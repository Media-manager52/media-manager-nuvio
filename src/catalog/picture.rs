//! Pictures for the front page: a wide one with the title and a short text, and
//! the numbered ones of "Top 10". Drawn by ffmpeg when a TV asks, then kept.
//! The address says all there is to draw, so nothing has to be remembered.
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, bail, ensure};
use axum::{
    http::{StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use sha2::{Digest, Sha256};
use tokio::process::Command;

use crate::{app::App, catalog::data::Item};

static FONT: &[u8] = include_bytes!("../../assets/Inter-SemiBold.ttf");
const TMDB: &str = "https://image.tmdb.org/t/p/";
/// Part of a kept picture's name: a new look draws them all again.
const LOOK: &str = "2";
const LONGEST_TEXT: usize = 80;
const LARGEST: usize = 8 << 20;
const KEPT_DAYS: u64 = 30;
/// About 200 MB. With more, pictures are drawn but not kept.
const MOST_KEPT: usize = 5000;

#[derive(Debug, PartialEq)]
enum Drawing<'a> {
    Wide { back: &'a str, logo: Option<&'a str>, name: &'a str, badge: &'a str },
    Numbered { number: u8, poster: &'a str },
}

/// `abc.jpg` of a picture at TMDB. Nothing else can be asked for.
fn file(address: &str) -> Option<&str> {
    let name = address.strip_prefix(TMDB)?.split_once('/')?.1;
    is_file(name).then_some(name)
}

fn is_file(name: &str) -> bool {
    let Some((stem, kind)) = name.rsplit_once('.') else { return false };
    matches!(kind, "jpg" | "png") && (1..=64).contains(&stem.len()) && stem.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// None when the title has no picture at TMDB.
pub fn wide(base: &str, item: &Item, badge: &str) -> Option<String> {
    let text = |text: &str| match text.replace(['/', '\n'], " ").trim() {
        "" => "-".to_string(),
        text => text.chars().take(LONGEST_TEXT).collect(),
    };
    let logo = file(&item.logo).unwrap_or("-");
    address(base, &["wide", file(&item.background)?, logo, &text(&item.name), &format!("{}.jpg", text(badge))])
}

pub fn has_poster(item: &Item) -> bool {
    file(&item.poster).is_some()
}

pub fn numbered(base: &str, item: &Item, number: usize) -> Option<String> {
    address(base, &["top", &number.to_string(), &format!("{}.jpg", file(&item.poster)?)])
}

fn address(base: &str, parts: &[&str]) -> Option<String> {
    let mut url = url::Url::parse(base).ok()?;
    url.path_segments_mut().ok()?.push("card").extend(parts);
    Some(url.into())
}

fn parse<'a>(parts: &[&'a str]) -> Option<Drawing<'a>> {
    let text = |text: &'a str| (text.chars().count() <= LONGEST_TEXT).then_some(if text == "-" { "" } else { text });
    match parts {
        ["wide", back, logo, name, badge] => {
            let logo = if *logo == "-" { None } else { Some(*logo) };
            let ok = is_file(back) && logo.is_none_or(is_file);
            ok.then_some(Drawing::Wide { back, logo, name: text(name)?, badge: text(badge.strip_suffix(".jpg")?)? })
        }
        ["top", number, poster] => {
            let number = number.parse().ok().filter(|n| (1..=10).contains(n))?;
            Some(Drawing::Numbered { number, poster: poster.strip_suffix(".jpg").filter(|name| is_file(name))? })
        }
        _ => None,
    }
}

