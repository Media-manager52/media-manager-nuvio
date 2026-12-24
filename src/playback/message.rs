//! A short video that shows a Danish text, for players that show no errors.
use std::{path::PathBuf, process::Stdio, time::Duration};

use anyhow::{Context, Result, bail};
use axum::{
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use sha2::{Digest, Sha256};

use super::play::send;
use crate::app::App;

static FONT: &[u8] = include_bytes!("../../assets/Fredoka.ttf");
const LETTERS_PER_LINE: usize = 36;

pub async fn video(app: &App, text: &str) -> Response {
    answer(app, text, &HeaderMap::new()).await
}

/// The same for a player that asks for a range.
pub async fn answer(app: &App, text: &str, headers: &HeaderMap) -> Response {
    let reads = &app.playback.play.reads;
    // On its own task: a player that leaves meanwhile leaves no half folder.
    let (worker, words) = (app.clone(), text.to_string());
    let drawn = tokio::spawn(async move { clip(&worker, &words).await }).await;
    let opened = match drawn.unwrap_or_else(|error| Err(error.into())) {
        Ok(path) => send::open(reads, true, move || Some(path)).await.map_err(|error| anyhow::anyhow!("{error:?}")),
        Err(error) => Err(error),
    };
    let clip = match opened {
        Ok(clip) => clip,
        Err(error) => {
            tracing::warn!("no message video: {error:#}");
            let mut answer = send::refusal(StatusCode::TOO_MANY_REQUESTS, text);
            answer.headers_mut().insert(header::RETRY_AFTER, 30.into());
            return answer;
        }
    };
    let mut answer = match clip.asked(headers) {
        Ok(part) => clip.send(reads, part, |_, _| {}, std::future::pending()).await,
        Err(answer) => answer,
    };
    // The same address plays the film a moment later.
    answer.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("private, no-store"));
    answer
}

fn lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(line) if line.chars().count() + word.chars().count() < LETTERS_PER_LINE => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.into()),
        }
    }
    lines.truncate(6);
    lines
}

/// Draws the text once and keeps the file; there are only a few texts.
async fn clip(app: &App, text: &str) -> Result<PathBuf> {
    let folder = app.config.data_dir.join("messages");
    let path = folder.join(format!("{}.mp4", &hex::encode(Sha256::digest(text))[..24]));
    if tokio::fs::try_exists(&path).await? {
        return Ok(path);
    }
    // ffmpeg works in its own folder, so its filter needs no escaped paths.
    let work = folder.join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&work).await?;
    let drawn = draw(&work, &lines(text)).await;
    let kept = match drawn {
        Ok(()) => tokio::fs::rename(work.join("clip.mp4"), &path).await.context("keep the message video"),
        Err(error) => Err(error),
    };
    let _ = tokio::fs::remove_dir_all(&work).await;
    kept.map(|()| path)
}

async fn draw(work: &std::path::Path, lines: &[String]) -> Result<()> {
    tokio::fs::write(work.join("font.ttf"), FONT).await?;
    let mut filters = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        tokio::fs::write(work.join(format!("{i}.txt")), line).await?;
        filters.push(format!(
            "drawtext=fontfile=font.ttf:textfile={i}.txt:expansion=none:fontcolor=0xf0f7f3:fontsize=56:\
             x=(w-text_w)/2:y=h/2-{}+{}",
            lines.len() * 40,
            i * 80 + 12
        ));
    }
    let run = tokio::process::Command::new("ffmpeg")
        .current_dir(work)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=0x0b1410:s=1280x720:r=10:d=3"])
        .args(["-vf", &filters.join(","), "-an", "-c:v", "libx264", "-preset", "veryfast", "-crf", "30"])
        .args(["-profile:v", "baseline", "-level", "3.1", "-pix_fmt", "yuv420p", "-movflags", "+faststart", "clip.mp4"])
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(30), run).await.context("ffmpeg was too slow")?.context("ffmpeg")?;
    if !output.status.success() {
        bail!("ffmpeg: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_are_broken_between_words() {
        assert_eq!(lines("Der ses allerede på 1 skærm"), ["Der ses allerede på 1 skærm"]);
        assert_eq!(lines("Afspilningen blev afsluttet af administratoren."), ["Afspilningen blev afsluttet af", "administratoren."]);
        assert!(lines("").is_empty());
    }

    #[tokio::test]
    async fn draws_once_and_answers_ranges() {
        if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
            eprintln!("ffmpeg is not here; not tested");
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let text = "Der ses allerede på 2 skærme: 100%, 'æøå'";
        let answer = video(&app, text).await;
        assert_eq!(answer.status(), StatusCode::OK);
        assert_eq!(answer.headers()[header::CONTENT_TYPE], "video/mp4");
        assert_eq!(answer.headers()[header::CACHE_CONTROL], "private, no-store");
        let whole = axum::body::to_bytes(answer.into_body(), 4 << 20).await.unwrap();
        assert_eq!(&whole[4..8], b"ftyp");
        let kept = clip(&app, text).await.unwrap();
        let drawn = kept.metadata().unwrap().modified().unwrap();
        let headers = HeaderMap::from_iter([(header::RANGE, header::HeaderValue::from_static("bytes=4-7"))]);
        let answer = super::answer(&app, text, &headers).await;
        assert_eq!(answer.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(&axum::body::to_bytes(answer.into_body(), 99).await.unwrap()[..], b"ftyp");
        assert_eq!(kept.metadata().unwrap().modified().unwrap(), drawn);
        assert_eq!(std::fs::read_dir(folder.path().join("messages")).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn a_player_that_leaves_while_it_is_drawn_leaves_nothing_behind() {
        if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
            eprintln!("ffmpeg is not here; not tested");
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let messages = folder.path().join("messages");
        let names = || std::fs::read_dir(&messages).map(|all| all.flatten().map(|f| f.path()).collect::<Vec<_>>()).unwrap_or_default();
        let asked = tokio::spawn(async move { video(&app, "Der ses allerede på 1 skærm").await });
        while names().is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        asked.abort();
        let done = || matches!(&names()[..], [only] if only.extension().is_some_and(|e| e == "mp4"));
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("left behind: {:?}", names());
    }
}
