//! Saves one connection at a time, and only after it has answered. Errors are
//! Danish sentences without the key, and leave everything as it was.
use std::{collections::HashMap, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use reqwest::RequestBuilder;
use serde_json::{Value, json};

use crate::{
    altmount::providers::{self, Provider},
    app::App,
    catalog,
    config::{Config, Indexer, Keys},
    indexers, jobs,
    meta::tmdb,
};

pub type Form = HashMap<String, String>;

/// The addresses the old Media Manager was proven to work with.
pub const KNOWN: [(&str, &str); 10] = [
    ("abNZB", "https://abnzb.com/api"),
    ("altHUB", "https://api.althub.co.za/api"),
    ("DrunkenSlug", "https://drunkenslug.com/api"),
    ("msgnews", "https://msgnews.live/api"),
    ("NinjaCentral", "https://ninjacentral.co.za/api"),
    ("NZBFinder", "https://nzbfinder.ws/api"),
    ("NZBgeek", "https://api.nzbgeek.info/api"),
    ("Nzb.life", "https://api.nzb.life/api"),
    ("omgwtfnzbs", "https://api.omgwtfnzbs.org/api"),
    ("treasure-maps", "https://treasure-maps.com/api"),
];
pub const OLDBOYS: &str = "OldBoys";
/// The choice "my indexer is not on the list".
pub const OTHER: &str = "andet";

fn text<'a>(form: &'a Form, name: &str) -> &'a str {
    form.get(name).map_or("", |value| value.trim())
}

/// Empty means: keep the saved one.
fn secret<'a>(form: &'a Form, name: &str) -> Result<&'a str> {
    let key = text(form, name);
    ensure!(
        key.len() <= 1000 && key.bytes().all(|b| b.is_ascii_graphic()),
        "Nøglen har mellemrum eller andre tegn, den ikke kan have. Kopiér den igen."
    );
    Ok(key)
}

fn is_on(form: &Form) -> bool {
    text(form, "on") != "nej"
}

/// Does what a form on the page asks for and gives the code for what was done.
pub async fn act(app: &App, path: &[&str], form: &Form) -> Result<&'static str> {
    match path {
        ["usenet"] => usenet(app, form).await,
        ["usenet", "fjern"] => {
            let settings = providers::settings(app).await?;
            let old = server(&settings.providers, text(form, "id"))?;
            providers::remove(app, &old.id).await?;
            crate::usenet::providers::mirror(&app.config, Some(old), None);
            Ok("usenet-fjernet")
        }
        ["indexer"] => indexer(app, form).await,
        ["indexer", "fjern"] => {
            crate::setup::change(app, |c| {
                c.indexers.retain(|i| i.name != text(form, "name"));
                Ok(())
            })?;
            Ok("indexer-fjernet")
        }
        [service @ ("tmdb" | "tvdb" | "mdblist")] => key(app, service, form).await,
        [service @ ("tvdb" | "mdblist"), "fjern"] => {
            crate::setup::change(app, |c| {
                key_of(&mut c.keys, service).clear();
                Ok(())
            })?;
            Ok("noegle-fjernet")
        }
        _ => bail!("Den knap findes ikke længere. Åbn siden igen."),
    }
}

// ---- Usenet servers ----

fn server<'a>(all: &'a [Provider], id: &str) -> Result<&'a Provider> {
    all.iter().find(|p| p.id == id).context("Serveren findes ikke længere. Åbn siden igen.")
}

