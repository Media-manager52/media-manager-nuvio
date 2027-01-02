//! Per-request article cache, shared provider pools and private on-disk mappings.
use super::{
    nntp::Client,
    nzb,
    reader::{Reader, Video},
};
use crate::{
    altmount::{self, Failure},
    app::App,
    model::{Candidate, Kind, Target},
};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::{os::unix::fs::DirBuilderExt, path::Path, sync::Arc};
use tokio::sync::Mutex;

#[derive(Default)]
pub(crate) struct Providers {
    current: Mutex<Option<([u8; 32], Arc<Client>)>>,
    #[cfg(test)]
    mock: std::sync::OnceLock<Arc<Client>>,
}

impl Providers {
    async fn client(&self, path: &Path) -> Result<Arc<Client>, Failure> {
        #[cfg(test)]
        if let Some(client) = self.mock.get() {
            return Ok(client.clone());
        }
        let config = tokio::fs::read_to_string(path).await.map_err(|_| Failure::Unavailable)?;
        let digest = Sha256::digest(&config).into();
        let mut current = self.current.lock().await;
        if let Some((key, client)) = &*current
            && *key == digest
        {
            return Ok(client.clone());
        }
        let client = Arc::new(Client::new(&config).map_err(|_| Failure::Unavailable)?);
        *current = Some((digest, client.clone()));
        Ok(client)
    }

    #[cfg(test)]
    pub(crate) fn install(&self, data: Vec<(&str, &[u8])>) {
        let articles = data.into_iter().map(|(id, bytes)| (id.to_string(), super::tests::article(bytes, 0, bytes.len()))).collect();
        let client = Client::mock(vec![super::tests::server("mock", articles, false)]);
        assert!(self.mock.set(Arc::new(client)).is_ok());
    }
}

pub(crate) struct Stream {
    reader: Reader<Arc<nzb::Nzb>>,
    pub video: Video,
    pub identity: String,
    pub modified: DateTime<Utc>,
}

fn classify(error: anyhow::Error) -> Failure {
    if let Some(article) = error.downcast_ref::<super::nntp::ArticleError>() {
        if article.missing { Failure::Dead } else { Failure::Unavailable }
    } else if error.is::<super::reader::EpisodeMissing>() {
        Failure::EpisodeMissing
    } else {
        Failure::Failed
    }
}

impl Stream {
    pub async fn open(app: &App, providers: &Providers, target: &Target, candidate: &Candidate) -> Result<Self, Failure> {
        let path = app.config.usenet_providers_path().ok_or(Failure::Unavailable)?;
        let client = providers.client(&path).await?;
        let body = altmount::native_nzb(app, &candidate.release).await?;
        let folder = app.config.data_dir.join("native");
        let upload = candidate.release.upload_key();
        let (season, episode) = (target.season, target.episode);
        let (mut reader, digest, path, cached) = tokio::task::spawn_blocking(move || {
            let digest = hex::encode(Sha256::digest(&*body));
            let key = hex::encode(Sha256::digest(upload));
            let path = folder.join(format!("v1-{key}-{season}-{episode}.json"));
            let parsed = nzb::parse(std::str::from_utf8(&body)?)?;
            let reader = Reader::shared(Arc::new(parsed), client, 8 << 20);
            let cached = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<(String, DateTime<Utc>, Video)>(&bytes).ok())
                .filter(|(hash, _, video)| hash == &digest && reader.valid(video));
            Ok::<_, anyhow::Error>((reader, digest, path, cached))
        })
        .await
        .map_err(|_| Failure::Unavailable)?
        .map_err(classify)?;
        let (modified, video) = if let Some((_, time, video)) = cached {
            (time, video)
        } else {
            let video = if target.kind == Kind::Series {
                reader.prepare_episode(season, episode).await
            } else {
                reader.prepare_with_pick(None).await
            }
            .map_err(classify)?;
            let time = Utc::now();
            let entry = (digest.clone(), time, video.clone());
            // Contains derived RAR keys. Atomic, owner-only and outside backups.
            let saved = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                let folder = path.parent().unwrap();
                std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)?;
                let mut file = tempfile::NamedTempFile::new_in(folder)?;
                serde_json::to_writer(&mut file, &entry)?;
                file.persist(path)?;
                Ok(())
            })
            .await;
            if !matches!(saved, Ok(Ok(()))) {
                tracing::warn!("could not save native video mapping");
            }
            (time, video)
        };
        let mut hash = Sha256::new();
        hash.update(digest);
        hash.update(serde_json::to_vec(&video).map_err(|_| Failure::Failed)?);
        Ok(Self { reader, video, identity: hex::encode(hash.finalize()), modified })
    }

    // Share the mapping and provider pool, never the player's mutable read state.
    pub(crate) fn fresh(&self) -> Self {
        Self { reader: self.reader.fresh(), video: self.video.clone(), identity: self.identity.clone(), modified: self.modified }
    }

    pub async fn read(&mut self, at: u64, len: u64) -> Result<axum::body::Bytes, Failure> {
        let mut bytes = Vec::with_capacity(len as usize);
        self.reader
            .read(&self.video, at, len, |chunk| {
                bytes.extend_from_slice(chunk);
                Ok(())
            })
            .await
            .map_err(classify)?;
        if bytes.len() as u64 != len {
            return Err(Failure::Failed);
        }
        Ok(bytes.into())
    }
}
