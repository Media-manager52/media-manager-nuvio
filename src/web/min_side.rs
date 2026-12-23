//! Each person's own page, `/{token}/min-side`. The token is the key, exactly
//! as for watching, so there is no other login. It never shows other people.
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use axum::{
    Extension, Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use chrono::{Datelike, TimeZone, Timelike};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use url::{Url, form_urlencoded};

use crate::{
    app::App,
    catalog::{
        data::{self, Item},
        personal,
    },
    db,
    model::{Kind, Measured, Person, Profile, Target, Viewer},
    people,
    playback::history::{self, Watched},
};

const DAY: i64 = 24 * 60 * 60;
const HISTORY_DAYS: i64 = 30;
const LIST_MAX: usize = 200;
const REPORTS_PER_DAY: usize = 20;
/// Settings key holding a JSON array of `Problem`, newest last.
const PROBLEMS: &str = "problems";
const TRY_LATER: &str = "Det kunne ikke gemmes lige nu. Prøv igen om lidt.";

type Choices = [(&'static str, &'static str, &'static str)];
const DEVICES: &Choices = &[
    ("", "Automatisk", "Vi følger profilens normale rækkefølge."),
    ("4k", "4K-tv", "Vi vælger 4K-versioner først."),
    ("hd", "HD-tv", "Vi vælger 1080p-versioner, der starter hurtigere."),
    ("mobile", "Mobil", "Vi vælger mindre HD-versioner, der starter hurtigere."),
];
const DOLBY_VISION: &Choices = &[
    ("", "Ved ikke", "Filer, der kun virker på Dolby Vision-tv, får en advarsel."),
    ("yes", "Ja", "Dolby Vision-filer vises som alle andre."),
    ("no", "Nej", "Filer, der kun virker på Dolby Vision-tv, skjules, når der er andre valg."),
];
const LANGUAGES: &Choices = &[
    ("", "Ingen krav", "Sproget er ikke et krav; vi vælger den bedste version."),
    ("danish_audio", "Dansk tale", "Vi vælger versioner med dansk tale først."),
    ("danish_subtitles", "Dansk tekst", "Vi vælger versioner med danske undertekster først."),
];

/// Code, text, and how many days the upload is hidden for the title. Wrong
/// content stays wrong; a bad start or a stutter can pass.
const CATEGORIES: &[(&str, &str, i64)] = &[
    ("danish_audio", "Mangler dansk tale", 365),
    ("wrong_language", "Forkert sprog", 365),
    ("danish_subtitles", "Mangler danske undertekster", 7),
    ("wont_start", "Starter ikke", 7),
    ("stutters", "Hakker eller stopper", 7),
    ("wrong_title", "Forkert film eller afsnit", 365),
    ("poor_quality", "Dårlig billedkvalitet", 7),
    ("other", "Andet", 0),
];

/// One report from a person. All text is as typed: escape it before showing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Problem {
    /// The id of the playback in `history`.
    pub id: String,
    pub at: i64,
    pub person_id: String,
    pub person: String,
    pub title: String,
    pub target: String,
    /// What was wrong, in Danish.
    pub category: String,
    pub message: String,
    pub release_name: String,
    pub indexer: String,
    /// The upload is in `avoid` for this title because of the report.
    pub hidden: bool,
}

/// Every report, newest last, for the owner's page.
pub fn problems(app: &App) -> Result<Vec<Problem>> {
    Ok(app.db.setting(PROBLEMS)?.unwrap_or_default())
}

/// Form posts per person, 20 in ten minutes from the first one. Tapping again
/// does not make the wait longer.
#[derive(Default)]
struct Limits(Mutex<HashMap<String, (i64, u32)>>);

impl Limits {
    fn allow(&self, person: &str, now: i64) -> bool {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, (start, _)| now - *start < 600);
        let (_, count) = all.entry(person.into()).or_insert((now, 0));
        *count += 1;
        *count <= 20
    }
}

/// Everything below `/{token}/min-side`. Handlers find the person with
/// `crate::server::viewer`.
pub fn routes() -> Router<App> {
    Router::new().route("/{token}/min-side", get(handle).post(handle)).layer(Extension(Arc::new(Limits::default())))
}

/// What the page says after a form, and the status it is sent with.
type Note = (StatusCode, String);

fn note(status: StatusCode, text: impl Into<String>) -> Note {
    (status, text.into())
}

#[allow(clippy::too_many_arguments)]
async fn handle(
    State(app): State<App>,
    Extension(limits): Extension<Arc<Limits>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path(token): Path<String>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let post = method == Method::POST;
    if post && !same_site(&headers, &app.config.public_url) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(mut viewer) = crate::server::viewer(&app, &token, false, &headers, peer) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let now = db::now();
    let mut said = None;
    if post {
        let Ok(Ok(body)) = tokio::time::timeout(Duration::from_secs(10), to_bytes(body, 4096)).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        said = Some(if limits.allow(&viewer.person.id, now) {
            let form = fields(&body);
            match form.get("action").map(String::as_str) {
                Some("settings") => save_choices(&app, &mut viewer.person, &form),
                Some("report") => send_report(&app, &viewer.person, &form, now),
                Some(action @ ("add" | "remove")) => change_list(&app, &viewer.person, &form, action == "add"),
                _ => note(StatusCode::BAD_REQUEST, "Det valg findes ikke. Prøv igen."),
            }
        } else {
            note(StatusCode::TOO_MANY_REQUESTS, "Du har sendt mange ændringer. Prøv igen om lidt.")
        });
    }
    let query: String =
        fields(uri.query().unwrap_or_default().as_bytes()).get("q").map(|q| q.trim().chars().take(100).collect()).unwrap_or_default();
    let profile = viewer.person.profile;
    let status = said.as_ref().map_or(StatusCode::OK, |(status, _)| *status);
    let html = page(&View {
        seen: seen(history::recent(&app, &viewer.person.id, 300), now, |target| people::may_open(&app, profile, target)),
        reported: problems(&app).unwrap_or_default().into_iter().map(|p| ((p.id, p.release_name), p.category)).collect(),
        list: own_list(&app, &viewer.person),
        results: match query.chars().count() {
            0 | 1 => Vec::new(),
            _ => find_titles(&data::current(&app, profile).catalogs, &query, |item| fits(&app, profile, item)),
        },
        viewer,
        query,
        said,
        now,
    });
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        // `same-origin`, not `no-referrer`: other sites still get nothing, and
        // every browser keeps a real Origin on our own forms.
        (header::REFERRER_POLICY, "same-origin"),
        (
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; img-src https:; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        ),
    ];
    (status, headers, html).into_response()
}

