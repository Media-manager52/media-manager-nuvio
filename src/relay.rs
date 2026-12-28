//! An independent loopback listener for video only. Keep this process alive
//! while replacing the main service. Every continuation goes through the
//! original token, profile, limits and stop checks again.
use axum::{
    Router,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header::*},
    response::{IntoResponse, Response},
    routing::get,
};
use reqwest::Client;
use std::{io, net::Ipv4Addr, time::Duration};
use tokio::time::{Instant, sleep, timeout};
#[cfg(test)]
mod tests;

#[derive(Clone)]
struct Relay {
    port: u16,
    client: Client,
    pause: Duration,
}

pub async fn serve(listen: u16, upstream: u16) -> anyhow::Result<()> {
    anyhow::ensure!(listen != 0 && upstream != 0 && listen != upstream, "Brug to forskellige portnumre.");
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, listen)).await?;
    axum::serve(listener, router(upstream, Duration::from_secs(1))?).await?;
    Ok(())
}

fn router(port: u16, pause: Duration) -> anyhow::Result<Router> {
    let client = Client::builder()
        .no_proxy()
        .no_gzip()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .build()?;
    Ok(Router::new().route("/{token}/usenet/{id}", get(forward)).route("/{token}/uden-unge/usenet/{id}", get(forward)).with_state(Relay {
        port,
        client,
        pause,
    }))
}

struct Request {
    relay: Relay,
    url: reqwest::Url,
    method: Method,
    headers: HeaderMap,
}

impl Request {
    async fn send(&self) -> Option<reqwest::Response> {
        let until = Instant::now() + Duration::from_secs(120);
        loop {
            let request = self.relay.client.request(self.method.clone(), self.url.clone()).headers(self.headers.clone());
            // Only bound the wait for headers. The film can last for hours.
            if let Ok(response) = timeout(Duration::from_secs(180), request.send()).await.ok()? {
                if !matches!(response.status().as_u16(), 502..=504) {
                    return Some(response);
                }
                // Application errors such as a failed preparation carry a
                // message for the player. Never replay a preparation.
                if response.status() != StatusCode::BAD_GATEWAY || response.headers().contains_key(CONTENT_TYPE) {
                    return Some(response);
                }
            }
            if Instant::now() >= until || self.headers.contains_key("x-mm-prepare") {
                return None;
            }
            sleep(self.relay.pause).await;
        }
    }
}

async fn forward(State(relay): State<Relay>, method: Method, uri: Uri, headers: HeaderMap) -> Response {
    // Do not let URL normalisation turn a video path into another route.
    let path = uri.path();
    if path
        .split('/')
        .skip(1)
        .any(|s| s.is_empty() || s == "." || s == ".." || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b)))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(url) = reqwest::Url::parse(&format!("http://127.0.0.1:{}{}", relay.port, path)) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let mut request = Request { relay, url, method, headers: HeaderMap::new() };
    for key in [
        RANGE,
        IF_RANGE,
        IF_MODIFIED_SINCE,
        IF_UNMODIFIED_SINCE,
        IF_NONE_MATCH,
        USER_AGENT,
        HeaderName::from_static("x-forwarded-for"),
        HeaderName::from_static("x-mm-prepare"),
    ] {
        if let Some(value) = headers.get_all(&key).iter().next_back() {
            request.headers.insert(key, value.clone());
        }
    }
    request.headers.insert("x-mm-relay", HeaderValue::from_static("1"));
    let Some(upstream) = request.send().await else { return StatusCode::BAD_GATEWAY.into_response() };
    let mut answer = upstream.status().into_response();
    for key in [
        CONTENT_LENGTH,
        CONTENT_RANGE,
        CONTENT_TYPE,
        ACCEPT_RANGES,
        LAST_MODIFIED,
        ETAG,
        CACHE_CONTROL,
        ACCESS_CONTROL_ALLOW_ORIGIN,
        REFERRER_POLICY,
        RETRY_AFTER,
    ] {
        if let Some(value) = upstream.headers().get(&key) {
            answer.headers_mut().insert(key, value.clone());
        }
    }
    if request.method != Method::HEAD {
        *answer.body_mut() = match span(&upstream) {
            Some(part) => {
                Body::from_stream(futures::stream::try_unfold(Transfer { request, upstream, part, retries: 0, cut_at: 0 }, Transfer::next))
            }
            None => Body::from_stream(upstream.bytes_stream().map_err(|_| io::Error::from(io::ErrorKind::UnexpectedEof))),
        };
    }
    answer
}

use futures::TryStreamExt;
#[derive(Debug, PartialEq)]
struct Span {
    next: u64,
    end: u64,
    total: u64,
    source: HeaderValue,
    modified: HeaderValue,
}

fn span(response: &reqwest::Response) -> Option<Span> {
    let h = response.headers();
    let len = h.get(CONTENT_LENGTH)?.to_str().ok()?.parse::<u64>().ok()?;
    let (next, end, total) = match response.status() {
        StatusCode::OK if !h.contains_key(CONTENT_RANGE) => (0, len, len),
        StatusCode::PARTIAL_CONTENT => {
            let (range, total) = h.get(CONTENT_RANGE)?.to_str().ok()?.strip_prefix("bytes ")?.split_once('/')?;
            let (first, last) = range.split_once('-')?;
            (first.parse().ok()?, last.parse::<u64>().ok()?.checked_add(1)?, total.parse().ok()?)
        }
        _ => return None,
    };
    if len == 0 || end > total || end.checked_sub(next)? != len || h.contains_key(CONTENT_ENCODING) {
        return None;
    }
    Some(Span { next, end, total, source: h.get("x-mm-source")?.clone(), modified: h.get(LAST_MODIFIED)?.clone() })
}

/// After this much more of the film, earlier cuts no longer count.
const RECOVERED: u64 = if cfg!(test) { 4 } else { 16 << 20 };

struct Transfer {
    request: Request,
    upstream: reqwest::Response,
    part: Span,
    /// Cuts in a row, and where the last one was.
    retries: u8,
    cut_at: u64,
}

impl Transfer {
    async fn next(mut self) -> io::Result<Option<(bytes::Bytes, Self)>> {
        let cut = || io::Error::from(io::ErrorKind::UnexpectedEof);
        while self.part.next < self.part.end {
            if let Ok(Some(chunk)) = self.upstream.chunk().await {
                if chunk.len() as u64 > self.part.end - self.part.next {
                    return Err(cut());
                }
                self.part.next += chunk.len() as u64;
                return Ok(Some((chunk, self)));
            }
            if self.part.next - self.cut_at >= RECOVERED {
                self.retries = 0;
            }
            self.cut_at = self.part.next;
            if self.retries >= 3 {
                return Err(cut());
            }
            self.retries += 1;
            let h = &mut self.request.headers;
            h.insert(RANGE, HeaderValue::from_str(&format!("bytes={}-{}", self.part.next, self.part.end - 1)).map_err(|_| cut())?);
            h.insert(IF_RANGE, self.part.modified.clone());
            h.insert("x-mm-resume", self.part.source.clone());
            let response = self.request.send().await.ok_or_else(cut)?;
            if response.status() != StatusCode::PARTIAL_CONTENT || span(&response).as_ref() != Some(&self.part) {
                return Err(cut());
            }
            self.upstream = response;
        }
        Ok(None)
    }
}
