//! Reads the real languages, picture and length of a prepared file.
use std::{path::Path, process::Stdio, time::Duration};

use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, params};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::Semaphore,
    time::timeout,
};

use crate::{
    altmount,
    app::App,
    db::now,
    model::{Candidate, Kind, Measured, Release, Target},
};

#[cfg(test)]
mod tests;
mod tracks;

/// Waiting for a turn, ffprobe and the NFO together.
const TOTAL: Duration = Duration::from_secs(90);
const FFPROBE: Duration = Duration::from_secs(30);
/// ffmpeg's own default, stated so another build cannot read more of a cold
/// file: the header is enough, and every byte comes from Usenet.
const PROBE_BYTES: &str = "5000000";
const AT_ONCE: usize = 4;
const DAY: i64 = 24 * 3600;
const TRUST: i64 = 60 * DAY;
const KEEP: i64 = 180 * DAY;

pub struct State {
    turns: Semaphore,
}

impl Default for State {
    fn default() -> Self {
        State { turns: Semaphore::new(AT_ONCE) }
    }
}

/// The file was read and cannot be played by anybody: no video, encrypted, or
/// not a video file at all. Every other error of `measure` (a slow or missing
/// mount) says nothing about the upload.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unplayable(&'static str);

impl std::fmt::Display for Unplayable {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Unplayable {}

/// The file inside the upload: `S01E02`, or empty for a film.
pub(crate) fn part(target: &Target) -> String {
    match target.kind {
        Kind::Movie => String::new(),
        Kind::Series => format!("S{:02}E{:02}", target.season, target.episode),
    }
}

/// Runs ffprobe with a time and byte limit and saves the answer for this exact
/// upload. A recent answer is reused, also from another episode of the same
/// season pack. An `Unplayable` error is a verdict on the upload.
pub async fn measure(app: &App, target: &Target, candidate: &Candidate, path: &str) -> Result<Measured> {
    measure_with(app, target, candidate, async {
        // A file straight in the category folder has other uploads' NFO beside it.
        let own_folder = path.split('/').filter(|p| !p.is_empty()).count() > 2;
        let path = path.to_owned();
        let file = altmount::aside(app, move |app| altmount::on_mount(app, &path))
            .await
            .context("AltMount did not answer in time")?
            .context("the file is not on the AltMount mount")?;
        read(&file, own_folder).await
    })
    .await
}

/// The mount lookup or loopback server starts only once a probe slot is free.
pub(crate) async fn measure_with(
    app: &App,
    target: &Target,
    candidate: &Candidate,
    source: impl Future<Output = Result<Measured>>,
) -> Result<Measured> {
    if let Some(found) = recent(app, target, &candidate.release)? {
        return Ok(found);
    }
    let measured = timeout(TOTAL, async {
        let _turn = app.measure.turns.acquire().await?;
        source.await
    })
    .await
    .context("measuring took too long")??;
    save(app, target, &candidate.release, &measured)?;
    Ok(measured)
}

async fn read(file: &Path, own_folder: bool) -> Result<Measured> {
    probe(file.as_os_str(), Some((file, own_folder))).await
}

pub(crate) async fn read_http(url: &str) -> Result<Measured> {
    probe(url.as_ref(), None).await
}

async fn probe(input: &std::ffi::OsStr, nfo: Option<(&Path, bool)>) -> Result<Measured> {
    let mut command = ffprobe(nfo.is_none());
    command.args(["-show_entries", tracks::ENTRIES]).arg(input);
    let mut found = tracks::parse(&run(command, FFPROBE).await?)?;
    if let Some((file, own_folder)) = nfo
        && found.nfo_helps()
    {
        let file = file.to_owned();
        if let Some(nfo) = tokio::task::spawn_blocking(move || tracks::nfo_beside(&file, own_folder)).await? {
            found.use_nfo(&nfo);
        }
    }
    if found.measured.hdr10 {
        // HDR10+ is only written on the pictures, so one has to be decoded.
        // Failing to costs the mark, not the measurement.
        let mut command = ffprobe(nfo.is_none());
        command.args(["-select_streams", &found.video_index.to_string(), "-read_intervals", "%+#1"]);
        command.args(["-show_entries", "frame_side_data=side_data_type"]).arg(input);
        let frame = run(command, FFPROBE).await.unwrap_or_default();
        found.measured.hdr10_plus = String::from_utf8_lossy(&frame).contains("SMPTE2094-40");
    }
    Ok(found.measured)
}

fn ffprobe(http: bool) -> Command {
    let mut command = Command::new("ffprobe");
    if http {
        command.args(["-protocol_whitelist", "http,tcp", "-format_whitelist", "matroska,webm,mov,mp4,m4a,3gp,3g2,mj2,avi,mpegts"]);
    }
    command.args(["-v", "error", "-probesize", PROBE_BYTES, "-of", "json"]);
    command
}

/// The output of a program that is killed at the limit or when nobody waits.
async fn run(mut command: Command, limit: Duration) -> Result<Vec<u8>> {
    command.env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default()).env("LC_ALL", "C");
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = command.spawn().context("start ffprobe")?;
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let (status, output, errors) =
        timeout(limit, async { tokio::join!(child.wait(), start_of(stdout, 1 << 20), start_of(stderr, 16 << 10)) })
            .await
            .context("ffprobe did not finish in time")?;
    if !status?.success() {
        // The text holds the file name and goes no further than here.
        let errors = String::from_utf8_lossy(&errors);
        if errors.contains("Invalid data found when processing input") && !errors.contains("Input/output error") {
            return Err(Unplayable("the file is not a video").into());
        }
        bail!("ffprobe could not read the file");
    }
    Ok(output)
}

