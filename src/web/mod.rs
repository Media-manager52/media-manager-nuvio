//! The owner's page and each person's own page. Plain HTML from the server.
pub mod min_side;
pub mod owner;

use std::time::Duration;

use axum::body::{Body, Bytes, to_bytes};

/// A form of at most `most` bytes. None: too large, or not here in time.
async fn form(body: Body, most: usize) -> Option<Bytes> {
    const WAIT: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(10) };
    tokio::time::timeout(WAIT, to_bytes(body, most)).await.ok()?.ok()
}

/// Encode the exact installation URL on this server. Never pass a personal
/// link to an image provider. A four-module white border protects dark mode.
fn install_code(manifest: &str) -> String {
    use std::fmt::Write;
    let Ok(code) = qrcode::QrCode::new(manifest) else { return String::new() };
    let width = code.width();
    let size = width + 8;
    let mut path = String::new();
    for (i, color) in code.to_colors().iter().enumerate() {
        if *color == qrcode::Color::Dark {
            let _ = write!(path, "M{} {}h1v1h-1z", 4 + i % width, 4 + i / width);
        }
    }
    format!(
        r#"<details><summary>Vis personlig QR-kode</summary><p>Koden giver adgang til profilen. Vis den kun til den, der skal bruge den.</p><svg role="img" aria-label="QR-kode til Nuvio og Stremio" width="100%" viewBox="0 0 {size} {size}" shape-rendering="crispEdges" xmlns="http://www.w3.org/2000/svg"><rect width="{size}" height="{size}" fill="white"/><path fill="black" d="{path}"/></svg></details>"#
    )
}
