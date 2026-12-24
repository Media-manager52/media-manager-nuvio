//! Cosmos sends its generated credential only on the admin-only route.
//! The companion TV route shares the port but must never expose setup.
mod connections;
#[cfg(test)]
mod tests;

use crate::config::{AltMount, Config, Indexer, Keys};
use anyhow::{Result, ensure};
use axum::{
    Form, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use std::{
    collections::HashMap,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::Arc,
};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, Notify};

pub const LISTEN: &str = "0.0.0.0:7000";
type Fields = HashMap<String, String>;
type Check<T> = std::result::Result<T, &'static str>;

pub fn enabled() -> bool {
    std::env::var_os("MM_COSMOS_TOKEN").is_some()
}

fn valid_token(token: &str) -> bool {
    token.len() >= 32 && !token.contains("{Passwords.")
}

fn matches_token(headers: &HeaderMap, token: &str) -> bool {
    valid_token(token)
        && headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .is_some_and(|s| bool::from(token.as_bytes().ct_eq(s.as_bytes())))
}

pub fn authorized(headers: &HeaderMap) -> bool {
    std::env::var("MM_COSMOS_TOKEN").is_ok_and(|token| matches_token(headers, &token))
}

struct Install {
    path: PathBuf,
    public: String,
    alt: String,
    token: String,
    gate: Mutex<()>,
    done: Notify,
}

pub async fn install(path: &Path) -> Result<()> {
    let token = std::env::var("MM_COSMOS_TOKEN")?;
    ensure!(valid_token(&token), "Cosmos skal oprette en nøgle på mindst 32 tegn");
    let public = std::env::var("MM_PUBLIC_URL")?;
    let alt = std::env::var("MM_ALTMOUNT_URL")?;
    ensure!(site(&public, "https") && site(&alt, "http"), "Kontrollér adresserne i Cosmos");
    let state = Arc::new(Install { path: path.to_owned(), public, alt, token, gate: Mutex::new(()), done: Notify::new() });
    let router = routes(state.clone());
    let listener = tokio::net::TcpListener::bind(LISTEN).await?;
    axum::serve(listener, router).with_graceful_shutdown(async move { state.done.notified().await }).await?;
    Ok(())
}

fn routes(state: Arc<Install>) -> Router {
    Router::new()
        .route("/", get(form))
        .route("/admin", get(form).post(save))
        .route("/healthz", get(|| async { "setup\n" }))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .with_state(state)
}

fn page(status: StatusCode, text: &str) -> Response {
    let nonce = hex::encode(rand::random::<[u8; 16]>());
    let policy = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; connect-src 'self'; style-src 'nonce-{nonce}'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"
    );
    let headers =
        [(header::CACHE_CONTROL, "no-store"), (header::X_FRAME_OPTIONS, "DENY"), (header::CONTENT_SECURITY_POLICY, policy.as_str())];
    (status, headers, Html(text.replace("{{nonce}}", &nonce))).into_response()
}

async fn form(State(state): State<Arc<Install>>, headers: HeaderMap) -> Response {
    if !matches_token(&headers, &state.token) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let more = (2..=12)
        .map(|i| {
            format!(
                r#"<label>API-adresse {i}<input name="url{i}" type="url"></label>
            <label>API-nøgle {i}<input type="password" name="key{i}"></label>"#
            )
        })
        .collect::<String>();
    page(
        StatusCode::OK,
        &include_str!("../assets/setup.html")
            .replace("<!--more-->", &format!("<details><summary>Tilføj flere indexere</summary>{more}</details>")),
    )
}

