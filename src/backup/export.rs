//! Optional encrypted second copy on a mounted filesystem. Only the public
//! age recipient belongs on this machine. Never copy plaintext to the mount.
use super::Destination;
use anyhow::{Context, Result, bail, ensure};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{fs, process::Command, time::timeout};

pub async fn configured(source: &Path) -> Result<Destination> {
    let dir = std::env::var_os("MM_BACKUP_EXPORT_DIR");
    let remote = std::env::var_os("MM_BACKUP_REMOTE").is_some() || std::env::var_os("MM_BACKUP_RCLONE_CONFIG").is_some();
    let recipient = std::env::var_os("MM_BACKUP_AGE_RECIPIENT");
    match (dir, recipient) {
        (None, None) if !remote => Ok(Destination::Local),
        (Some(dir), Some(key)) => {
            let folder = Path::new(&dir);
            let key = key.to_str().unwrap_or_default();
            ensure!(
                folder.is_absolute() && key.starts_with("age1") && key.bytes().all(|b| b.is_ascii_alphanumeric()),
                "Vælg en absolut mappe og en offentlig age-nøgle."
            );
            let file = export(source, folder, key).await?;
            if !remote {
                return Ok(Destination::Encrypted);
            }
            super::remote::send(&file).await.context("Den krypterede eksport er gemt. Fjernkopien er ikke bekræftet")?;
            Ok(Destination::VerifiedRemote)
        }
        _ => bail!("Angiv både mappe og offentlig age-nøgle til eksporten."),
    }
}

async fn export(source: &Path, folder: &Path, key: &str) -> Result<std::path::PathBuf> {
    let mut name = source.file_name().context("Mangler filnavn")?.to_owned();
    name.push(".age");
    let temporary = folder.join(format!(".mm-{}.part", uuid::Uuid::new_v4()));
    let output = fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temporary).await?;
    let result = timeout(Duration::from_secs(300), async {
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
        let file = folder.join(name);
        fs::hard_link(&temporary, &file).await?;
        fs::File::open(folder).await?.sync_all().await?;
        Ok(file)
    })
    .await;
    fs::remove_file(temporary).await?;
    result.context("Eksporten tog for lang tid")?
}
