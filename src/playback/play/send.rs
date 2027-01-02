//! Reads a file from the mount and sends the asked part of it.
//!
//! The mount is a network folder: a read can hang for as long as it likes.
//! Every read therefore runs on its own thread with a limited wait, and only a
//! limited number of threads can be stuck at once, so the rest of the program
//! goes on.
use std::{fs::File, future::Future, io, os::unix::fs::FileExt, path::PathBuf, sync::Arc, time::Duration};

use crate::{altmount::Failure, usenet::native::Stream};
use axum::{
    body::{Body, Bytes},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use chrono::{DateTime, Utc};
use tokio::sync::{Semaphore, mpsc};

/// The first chunk is small so the picture starts early; later ones are large.
const FIRST_CHUNK: u64 = 64 << 10;
const CHUNK: u64 = 1 << 20;
/// A read this slow is written in the log: it tells whether a player that
/// stopped to wait was waiting for the file or for something after us.
const SLOW: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub struct Reads {
    slots: Arc<Semaphore>,
    wait: Duration,
}

impl Default for Reads {
    fn default() -> Self {
        Reads { slots: Arc::new(Semaphore::new(64)), wait: Duration::from_secs(30) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ReadError {
    Missing,
    Broken,
    /// No answer within the wait.
    Hangs,
}

impl Reads {
    /// Runs one short piece of file work. A thread that hangs keeps its slot.
    pub async fn run<T: Send + 'static>(&self, work: impl FnOnce() -> io::Result<T> + Send + 'static) -> Result<T, ReadError> {
        let slots = self.slots.clone();
        let job = async move {
            let slot = slots.acquire_owned().await.map_err(io::Error::other)?;
            let work = move || {
                let _slot = slot;
                work()
            };
            tokio::task::spawn_blocking(work).await.map_err(io::Error::other)?
        };
        match tokio::time::timeout(self.wait, job).await {
            Err(_) => Err(ReadError::Hangs),
            Ok(Err(error)) if error.kind() == io::ErrorKind::NotFound => Err(ReadError::Missing),
            Ok(Err(_)) => Err(ReadError::Broken),
            Ok(Ok(value)) => Ok(value),
        }
    }
}

enum Source {
    Mount(Arc<File>),
    Native(Box<Stream>),
}

pub struct Video {
    file: Source,
    first_at: u64,
    pub source: HeaderValue,
    pub size: u64,
    modified: DateTime<Utc>,
    content_type: &'static str,
    /// The first bytes, when they were read to see that the file really opens.
    beginning: Bytes,
}

fn content_type(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
        "mkv" => "video/x-matroska",
        "mp4" | "m4v" => "video/mp4",
        "avi" => "video/x-msvideo",
        "ts" | "m2ts" => "video/mp2t",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mpg" | "mpeg" => "video/mpeg",
        "wmv" => "video/x-ms-wmv",
        _ => "application/octet-stream",
    }
}

fn read_at(file: &File, at: u64, length: u64) -> io::Result<Bytes> {
    let mut chunk = vec![0; length as usize];
    let read = loop {
        match file.read_at(&mut chunk, at) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            other => break other?,
        }
    };
    if read == 0 && length > 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    chunk.truncate(read);
    Ok(chunk.into())
}

/// Opens the file `find` names. With `beginning` the first bytes are read too,
/// so a file that opens but cannot be read is known before anything is sent.
pub async fn open(reads: &Reads, beginning: bool, find: impl FnOnce() -> Option<PathBuf> + Send + 'static) -> Result<Video, ReadError> {
    reads
        .run(move || {
            let path = find().ok_or(io::ErrorKind::NotFound)?;
            let file = File::open(&path)?;
            let info = file.metadata()?;
            if !info.is_file() {
                return Err(io::ErrorKind::NotFound.into());
            }
            let size = info.len();
            let beginning = if beginning { read_at(&file, 0, size.min(FIRST_CHUNK))? } else { Bytes::new() };
            let modified: DateTime<Utc> = info.modified()?.into();
            // The mount is read-only. Distinguish files even if their length
            // and modification date rounded to a second happen to match.
            use sha2::{Digest, Sha256};
            let mut identity = Sha256::new();
            identity.update(path.as_os_str().as_encoded_bytes());
            identity.update(size.to_be_bytes());
            identity.update(modified.timestamp().to_be_bytes());
            identity.update(modified.timestamp_subsec_nanos().to_be_bytes());
            let source = value(hex::encode(identity.finalize()));
            Ok(Video {
                source,
                first_at: 0,
                file: Source::Mount(Arc::new(file)),
                size,
                modified,
                content_type: content_type(&path),
                beginning,
            })
        })
        .await
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Whole,
    Range { start: u64, length: u64 },
    Outside,
}

/// Reads a `Range` header. Several ranges at once are answered with the whole
/// file, which the standard allows and no player asks for.
fn part(header: &str, size: u64) -> Part {
    let number = |s: &str| if s.bytes().all(|b| b.is_ascii_digit()) { s.parse::<u64>().ok() } else { None };
    let Some(ranges) = header.strip_prefix("bytes=") else { return Part::Outside };
    let mut ranges = ranges.split(',').map(str::trim).filter(|r| !r.is_empty());
    let (Some(range), None) = (ranges.next(), ranges.next()) else { return Part::Whole };
    let Some((first, last)) = range.split_once('-') else { return Part::Outside };
    let (first, last) = (first.trim(), last.trim());
    let (start, end) = if first.is_empty() {
        let Some(length) = number(last) else { return Part::Outside };
        (size.saturating_sub(length), size)
    } else {
        let Some(start) = number(first) else { return Part::Outside };
        match (last.is_empty(), number(last)) {
            (true, _) => (start, size),
            (false, Some(last)) if last >= start => (start, size.min(last.saturating_add(1))),
            _ => return Part::Outside,
        }
    };
    match size {
        0 => Part::Whole,
        _ if start >= end => Part::Outside,
        _ => Part::Range { start, length: end - start },
    }
}

fn date(headers: &HeaderMap, name: header::HeaderName) -> Option<i64> {
    let text = headers.get(name)?.to_str().ok()?;
    DateTime::parse_from_rfc2822(text).ok().map(|d| d.timestamp())
}

impl Video {
    /// The part to send, or the answer when nothing is to be sent.
    pub fn asked(&self, headers: &HeaderMap) -> Result<Part, Response> {
        let modified = self.modified.timestamp();
        let refuse = |status: StatusCode| {
            let mut answer = status.into_response();
            self.describe(answer.headers_mut());
            answer
        };
        if date(headers, header::IF_UNMODIFIED_SINCE).is_some_and(|since| modified > since) {
            return Err(refuse(StatusCode::PRECONDITION_FAILED));
        }
        if !headers.contains_key(header::IF_NONE_MATCH) && date(headers, header::IF_MODIFIED_SINCE).is_some_and(|since| modified <= since) {
            return Err(refuse(StatusCode::NOT_MODIFIED));
        }
        // The file has no ETag, so only the exact date proves it is unchanged.
        let unchanged = !headers.contains_key(header::IF_RANGE) || date(headers, header::IF_RANGE) == Some(modified);
        let Some(range) = headers.get(header::RANGE).filter(|_| unchanged) else { return Ok(Part::Whole) };
        match part(range.to_str().unwrap_or_default(), self.size) {
            Part::Outside => {
                let mut answer = refuse(StatusCode::RANGE_NOT_SATISFIABLE);
                answer.headers_mut().insert(header::CONTENT_RANGE, value(format!("bytes */{}", self.size)));
                Err(answer)
            }
            part => Ok(part),
        }
    }

    fn describe(&self, headers: &mut HeaderMap) {
        headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-transform"));
        headers.insert(header::LAST_MODIFIED, value(self.modified.format("%a, %d %b %Y %H:%M:%S GMT").to_string()));
    }

    fn span(&self, part: Part) -> (u64, u64) {
        match part {
            Part::Range { start, length } => (start, length),
            _ => (0, self.size),
        }
    }

    /// Status and headers for `part`; the body is still empty.
    pub fn head(&self, part: Part) -> Response {
        let (start, length) = self.span(part);
        let mut answer = Response::new(Body::empty());
        let headers = answer.headers_mut();
        self.describe(headers);
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(self.content_type));
        headers.insert(header::CONTENT_LENGTH, length.into());
        if matches!(part, Part::Range { .. }) {
            headers.insert(header::CONTENT_RANGE, value(format!("bytes {start}-{}/{}", start + length - 1, self.size)));
            *answer.status_mut() = StatusCode::PARTIAL_CONTENT;
        }
        answer
    }

    pub(super) fn probe_stream(&self) -> Option<Stream> {
        match &self.file {
            Source::Native(stream) => Some(stream.fresh()),
            Source::Mount(_) => None,
        }
    }

    pub(super) fn from_native(stream: Stream) -> Self {
        Self {
            source: value(stream.identity.clone()),
            size: stream.video.size,
            modified: stream.modified,
            content_type: content_type(std::path::Path::new(&stream.video.name)),
            file: Source::Native(Box::new(stream)),
            first_at: 0,
            beginning: Bytes::new(),
        }
    }

    pub(super) async fn native(reads: &Reads, stream: Stream, headers: &HeaderMap, head: bool) -> Result<Self, Failure> {
        let mut video = Self::from_native(stream);
        if !head && let Ok(part) = video.asked(headers) {
            let (at, len) = video.span(part);
            video.first_at = at;
            if let Source::Native(stream) = &mut video.file {
                video.beginning = native_read(reads, stream, at, len.min(FIRST_CHUNK)).await?;
            }
        }
        Ok(video)
    }

    async fn read(&mut self, reads: &Reads, at: u64, length: u64) -> Result<Bytes, ReadError> {
        let file = match &mut self.file {
            Source::Mount(file) => file.clone(),
            Source::Native(stream) => {
                return native_read(reads, stream, at, length).await.map_err(|failure| {
                    tracing::warn!(?failure, at, "native Usenet read failed after sending headers");
                    ReadError::Broken
                });
            }
        };
        let asked = std::time::Instant::now();
        let answer = reads.run(move || read_at(&file, at, length)).await;
        let took = asked.elapsed();
        if took >= SLOW {
            tracing::warn!(seconds = took.as_secs(), at, size = self.size, "the file answered slowly; the player may have waited");
        }
        answer
    }

    /// Sends `part`. `sent` hears about every chunk handed to the connection,
    /// and whether it was the last;
    /// `stop` ends the answer at once, also when the player is paused. Both are
    /// dropped as soon as the player leaves.
    pub async fn send(
        mut self,
        reads: &Reads,
        part: Part,
        mut sent: impl FnMut(u64, bool) + Send + 'static,
        stop: impl Future<Output = ()> + Send + 'static,
    ) -> Response {
        let mut answer = self.head(part);
        let (start, length) = self.span(part);
        if length == 0 {
            return answer;
        }
        // Read before the status is sent, so a failure can still be told.
        let first = if start == self.first_at && !self.beginning.is_empty() {
            Ok(self.beginning.slice(..self.beginning.len().min(length as usize)))
        } else {
            self.read(reads, start, length.min(FIRST_CHUNK)).await
        };
        let mut chunk = match first {
            Ok(chunk) => chunk,
            Err(error) => {
                let (status, text) = error.answer();
                return refusal(status, text);
            }
        };
        let (sender, mut receiver) = mpsc::channel::<Bytes>(1);
        let reads = reads.clone();
        tokio::spawn(async move {
            let end = start + length;
            let work = async {
                let (mut at, mut size) = (start, FIRST_CHUNK);
                loop {
                    let read = chunk.len() as u64;
                    if sender.send(chunk).await.is_err() {
                        return;
                    }
                    at += read;
                    sent(read, at >= end);
                    if at >= end {
                        return;
                    }
                    size = (size * 2).min(CHUNK);
                    let next = tokio::select! {
                        next = self.read(&reads, at, size.min(end - at)) => next,
                        _ = sender.closed() => return,
                    };
                    match next {
                        Ok(next) => chunk = next,
                        Err(error) => {
                            tracing::warn!(?error, at, size = self.size, "the video stopped: the file could not be read");
                            return;
                        }
                    }
                }
            };
            tokio::select! { _ = work => {}, _ = stop => {} }
        });
        let mut left = length;
        *answer.body_mut() = Body::from_stream(futures::stream::poll_fn(move |context| {
            receiver.poll_recv(context).map(|chunk| match chunk {
                Some(chunk) => {
                    left -= chunk.len() as u64;
                    Some(Ok(chunk))
                }
                // Break the connection: a cut-off film must not look complete.
                None if left > 0 => {
                    left = 0;
                    Some(Err(io::Error::from(io::ErrorKind::UnexpectedEof)))
                }
                None => None,
            })
        }));
        answer
    }
}

async fn native_read(reads: &Reads, stream: &mut Stream, at: u64, len: u64) -> Result<Bytes, Failure> {
    tokio::time::timeout(reads.wait, async {
        let _slot = reads.slots.acquire().await.map_err(|_| Failure::Unavailable)?;
        stream.read(at, len).await
    })
    .await
    .unwrap_or(Err(Failure::Unavailable))
}

fn value(text: String) -> HeaderValue {
    HeaderValue::from_str(&text).unwrap_or(HeaderValue::from_static(""))
}

/// A short Danish error. Never cached: the next try can work.
pub fn refusal(status: StatusCode, text: &str) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], text.to_string()).into_response()
}

impl ReadError {
    pub fn answer(self) -> (StatusCode, &'static str) {
        match self {
            ReadError::Hangs => (StatusCode::GATEWAY_TIMEOUT, "Filen svarer ikke lige nu. Prøv igen om lidt."),
            _ => (StatusCode::BAD_GATEWAY, "Filen kan ikke læses lige nu. Prøv igen om lidt."),
        }
    }
}

#[cfg(test)]
mod tests;