fn fields(text: &[u8]) -> HashMap<String, String> {
    form_urlencoded::parse(text).into_owned().collect()
}

/// True only when the browser says the form came from this page's own site.
fn same_site(headers: &HeaderMap, public_url: &str) -> bool {
    let text = |name: header::HeaderName| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or_default();
    // Host and port; the scheme differs behind the proxy.
    let place = |address: &str| {
        let url = Url::parse(address).ok()?;
        Some(url.port().map_or(url.host_str()?.to_string(), |port| format!("{}:{port}", url.host_str().unwrap_or_default())))
    };
    let from = match text(header::ORIGIN) {
        "" | "null" => text(header::REFERER),
        origin => origin,
    };
    match place(from) {
        Some(from) => from.eq_ignore_ascii_case(text(header::HOST)) || Some(from) == place(public_url),
        None => from.is_empty() && headers.get("sec-fetch-site").is_some_and(|v| v == "same-origin"),
    }
}

/// Changes the saved person, never the one in the `Viewer`: that one can say
/// Kids only because of the address, and saving it would take Unge away.
fn save_choices(app: &App, person: &mut Person, form: &HashMap<String, String>) -> Note {
    let Some(chosen) = with_choices(person, form) else {
        return note(StatusCode::BAD_REQUEST, "Det valg findes ikke. Prøv igen.");
    };
    let saved = people::all(app).and_then(|all| {
        let before = all.into_iter().find(|p| p.id == person.id).context("the person is gone")?;
        people::save(app, &with_choices(&before, form).unwrap_or(before))
    });
    if let Err(error) = saved {
        tracing::warn!("min side: save choices: {error:#}");
        return note(StatusCode::INTERNAL_SERVER_ERROR, TRY_LATER);
    }
    *person = chosen;
    note(StatusCode::OK, "Gemt. Det gælder fra næste gang, du vælger noget at se.")
}