async fn save(State(state): State<Arc<Install>>, headers: HeaderMap, Form(fields): Form<Fields>) -> Response {
    if !matches_token(&headers, &state.token) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if headers.get("sec-fetch-site").is_none_or(|v| v != "same-origin") {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(_lock) = state.gate.try_lock() else { return StatusCode::CONFLICT.into_response() };
    if state.path.try_exists().unwrap_or(true) {
        return StatusCode::CONFLICT.into_response();
    }
    match configure(&state, &fields).await {
        Ok(()) => {
            state.done.notify_one();
            page(
                StatusCode::OK,
                r#"<!doctype html><html lang="da"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><meta http-equiv="refresh" content="3;url=/admin/personer"><title>Din profil</title><h1>Indstillingerne er gemt</h1><p>Kataloget bygges i baggrunden. Åbn profilen Hjem, og kopiér adressen til Nuvio.</p><a href="/admin/personer">Åbn Personer</a></html>"#,
            )
        }
        Err(reason) => page(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!(
                r#"<!doctype html><html lang="da"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>Opsætning</title><h1>Opsætningen er ikke færdig</h1><p>{reason}</p><a href="/admin">Prøv igen</a></html>"#
            ),
        ),
    }
}

fn site(value: &str, scheme: &str) -> bool {
    url::Url::parse(value).is_ok_and(|u| {
        u.scheme() == scheme
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    })
}
fn field<'a>(fields: &'a Fields, key: &str) -> &'a str {
    fields.get(key).map(|s| s.trim()).unwrap_or_default()
}

fn settings(state: &Install, fields: &Fields) -> Check<Config> {
    let tmdb = field(fields, "tmdb");
    if tmdb.is_empty() {
        return Err("Indtast din API-nøgle eller læseadgangstoken fra TMDB.");
    }
    let mut indexers: Vec<Indexer> = Vec::new();
    for i in 1..=12 {
        let address = field(fields, &format!("url{i}"));
        let key = field(fields, &format!("key{i}"));
        if address.is_empty() && key.is_empty() {
            continue;
        }
        if key.is_empty() || !site(address, "https") {
            return Err("Angiv både en HTTPS-adresse uden nøgle i linket og en API-nøgle for hver indexer.");
        }
        let name = url::Url::parse(address).ok().and_then(|u| u.host_str().map(String::from)).ok_or("Kontrollér indexerens adresse.")?;
        if indexers.iter().any(|other| other.name == name) {
            return Err("Den samme indexer er angivet flere gange.");
        }
        indexers.push(Indexer {
            name,
            kind: "newznab".into(),
            url: address.into(),
            api_key: key.into(),
            pause_ms: 2000,
            ..Default::default()
        });
    }
    let (api, pid) = (field(fields, "oldboys"), field(fields, "pid"));
    if !api.is_empty() || !pid.is_empty() {
        if api.is_empty() || pid.is_empty() {
            return Err("OldBoys kræver både token og PID.");
        }
        indexers.push(Indexer {
            name: "OldBoys".into(),
            kind: "oldboys".into(),
            api_key: api.into(),
            password: pid.into(),
            no_sport: true,
            pause_ms: 2000,
            ..Default::default()
        });
    }
    if indexers.is_empty() {
        return Err("Tilføj mindst én indexer.");
    }
    Ok(Config {
        listen: LISTEN.into(),
        public_url: state.public.clone(),
        data_dir: state.path.parent().unwrap_or(Path::new("/data")).to_owned(),
        admin_password: hex::encode(rand::random::<[u8; 32]>()),
        keys: Keys { tmdb: tmdb.into(), tvdb: field(fields, "tvdb").into(), mdblist: field(fields, "mdblist").into() },
        altmount: AltMount { url: state.alt.clone(), mount: "/mnt/altmount".into(), category: "nuvio".into(), api_key: String::new() },
        indexers,
        backup_time: "03:30".into(),
        catalog_time: "03:45".into(),
        measure_time: "04:15".into(),
    })
}

async fn configure(state: &Install, fields: &Fields) -> Check<()> {
    let mut config = settings(state, fields)?;
    connections::connect(&mut config, fields).await?;
    persist(&state.path, &config).map_err(|_| "Kontrollér, at Media Manager kan skrive i sin datamappe.")
}

fn persist(path: &Path, config: &Config) -> Result<()> {
    let text = toml::to_string(config).map_err(|_| anyhow::anyhow!("config"))?;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut file = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(&temporary)?;
    let result = (|| -> Result<()> {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Config::load(&temporary)?;
        std::fs::hard_link(&temporary, path)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(temporary);
    result
}
