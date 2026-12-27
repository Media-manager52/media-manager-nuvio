//! How the page looks: plain HTML, no scripts, everything escaped.
use std::{collections::HashMap, fmt::Write};

use chrono::{Datelike, TimeZone, Timelike};

use super::*;
use crate::model::Viewer;

pub fn episode(id: &str) -> String {
    match target(id) {
        Some(Target { kind: Kind::Series, season, episode, .. }) => format!("sæson {season}, afsnit {episode}"),
        _ => String::new(),
    }
}

pub fn danish_day(at: i64, now: i64) -> String {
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

pub struct View {
    pub week: String,
    pub show_code: bool,
    pub viewer: Viewer,
    pub playing: Vec<Playing>,
    pub seen: Vec<Watched>,
    /// Playback id and release to what was wrong.
    pub reports: Vec<Problem>,
    pub reported: HashMap<(String, String), String>,
    pub list: Vec<Item>,
    pub query: String,
    pub results: Vec<Item>,
    pub said: Option<Note>,
    pub now: i64,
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
        percent if watched.duration_seconds.is_finite() && watched.duration_seconds >= 60.0 => {
            let total = watched.duration_seconds as u64 / 60;
            let position = total.saturating_mul(percent.into()) / 100;
            format!("{percent} % set · ca. {position} af {total} min")
        }
        percent => format!("{percent} % set"),
    };
    let detail = [episode(&watched.target), progress, danish_day(watched.last_at, view.now)];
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

fn playing_row(playing: &Playing) -> String {
    let since = chrono_tz::Europe::Copenhagen.timestamp_opt(playing.started_at, 0).single();
    let since = since.map(|at| format!("I gang siden kl. {:02}:{:02}", at.hour(), at.minute())).unwrap_or_default();
    format!(
        r#"<li><div><b>{}</b><p class="dim">{since}</p></div><details><summary>Stop</summary><form method="post"><input type="hidden" name="action" value="stop"><input type="hidden" name="id" value="{}"><button>Ja, stop</button></form></details></li>"#,
        esc(&playing.title),
        esc(&playing.key)
    )
}

pub fn page(view: &View) -> String {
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

    let mut reports = String::new();
    if !view.reports.is_empty() {
        reports.push_str("<section><h2>Dine fejlmeldinger</h2>");
        for p in &view.reports {
            let state = if p.resolved { "Løst" } else { "Åben" };
            let _ = write!(
                reports,
                "<details><summary>{state} · {} · {}</summary><p>{} · {}</p>",
                esc(&p.title),
                esc(&p.category),
                danish_day(p.at, view.now),
                esc(&p.message)
            );
            if !p.reply.is_empty() {
                let _ = write!(reports, "<p><b>Svar fra ejeren</b></p><p>{}</p>", esc(&p.reply));
            }
            reports.push_str("</details>");
        }
        reports.push_str("</section>");
    }
    let week = &view.week;
    let playing: String = view.playing.iter().map(playing_row).collect();
    let playing = if playing.is_empty() { playing } else { format!("<section><h2>Du ser lige nu</h2><ul>{playing}</ul></section>") };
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
    let code = if view.show_code {
        crate::web::install_code(&format!("{}/manifest.json", view.viewer.base_url)).replacen("<details>", "<details open>", 1)
    } else {
        r#"<a href="?qr=1#install">Vis personlig QR-kode</a>"#.to_string()
    };
    let app_link = base.trim_start_matches("https://").trim_start_matches("http://");
    let query = esc(&view.query);
    format!(
        r#"<!doctype html><html lang="da"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>{name} · Min side</title><style>{STYLE}</style><main>
<span class="tag">{profile}</span><h1>Hej {name}</h1><p>Det her er din egen side. Adressen er personlig, så del den ikke med andre.</p>{top}
{playing}{resume}{reports}{week}
<section><h2>Min liste</h2><p>Gem film og serier, du vil se. De står i Nuvio under "Min liste".</p>
<form method="get" class="find"><input name="q" value="{query}" placeholder="Søg efter en titel" aria-label="Søg efter en titel" maxlength="100"><button>Søg</button></form>{results}{list}</section>
<section><h2>Det har du set</h2>{watched}</section>
<section><h2>Dit tv og dit sprog</h2><p>Så vælger vi de filer, der spiller bedst hos dig. Det gælder alle enheder, der bruger din adresse.</p>
<form method="post"><input type="hidden" name="action" value="settings">{choices}<button>Gem</button></form>{limit}</section>
<section id="install"><h2>Brug en ny enhed</h2>{code}<label>Din addon-adresse til Nuvio eller Stremio<input readonly value="{base}/manifest.json"></label>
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
svg{max-width:280px}ul{list-style:none;padding:0;margin:0}li{display:flex;gap:12px;padding:10px 0;border-top:1px solid #1f3a2b}li:first-child{border-top:0}\
li>div{flex:1;min-width:0;overflow-wrap:anywhere}li img,.no{width:44px;height:66px;object-fit:cover;border-radius:6px;background:#08100c;flex:none}\
label{display:block;margin:12px 0 4px;font-weight:600}input,select,textarea{width:100%;min-height:44px;margin-top:4px;padding:10px;border-radius:10px;border:1px solid #2c5a42;background:#08100c;color:#e7f2ec;font:inherit}\
button{min-height:44px;padding:8px 16px;border:0;border-radius:10px;background:#3fbf7f;color:#04140b;font:inherit;font-weight:700;cursor:pointer}\
.find{display:flex;gap:8px;margin:10px 0}.find input{margin:0}summary{min-height:44px;padding:10px 0;color:#8fe0b4;cursor:pointer}";

/// Count sessions before the history list collapses repeats. Position includes
/// seeks and buffering, so duration is an estimate, never a viewing log.
pub fn week(recent: &[Watched], person: &str, now: i64, fits: impl Fn(&Target) -> bool) -> String {
    let zone = chrono_tz::Europe::Copenhagen;
    let Some(today) = zone.timestamp_opt(now, 0).single() else { return String::new() };
    let monday = today.date_naive() - chrono::Days::new(today.weekday().num_days_from_monday().into());
    let start = monday.and_hms_opt(0, 0, 0).unwrap().and_local_timezone(zone).single().unwrap().timestamp();
    let mut titles = HashMap::new();
    let mut seconds = 0.0;
    let mut plays = 0;
    for w in recent {
        if w.person_id != person
            || !(start..=now).contains(&w.started_at)
            || !w.failure.is_empty()
            || w.title.trim().is_empty()
            || !target(&w.target).is_some_and(|t| fits(&t))
        {
            continue;
        }
        let entry = titles.entry(&w.title_id).or_insert((w.title.trim(), 0));
        entry.1 += 1;
        plays += 1;
        if w.duration_seconds.is_finite() && w.duration_seconds > 0.0 {
            seconds += w.duration_seconds * f64::from(w.percent.min(100)) / 100.0;
        }
    }
    if plays == 0 {
        return String::new();
    }
    let mut top: Vec<_> = titles.into_values().collect();
    top.sort_by_key(|(name, n)| (std::cmp::Reverse(*n), name.to_lowercase(), *name));
    let mut html = format!("<section><h2>Din uge</h2><p>{plays} {} siden mandag", if plays == 1 { "afspilning" } else { "afspilninger" });
    let minutes = (seconds / 60.0).round() as u64;
    if minutes > 0 {
        let _ = write!(html, " · ca. {} t {} min med kendt spilletid", minutes / 60, minutes % 60);
    }
    html.push_str(".</p><ul>");
    for (name, n) in top.into_iter().take(3) {
        let _ = write!(html, "<li>{} · {n} {}</li>", esc(name), if n == 1 { "gang" } else { "gange" });
    }
    html.push_str("</ul></section>");
    html
}
