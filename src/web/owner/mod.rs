//! The owner's pages below `/admin`: the door (password, session, same-origin
//! check) and what each button does. `health` finds the facts, `pages` shows them.
mod connections;
mod front;
mod health;
mod insights;
mod inventory;
mod journal;
mod operation;
mod pages;
mod problems;
mod scope;
mod studio;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex, PoisonError},
};

use anyhow::{Context, Result};
use axum::{
    Extension, Router,
    body::Body,
    extract::{ConnectInfo, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{Html, IntoResponse, Response},
    routing::any,
};
use chrono::{Days, NaiveDate, NaiveTime};
use chrono_tz::Europe::Copenhagen;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::{
    app::App,
    db::now,
    model::{Person, Profile},
    people,
    playback::{history, live},
};

type Form = HashMap<String, String>;

const COOKIE: &str = "mm_admin";
const SESSIONS: &str = "owner:sessions";
const SESSION_SECONDS: i64 = 30 * 86_400;
const DAY: i64 = 86_400;

/// What the pages remember between requests.
struct Door {
    /// A job marked as running before this was cut off by a restart.
    started: i64,
    /// Wrong passwords in a row and when the next try is allowed, per address.
    wrong: Mutex<HashMap<String, (u32, i64)>>,
}

#[derive(Serialize, Deserialize)]
struct Session {
    hash: String,
    until: i64,
}

/// Everything below `/admin`, behind the admin password.
pub fn routes() -> Router<App> {
    let door = Arc::new(Door { started: now(), wrong: Mutex::default() });
    Router::new().route("/admin", any(admin)).route("/admin/", any(admin)).route("/admin/{*rest}", any(admin)).layer(Extension(door))
}

async fn admin(
    State(app): State<App>,
    Extension(door): Extension<Arc<Door>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let app = app.current();
    if crate::setup::enabled() && (on_public_address(&app, &headers) || !crate::setup::authorized(&headers)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path: Vec<&str> = uri.path().split('/').skip(2).filter(|p| !p.is_empty()).collect();
    let upload = method == Method::POST
        && matches!(path.as_slice(), ["forside", _, "upload"])
        && same_origin(&app, &headers)
        && signed_in(&app, &headers);
    let limit = if upload { crate::catalog::collections::uploads::REQUEST_MAX } else { 16 * 1024 };
    let Some(body) = super::form(body, limit).await else { return StatusCode::PAYLOAD_TOO_LARGE.into_response() };
    let read = |text: &[u8]| url::form_urlencoded::parse(text).into_owned().collect::<Form>();
    let mut answer = match method {
        Method::GET | Method::HEAD => show(&app, &door, &headers, &path, &read(uri.query().unwrap_or("").as_bytes())).await,
        Method::POST if !same_origin(&app, &headers) => page(
            StatusCode::FORBIDDEN,
            "",
            "Afvist",
            "<h1>Afvist</h1><p>Knappen blev ikke trykket på denne side. Åbn siden igen, og prøv derfra.</p>",
        ),
        Method::POST if path == ["login"] => log_in(&app, &door, &crate::server::client_address(&headers, peer), &read(&body)),
        Method::POST if !signed_in(&app, &headers) => go("/admin/login"),
        Method::POST if upload => match front::upload(&app, path[1], &headers, body).await {
            Ok(to) => go(&to),
            Err(error) => view(&app, &door, &path[..2], &Form::new(), Err(&plain(&error))).await,
        },
        Method::POST => act(&app, &door, &headers, &path, &read(&body)).await,
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    };
    let set = answer.headers_mut();
    set.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    set.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    set.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // Not `no-referrer`: browsers then send `Origin: null` with our own forms.
    set.insert(header::REFERRER_POLICY, HeaderValue::from_static("same-origin"));
    answer
}

fn page(status: StatusCode, tab: &str, title: &str, content: &str) -> Response {
    let nonce = hex::encode(rand::random::<[u8; 16]>());
    let rules = format!(
        "default-src 'none'; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"
    );
    let mut answer = (status, Html(pages::frame(&nonce, tab, title, content))).into_response();
    answer.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_str(&rules).unwrap());
    answer
}

fn go(to: &str) -> Response {
    let to = HeaderValue::from_str(to).unwrap_or(HeaderValue::from_static("/admin"));
    (StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response()
}

fn missing() -> Response {
    page(StatusCode::NOT_FOUND, "", "Findes ikke", "<h1>Siden findes ikke</h1><p><a class=\"btn\" href=\"/admin\">Til oversigten</a></p>")
}

/// The text a person may see. Errors from `people` are Danish sentences;
/// anything from the database is not.
fn plain(error: &anyhow::Error) -> String {
    tracing::warn!("owner page: {error:#}");
    if error.chain().any(|e| e.is::<rusqlite::Error>()) { "Det lykkedes ikke. Intet er ændret.".into() } else { error.to_string() }
}

// ---- the door ----

/// Cosmos gives its key along only on the private address, but the TVs' public
/// address reaches the same port. There the key must open nothing.
fn on_public_address(app: &App, headers: &HeaderMap) -> bool {
    let host = |address: &str| url::Url::parse(address).ok()?.host_str().map(String::from);
    let public = host(&app.config.public_url);
    let asked = ["host", "x-forwarded-host"].into_iter().flat_map(|name| headers.get_all(name));
    let mut asked = asked.filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(','));
    asked.any(|name| host(&format!("http://{}", name.trim())) == public)
}

/// Browsers say where a form was sent from; a write without that is refused.
fn same_origin(app: &App, headers: &HeaderMap) -> bool {
    let text = |name: &str| headers.get(name).map(|v| v.to_str().unwrap_or("?"));
    let (site, origin) = (text("sec-fetch-site"), text("origin"));
    let ours = |origin: &str| {
        let parse = |s: &str| url::Url::parse(s).ok().map(|u| u.origin()).filter(|o| o.is_tuple());
        let public = parse(origin).is_some_and(|o| Some(o) == parse(&app.config.public_url));
        public || origin.split_once("://").is_some_and(|(_, host)| Some(host) == text("host"))
    };
    (site.is_some() || origin.is_some()) && site.is_none_or(|s| s == "same-origin") && origin.is_none_or(ours)
}

/// The password is part of it, so changing the password ends every session.
fn session_hash(app: &App, token: &str) -> String {
    hex::encode(Sha256::digest(format!("{token}:{}", app.config.admin_password)))
}

fn cookies(headers: &HeaderMap) -> impl Iterator<Item = &str> {
    let all = headers.get_all(header::COOKIE).into_iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';'));
    all.filter_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

