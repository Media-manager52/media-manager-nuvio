//! Only the AltMount installed in this private Cosmos stack receives the news login.
use super::{Check, Config, Fields, field};
use crate::{app::App, db::Db, indexers::newznab, meta::tmdb};
use reqwest::RequestBuilder;
use serde_json::{Value, json};
use std::time::Duration;

const OFFLINE: &str = "AltMount svarer ikke som forventet. Vent et øjeblik, og prøv igen.";
const NEWS: &str = "Kontrollér servernavn, TLS-port, brugernavn og adgangskode hos din Usenet-udbyder.";

async fn send(request: RequestBuilder) -> Check<Value> {
    let mut response = request.timeout(Duration::from_secs(35)).send().await.map_err(|_| OFFLINE)?;
    if !response.status().is_success() {
        return Err(OFFLINE);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| OFFLINE)? {
        if data.len() + chunk.len() > 2 << 20 {
            return Err(OFFLINE);
        }
        data.extend_from_slice(&chunk);
    }
    if data.is_empty() {
        return Ok(Value::Null);
    }
    let mut body: Value = serde_json::from_slice(&data).map_err(|_| OFFLINE)?;
    Ok(body.get_mut("data").map(Value::take).unwrap_or(body))
}

pub(super) fn login(fields: &Fields) -> Check<Value> {
    let (host, user) = (field(fields, "host"), field(fields, "username"));
    let password = fields.get("password").ok_or(NEWS)?;
    let port = field(fields, "port").parse::<u16>().map_err(|_| NEWS)?;
    let count = field(fields, "connections").parse::<u16>().map_err(|_| NEWS)?;
    if host.is_empty()
        || !host.bytes().all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c))
        || user.is_empty()
        || password.is_empty()
        || port == 0
        || !(1..=100).contains(&count)
    {
        return Err(NEWS);
    }
    Ok(
        json!({"host":host,"username":user,"password":password,"port":port,"tls":true,"insecure_tls":false,"max_connections":count,"enabled":true,"name":host}),
    )
}

pub(super) async fn connect(config: &mut Config, fields: &Fields) -> Check<()> {
    let provider = login(fields)?;
    let db = Db::open(&config.data_dir.join("mm.sqlite")).map_err(|_| "Datamappen kan ikke åbnes.")?;
    let app = App::new(config.clone(), db);
    validate(&app, config, provider).await
}

pub(super) async fn validate(app: &App, config: &mut Config, provider: Value) -> Check<()> {
    let bad_key = "TMDB svarede ikke med en gyldig konfiguration. Kontrollér din nøgle.";
    let tmdb = tmdb::get(app, "configuration", &[], 0).await.map_err(|_| bad_key)?;
    if !tmdb["images"]["secure_base_url"].is_string() {
        return Err(bad_key);
    }
    for indexer in &config.indexers {
        if indexer.kind == "newznab" {
            newznab::check_setup(app, indexer)
                .await
                .map_err(|_| "En indexer kunne ikke oplyse sine søgemuligheder. Kontrollér API-adressen, nøglen og forbrugsgrænsen.")?;
        }
    }
    let base = format!("{}/api", config.altmount.url.trim_end_matches('/'));
    let http = &app.http_no_redirect;
    let settings = send(http.get(format!("{base}/config"))).await?;
    let key = settings["api_key"].as_str().filter(|s| !s.trim().is_empty()).ok_or(OFFLINE)?;
    let saved = settings["providers"].as_array().ok_or(OFFLINE)?;
    if saved.is_empty() {
        let tested = send(http.post(format!("{base}/providers/test")).json(&provider)).await.map_err(|_| NEWS)?;
        if tested["success"] != true {
            return Err(NEWS);
        }
        send(http.post(format!("{base}/providers")).json(&provider)).await?;
    } else if !saved.iter().any(|p| {
        p["host"] == provider["host"]
            && p["port"] == provider["port"]
            && p["username"] == provider["username"]
            && p["enabled"] == true
            && p["tls"] == true
    }) {
        return Err("AltMount har allerede en anden server. De eksisterende oplysninger er bevaret.");
    }
    if settings["stremio"]["enabled"] != true {
        send(http.patch(format!("{base}/config/stremio")).json(&json!({"stremio":{"enabled":true}}))).await?;
    }
    config.altmount.api_key = key.to_owned();
    Ok(())
}