async fn usenet(app: &App, form: &Form) -> Result<&'static str> {
    let (host, username) = (text(form, "host"), text(form, "username"));
    // Not trimmed: a password may begin or end with a space.
    let password = form.get("password").map_or("", String::as_str);
    ensure!(
        !host.is_empty() && host.len() <= 253 && host.bytes().all(|c| c.is_ascii_alphanumeric() || b".-".contains(&c)),
        "Skriv servernavnet uden https:// og skråstreger, fx news.eksempel.dk."
    );
    let port: u16 = text(form, "port").parse().ok().filter(|p| *p > 0).context("Porten er et tal, som regel 563.")?;
    let most: u16 = text(form, "connections").parse().ok().filter(|n| (1..=500).contains(n)).context("Skriv et antal forbindelser.")?;
    ensure!(!username.is_empty() && username.len() <= 500 && password.len() <= 1000, "Skriv dit brugernavn.");

    let settings = providers::settings(app).await?;
    let all = &settings.providers;
    let same = |p: &Provider| p.host == host && p.port == port && p.username == username;
    let old = match text(form, "id") {
        // A second try after a lost answer must not add it twice.
        "" => all.iter().find(|p| same(p)),
        id => Some(server(all, id)?),
    };
    if password.is_empty() {
        ensure!(old.is_some(), "Skriv adgangskoden.");
        ensure!(old.is_some_and(same), "Skriv også adgangskoden, når du ændrer server, port eller brugernavn.");
    }
    let mut wanted = json!({ "host": host, "port": port, "username": username, "max_connections": most, "enabled": is_on(form) });
    // An older server without TLS stays as the owner made it.
    if old.is_none() {
        wanted["tls"] = true.into();
    }
    if old.is_none_or(|p| p.name == p.host) {
        wanted["name"] = host.into();
    }
    if !password.is_empty() {
        wanted["password"] = password.into();
        let mut login = wanted.clone();
        login["tls"] = old.is_none_or(|p| p.tls).into();
        login["insecure_tls"] = old.is_some_and(|p| p.insecure_tls).into();
        providers::test(app, &login).await?;
    }
    let key = providers::connect(app, &settings).await?;
    crate::setup::change(app, |c| {
        c.altmount.api_key = key;
        Ok(())
    })?;
    providers::save(app, old.map(|p| p.id.as_str()), &wanted).await?;
    let saved = Provider {
        host: host.into(),
        port,
        username: username.into(),
        max_connections: most.into(),
        tls: old.is_none_or(|p| p.tls),
        enabled: is_on(form),
        ..Default::default()
    };
    crate::usenet::providers::mirror(&app.config, old, Some((&saved, password)));
    Ok(if password.is_empty() { "usenet-uproevet" } else { "usenet" })
}

// ---- indexers ----

async fn indexer(app: &App, form: &Form) -> Result<&'static str> {
    let name = text(form, "name");
    let new = name.is_empty();
    let mut wanted = if new { chosen(form)? } else { find(&mut (*app.config).clone(), name)?.clone() };
    if new {
        unused(&app.config, &wanted)?;
    }
    fill(&mut wanted, form)?;
    ensure!(!wanted.api_key.is_empty(), "Indsæt nøglen.");
    ensure!(wanted.kind != "oldboys" || !wanted.password.is_empty(), "OldBoys skal bruge både token og PID.");
    if !wanted.disabled {
        indexers::test(app, &wanted).await?;
    }
    crate::setup::change(app, |c| {
        if new {
            unused(c, &wanted)?;
            c.indexers.push(wanted.clone());
            return Ok(());
        }
        fill(find(c, name)?, form)
    })?;
    Ok(match (wanted.disabled, wanted.kind.as_str()) {
        (true, _) => "indexer-slukket",
        (_, "oldboys") => "oldboys",
        _ => "indexer",
    })
}

fn find<'a>(config: &'a mut Config, name: &str) -> Result<&'a mut Indexer> {
    config.indexers.iter_mut().find(|i| i.name == name).context("Indexeren findes ikke længere. Åbn siden igen.")
}

fn host(indexer: &Indexer) -> Option<String> {
    Some(url::Url::parse(&indexer.url).ok()?.host_str()?.trim_start_matches("www.").to_string())
}

/// Two entries for one site would share its limits without knowing it.
fn unused(config: &Config, wanted: &Indexer) -> Result<()> {
    let same = |i: &&Indexer| i.name.eq_ignore_ascii_case(&wanted.name) || host(i).is_some() && host(i) == host(wanted);
    match config.indexers.iter().find(same) {
        Some(old) => bail!("{} er der allerede. Tryk Ret ud for den.", old.name),
        None => Ok(()),
    }
}

fn chosen(form: &Form) -> Result<Indexer> {
    let base = Indexer { kind: "newznab".into(), ..Default::default() };
    match text(form, "choice") {
        "" => bail!("Vælg en indexer på listen."),
        OLDBOYS => Ok(Indexer { name: OLDBOYS.into(), kind: "oldboys".into(), no_sport: true, ..base }),
        OTHER => {
            let address = text(form, "url").trim_end_matches('/');
            let address = if address.contains("://") { address.into() } else { format!("https://{address}") };
            let safe = super::site(&address, "https") || cfg!(test) && address.starts_with("http://127.0.0.1:");
            ensure!(
                safe && address.len() <= 500,
                "Skriv API-adressen, fx https://api.eksempel.dk. Den skal begynde med https og må ikke have nøglen i sig."
            );
            let mut wanted = Indexer { url: address, ..base };
            wanted.name = host(&wanted).context("API-adressen kan ikke læses.")?;
            Ok(wanted)
        }
        name => {
            let (name, url) = KNOWN.iter().find(|known| known.0 == name).context("Vælg en indexer på listen.")?;
            Ok(Indexer { name: (*name).into(), url: (*url).into(), ..base })
        }
    }
}

