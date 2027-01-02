//! The talk with AltMount: send one NZB, understand the answer.
use std::{collections::HashMap, sync::LazyLock, time::Duration};

use anyhow::bail;
use regex::Regex;
use reqwest::{
    StatusCode,
    multipart::{Form, Part},
};
use serde::Deserialize;

use super::files;
use crate::{app::App, model::Target};

/// How long AltMount may work on one upload.
pub const PATIENCE: u64 = 100;

/// Why AltMount gave no file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trouble {
    /// The articles are gone, or there is no video in it.
    Dead,
    /// A format limitation of this engine says nothing about article availability.
    Unsupported,
    /// AltMount tried this upload and could not open it.
    Broken,
    /// Finished, but not one clear video.
    Unclear,
    /// Finished without a video for the request; the import's files say why.
    NoVideo,
    /// Too slow, or an answer nobody understands. Only a repeat says something.
    Strange,
    /// AltMount or its news servers are out; nothing is known about the upload.
    Outage,
    /// The indexer cannot send any NZB now; nothing is known about the upload.
    NoNzb,
}

/// Texts that mean the same NZB can never work.
const DEAD: [&str; 10] = [
    "no such article",
    "total size is zero",
    "fast-fail segment check failed",
    "missing segments",
    "contains only par2",
    "contains no valid files",
    "on any of the configured usenet providers",
    "segments cover only",
    "is truncated: followed",
    "bad header crc",
];
const UNSUPPORTED: &[&str] = &[
    "not supported",
    "unsupported format",
    "unsupported archive",
    "7zip",
    "7z archive",
    "password protected",
    "password-protected",
    "archive encrypted",
    "no files with allowed extensions found",
    "does not match allowed extensions",
];
/// Texts about the upload itself that a later try has been seen to survive.
/// "Processing failed" is not one: it also covers AltMount's own faults.
const BROKEN: [&str; 7] = [
    "all files failed validation",
    "failed to iterate rar archive",
    "rardecode:",
    "incomplete nzb data",
    "failed to parse nzb file",
    "no valid first rar part found",
    "no valid files found in rar archive",
];
/// Texts about AltMount or its news servers. They win over the lists above.
const OUTAGE: [&str; 18] = [
    "inconclusive",
    "connection pool",
    "context deadline exceeded",
    "context canceled",
    "connection refused",
    "connection reset",
    "too many connections",
    "broken pipe",
    "no such host",
    "dial tcp",
    "i/o timeout",
    "tls:",
    "authentication",
    "socket not connected",
    "endpoint is not connected",
    "permission denied",
    "no space left",
    "database is locked",
];

pub(super) fn failure(status: StatusCode, body: &str) -> Trouble {
    let body = body.to_lowercase();
    let says = |texts: &[&str]| texts.iter().any(|text| body.contains(text));
    match status.as_u16() {
        _ if says(UNSUPPORTED) && !says(&OUTAGE) => Trouble::Unsupported,
        _ if says(&DEAD) && !says(&OUTAGE) => Trouble::Dead,
        // 500 is both for a bad upload and for AltMount's own faults.
        500 if says(&BROKEN) && !says(&OUTAGE) => Trouble::Broken,
        // 404: AltMount's streaming is switched off.
        500.. | 300..=399 | 401 | 403 | 404 | 429 => Trouble::Outage,
        _ => Trouble::Strange,
    }
}

/// AltMount's own short text, for the log.
fn message(body: &str, key: &str) -> String {
    let answer: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let texts = [&answer["error"]["message"], &answer["error"]["details"], &answer["message"]];
    let text = texts.iter().filter_map(|text| text.as_str()).collect::<Vec<_>>().join(" ");
    let text = if key.is_empty() { text } else { text.replace(key, "***") };
    text.trim().chars().take(300).collect()
}

#[derive(Deserialize)]
struct Stream {
    url: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    streams: Option<Vec<Stream>>,
}

/// The path in AltMount's stream address. Its download key is dropped here.
fn stream_path(address: &str) -> Option<String> {
    let base = url::Url::parse("http://altmount/").ok()?;
    let address = base.join(address).ok()?;
    if address.path() != "/api/files/stream" || !address.username().is_empty() {
        return None;
    }
    let path = address.query_pairs().find(|(name, _)| name == "path")?.1.into_owned();
    let path = if path.starts_with('/') { path } else { format!("/{path}") };
    files::is_plain(&path).then_some(path)
}

fn extra_words(text: &str) -> HashMap<String, usize> {
    static WORDS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:^|[^a-z0-9])(samples?|trailers?|featurettes?|extras?)(?:$|[^a-z0-9])").expect("fixed pattern")
    });
    let mut count = HashMap::new();
    for word in WORDS.captures_iter(text) {
        *count.entry(word[1].to_lowercase().trim_end_matches('s').to_string()).or_default() += 1;
    }
    count
}

