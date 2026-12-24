//! NZB files already paid for with a grab, kept a week so a restart, a second
//! try or the next episode of a pack costs no new one.
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use sha2::{Digest, Sha256};

const LARGEST: usize = 16 << 20;
const TOTAL: u64 = 1 << 30;
const KEEP: Duration = Duration::from_secs(7 * 24 * 3600);

/// The upload's key is hashed: it can hold an address.
fn file(folder: &Path, upload: &str) -> PathBuf {
    folder.join(format!("{}.nzb", hex::encode(Sha256::digest(upload))))
}

/// An indexer can answer 200 with a page that is no NZB.
pub fn is_nzb(body: &[u8]) -> bool {
    let has = |part: &[u8], word: &[u8]| part.windows(word.len()).any(|w| w.eq_ignore_ascii_case(word));
    body.len() <= 100 << 20
        && has(&body[..body.len().min(8192)], b"<nzb")
        && has(body, b"<segment ")
        && has(&body[body.len().saturating_sub(8192)..], b"</nzb>")
}

fn fresh(info: &std::fs::Metadata) -> bool {
    info.modified().is_ok_and(|at| at.elapsed().unwrap_or_default() < KEEP)
}

pub fn load(folder: &Path, upload: &str) -> Option<Vec<u8>> {
    let path = file(folder, upload);
    let info = path.symlink_metadata().ok()?;
    if !info.is_file() || !fresh(&info) || info.len() > LARGEST as u64 {
        return None;
    }
    std::fs::read(path).ok().filter(|body| is_nzb(body))
}

pub fn store(folder: &Path, upload: &str, body: &[u8]) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::*};
    if body.len() > LARGEST {
        return Ok(());
    }
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
    let path = file(folder, upload);
    let draft = path.with_extension("tmp");
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&draft)?.write_all(body)?;
    std::fs::rename(draft, path)?;
    prune(folder, TOTAL)
}

fn prune(folder: &Path, total: u64) -> std::io::Result<()> {
    let mut kept: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(folder)?.flatten() {
        let Ok(info) = entry.metadata() else { continue };
        if !info.is_file() {
            continue;
        }
        if fresh(&info) {
            kept.push((info.modified()?, info.len(), entry.path()));
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    kept.sort();
    let mut size: u64 = kept.iter().map(|(_, size, _)| size).sum();
    for (_, bytes, path) in kept {
        if size <= total {
            break;
        }
        std::fs::remove_file(path)?;
        size -= bytes;
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const NZB: &[u8] =
        br#"<?xml version="1.0"?><nzb><file subject="Movie"><segments><segment bytes="123" number="1">a@b</segment></segments></file></nzb>"#;

    #[test]
    fn keeps_real_nzbs_for_a_week() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("nzb");
        assert!(load(&folder, "a").is_none());
        store(&folder, "a", NZB).unwrap();
        assert_eq!(load(&folder, "a").as_deref(), Some(NZB));
        assert!(load(&folder, "b").is_none());
        let age = |upload: &str, days: u64| {
            let at = SystemTime::now() - Duration::from_secs(days * 24 * 3600);
            std::fs::File::options().write(true).open(file(&folder, upload)).unwrap().set_modified(at).unwrap();
        };
        age("a", 8);
        assert!(load(&folder, "a").is_none());
        store(&folder, "b", NZB).unwrap();
        assert!(!file(&folder, "a").exists(), "an old file is removed");
        store(&folder, "c", NZB).unwrap();
        age("b", 1);
        prune(&folder, NZB.len() as u64 + 1).unwrap();
        assert!(load(&folder, "b").is_none() && load(&folder, "c").is_some(), "the oldest goes first");
        std::fs::write(file(&folder, "c"), "<html>limit reached</html>").unwrap();
        assert!(load(&folder, "c").is_none());
    }

    #[test]
    fn knows_an_nzb() {
        assert!(is_nzb(NZB));
        for body in ["", "<html>", "<error code=\"500\" description=\"limit\"/>", "<nzb></nzb>", "<nzb><segment bytes=\"1\">cut"] {
            assert!(!is_nzb(body.as_bytes()), "{body}");
        }
    }
}
