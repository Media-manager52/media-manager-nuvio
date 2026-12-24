//! The Usenet servers, which live in AltMount. It never gives a password back.
use std::time::Duration;

use anyhow::{Result, anyhow, bail, ensure};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use super::client;
use crate::app::App;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub max_connections: u32,
    pub tls: bool,
    pub insecure_tls: bool,
    pub enabled: bool,
}

pub struct Settings {
    pub providers: Vec<Provider>,
    api_key: String,
    playback: bool,
}

/// Errors are Danish sentences without anything AltMount wrote: its texts can
/// repeat what was sent.
async fn call(app: &App, method: Method, path: &str, body: Option<&Value>, seconds: u64) -> Result<Value> {
    let config = &app.config.altmount;
    ensure!(!config.url.is_empty(), "AltMounts adresse mangler i config.toml.");
    let request = app.http_no_redirect.request(method, format!("{}/api/{path}", config.url)).timeout(Duration::from_secs(seconds));
    let request = if let Some(body) = body { request.json(body) } else { request };
    let answered = async {
        let response = request.send().await?;
        Ok::<_, reqwest::Error>((response.status(), client::text(response).await?))
    };
    let (status, text) = answered.await.map_err(|error| {
        tracing::warn!(error = %error.without_url(), "AltMount did not answer");
        anyhow!("AltMount svarer ikke. Vent et øjeblik, og prøv igen.")
    })?;
    match status.as_u16() {
        200..=299 => {}
        401 | 403 => bail!("AltMount har sit eget login, så Usenet-servere kan kun rettes i AltMount."),
        code => bail!("AltMount sagde nej (fejl {code}). Prøv igen, eller genstart AltMount."),
    }
    let mut answer: Value = serde_json::from_str(&text.unwrap_or_default()).unwrap_or_default();
    Ok(answer.get_mut("data").map(Value::take).unwrap_or_default())
}

pub async fn settings(app: &App) -> Result<Settings> {
    let mut answer = call(app, Method::GET, "config", None, 5).await?;
    let providers = serde_json::from_value(answer["providers"].take()).ok();
    Ok(Settings {
        providers: providers.ok_or_else(|| anyhow!("AltMount svarer ikke som forventet. Genstart AltMount, og prøv igen."))?,
        api_key: answer["api_key"].as_str().unwrap_or_default().trim().into(),
        playback: answer["stremio"]["enabled"] == true,
    })
}

/// Switches on what Media Manager plays through and gives the key to it.
pub async fn connect(app: &App, settings: &Settings) -> Result<String> {
    ensure!(!settings.api_key.is_empty(), "AltMount er ikke helt klar endnu. Vent et øjeblik, og prøv igen.");
    if !settings.playback {
        call(app, Method::PATCH, "config/stremio", Some(&json!({ "stremio": { "enabled": true } })), 15).await?;
    }
    Ok(settings.api_key.clone())
}

/// Signs in at the Usenet server.
pub async fn test(app: &App, server: &Value) -> Result<()> {
    let answer = call(app, Method::POST, "providers/test", Some(server), 35).await?;
    if answer["success"] == true {
        return Ok(());
    }
    let why = answer["error_message"].as_str().unwrap_or_default().to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| why.contains(word));
    if says(&["too many", "502", "limit"]) {
        bail!("Serveren siger, at alle forbindelser er i brug. Sæt antallet ned, eller luk andre programmer, der bruger kontoen.");
    } else if says(&["auth", "481", "482", "password", "credential"]) {
        bail!("Serveren afviste brugernavnet eller adgangskoden. Skriv dem af fra din Usenet-udbyder.");
    }
    bail!("Der kom ingen forbindelse til serveren. Kontrollér servernavnet og porten hos din Usenet-udbyder.")
}

/// Adds a server, or changes the fields in `server` on the one with this id.
pub async fn save(app: &App, id: Option<&str>, server: &Value) -> Result<()> {
    match id {
        Some(id) => call(app, Method::PUT, &format!("providers/{id}"), Some(server), 15).await?,
        None => call(app, Method::POST, "providers", Some(server), 15).await?,
    };
    Ok(())
}

pub async fn remove(app: &App, id: &str) -> Result<()> {
    call(app, Method::DELETE, &format!("providers/{id}"), None, 15).await.map(drop)
}