/// `/{token}/card/…`. When it cannot be drawn, the TV gets TMDB's own picture.
pub async fn answer(app: &App, parts: &[&str]) -> Response {
    let Some(drawing) = parse(parts) else { return StatusCode::NOT_FOUND.into_response() };
    let plain = match drawing {
        Drawing::Wide { back, .. } => format!("{TMDB}w780/{back}"),
        Drawing::Numbered { poster, .. } => format!("{TMDB}w342/{poster}"),
    };
    // On its own task: a TV that scrolls past leaves no half picture.
    let (worker, wanted) = (app.clone(), parts.iter().map(|part| part.to_string()).collect::<Vec<_>>());
    let drawn = tokio::spawn(async move { kept(&worker, &wanted).await }).await;
    match drawn.map_err(anyhow::Error::from).and_then(|drawn| drawn) {
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "public, max-age=2592000")], bytes).into_response(),
        Err(error) => {
            tracing::warn!("front page picture: {error:#}");
            ([(header::CACHE_CONTROL, "no-store")], Redirect::temporary(&plain)).into_response()
        }
    }
}

fn folder(app: &App) -> PathBuf {
    app.config.data_dir.join("cards")
}

async fn kept(app: &App, parts: &[String]) -> Result<Vec<u8>> {
    let folder = folder(app);
    let path = folder.join(format!("{}.jpg", &hex::encode(Sha256::digest(format!("{LOOK}/{}", parts.join("/"))))[..32]));
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return Ok(bytes);
    }
    // A front page asks for thirty at once; playback needs the processors too.
    let _turn = app.catalog.drawing.acquire().await?;
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return Ok(bytes);
    }
    let work = folder.join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&work).await?;
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let drawn = async {
        draw(app, &work, &parse(&parts).context("not a picture")?).await?;
        let bytes = tokio::fs::read(work.join("out.jpg")).await?;
        let place = folder.clone();
        let kept = tokio::task::spawn_blocking(move || std::fs::read_dir(place).map_or(0, Iterator::count)).await?;
        if kept < MOST_KEPT {
            tokio::fs::rename(work.join("out.jpg"), &path).await?;
        }
        Ok(bytes)
    };
    let drawn = drawn.await;
    let _ = tokio::fs::remove_dir_all(&work).await;
    drawn
}

/// Removes old pictures; the ones still in use are drawn again.
pub fn tidy(app: &App) {
    let old = SystemTime::now() - Duration::from_secs(KEPT_DAYS * 86400);
    for entry in std::fs::read_dir(folder(app)).into_iter().flatten().flatten() {
        let Ok(info) = entry.metadata() else { continue };
        if info.modified().is_ok_and(|at| at < old) {
            let path = entry.path();
            // A folder is work that a stop of the program cut short.
            let _ = if info.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        }
    }
}

/// False when TMDB does not have it.
async fn fetch(app: &App, size: &str, name: &str, to: PathBuf) -> Result<bool> {
    let ask = app.http.get(format!("{}/{size}/{name}", app.hosts.images)).timeout(Duration::from_secs(8));
    let answer = ask.send().await?;
    if answer.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    let answer = answer.error_for_status()?;
    ensure!(answer.content_length().is_none_or(|length| length <= LARGEST as u64), "the picture is too large");
    let bytes = answer.bytes().await?;
    ensure!(!bytes.is_empty() && bytes.len() <= LARGEST, "the picture is empty or too large");
    tokio::fs::write(to, bytes).await?;
    Ok(true)
}

