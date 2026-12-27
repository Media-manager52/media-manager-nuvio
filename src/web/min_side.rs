//! Each person's own page, `/{token}/min-side`. The token is the key, exactly
//! as for watching, so there is no other login. It never shows other people.
mod page;

use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{Arc, Mutex},
};

use anyhow::{Context, Result};
use axum::{
    Extension, Router,
    body::Body,
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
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
    model::{Kind, Measured, Person, Profile, Target},
    people,
    playback::{
        history::{self, Watched},
        live::{self, Playing},
    },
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
    /// Never rendered in HTML. Older reports have no exact key.
    pub hidden_upload: Option<String>,
    pub reply: String,
    pub resolved: bool,
    pub revision: u64,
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
    Router::new()
        .route("/{token}/min-side", get(handle).post(handle))
        .route("/{token}/uden-unge/min-side", get(handle).post(handle))
        .layer(Extension(Arc::new(Limits::default())))
}

use page::{View, episode, page};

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
    let Some(mut viewer) = crate::server::viewer(&app, &token, uri.path().ends_with("/uden-unge/min-side"), &headers, peer) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let now = db::now();
    let mut said = None;
    if post {
        let Some(body) = super::form(body, 4096).await else {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        };
        said = Some(if limits.allow(&viewer.person.id, now) {
            let form = fields(&body);
            match form.get("action").map(String::as_str) {
                Some("settings") => save_choices(&app, &mut viewer.person, &form),
                Some("stop") if live::stop_own(&app, &viewer.person.id, form.get("id").map(String::as_str).unwrap_or_default()) => {
                    note(StatusCode::OK, "Afspilningen er stoppet.")
                }
                Some("stop") => note(StatusCode::NOT_FOUND, "Den afspilning kunne ikke findes."),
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
    let recent = history::recent(&app, &viewer.person.id, 300);
    let mine: Vec<_> = problems(&app)
        .unwrap_or_default()
        .into_iter()
        .rev()
        .filter(|p| p.person_id == viewer.person.id && target(&p.target).is_some_and(|t| people::may_open(&app, profile, &t)))
        .collect();
    let html = page(&View {
        show_code: uri.query() == Some("qr=1"),
        week: page::week(&recent, &viewer.person.id, now, |target| people::may_open(&app, profile, target)),
        playing: own_playing(live::now_playing(&app), &viewer.person.id, |target| people::may_open(&app, profile, target)),
        seen: seen(recent, now, |target| people::may_open(&app, profile, target)),
        reported: mine.iter().map(|p| ((p.id.clone(), p.release_name.clone()), p.category.clone())).collect(),
        reports: mine,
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
    let item = if add {
        if personal::watchlist(app, &person.id).len() >= LIST_MAX {
            return note(StatusCode::CONFLICT, "Listen er fuld. Fjern noget først.");
        }
        data::lookup(app, person.profile, kind, id).filter(|item| fits(app, person.profile, item))
    } else {
        // Without the titles an `uden-unge` address does not show.
        own_list(app, person).into_iter().find(|item| item.id == id)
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

fn target(id: &str) -> Option<Target> {
    Target::parse("movie", id).or_else(|| Target::parse("series", id))
}

/// What this person plays now. A title that is no longer for them loses its
/// name, but can still be stopped.
fn own_playing(mut all: Vec<Playing>, person_id: &str, fits: impl Fn(&Target) -> bool) -> Vec<Playing> {
    all.retain(|p| p.person_id == person_id);
    for playing in &mut all {
        if playing.title.is_empty() || !target(&playing.target).is_some_and(|target| fits(&target)) {
            playing.title = "Ukendt titel".into();
        }
    }
    all
}

/// Each film or episode once, with its newest playback first. Somebody moved to
/// a younger profile no longer sees what only older ones may open.
fn seen(recent: Vec<Watched>, now: i64, fits: impl Fn(&Target) -> bool) -> Vec<Watched> {
    let mut known = HashSet::new();
    recent
        .into_iter()
        .filter(|w| !w.title.is_empty() && w.last_at > now - HISTORY_DAYS * DAY)
        .filter(|w| known.insert(w.target.clone()) && target(&w.target).is_some_and(|target| fits(&target)))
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
        .find(|w| w.id == text("id") && target(&w.target).is_some_and(|target| people::may_open(app, person.profile, &target)))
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
        // Another episode of a season pack cannot disprove the report.
        let part=target(&watched.target).map(|t|crate::measure::part(&t));
        let media: Vec<String> = tx
            .prepare("SELECT media FROM measured WHERE upload=?1 AND part=?2")?
            .query_map(params![&upload,part], |r| r.get(0))?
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
        if let Some(upload) = &hide {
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
            title: format!("{} {}", watched.title, episode(&watched.target)).trim().into(),
            target: watched.target.clone(),
            category: label.into(),
            message: message.into(),
            release_name: watched.release_name.clone(),
            indexer: watched.indexer.clone(),
            hidden,
            hidden_upload: hide,
            ..Default::default()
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
    let Some(part) = target(&watched.target).filter(|t| t.id == watched.title_id) else { return Ok(None) };
    let exact = serde_json::to_string(&part).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    c.query_row(
        "SELECT upload FROM (
           SELECT 0 AS source, upload, prepared_at AS at FROM prepared WHERE name=?1 AND title_id=?2 AND season=?4 AND episode=?5
           UNION ALL
           SELECT 1, candidate->>'$.release.indexer' || '|' || (candidate->>'$.release.guid'), created_at FROM choices
             WHERE candidate->>'$.release.name'=?1 AND (target=?6 OR target=?7))
         WHERE substr(upload, 1, length(?3) + 1) = ?3 || '|' ORDER BY source, at DESC LIMIT 1",
        params![watched.release_name, watched.title_id, watched.indexer, part.season, part.episode, exact, watched.target],
        |r| r.get(0),
    )
    .optional()
}

#[cfg(test)]
mod tests;