fn sessions(app: &App) -> Vec<Session> {
    let mut all: Vec<Session> = app.db.setting(SESSIONS).ok().flatten().unwrap_or_default();
    all.retain(|s| s.until > now());
    all
}

fn signed_in(app: &App, headers: &HeaderMap) -> bool {
    if crate::setup::enabled() {
        return crate::setup::authorized(headers);
    }
    let known = sessions(app);
    cookies(headers).any(|token| {
        let hash = session_hash(app, token);
        known.iter().fold(false, |found, s| found | bool::from(s.hash.as_bytes().ct_eq(hash.as_bytes())))
    })
}

fn cookie(app: &App, token: &str, seconds: i64) -> HeaderValue {
    let secure = if app.config.public_url.starts_with("https://") { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{COOKIE}={token}; Path=/admin; Max-Age={seconds}; HttpOnly; SameSite=Strict{secure}")).unwrap()
}

/// Five free tries, then 30 seconds, doubling up to 15 minutes.
fn wait_after(wrong: u32) -> i64 {
    if wrong < 5 { 0 } else { (30 << (wrong - 5).min(5)).min(900) }
}

fn log_in(app: &App, door: &Door, address: &str, form: &Form) -> Response {
    let refuse = |status, text: &str| page(status, "", "Log ind", &pages::login(text));
    {
        let mut wrong = door.wrong.lock().unwrap_or_else(PoisonError::into_inner);
        wrong.retain(|_, (_, until)| *until + DAY > now());
        if wrong.len() > 10_000 {
            wrong.clear();
        }
        let (count, until) = wrong.get(address).copied().unwrap_or_default();
        if until > now() {
            return refuse(StatusCode::TOO_MANY_REQUESTS, &format!("For mange forkerte forsøg. Prøv igen om {} sekunder.", until - now()));
        }
        // Hashed first: the time then says nothing about the length either.
        let given = Sha256::digest(form.get("password").map_or("", |p| p.trim()));
        let right: bool = given.ct_eq(&Sha256::digest(&app.config.admin_password)).into();
        if !right {
            wrong.insert(address.into(), (count + 1, now() + wait_after(count + 1)));
            tracing::warn!(address, "wrong admin password");
            return refuse(StatusCode::UNAUTHORIZED, "Adgangskoden er forkert.");
        }
        wrong.remove(address);
    }
    let token = hex::encode(rand::random::<[u8; 32]>());
    let mut all = sessions(app);
    all.push(Session { hash: session_hash(app, &token), until: now() + SESSION_SECONDS });
    let extra = all.len().saturating_sub(20);
    all.drain(..extra);
    if let Err(error) = app.db.set_setting(SESSIONS, &all) {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, &plain(&error));
    }
    let mut answer = go("/admin");
    answer.headers_mut().insert(header::SET_COOKIE, cookie(app, &token, SESSION_SECONDS));
    answer
}

