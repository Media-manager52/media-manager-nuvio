//! Optional encrypted second copy on a mounted filesystem. Only the public
//! age recipient belongs on this machine. Never copy plaintext to the mount.
use anyhow::{Context, Result, bail, ensure};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{fs, process::Command, time::timeout};

pub async fn configured(source: &Path) -> Result<()> {
    let dir = std::env::var_os("MM_BACKUP_EXPORT_DIR");
    let recipient = std::env::var_os("MM_BACKUP_AGE_RECIPIENT");
    match (dir, recipient) {
        (None, None) => Ok(()),
        (Some(dir), Some(key)) => {
            let folder = Path::new(&dir);
            let key = key.to_str().unwrap_or_default();
            ensure!(
                folder.is_absolute() && key.starts_with("age1") && key.bytes().all(|b| b.is_ascii_alphanumeric()),
                "Vælg en absolut mappe og en offentlig age-nøgle."
            );
            timeout(Duration::from_secs(300), export(source, folder, key)).await.context("Eksporten tog for lang tid")?
        }
        _ => bail!("Angiv både mappe og offentlig age-nøgle til eksporten."),
    }
}

async fn export(source: &Path, folder: &Path, key: &str) -> Result<()> {
    let mut name = source.file_name().context("Mangler filnavn")?.to_owned();
    name.push(".age");
    let temporary = folder.join(format!(".mm-{}.part", uuid::Uuid::new_v4()));
    let output = fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temporary).await?;
    let result = async {
        let input = fs::File::open(source).await?;
        let status = Command::new("age")
            .args(["--encrypt", "--recipient", key])
            .stdin(input.into_std().await)
            .stdout(output.try_clone().await?.into_std().await)
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await
            .context("Kunne ikke starte age")?;
        ensure!(status.success() && output.metadata().await?.len() > 0, "age kunne ikke kryptere kopien");
        output.sync_all().await?;
        // Never replace a previous export, even after the clock moved back.
        fs::hard_link(&temporary, folder.join(name)).await?;
        fs::File::open(folder).await?.sync_all().await?;
        Ok(())
    }
    .await;
    fs::remove_file(temporary).await?;
    result
}