/// Puts the form's fields on an indexer. The rest of it is not on the page.
fn fill(indexer: &mut Indexer, form: &Form) -> Result<()> {
    let limit = |name| match text(form, name) {
        "" => Ok(0),
        number => number
            .parse()
            .ok()
            .filter(|n| *n <= 1_000_000)
            .context("Grænsen pr. døgn er et tal. Lad feltet stå tomt, hvis du ikke kender den."),
    };
    (indexer.searches_per_day, indexer.grabs_per_day) = (limit("searches")?, limit("grabs")?);
    let given = secret(form, "key")?;
    if !given.is_empty() {
        indexer.api_key = given.into();
    }
    let given = secret(form, "pid")?;
    if indexer.kind == "oldboys" && !given.is_empty() {
        indexer.password = given.into();
    }
    indexer.disabled = !is_on(form);
    Ok(())
}

// ---- TMDB, TVDB and MDBList ----

pub fn key_of<'a>(keys: &'a mut Keys, service: &str) -> &'a mut String {
    match service {
        "tmdb" => &mut keys.tmdb,
        "tvdb" => &mut keys.tvdb,
        _ => &mut keys.mdblist,
    }
}

async fn key(app: &App, service: &str, form: &Form) -> Result<&'static str> {
    let old = key_of(&mut app.config.keys.clone(), service).clone();
    let given = secret(form, "key")?;
    let key = if given.is_empty() { old.as_str() } else { given };
    ensure!(!key.is_empty(), "Indsæt nøglen.");
    let (http, hosts) = (&app.http_no_redirect, &app.hosts);
    match service {
        "tmdb" => {
            let answer = ask("TMDB", tmdb::with_key(http.get(format!("{}/configuration", hosts.tmdb)), key)).await?;
            ensure!(answer["images"].is_object(), "TMDB svarer ikke som forventet. Prøv igen om lidt.");
        }
        "tvdb" => {
            let answer = ask("TVDB", http.post(format!("{}/login", hosts.tvdb)).json(&json!({ "apikey": key }))).await?;
            ensure!(answer["data"]["token"].is_string(), "TVDB svarer ikke som forventet. Prøv igen om lidt.");
        }
        _ => {
            let answer = ask("MDBList", http.get(format!("{}/user", hosts.mdblist)).query(&[("apikey", key)])).await?;
            // A wrong key can also come as a normal answer with an error in it.
            let known = ["user_id", "username", "limits"].iter().any(|field| !answer[field].is_null());
            ensure!(known, "MDBList afviste nøglen. Kontrollér, at hele nøglen er kopieret.");
        }
    }
    crate::setup::change(app, |c| {
        *key_of(&mut c.keys, service) = key.into();
        Ok(())
    })?;
    // The rows are made with these two, so nobody has to wait for the night.
    if service != "tvdb" && key != old || catalog::build::missing(&app.current()) {
        jobs::ask(app, "catalog")?;
    }
    Ok(if service == "tmdb" { "tmdb" } else { "noegle" })
}

/// One question, never from the cache: an old answer would hide a wrong key.
async fn ask(service: &str, request: RequestBuilder) -> Result<Value> {
    let silent = |error: reqwest::Error| {
        tracing::info!(error = %error.without_url(), "{service} test");
        anyhow::anyhow!("{service} svarer ikke lige nu. Prøv igen om lidt.")
    };
    let mut response = request.timeout(Duration::from_secs(20)).send().await.map_err(silent)?;
    match response.status().as_u16() {
        200..=299 => {}
        401 | 403 => bail!("{service} afviste nøglen. Kontrollér, at hele nøglen er kopieret."),
        429 => bail!("{service} beder om en pause. Prøv igen om nogle minutter."),
        code => bail!("{service} svarer med fejl {code}. Prøv igen om lidt."),
    }
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await.map_err(silent)? {
        ensure!(body.len() + part.len() <= 1 << 20, "{service} svarer ikke som forventet. Prøv igen om lidt.");
        body.extend_from_slice(&part);
    }
    Ok(serde_json::from_slice(&body).unwrap_or_default())
}