fn log_out(app: &App, headers: &HeaderMap) -> Response {
    let mut all = sessions(app);
    for token in cookies(headers) {
        let hash = session_hash(app, token);
        all.retain(|s| s.hash != hash);
    }
    if let Err(error) = app.db.set_setting(SESSIONS, &all) {
        return page(
            StatusCode::INTERNAL_SERVER_ERROR,
            "",
            "Fejl",
            &format!("<h1>Du er stadig logget ind</h1><p>{}</p>", pages::esc(&plain(&error))),
        );
    }
    let mut answer = go("/admin/login");
    answer.headers_mut().insert(header::SET_COOKIE, cookie(app, "", 0));
    answer
}

// ---- the pages ----

async fn show(app: &App, door: &Door, headers: &HeaderMap, path: &[&str], query: &Form) -> Response {
    if !signed_in(app, headers) {
        // A strict cookie stays home when the owner comes from a link on another
        // site. Loading the page once more from here brings it along.
        if headers.get("sec-fetch-site").is_some_and(|s| s == "cross-site" || s == "same-site") {
            return page(
                StatusCode::OK,
                "",
                "Åbner",
                "<meta http-equiv=\"refresh\" content=\"0;url=/admin\"><p><a href=\"/admin\">Åbn siden</a></p>",
            );
        }
        return if path == ["login"] { page(StatusCode::OK, "", "Log ind", &pages::login("")) } else { go("/admin/login") };
    }
    let notice = query.get("ok").map_or("", |code| pages::done(code));
    view(app, door, path, query, Ok(notice)).await
}