fn with_choices(person: &Person, form: &HashMap<String, String>) -> Option<Person> {
    let pick = |name: &str, choices: &Choices| {
        let value = form.get(name)?;
        choices.iter().any(|(code, ..)| code == value).then(|| value.clone())
    };
    let dolby_vision = match pick("dolby_vision", DOLBY_VISION)?.as_str() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    };
    Some(Person { device: pick("device", DEVICES)?, language: pick("language", LANGUAGES)?, dolby_vision, ..person.clone() })
}

/// The first episode stands for a whole series.
fn fits(app: &App, profile: Profile, item: &Item) -> bool {
    title_target(item).is_some_and(|target| people::may_open(app, profile, &target))
}

fn title_target(item: &Item) -> Option<Target> {
    match item.r#type.as_str() {
        "series" => Target::parse("series", &format!("{}:1:1", item.id)),
        kind => Target::parse(kind, &item.id),
    }
}

fn own_list(app: &App, person: &Person) -> Vec<Item> {
    personal::watchlist(app, &person.id).into_iter().filter(|item| fits(app, person.profile, item)).collect()
}

fn change_list(app: &App, person: &Person, form: &HashMap<String, String>, add: bool) -> Note {
    let text = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
    let (id, kind) = (text("id"), if text("kind") == "series" { Kind::Series } else { Kind::Movie });
    let list = personal::watchlist(app, &person.id);
    let item = if add {
        if list.len() >= LIST_MAX {
            return note(StatusCode::CONFLICT, "Listen er fuld. Fjern noget først.");
        }
        data::lookup(app, person.profile, kind, id).filter(|item| fits(app, person.profile, item))
    } else {
        list.into_iter().find(|item| item.id == id)
    };
    let Some(item) = item else {
        return note(StatusCode::NOT_FOUND, if add { "Den titel kan ikke gemmes her." } else { "Titlen står ikke på din liste." });
    };
    match personal::watchlist_set(app, &person.id, &item, add) {
        Ok(()) if add => note(StatusCode::OK, format!("{} er gemt på Min liste.", item.name)),
        Ok(()) => note(StatusCode::OK, format!("{} er fjernet fra Min liste.", item.name)),
        Err(error) => {
            tracing::warn!("min side: change list: {error:#}");
            note(StatusCode::INTERNAL_SERVER_ERROR, TRY_LATER)
        }
    }
}