/// The one real video; samples, trailers and extras are left out. Several real
/// videos are never guessed between.
fn choose(streams: Vec<Stream>) -> Result<String, Trouble> {
    let mut videos = Vec::new();
    for stream in streams {
        videos.push((stream_path(&stream.url).ok_or(Trouble::Strange)?, stream.name));
    }
    if videos.len() == 1 {
        return Ok(videos.remove(0).0);
    }
    let folders = |path: &str| -> Vec<String> { path.rsplit_once('/').map_or("", |(dir, _)| dir).split('/').map(String::from).collect() };
    let Some(mut shared) = videos.first().map(|(path, _)| folders(path)) else { return Err(Trouble::NoVideo) };
    for (path, _) in &videos {
        let same = shared.iter().zip(folders(path)).take_while(|(a, b)| *a == b).count();
        shared.truncate(same);
    }
    // `Trailer.Park.Boys` in the upload's own name says nothing about a file.
    let normal = extra_words(shared.last().map_or("", String::as_str));
    let marked = |text: &str| extra_words(text).iter().any(|(word, count)| count > normal.get(word).unwrap_or(&0));
    videos.retain(|(path, name)| {
        let dirs = folders(path);
        !(dirs.iter().any(|dir| files::is_extra_folder(dir))
            || dirs[shared.len()..].iter().any(|dir| marked(dir))
            || marked(files::stem(path))
            || marked(files::stem(name)))
    });
    if videos.len() == 1 { Ok(videos.remove(0).0) } else { Err(Trouble::Unclear) }
}

/// `None` when the answer is too large.
pub(super) async fn text(mut response: reqwest::Response) -> reqwest::Result<Option<String>> {
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await? {
        body.extend_from_slice(&part);
        if body.len() > 1 << 20 {
            return Ok(None);
        }
    }
    Ok(Some(String::from_utf8_lossy(&body).into_owned()))
}

/// Sends the NZB and waits until AltMount can serve its video. The answer is
/// the file's path below the mount.
pub async fn send(app: &App, target: &Target, filename: String, nzb: Vec<u8>) -> Result<String, Trouble> {
    let config = &app.config.altmount;
    let form = Form::new()
        .part("file", Part::bytes(nzb).file_name(filename.clone()))
        .text("timeout", PATIENCE.to_string())
        .text("category", super::category(app).to_string())
        .text("season", target.season.to_string())
        .text("episode", target.episode.to_string());
    let request = app
        .http_no_redirect
        .post(format!("{}/api/nzb/streams", config.url))
        .header("X-Api-Key", &config.api_key)
        .timeout(Duration::from_secs(PATIENCE + 10))
        .multipart(form);
    let answered = async {
        let response = request.send().await?;
        Ok::<_, reqwest::Error>((response.status(), text(response).await?))
    };
    let (status, body) = answered.await.map_err(|error| {
        tracing::warn!(error = %error.without_url(), "AltMount did not answer");
        Trouble::Outage
    })?;
    let body = body.ok_or(Trouble::Strange)?;
    if status != StatusCode::OK {
        let trouble = failure(status, &body);
        tracing::warn!(upload = filename, status = status.as_u16(), ?trouble, text = message(&body, &config.api_key), "AltMount refused");
        return Err(trouble);
    }
    let answer: Answer = serde_json::from_str(&body).map_err(|_| Trouble::Strange)?;
    choose(answer.streams.unwrap_or_default())
}

/// AltMount's own verdict on a file: `healthy`, `degraded`, `corrupted`, …
/// `None` when it has none or cannot be asked.
pub async fn health(app: &App, path: &str) -> Option<String> {
    #[derive(Deserialize)]
    struct List {
        data: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        file_path: String,
        status: String,
    }
    let config = &app.config.altmount;
    let request = app
        .http_no_redirect
        .get(format!("{}/api/health", config.url))
        .header("X-Api-Key", &config.api_key)
        .query(&[("search", path.rsplit('/').next()?), ("limit", "50")])
        .timeout(Duration::from_secs(2));
    let response = request.send().await.ok()?.error_for_status().ok()?;
    let list: List = serde_json::from_str(&text(response).await.ok()??).ok()?;
    let same = |item: &Item| item.file_path.trim_start_matches('/') == path.trim_start_matches('/');
    list.data.into_iter().find(same).map(|item| item.status.trim().to_lowercase())
}