/// One page. `notice` is the line on top: what was done, or why it was not.
async fn view(app: &App, door: &Door, path: &[&str], query: &Form, notice: Result<&str, &str>) -> Response {
    let status = if notice.is_ok() { StatusCode::OK } else { StatusCode::UNPROCESSABLE_ENTITY };
    let note = pages::notice(notice);
    let show = |tab: &str, title: &str, content: String| page(status, tab, title, &format!("{note}{content}"));
    let everybody = || people::all(app).map_err(|e| plain(&e));
    let failed = |text: String| page(StatusCode::INTERNAL_SERVER_ERROR, "", "Fejl", &pages::notice(Err(&text)));
    match path {
        [] | ["login"] => {
            let steps = connections::steps(app).await;
            if steps.iter().any(|step| step.level != health::Level::Good) {
                return show("", "Oversigt", connections::start(&steps));
            }
            let facts = health::gather(app, door.started).await;
            let reports = problems::unread(app).map_err(|e| plain(&e));
            show("", "Oversigt", pages::overview(&facts, &live::now_playing(app), reports, now()) + &operation::sharing(app))
        }
        ["driftslog" | "driftslog.txt"] => journal::show(app, query, door.started, path[0].ends_with(".txt")),
        ["indexere"] => {
            let (app, days) = (app.clone(), query.get("dage").cloned());
            match tokio::task::spawn_blocking(move || insights::page(&app, days.as_ref())).await {
                Ok(Ok(content)) => show("drift", "Indexere", content),
                _ => failed("Tallene kunne ikke læses.".into()),
            }
        }
        ["bibliotek"] => {
            let (app, query) = (app.clone(), query.clone());
            match tokio::task::spawn_blocking(move || inventory::page(&app, &query)).await {
                Ok(Ok(content)) => show("bibliotek", "Bibliotek", content),
                _ => failed("Biblioteket kunne ikke læses.".into()),
            }
        }
        ["klargoering", name] => match scope::page(app, name) {
            Ok(content) => show("drift", "Natlig klargøring", content),
            Err(_) => failed("Indstillingerne kunne ikke læses.".into()),
        },
        ["katalog", name] => match studio::page(app, name, query) {
            Ok(content) => show("drift", "Katalogstudie", content),
            Err(_) => failed("Kataloget kunne ikke læses. Kontrollér filen og prøv igen.".into()),
        },
        ["forside", name] => match front::page(app, name) {
            Ok(content) => show("drift", "Forsiden i Nuvio", content),
            Err(_) => failed("Forsiden kunne ikke indlæses. Prøv igen.".into()),
        },
        ["drift"] => show("drift", "Drift", pages::operation(&health::gather(app, door.started).await, now()) + &operation::details(app)),
        ["forbindelser"] => {
            let place = query.get("sted").map_or("", String::as_str);
            let facts = connections::Facts {
                config: &app.config,
                servers: connections::servers(app).await,
                usage: health::indexers(app),
                said: (place, notice),
                typed: query,
                now: now(),
            };
            page(status, "forbindelser", "Forbindelser", &facts.page())
        }
        ["personer"] => match everybody() {
            Ok(all) => show("personer", "Personer", operation::sharing(app) + &pages::people(&all, now())),
            Err(text) => failed(text),
        },
        ["personer", id] => match everybody() {
            Ok(all) => match all.iter().find(|p| p.id == *id) {
                Some(person) => show("personer", &person.name, pages::person(person, &app.config.public_url, now())),
                None => missing(),
            },
            Err(text) => failed(text),
        },
        ["historik"] => match everybody() {
            Ok(all) => {
                let person = query.get("person").map_or("", String::as_str);
                let limit = query.get("antal").and_then(|n| n.parse().ok()).unwrap_or(50).clamp(1, 1000);
                // The reports belong to the whole house, not to one person's list.
                let reports = if person.is_empty() { problems::section(app, query, now()) } else { Ok(String::new()) };
                let reports = reports.unwrap_or_else(|e| pages::notice(Err(&plain(&e))));
                let watched = history::recent(app, person, limit);
                show("historik", "Historik", pages::history(&watched, &all, person, &reports, limit, now()))
            }
            Err(text) => failed(text),
        },
        _ => missing(),
    }
}

/// A button. Done: back to the page it was on, so a reload repeats nothing.
async fn act(app: &App, door: &Door, headers: &HeaderMap, path: &[&str], form: &Form) -> Response {
    let field = |name: &str| form.get(name).map_or("", |v| v.trim());
    let (done, back): (Result<String>, &[&str]) = match path {
        ["logout"] => return log_out(app, headers),
        ["stop"] => (Ok(if live::stop(app, field("key")) { "/admin?ok=stoppet" } else { "/admin?ok=slut" }.into()), &[]),
        ["problem", "svar"] => (problems::answer(app, form).map(|()| "/admin/historik?ok=svar".into()), &["historik"]),
        ["problem", "vis"] => (problems::show_again(app, form).map(|()| "/admin/historik?ok=vist".into()), &["historik"]),
        ["problem", "fjern"] => (problems::remove(app, form).map(|()| "/admin/historik?ok=meldt".into()), &["historik"]),
        ["forside", name, "fjern-billede"] => (front::remove(app, name, form), &path[..2]),
        ["forside", name, "billeder"] => (front::save_pictures(app, name, form), &path[..2]),
        ["bibliotek", "genproev"] => (inventory::retry(app, form), &["bibliotek"]),
        ["klargoering", name] => (scope::save(app, name, form), path),
        ["katalog", name] => (studio::save(app, name, form), path),
        ["forside", name] => (front::save(app, name, form), path),
        ["tidsplan", name] => (operation::save(app, name, form).map(|()| "/admin/drift?ok=gemt".into()), &["drift"]),
        ["job", name] if health::JOBS.iter().any(|j| j.0 == *name) => {
            (crate::jobs::ask(app, name).map(|()| "/admin/drift?ok=job".into()), &["drift"])
        }
        ["forbindelser", what @ ..] => return connect(app, door, what, form).await,
        ["personer"] => (add(app, form).map(|p| format!("/admin/personer/{}?ok=oprettet", p.id)), &["personer"]),
        ["personer", id] => (save(app, id, form).map(|()| format!("/admin/personer/{id}?ok=gemt")), path),
        ["personer", id, "ny-adresse"] => (
            people::new_token(app, id).map(|_| {
                live::close(app, id);
                format!("/admin/personer/{id}?ok=adresse")
            }),
            &path[..2],
        ),
        ["personer", id, "fjern"] => (
            people::remove(app, id).map(|()| {
                live::close(app, id);
                "/admin/personer?ok=fjernet".into()
            }),
            &path[..2],
        ),
        _ => return missing(),
    };
    match done {
        Ok(to) => go(&to),
        Err(error) => view(app, door, back, &Form::new(), Err(&plain(&error))).await,
    }
}