async fn draw(app: &App, work: &Path, drawing: &Drawing<'_>) -> Result<()> {
    tokio::fs::write(work.join("font.ttf"), FONT).await?;
    match drawing {
        Drawing::Wide { back, logo, name, badge } => {
            let logo_ready = async {
                match logo {
                    Some(logo) => fetch(app, "w300", logo, work.join("logo")).await,
                    None => Ok(false),
                }
            };
            let (picture, has_logo) = tokio::join!(fetch(app, "w780", back, work.join("back")), logo_ready);
            // No answer is not "no title": then nothing is kept, and the next time it is asked for again.
            let has_logo = has_logo?;
            ensure!(picture?, "TMDB no longer has the picture");
            // Dark at the bottom, so any title can be read. The short text is a
            // quiet line under the title.
            let under = if badge.is_empty() { 26 } else { 58 };
            let mut graph = String::from(
                "[0:v]scale=640:360:force_original_aspect_ratio=increase,crop=640:360,setsar=1[b];\
                 [1:v]format=rgba,geq=r=4:g=10:b=7:a='240*pow(max(0,(Y-120)/240),1.2)',scale=640:360[s];[b][s]overlay",
            );
            let mut inputs = vec!["back", "-f", "lavfi", "-i", "color=c=black:s=2x360"];
            if has_logo {
                inputs.extend(["-i", "logo"]);
                let white = if is_dark(work).await.unwrap_or(false) { ",lutrgb=r=255:g=255:b=255" } else { "" };
                graph.push_str(&format!(
                    "[c];[2:v]format=rgba{white},scale=250:92:force_original_aspect_ratio=decrease:flags=lanczos[l];[c][l]overlay=28:H-h-{under}"
                ));
            } else {
                tokio::fs::write(work.join("name.txt"), name).await?;
                let size = (1000 / name.chars().count().max(1)).clamp(20, 38);
                graph.push_str(&format!(
                    ",drawtext=fontfile=font.ttf:textfile=name.txt:expansion=none:fontcolor=0xf5f8f6:fontsize={size}:x=28:y=h-text_h-{under}"
                ));
            }
            if !badge.is_empty() {
                tokio::fs::write(work.join("badge.txt"), badge).await?;
                graph.push_str(
                    ",drawtext=fontfile=font.ttf:textfile=badge.txt:expansion=none:fontcolor=white@0.82:fontsize=22:x=28:y=h-24-ascent",
                );
            }
            ffmpeg(work, &inputs, &graph).await?;
        }
        Drawing::Numbered { number, poster } => {
            ensure!(fetch(app, "w342", poster, work.join("poster")).await?, "TMDB no longer has the poster");
            let (size, gap) = if *number == 10 { (250, 24) } else { (400, 30) };
            let graph = format!(
                "[1:v]drawtext=fontfile=font.ttf:text={number}:fontcolor=0x10281b:borderw=9:bordercolor=0x4fdc90:fontsize={size}:\
                 x=160+{gap}-text_w:y=h-text_h-26[n];[0:v]scale=320:480:force_original_aspect_ratio=increase,crop=320:480,setsar=1[p];\
                 [n][p]overlay=160:0"
            );
            ffmpeg(work, &["poster", "-f", "lavfi", "-i", "color=c=0x0b1a12:s=480x480"], &graph).await?;
        }
    }
    Ok(())
}

/// Some titles are black, made for a white page.
async fn is_dark(work: &Path) -> Result<bool> {
    let small = ["-frames:v", "1", "-vf", "scale=48:24,format=rgba", "-f", "rawvideo", "-"];
    let pixels = run(work, &["logo"], &small).await?;
    let solid: Vec<u8> = pixels.as_chunks::<4>().0.iter().filter(|p| p[3] > 128).map(|[r, g, b, _]| *r.max(g).max(b)).collect();
    // One with colours in it would become a white blot.
    Ok(!solid.is_empty() && solid.iter().filter(|light| **light > 100).count() * 20 < solid.len())
}

async fn ffmpeg(work: &Path, inputs: &[&str], graph: &str) -> Result<()> {
    run(work, inputs, &["-filter_complex", graph, "-frames:v", "1", "-q:v", "3", "-pix_fmt", "yuvj420p", "out.jpg"]).await.map(|_| ())
}

async fn run(work: &Path, inputs: &[&str], then: &[&str]) -> Result<Vec<u8>> {
    let run = Command::new("ffmpeg")
        .current_dir(work)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-threads", "1", "-i"])
        .args(inputs)
        .args(then)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(20), run).await.context("ffmpeg was too slow")?.context("ffmpeg")?;
    if !output.status.success() {
        bail!("ffmpeg: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(output.stdout)
}

#[cfg(test)]
#[path = "picture_tests.rs"]
mod tests;