pub async fn status(app: &App) -> anyhow::Result<String> {
    let config = &app.config.altmount;
    if config.url.is_empty() || config.api_key.is_empty() {
        bail!("AltMount er ikke forbundet endnu");
    }
    // Without a file the real address refuses with 400 when the key is right
    // and streaming is on. The version alone would prove neither.
    let check = app
        .http_no_redirect
        .post(format!("{}/api/nzb/streams", config.url))
        .header("X-Api-Key", &config.api_key)
        .timeout(Duration::from_secs(3))
        .multipart(Form::new().text("timeout", "1"));
    match check.send().await.map(|response| response.status().as_u16()) {
        Ok(400) => {}
        Ok(401 | 403) => bail!("AltMount afviser nøglen"),
        Ok(404) => bail!("Afspilning (Stremio) er slået fra i AltMount"),
        Ok(status) => bail!("AltMount svarer med fejl {status}"),
        Err(error) => {
            tracing::debug!(error = %error.without_url(), "AltMount status");
            bail!("AltMount svarer ikke")
        }
    }
    let request = app.http_no_redirect.get(format!("{}/api/system/stats", config.url)).timeout(Duration::from_secs(1));
    let version = async {
        let body = text(request.send().await.ok()?.error_for_status().ok()?).await.ok()??;
        let stats: serde_json::Value = serde_json::from_str(&body).ok()?;
        Some(stats["data"]["system"]["version"].as_str()?.trim().to_string()).filter(|version| !version.is_empty())
    };
    // An AltMount with a login does not tell its version to a key.
    Ok(version.await.unwrap_or_else(|| "ukendt version".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures() {
        use Trouble::*;
        for (status, text, want) in [
            (500, "Processing failed: fast-fail segment check failed: no such article", Dead),
            (500, "article not found on any of the configured Usenet providers", Dead),
            (500, "compressed media files are not supported", Unsupported),
            (400, "compressed files are not supported", Unsupported),
            (500, "encrypted archives are not supported", Unsupported),
            (500, "no valid files found in 7zip archive", Unsupported),
            (500, "contains no valid files: no valid files found, codec not supported", Unsupported),
            (500, "failed to iterate RAR archive: rardecode: invalid volume number", Broken),
            (500, "no valid first RAR part found in archive", Broken),
            (503, "importer busy", Outage),
            (500, "internal error", Outage),
            (500, "NZB processing failed", Outage),
            (500, "segment check inconclusive: connection pool exhausted", Outage),
            (500, "failed to store metadata: read-only file system", Outage),
            (500, "compressed media files are not supported: permission denied", Outage),
            (500, "failed to list files in 7zip archive: transport endpoint is not connected", Outage),
            (500, "article not found on any of the configured usenet providers: dial tcp: i/o timeout", Outage),
            (401, "Invalid X-Api-Key", Outage),
            (403, "", Outage),
            (404, "Stremio endpoint not found", Outage),
            (429, "", Outage),
            (302, "", Outage),
            (408, "NZB processing timed out", Strange),
            (400, "Episode not specified", Strange),
        ] {
            assert_eq!(failure(StatusCode::from_u16(status).unwrap(), text), want, "{status} {text}");
        }
    }

    fn pick(paths: &[&str]) -> Result<String, Trouble> {
        choose(
            paths
                .iter()
                .map(|p| Stream { url: format!("http://a/api/files/stream?path={p}&download_key=k"), name: String::new() })
                .collect(),
        )
    }

    #[test]
    fn one_video() {
        let film = "/nuvio/Movie.2024/Movie.2024.1080p.mkv";
        let boys = "/nuvio/Trailer.Park.Boys.2006/Trailer.Park.Boys.2006.1080p.mkv";
        for (paths, want) in [
            (&[film][..], Ok(film)),
            (&["%2Fnuvio%2FMovie+2024%2FMovie%26.mkv"], Ok("/nuvio/Movie 2024/Movie&.mkv")),
            (&["nuvio/a.mkv"], Ok("/nuvio/a.mkv")),
            (&["/nuvio/Movie.2024/Sample/sample.mkv"], Ok("/nuvio/Movie.2024/Sample/sample.mkv")),
            (&[film, "/nuvio/Movie.2024/Sample/Movie.2024.1080p.mkv"], Ok(film)),
            (
                &[
                    film,
                    "/nuvio/Movie.2024/Movie.2024-sample.mkv",
                    "/nuvio/Movie.2024/Movie.2024.Trailer.mkv",
                    "/nuvio/Movie.2024/Extras/Deleted.Scene.mkv",
                    "/nuvio/Movie.2024/Featurettes/Making.Of.mkv",
                ],
                Ok(film),
            ),
            (&[boys, "/nuvio/Trailer.Park.Boys.2006/Trailer.Park.Boys.2006.Trailer.mkv"], Ok(boys)),
            (&["/nuvio/S/S01E01.mkv", "/nuvio/S/S01E02.mkv", "/nuvio/S/Sample/sample.mkv"], Err(Trouble::Unclear)),
            (&["/nuvio/M/Sample/sample.mkv", "/nuvio/M/Trailers/trailer.mkv"], Err(Trouble::Unclear)),
            (&["/a.mkv", "/b.mkv"], Err(Trouble::Unclear)),
            (&[], Err(Trouble::NoVideo)),
            (&["/nuvio/../../etc/passwd"], Err(Trouble::Strange)),
            (&[film, "/nuvio/../../etc/passwd"], Err(Trouble::Strange)),
            (&["%2Fnuvio%2F..%2F..%2Fetc%2Fpasswd"], Err(Trouble::Strange)),
        ] {
            assert_eq!(pick(paths), want.map(String::from), "{paths:?}");
        }
        let elsewhere = Stream { url: "http://a/elsewhere?path=/a.mkv".into(), name: String::new() };
        assert_eq!(choose(vec![elsewhere]), Err(Trouble::Strange));
    }

    #[test]
    fn log_text_has_no_key() {
        let body = r#"{"error":{"message":"bad key topsecret","details":"d"}}"#;
        assert_eq!(message(body, "topsecret"), "bad key *** d");
        assert_eq!(message("<html>", ""), "");
    }
}