/// Keeps the first `limit` bytes and reads the rest away, so the program
/// never stands still on a full pipe.
async fn start_of(pipe: Option<impl AsyncRead + Unpin>, limit: u64) -> Vec<u8> {
    let mut kept = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = (&mut pipe).take(limit).read_to_end(&mut kept).await;
        let _ = tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await;
    }
    kept
}

fn save(app: &App, target: &Target, release: &Release, measured: &Measured) -> Result<()> {
    if release.guid.is_empty() {
        return Ok(()); // It would speak for every upload without an id.
    }
    let media = serde_json::to_string(measured)?;
    app.db.with(|c| {
        c.execute("DELETE FROM measured WHERE measured_at<?1", [now() - KEEP])?;
        c.execute(
            "INSERT INTO measured(upload,part,name,size,media,measured_at) VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(upload,part) DO UPDATE SET name=excluded.name, size=excluded.size, media=excluded.media, measured_at=excluded.measured_at",
            params![release.upload_key(), part(target), release.name, release.size as i64, media, now()],
        )
    })?;
    Ok(())
}

/// What one episode says about the others in its pack. Length and picture
/// belong to that one file.
fn languages_only(measured: Measured) -> Measured {
    Measured { audio: measured.audio, unnamed_audio: measured.unnamed_audio, subtitles: measured.subtitles, ..Default::default() }
}

/// `S01E` when another episode may speak for this one. A pack of a whole
/// series can hold seasons in other languages, so only the same season.
fn season_prefix(target: &Target) -> Option<String> {
    (target.kind == Kind::Series).then(|| format!("S{:02}E", target.season))
}

fn recent(app: &App, target: &Target, release: &Release) -> Result<Option<Measured>> {
    let part = part(target);
    let row: Option<(String, String)> = app.db.with(|c| {
        c.query_row(
            "SELECT part, media FROM measured WHERE upload=?1 AND measured_at>?2 AND (part=?3 OR substr(part,1,length(?4))=?4)
             ORDER BY part=?3 DESC, part LIMIT 1",
            params![release.upload_key(), now() - TRUST, part, season_prefix(target)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
    })?;
    // A row that cannot be read is measured again.
    let Some((found, Ok(measured))) = row.map(|(found, media)| (found, serde_json::from_str(&media))) else { return Ok(None) };
    Ok(Some(if found == part { measured } else { languages_only(measured) }))
}

/// Puts saved measurements on the candidates (a season pack's first episode
/// speaks for the whole pack). The exact upload is preferred; else the same
/// name with the same size, where only the indexer's own overhead differs
/// (0.1 %). A width of 0 means that only the languages are known.
pub fn apply(app: &App, target: &Target, candidates: &mut [Candidate]) {
    let part = part(target);
    let season = season_prefix(target);
    let result = app.db.with(|c| {
        let mut query = c.prepare_cached(
            "SELECT upload=?1, part, media FROM measured
             WHERE (upload=?1 OR (name=?2 AND size>0 AND abs(size-?3)*1000<=max(size,?3))) AND (part=?4 OR substr(part,1,length(?5))=?5)
             ORDER BY upload=?1 DESC, part=?4 DESC, part LIMIT 1",
        )?;
        for candidate in candidates.iter_mut() {
            let release = &candidate.release;
            let row: Option<(bool, String, String)> = query
                .query_row(params![release.upload_key(), release.name, release.size as i64, part, season], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .optional()?;
            let Some((same_upload, found, media)) = row else { continue };
            let Ok(measured) = serde_json::from_str(&media) else { continue };
            if same_upload && found == part {
                candidate.measured = Some(measured);
            } else if candidate.measured.is_none() {
                candidate.measured = Some(if found == part { measured } else { languages_only(measured) });
            }
        }
        Ok(())
    });
    if let Err(error) = result {
        tracing::warn!(%error, "saved measurements could not be read");
    }
}