/// Titles by name in the person's own catalog, best match first.
fn find_titles(catalogs: &HashMap<String, Vec<Item>>, query: &str, fits: impl Fn(&Item) -> bool) -> Vec<Item> {
    let query = query.to_lowercase();
    let mut known = HashSet::new();
    let mut hits: Vec<(u8, String, &Item)> = catalogs
        .values()
        .flatten()
        .filter_map(|item| {
            let name = item.name.to_lowercase();
            let rank = match name.find(&query)? {
                0 if name.len() == query.len() => 0,
                0 => 1,
                _ => 2,
            };
            known.insert((&item.r#type, &item.id)).then_some((rank, name, item))
        })
        .collect();
    hits.sort_by(|a, b| (a.0, &a.1, &a.2.id).cmp(&(b.0, &b.1, &b.2.id)));
    hits.into_iter().map(|(_, _, item)| item).filter(|item| fits(item)).take(12).cloned().collect()
}

fn watched_target(watched: &Watched) -> Option<Target> {
    Target::parse("movie", &watched.target).or_else(|| Target::parse("series", &watched.target))
}

/// Each film or episode once, with its newest playback first. Somebody moved to
/// a younger profile no longer sees what only older ones may open.
fn seen(recent: Vec<Watched>, now: i64, fits: impl Fn(&Target) -> bool) -> Vec<Watched> {
    let mut known = HashSet::new();
    recent
        .into_iter()
        .filter(|w| !w.title.is_empty() && w.last_at > now - HISTORY_DAYS * DAY)
        .filter(|w| known.insert(w.target.clone()) && watched_target(w).is_some_and(|target| fits(&target)))
        .take(40)
        .collect()
}

fn send_report(app: &App, person: &Person, form: &HashMap<String, String>, now: i64) -> Note {
    let text = |name: &str| form.get(name).map(|v| v.trim()).unwrap_or_default();
    let category = CATEGORIES.iter().find(|(code, ..)| *code == text("category"));
    let (Some(category), true) = (category, text("message").chars().count() <= 500) else {
        return note(StatusCode::BAD_REQUEST, "Vælg hvad der var galt, og prøv igen.");
    };
    // The form only names the playback; what played comes from the history.
    let Some(watched) = history::recent(app, &person.id, 300)
        .into_iter()
        .find(|w| w.id == text("id") && watched_target(w).is_some_and(|target| people::may_open(app, person.profile, &target)))
    else {
        return note(StatusCode::NOT_FOUND, "Den afspilning kunne ikke findes.");
    };
    match report(app, person, &watched, category, text("message"), now) {
        Ok(answer) => answer,
        Err(error) => {
            tracing::warn!("min side: report: {error:#}");
            note(StatusCode::INTERNAL_SERVER_ERROR, "Beskeden kunne ikke sendes lige nu. Prøv igen om lidt.")
        }
    }
}

/// Saves the report and hides the upload for this title, both or neither.
fn report(app: &App, person: &Person, watched: &Watched, category: &(&str, &str, i64), message: &str, now: i64) -> Result<Note> {
    let (code, label, days) = *category;
    let json = |e: serde_json::Error| rusqlite::Error::ToSqlConversionFailure(Box::new(e));
    app.db.with(|c| {
        let tx = c.transaction()?;
        let saved: Option<String> = tx.query_row("SELECT value FROM settings WHERE key=?1", [PROBLEMS], |r| r.get(0)).optional()?;
        let mut all: Vec<Problem> = saved.map(|text| serde_json::from_str(&text).map_err(json)).transpose()?.unwrap_or_default();
        // Another upload tried the same evening continues the same playback.
        if all.iter().any(|p| p.id == watched.id && p.release_name == watched.release_name) {
            return Ok(note(StatusCode::OK, "Du har allerede meldt den udgave."));
        }
        if all.iter().filter(|p| p.person_id == person.id && p.at > now - DAY).count() >= REPORTS_PER_DAY {
            return Ok(note(StatusCode::TOO_MANY_REQUESTS, "Du har sendt mange beskeder i dag. Prøv igen i morgen."));
        }
        let upload = played_upload(&tx, watched)?;
        let media: Vec<String> = tx
            .prepare("SELECT media FROM measured WHERE upload=?1")?
            .query_map([&upload], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        // The measured file wins over the report: the track is there, but the
        // player chose another one.
        let has_danish = media.iter().filter_map(|text| serde_json::from_str::<Measured>(text).ok()).any(|m| match code {
            "danish_audio" | "wrong_language" => m.audio.iter().any(|l| l == "da"),
            "danish_subtitles" => m.subtitles.iter().any(|l| l == "da"),
            _ => false,
        });
        let hide = upload.filter(|_| days > 0 && !has_danish);
        let hidden = hide.is_some();
        if let Some(upload) = hide {
            tx.execute(
                "INSERT INTO avoid VALUES(?1,?2,?3,?4,?5) ON CONFLICT DO UPDATE SET reason=excluded.reason, until=max(until,excluded.until)",
                params![upload, watched.title_id, watched.release_name, format!("Meldt af {}: {label}", person.name), now + days * DAY],
            )?;
        }
        all.push(Problem {
            id: watched.id.clone(),
            at: now,
            person_id: person.id.clone(),
            person: person.name.clone(),
            title: format!("{} {}", watched.title, episode(watched)).trim().into(),
            target: watched.target.clone(),
            category: label.into(),
            message: message.into(),
            release_name: watched.release_name.clone(),
            indexer: watched.indexer.clone(),
            hidden,
        });
        all.drain(..all.len().saturating_sub(200));
        tx.execute(
            "INSERT INTO settings VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [PROBLEMS, &serde_json::to_string(&all).map_err(json)?],
        )?;
        tx.commit()?;
        let more = match (hidden, has_danish) {
            (true, _) => " Næste gang du åbner titlen, viser vi ikke den udgave.",
            (_, true) if code == "danish_subtitles" => " Filen har danske undertekster. Prøv at vælge dem i afspilleren.",
            (_, true) => " Filen har dansk tale. Prøv at vælge det danske lydspor i afspilleren.",
            _ => "",
        };
        Ok(note(StatusCode::OK, format!("Tak! Din besked om {} er gemt.{more}", watched.title)))
    })
}

/// The `Release::upload_key` of what played: from the prepared file, else (it
/// never got that far) from the choices shown. None for a file from the old
/// library, and without a title, because an empty title in `avoid` means all.
fn played_upload(c: &rusqlite::Connection, watched: &Watched) -> rusqlite::Result<Option<String>> {
    if watched.indexer.is_empty() || watched.release_name.is_empty() || watched.title_id.is_empty() {
        return Ok(None);
    }
    c.query_row(
        "SELECT upload FROM (
           SELECT 0 AS source, upload, prepared_at AS at FROM prepared WHERE name=?1 AND title_id=?2
           UNION ALL
           SELECT 1, candidate->>'$.release.indexer' || '|' || (candidate->>'$.release.guid'), created_at FROM choices
             WHERE candidate->>'$.release.name'=?1)
         WHERE substr(upload, 1, length(?3) + 1) = ?3 || '|' ORDER BY source, at DESC LIMIT 1",
        [&watched.release_name, &watched.title_id, &watched.indexer],
        |r| r.get(0),
    )
    .optional()
}

fn episode(watched: &Watched) -> String {
    match watched_target(watched) {
        Some(Target { kind: Kind::Series, season, episode, .. }) => format!("sæson {season}, afsnit {episode}"),
        _ => String::new(),
    }
}

fn danish_day(at: i64, now: i64) -> String {
    let zone = chrono_tz::Europe::Copenhagen;
    let (Some(at), Some(now)) = (zone.timestamp_opt(at, 0).single(), zone.timestamp_opt(now, 0).single()) else { return String::new() };
    match (now.date_naive() - at.date_naive()).num_days() {
        0 => "i dag".into(),
        1 => "i går".into(),
        _ => {
            let months = ["jan.", "feb.", "mar.", "apr.", "maj", "jun.", "jul.", "aug.", "sep.", "okt.", "nov.", "dec."];
            format!("{}. {}", at.day(), months[at.month0() as usize])
        }
    }
}

struct View {
    viewer: Viewer,
    seen: Vec<Watched>,
    /// Playback id and release to what was wrong.
    reported: HashMap<(String, String), String>,
    list: Vec<Item>,
    query: String,
    results: Vec<Item>,
    said: Option<Note>,
    now: i64,
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

fn poster(address: &str, id: &str) -> String {
    let address = match (address.starts_with("https://"), id.starts_with("tt")) {
        (true, _) => address.to_string(),
        (_, true) => format!("https://images.metahub.space/poster/medium/{id}/img"),
        _ => return "<span class=\"no\"></span>".into(),
    };
    format!(r#"<img src="{}" alt="" width="44" height="66" loading="lazy">"#, esc(&address))
}

fn select(name: &str, label: &str, choices: &Choices, chosen: &str) -> String {
    let mut hint = "";
    let mut options = String::new();
    for (code, text, about) in choices {
        let mark = if *code == chosen { " selected" } else { "" };
        hint = if *code == chosen { about } else { hint };
        let _ = write!(options, r#"<option value="{code}"{mark}>{text}</option>"#);
    }
    format!(r#"<label>{label}<select name="{name}">{options}</select></label><p class="dim">{hint}</p>"#)
}

fn list_row(item: &Item, action: &str, button: &str) -> String {
    let kind = if item.r#type == "series" { "serie" } else { "film" };
    let year = if item.release_info.is_empty() { String::new() } else { format!(" · {}", esc(&item.release_info)) };
    let (name, id) = (esc(&item.name), esc(&item.id));
    let form = match action {
        "" => r#"<span class="dim">På listen</span>"#.to_string(),
        _ => format!(
            r#"<form method="post"><input type="hidden" name="action" value="{action}"><input type="hidden" name="kind" value="{}"><input type="hidden" name="id" value="{id}"><button aria-label="{button} {name}">{button}</button></form>"#,
            esc(&item.r#type)
        ),
    };
    format!(r#"<li>{}<div><b>{name}</b><p class="dim">{kind}{year}</p></div>{form}</li>"#, poster(&item.poster, &item.id))
}

fn watched_row(view: &View, watched: &Watched, with_report: bool) -> String {
    let progress = match watched.percent {
        90.. => "Set".to_string(),
        percent => format!("{percent} % set"),
    };
    let detail = [episode(watched), progress, danish_day(watched.last_at, view.now)];
    let detail: Vec<_> = detail.into_iter().filter(|part| !part.is_empty()).collect();
    let report = match view.reported.get(&(watched.id.clone(), watched.release_name.clone())) {
        _ if !with_report => String::new(),
        Some(category) => format!(r#"<p class="dim">Du har meldt: {}</p>"#, esc(category)),
        None => {
            let options: String = CATEGORIES.iter().map(|(code, text, _)| format!(r#"<option value="{code}">{text}</option>"#)).collect();
            format!(
                r#"<details><summary>Meld et problem</summary><form method="post"><input type="hidden" name="action" value="report"><input type="hidden" name="id" value="{}"><label>Hvad var galt?<select name="category">{options}</select></label><label>Vil du fortælle mere? (valgfrit)<textarea name="message" maxlength="500" rows="2"></textarea></label><button>Send</button></form></details>"#,
                esc(&watched.id)
            )
        }
    };
    let image = poster(watched.poster.as_deref().unwrap_or_default(), &watched.title_id);
    format!(r#"<li>{image}<div><b>{}</b><p class="dim">{}</p>{report}</div></li>"#, esc(&watched.title), detail.join(" · "))
}

fn page(view: &View) -> String {
    let person = &view.viewer.person;
    let (name, base) = (esc(&person.name), esc(&view.viewer.base_url));
    let profile = match person.profile {
        Profile::Main => "Voksen",
        Profile::Teen => "Unge",
        Profile::Kids => "Børn",
    };
    let mut top = String::new();
    if let Some(end) = person.expires_at.and_then(|at| chrono_tz::Europe::Copenhagen.timestamp_opt(at, 0).single()) {
        let day = format!("{}. kl. {:02}:{:02}", end.format("%d.%m"), end.hour(), end.minute());
        let _ = write!(top, r#"<p class="ok">Du har et gæstepas. Det virker til {day}.</p>"#);
    }
    if let Some((status, text)) = &view.said {
        let (class, role) = if status.is_success() { ("ok", "status") } else { ("bad", "alert") };
        let _ = write!(top, r#"<p class="{class}" role="{role}">{}</p>"#, esc(text));
    }

    let unfinished: String =
        view.seen.iter().filter(|w| (1..90).contains(&w.percent)).take(10).map(|w| watched_row(view, w, false)).collect();
    let resume =
        if unfinished.is_empty() { unfinished } else { format!("<section><h2>Fortsæt hvor du slap</h2><ul>{unfinished}</ul></section>") };

    let rows: Vec<String> = view.seen.iter().map(|w| watched_row(view, w, true)).collect();
    let (first, more) = rows.split_at(rows.len().min(8));
    let mut watched = format!("<ul>{}</ul>", first.concat());
    if rows.is_empty() {
        watched = format!(r#"<p class="dim">Du har ikke set noget de sidste {HISTORY_DAYS} dage.</p>"#);
    }
    if !more.is_empty() {
        let _ = write!(watched, "<details><summary>Vis flere</summary><ul>{}</ul></details>", more.concat());
    }

    let mut results: String = view
        .results
        .iter()
        .map(|item| list_row(item, if view.list.iter().any(|own| own.id == item.id) { "" } else { "add" }, "Tilføj"))
        .collect();
    if !view.query.is_empty() {
        results = if results.is_empty() { "<p>Ingen titler fundet. Prøv et andet ord.</p>".into() } else { format!("<ul>{results}</ul>") };
    }
    let mut list: String = view.list.iter().map(|item| list_row(item, "remove", "Fjern")).collect();
    list = if list.is_empty() { r#"<p class="dim">Listen er tom.</p>"#.into() } else { format!("<ul>{list}</ul>") };

    let dolby_vision = person.dolby_vision.map_or("", |yes| if yes { "yes" } else { "no" });
    let choices = select("device", "Hvilken slags skærm", DEVICES, &person.device)
        + &select("dolby_vision", "Kan dit tv vise Dolby Vision?", DOLBY_VISION, dolby_vision)
        + &select("language", "Sprog", LANGUAGES, &person.language);
    let limit = match person.max_streams {
        0 => String::new(),
        n => format!(r#"<p class="dim">Du kan se {n} ting ad gangen.</p>"#),
    };
    let app_link = base.trim_start_matches("https://").trim_start_matches("http://");
    let query = esc(&view.query);
    format!(
        r#"<!doctype html><html lang="da"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>{name} · Min side</title><style>{STYLE}</style><main>
<span class="tag">{profile}</span><h1>Hej {name}</h1><p>Det her er din egen side. Adressen er personlig, så del den ikke med andre.</p>{top}
{resume}
<section><h2>Min liste</h2><p>Gem film og serier, du vil se. De står i Nuvio under "Min liste".</p>
<form method="get" class="find"><input name="q" value="{query}" placeholder="Søg efter en titel" aria-label="Søg efter en titel" maxlength="100"><button>Søg</button></form>{results}{list}</section>
<section><h2>Det har du set</h2>{watched}</section>
<section><h2>Dit tv og dit sprog</h2><p>Så vælger vi de filer, der spiller bedst hos dig. Det gælder alle enheder, der bruger din adresse.</p>
<form method="post"><input type="hidden" name="action" value="settings">{choices}<button>Gem</button></form>{limit}</section>
<section><h2>Brug en ny enhed</h2><label>Din addon-adresse til Nuvio eller Stremio<input readonly value="{base}/manifest.json"></label>
<label>Samlinger til Nuvio (Indstillinger, Samlinger)<input readonly value="{base}/collections.json"></label><p><a href="stremio://{app_link}/manifest.json">Åbn i Stremio</a></p></section>
</main></html>"#
    )
}

const STYLE: &str = "\
:root{color-scheme:dark}*{box-sizing:border-box}\
body{margin:0;min-height:100vh;background:#0b1410 radial-gradient(ellipse at top,#123524 0,#0b1410 60%) no-repeat;color:#e7f2ec;font:16px/1.5 system-ui,sans-serif}\
main{max-width:720px;margin:0 auto;padding:24px 16px 60px}h1{font-size:1.8rem;margin:.2em 0}h2{font-size:1.15rem;margin:0 0 .5em}\
p{color:#b8cfc2;margin:.4em 0}.dim{color:#8fab9c;font-size:.9rem}a{color:#8fe0b4}\
section{background:#111f18;border:1px solid #1f3a2b;border-radius:16px;padding:18px;margin:16px 0;box-shadow:0 0 40px #3fbf7f12}\
.tag{padding:2px 10px;border-radius:99px;background:#1d4a33;color:#9fe3bd;font-size:.85rem;font-weight:600}\
.ok,.bad{padding:10px 14px;border-radius:10px;background:#16402b;color:#c9f5dd}.bad{background:#4a1d1d;color:#f5c9c9}\
ul{list-style:none;padding:0;margin:0}li{display:flex;gap:12px;padding:10px 0;border-top:1px solid #1f3a2b}li:first-child{border-top:0}\
li>div{flex:1;min-width:0;overflow-wrap:anywhere}li img,.no{width:44px;height:66px;object-fit:cover;border-radius:6px;background:#08100c;flex:none}\
label{display:block;margin:12px 0 4px;font-weight:600}input,select,textarea{width:100%;min-height:44px;margin-top:4px;padding:10px;border-radius:10px;border:1px solid #2c5a42;background:#08100c;color:#e7f2ec;font:inherit}\
button{min-height:44px;padding:8px 16px;border:0;border-radius:10px;background:#3fbf7f;color:#04140b;font:inherit;font-weight:700;cursor:pointer}\
.find{display:flex;gap:8px;margin:10px 0}.find input{margin:0}summary{min-height:44px;padding:10px 0;color:#8fe0b4;cursor:pointer}";

#[cfg(test)]
mod tests;
