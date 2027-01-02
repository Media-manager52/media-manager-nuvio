//! Shared Usenet engine for playback and standalone PoC commands.
//! USENET_HEDGE_MS sets the delay before trying another provider (default 400 ms, maximum 8000).
//! probe uses USENET_POC_PROVIDERS or ./providers.toml if present. Without
//! either it only classifies the NZB. USENET_POC_PICK selects by filename substring.
//! Supported archives use RAR STORE or non-solid 7z Copy. Segment numbers must follow yEnc byte order.
//! Only complete articles are cached and checked against trailer checksums.
pub(crate) mod native;
mod nntp;
mod nzb;
mod par2;
pub mod poc;
pub(crate) mod providers;
mod rar;
mod rar_crypto;
mod reader;
mod sevenzip;
#[cfg(test)]
mod tests;
mod yenc;

/// Writes `data` to a new owner-only file next to `path`, then renames it in place.
pub(crate) fn write_atomic_private(path: &std::path::Path, data: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let folder = path.parent().ok_or_else(|| anyhow::anyhow!("path has no parent"))?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    let name = format!(".{}.{}.tmp", path.file_name().and_then(|s| s.to_str()).unwrap_or("file"), uuid::Uuid::new_v4().simple());
    let tmp = folder.join(name);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    let result = (|| -> anyhow::Result<()> {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        std::fs::File::open(folder)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}