/// Saves a connection. What was typed is shown again when it does not work,
/// but never a key.
async fn connect(app: &App, door: &Door, what: &[&str], form: &Form) -> Response {
    let place = what.first().copied().unwrap_or_default();
    let (worker, path, typed) = (app.clone(), what.iter().map(|part| part.to_string()).collect::<Vec<_>>(), form.clone());
    // A task of its own: a person who leaves the page does not stop it halfway.
    let work = tokio::spawn(async move {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        crate::setup::connections::act(&worker, &path, &typed).await
    });
    match work.await.context("Det lykkedes ikke.").flatten() {
        Ok(code) => go(&format!("/admin/forbindelser?ok={code}&sted={place}#{place}")),
        Err(error) => {
            let mut form = form.clone();
            form.insert("sted".into(), place.into());
            view(app, door, &["forbindelser"], &form, Err(&plain(&error))).await
        }
    }
}

fn add(app: &App, form: &Form) -> Result<Person> {
    let get = |name: &str| form.get(name).map_or("", String::as_str);
    let profile = profile(get("profile")).context("Vælg en profil.")?;
    let expires_at = match get("guest") {
        "" => None,
        hours => Some(
            now()
                + hours.parse::<u32>().ok().filter(|h| (1..=8760).contains(h)).context("Vælg, hvor længe gæstepasset gælder.")? as i64
                    * 3600,
        ),
    };
    people::add(app, get("name"), profile, expires_at)
}

fn save(app: &App, id: &str, form: &Form) -> Result<()> {
    let mut person = people::all(app)?.into_iter().find(|p| p.id == id).context("Personen findes ikke.")?;
    change(&mut person, form)?;
    people::save(app, &person)
}

fn profile(code: &str) -> Option<Profile> {
    [("main", Profile::Main), ("teen", Profile::Teen), ("kids", Profile::Kids)].into_iter().find(|p| p.0 == code).map(|p| p.1)
}

/// Puts the form's fields on the person; a field that was not sent stays.
fn change(person: &mut Person, form: &Form) -> Result<()> {
    let get = |name: &str| form.get(name).map(|v| v.trim());
    if let Some(name) = get("name") {
        person.name = name.into();
    }
    if let Some(code) = get("profile") {
        person.profile = profile(code).context("Vælg en profil.")?;
    }
    if let Some(answer) = get("dolby_vision") {
        person.dolby_vision = match answer {
            "ja" => Some(true),
            "nej" => Some(false),
            _ => None,
        };
    }
    if let Some(language) = get("language") {
        person.language = language.into();
    }
    if let Some(limit) = get("max_streams") {
        person.max_streams = limit.parse().context("Vælg, hvor meget personen må se ad gangen.")?;
    }
    if let Some(date) = get("expires") {
        // The page shows only the day, so an unchanged day keeps its exact time.
        if date != person.expires_at.map(day_of).map_or(String::new(), |d| d.to_string()) {
            person.expires_at = if date.is_empty() { None } else { Some(end_of(date.parse().ok().context("Datoen kan ikke læses.")?)?) };
        }
    }
    Ok(())
}

fn day_of(at: i64) -> NaiveDate {
    pages::danish(at).date_naive()
}

/// The last second of that day in Denmark.
fn end_of(day: NaiveDate) -> Result<i64> {
    let midnight = day.checked_add_days(Days::new(1)).and_then(|d| d.and_time(NaiveTime::MIN).and_local_timezone(Copenhagen).earliest());
    Ok(midnight.context("Datoen kan ikke læses.")?.timestamp() - 1)
}
