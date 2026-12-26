//! Optional rclone transfer of a completed age export. A dedicated config
//! supplies S3 or WebDAV credentials. Never sync, delete, or log its output.
use anyhow::{Context, Result, ensure};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    fs::File,
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::timeout,
};

fn prefix(value: &str) -> bool {
    let Some((remote, folder)) = value.split_once(':') else { return false };
    let segment = |s: &str| !s.is_empty() && s != "." && s != ".." && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    segment(remote) && !remote.starts_with('-') && remote.len() > 1 && folder.split('/').all(segment)
}

pub async fn send(file: &Path) -> Result<()> {
    let config = std::env::var_os("MM_BACKUP_RCLONE_CONFIG");
    let remote = std::env::var_os("MM_BACKUP_REMOTE");
    if config.is_none() && remote.is_none() {
        return Ok(());
    }
    let config = config.context("Angiv en rclone-fil til fjernkopien.")?;
    let config = Path::new(&config);
    let remote = remote.as_ref().and_then(|v| v.to_str()).filter(|s| prefix(s)).context("Angiv en fjernmappe som lager:mappe.")?;
    ensure!(config.is_absolute() && config.is_file(), "Rclone-filen skal findes og have en absolut sti.");
    ensure!(file.extension().is_some_and(|ext| ext == "age"), "Kun krypterede kopier kan sendes.");
    let name = file.file_name().and_then(|v| v.to_str()).context("Mangler filnavn.")?;
    let target = format!("{remote}/{name}");
    timeout(Duration::from_secs(1800), transfer(config, file, &target)).await.context("Fjernkopien tog for lang tid.")?
}

fn command(config: &Path) -> Command {
    let mut cmd = Command::new("rclone");
    cmd.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .arg("--config")
        .arg(config)
        .args(["--ask-password=false", "--retries", "2", "--timeout", "60s"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    cmd
}

async fn transfer(config: &Path, file: &Path, target: &str) -> Result<()> {
    let mut original = File::open(file).await?;
    ensure!(original.metadata().await?.len() > 0, "Eksporten er tom.");
    let status =
        command(config).args(["copyto", "--immutable"]).arg(file).arg(target).status().await.context("Kunne ikke starte rclone.")?;
    ensure!(status.success(), "Kunne ikke sende den krypterede kopi. Kontrollér fjernlager og adgang.");
    let mut check = command(config).args(["cat", target]).stdout(Stdio::piped()).spawn()?;
    let mut received = check.stdout.take().context("Ingen fjernkopi at kontrollere.")?;
    ensure!(equal(&mut original, &mut received).await? && check.wait().await?.success(), "Fjernkopien kunne ikke bekræftes.");
    Ok(())
}

async fn equal(a: &mut (impl AsyncRead + Unpin), b: &mut (impl AsyncRead + Unpin)) -> std::io::Result<bool> {
    let mut local = vec![0; 65536];
    let mut remote = vec![0; 65536];
    loop {
        let n = a.read(&mut local).await?;
        if n == 0 {
            return Ok(b.read(&mut remote).await? == 0);
        }
        b.read_exact(&mut remote[..n]).await?;
        if remote[..n] != local[..n] {
            return Ok(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_named_remote_and_explicit_directory() {
        assert!(prefix("s3store:my.bucket/media-manager"));
        assert!(prefix("webdav:backups"));
        for bad in [
            "",
            "storage:",
            "local:/a",
            "--bad:file",
            "remote:../lost",
            ":s3,secret=x:bucket",
            "https://example.test/",
            "backup:a//b",
            "backup:folder/..",
        ] {
            assert!(!prefix(bad));
        }
    }
    #[tokio::test]
    async fn whole_file_required() {
        let raw = vec![1u8; 100000];
        assert!(equal(&mut &raw[..], &mut &raw[..]).await.unwrap());
        assert!(!equal(&mut &raw[..90000], &mut &raw[..]).await.unwrap());
        assert!(equal(&mut &raw[..], &mut &raw[..90000]).await.is_err());
        assert!(!equal(&mut &b"abc"[..], &mut &b"abd"[..]).await.unwrap());
    }
}
