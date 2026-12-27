//! The HTML. Every outside text goes through `esc`; nothing here asks anybody
//! for anything, so each page can be tested with made-up facts.
use std::fmt::{self, Display, Write};

use chrono::{DateTime, Datelike, Days, TimeZone, Utc};
use chrono_tz::{Europe::Copenhagen, Tz};

use super::health::{Check, Facts, Job, Level};
use crate::{
    model::{Person, Profile, Target},
    playback::{history::Watched, live::Playing},
    web::min_side::Problem,
};

const STYLE: &str = include_str!("../../../assets/owner.css");
/// Copy buttons. Without a clipboard (plain http) the address is selected
/// instead. A test takes a while, so its button says that it is working.
const SCRIPT: &str = "document.addEventListener('click',e=>{const b=e.target.closest('button[data-pick]');if(!b)return;\
const id=document.getElementById('pick-title').value,field=b.form.elements.ids;if(!id)return;\
const ids=new Set(field.value.split(/[,\\s]+/).filter(Boolean));if(b.dataset.pick==='add')ids.add(id);else ids.delete(id);\
field.value=[...ids].join(', ')});\
document.addEventListener('click',async e=>{const b=e.target.closest('[data-copy]');if(!b)return;\
const i=document.getElementById(b.dataset.copy);i.select();try{await navigator.clipboard.writeText(i.value);b.textContent='Kopieret'}\
catch{b.textContent=document.execCommand('copy')?'Kopieret':'Markeret: kopiér selv'}});\
document.addEventListener('submit',e=>{const t=e.target.dataset.busy,b=e.target.querySelector('button');if(!t)return;\
if(b.dataset.on)return e.preventDefault();b.dataset.on=1;b.textContent=t});\
addEventListener('pageshow',e=>{if(e.persisted)location.reload()})";
const TABS: [(&str, &str); 6] = [
    ("", "Oversigt"),
    ("bibliotek", "Bibliotek"),
    ("personer", "Personer"),
    ("historik", "Historik"),
    ("forbindelser", "Forbindelser"),
    ("drift", "Drift"),
];

pub struct Esc<'a>(&'a str);

/// The one way outside text gets into a page, also inside `"…"`.
pub fn esc(text: &str) -> Esc<'_> {
    Esc(text)
}

impl Display for Esc<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.chars().try_for_each(|c| match c {
            '&' => f.write_str("&amp;"),
            '<' => f.write_str("&lt;"),
            '>' => f.write_str("&gt;"),
            '"' => f.write_str("&quot;"),
            '\'' => f.write_str("&#39;"),
            c => f.write_char(c),
        })
    }
}

// ---- time and size in Danish ----

pub fn danish(at: i64) -> DateTime<Tz> {
    Utc.timestamp_opt(at, 0).single().unwrap_or_default().with_timezone(&Copenhagen)
}

pub fn clock(at: i64) -> String {
    danish(at).format("%H.%M").to_string()
}

fn day(at: i64, now: i64) -> String {
    const MONTHS: [&str; 12] =
        ["januar", "februar", "marts", "april", "maj", "juni", "juli", "august", "september", "oktober", "november", "december"];
    let (day, today) = (danish(at).date_naive(), danish(now).date_naive());
    match day {
        d if d == today => "i dag".into(),
        d if d + Days::new(1) == today => "i går".into(),
        d if d == today + Days::new(1) => "i morgen".into(),
        d => {
            let year = if d.year() == today.year() { String::new() } else { format!(" {}", d.year()) };
            format!("{}. {}{year}", d.day(), MONTHS[d.month0() as usize])
        }
    }
}

pub fn when(at: i64, now: i64) -> String {
    format!("{} kl. {}", day(at, now), clock(at))
}

pub fn gigabytes(bytes: u64) -> String {
    match bytes as f64 / 1e9 {
        gb if gb >= 10.0 => format!("{gb:.0} GB"),
        gb if gb >= 1.0 => format!("{gb:.1} GB").replace('.', ","),
        gb => format!("{:.0} MB", gb * 1000.0),
    }
}

// ---- pieces ----

pub fn frame(nonce: &str, tab: &str, title: &str, content: &str) -> String {
    // The door and error pages have no menu.
    let menu = if TABS.iter().any(|(path, name)| *path == tab && (!tab.is_empty() || *name == title)) {
        let links = TABS.iter().fold(String::new(), |all, (path, name)| {
            let here = if *path == tab { " aria-current=\"page\"" } else { "" };
            all + &format!("<a href=\"/admin{}{path}\"{here}>{name}</a>", if path.is_empty() { "" } else { "/" })
        });
        format!("<nav aria-label=\"Menu\">{links}</nav>")
    } else {
        String::new()
    };
    format!(
        "<!doctype html><html lang=\"da\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <meta name=\"robots\" content=\"noindex\"><meta name=\"theme-color\" content=\"#0b1410\"><title>{} · Media Manager</title>\
         <style nonce=\"{nonce}\">{STYLE}</style></head><body>{menu}<main>{content}</main><script nonce=\"{nonce}\">{SCRIPT}</script></body></html>",
        esc(title)
    )
}

/// The line on top: what was done, or why it was not.
pub fn notice(text: Result<&str, &str>) -> String {
    match text {
        Ok("") => String::new(),
        Ok(text) => format!("<p class=\"said\" role=\"status\">{}</p>", esc(text)),
        Err(text) => format!("<p class=\"said bad\" role=\"alert\">{}</p>", esc(text)),
    }
}

/// The address carries only a code, so a link cannot put words on the page.
pub fn done(code: &str) -> &'static str {
    match code {
        "genproev" => "Pausen er ophævet. Titlen kan prøves igen, næste gang den er med i natkørslen.",
        "gemt" => "Gemt.",
        "oprettet" => "Personen er oprettet. Kopiér adressen herunder, og sæt den ind i Nuvio.",
        "adresse" => "Der er lavet en ny adresse. Den gamle virker ikke længere. Sæt den nye ind på personens enheder.",
        "fjernet" => "Personen er fjernet, og adressen virker ikke længere.",
        "stoppet" => "Afspilningen er stoppet.",
        "slut" => "Den afspilning var allerede slut.",
        "vist" => "Udgaven er ikke længere skjult for den titel.",
        "svar" => "Sagen er opdateret på Min side.",
        "meldt" => "Meldingen er fjernet.",
        "usenet" => "Gemt. Serveren svarer, og dit login virker.",
        "usenet-uproevet" => "Gemt. Den gemte adgangskode er ikke prøvet igen.",
        "usenet-fjernet" => "Serveren er fjernet.",
        "indexer" => "Gemt. Indexeren svarer, og nøglen virker.",
        "indexer-slukket" => "Gemt. Indexeren er slået fra og bliver ikke spurgt.",
        "indexer-fjernet" => "Indexeren er fjernet.",
        "oldboys" => "Gemt. OldBoys svarer, og dit token virker. PID bliver først prøvet, når noget hentes.",
        "tmdb" => "Gemt. TMDB svarer, og nøglen virker. Rækkerne i Nuvio bliver bygget i baggrunden.",
        "noegle" => "Gemt. Nøglen virker.",
        "noegle-fjernet" => "Nøglen er fjernet.",
        "job" => "Sat i kø. Jobbet starter, når der ikke kører et andet.",
        _ => "",
    }
}

fn section(title: &str, content: &str) -> String {
    format!("<section><h2>{title}</h2>{content}</section>")
}

/// Opens on the first press and does it on the second.
pub fn ask(button: &str, question: &str, yes: &str, action: &str, fields: &str) -> String {
    format!(
        "<details class=\"ask\"><summary class=\"btn quiet\">{button}</summary><form method=\"post\" action=\"{}\"><p>{}</p>{fields}\
         <button class=\"btn danger\">{yes}</button></form></details>",
        esc(action),
        esc(question)
    )
}

pub fn select(label: &str, name: &str, options: &[(&str, &str)], chosen: &str) -> String {
    let options = options.iter().fold(String::new(), |all, (value, text)| {
        all + &format!("<option value=\"{value}\"{}>{text}</option>", if *value == chosen { " selected" } else { "" })
    });
    format!("<label>{label}<select name=\"{name}\">{options}</select></label>")
}

fn copy(id: &str, label: &str, address: &str) -> String {
    format!(
        "<label for=\"{id}\">{label}</label><div class=\"copy\"><input id=\"{id}\" readonly value=\"{}\"><button type=\"button\" class=\"btn\" \
         data-copy=\"{id}\">Kopiér</button></div>",
        esc(address)
    )
}

pub fn row(check: &Check, more: &str) -> String {
    let (class, word) = match check.level {
        Level::Good => ("good", "I orden"),
        Level::Note => ("note", "Bemærk"),
        Level::Bad => ("bad", "Fejl"),
    };
    format!(
        "<li><i class=\"dot {class}\" role=\"img\" aria-label=\"{word}\"></i><div><strong>{}</strong><p>{}</p>{more}</div></li>",
        check.label,
        esc(&check.text)
    )
}

fn details(job: &Job) -> String {
    if job.details.is_empty() {
        return String::new();
    }
    let lines = job.details.iter().take(50).fold(String::new(), |all, line| all + &format!("<li>{}</li>", esc(line)));
    format!("<details><summary>Teknisk besked</summary><ul class=\"tech\">{lines}</ul></details>")
}

fn profile_name(profile: Profile) -> &'static str {
    match profile {
        Profile::Main => "Voksen",
        Profile::Teen => "Unge",
        Profile::Kids => "Børn",
    }
}

fn guest(person: &Person, now: i64) -> Option<String> {
    person.expires_at.map(|end| match end > now {
        true => format!("Gæst til {}", when(end, now)),
        false => format!("Adgangen sluttede {}", when(end, now)),
    })
}

// ---- pages ----

pub fn login(error: &str) -> String {
    let error = if error.is_empty() { String::new() } else { notice(Err(error)) };
    format!(
        "<h1>Media Manager</h1>{error}<form class=\"card\" method=\"post\" action=\"/admin/login\">\
         <label>Adgangskode<input type=\"password\" name=\"password\" autocomplete=\"current-password\" required autofocus></label>\
         <button class=\"btn\">Log ind</button><p>Koden står som <code>admin_password</code> i indstillingsfilen på serveren.</p></form>"
    )
}

pub fn overview(facts: &Facts, playing: &[Playing], reports: Result<usize, String>, now: i64) -> String {
    let all = || facts.checks.iter().chain(facts.jobs.iter().map(|j| &j.check));
    let count = |level| all().filter(|c| c.level == level).count();
    let bad = count(Level::Bad) + usize::from(reports.is_err());
    let notes = count(Level::Note) + usize::from(matches!(reports, Ok(1..)));
    let (class, headline) = match (bad, notes) {
        (0, 0) => ("good", "Alt fungerer normalt".to_string()),
        (0, 1) => ("note", "Ingen fejl, men én ting er værd at vide".into()),
        (0, n) => ("note", format!("Ingen fejl, men {n} ting er værd at vide")),
        (1, _) => ("bad", "Én ting skal du se på".into()),
        (n, _) => ("bad", format!("{n} ting skal du se på")),
    };
    let mut out = format!("<h1>Oversigt</h1><p class=\"state {class}\">{headline}</p>");
    if count(Level::Bad) > 0 {
        let rows: String = all().filter(|c| c.level == Level::Bad).map(|c| row(c, "")).collect();
        out += &format!("<section><ul class=\"rows\">{rows}</ul></section>");
    }
    out += &match reports {
        Ok(0) => String::new(),
        Ok(n) => {
            let text = if n == 1 { "Der er meldt et nyt problem".into() } else { format!("Der er meldt {n} nye problemer") };
            format!("<p class=\"said\"><a href=\"/admin/historik\">{text}</a></p>")
        }
        Err(text) => notice(Err(&format!("Meldte problemer kan ikke læses. {text}"))),
    };
    let mut watching = String::new();
    for p in playing {
        let facts = [
            p.quality.clone(),
            format!("{} %", p.position_percent),
            format!("startet {}", when(p.started_at, now)),
            // Players fill a buffer and then rest, so silence is not the end.
            if now - p.last_at > 90 { "henter ikke lige nu".into() } else { format!("{} Mbit/s", p.bits_per_second / 1_000_000) },
        ];
        let facts = facts.iter().filter(|f| !f.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" · ");
        let key = format!("<input type=\"hidden\" name=\"key\" value=\"{}\">", esc(&p.key));
        let _ = write!(
            watching,
            "<li><div><strong>{}</strong> ser {}<p>{}</p><progress max=\"100\" value=\"{}\"></progress><details><summary>Mere</summary>\
             <p class=\"tech\">{}<br>{} · {}</p></details>{}</div></li>",
            esc(&p.person),
            esc(&p.title),
            esc(&facts),
            p.position_percent.min(100),
            esc(&p.release_name),
            esc(&p.indexer),
            esc(&p.address),
            ask("Stop", &format!("Stop “{}” for {}?", p.title, p.person), "Ja, stop", "/admin/stop", &key)
        );
    }
    let watching =
        if playing.is_empty() { "<p>Ingen ser noget lige nu.</p>".into() } else { format!("<ul class=\"rows\">{watching}</ul>") };
    out += &section("Ser lige nu", &format!("{watching}<p class=\"small\">Vist kl. {}. <a href=\"/admin\">Opdatér</a></p>", clock(now)));
    let jobs: String = facts.jobs.iter().map(|j| row(&j.check, "")).collect();
    out += &section("Nattens arbejde", &format!("<ul class=\"rows\">{jobs}</ul>"));
    let checks: String = facts.checks.iter().map(|c| row(c, "")).collect();
    out + &section("Systemet", &format!("<ul class=\"rows\">{checks}</ul>")) + log_out()
}

pub fn log_out() -> &'static str {
    if crate::setup::enabled() {
        "<p>Du er logget ind via Cosmos. Log ud i Cosmos.</p>"
    } else {
        r#"<form method="post" action="/admin/logout"><button class="btn quiet">Log ud</button></form>"#
    }
}

pub fn people(all: &[Person], now: i64) -> String {
    let rows = all.iter().fold(String::new(), |rows, p| {
        let guest = guest(p, now).map_or(String::new(), |text| format!("<p>{}</p>", esc(&text)));
        rows + &format!(
            "<li><a class=\"who\" href=\"/admin/personer/{}\"><div><strong>{}</strong>{guest}</div><span class=\"tag\">{}</span></a></li>",
            esc(&p.id),
            esc(&p.name),
            profile_name(p.profile)
        )
    });
    let rows = if all.is_empty() { "<p>Der er ingen personer endnu.</p>".into() } else { format!("<ul class=\"rows\">{rows}</ul>") };
    let form = format!(
        "<form method=\"post\" action=\"/admin/personer\"><label>Navn<input name=\"name\" maxlength=\"40\" required autocomplete=\"off\" \
         placeholder=\"Fx Mor eller Liv\"></label>{}{}<button class=\"btn\">Tilføj person</button></form>",
        select("Profil", "profile", &[("main", "Voksen"), ("teen", "Unge (Børn og ungeafsnittet)"), ("kids", "Børn")], "main"),
        select("Adgang", "guest", &[("", "Altid"), ("48", "Gæst i 48 timer"), ("168", "Gæst i 7 dage"), ("720", "Gæst i 30 dage")], "")
    );
    format!(
        "<h1>Personer</h1><p>Hver person har sin egen adresse. Tryk på et navn for at se den eller ændre noget.</p><section>{rows}</section>"
    ) + &section("Tilføj person", &form)
}

pub fn person(p: &Person, public_url: &str, now: i64) -> String {
    let base = format!("{public_url}/{}", p.token);
    let manifest = format!("{base}/manifest.json");
    let app = manifest.split_once("://").map_or("", |(_, rest)| rest);
    let guest = guest(p, now).map_or(String::new(), |text| format!("<p>{}</p>", esc(&text)));
    let mut out = format!(
        "<p><a href=\"/admin/personer\">‹ Alle personer</a></p><h1>{} <span class=\"tag\">{}</span></h1>{guest}",
        esc(&p.name),
        profile_name(p.profile)
    );
    let install = format!(
        "<p>I Nuvio: Indstillinger → Tilføjelser → indsæt adressen. Adressen virker som en adgangskode: del den kun med {}.</p>{}\
         <details><summary>Flere links</summary>{}{}<p><a class=\"btn quiet\" href=\"stremio://{}\">Åbn i Stremio</a></p></details>",
        esc(&p.name),
        copy("install", "Adresse til Nuvio og Stremio", &manifest),
        copy("own", "Min side (personens egen side)", &format!("{base}/min-side")),
        copy("sets", "Samlinger til Nuvio", &format!("{base}/collections.json")),
        esc(app)
    );
    out += &section("Installér", &(install + &crate::web::install_code(&manifest)));

    let action = format!("/admin/personer/{}", p.id);
    // An address belongs to the adults' or the children's catalog for good.
    let profile = match p.profile {
        Profile::Main => "<p>Profilen er Voksen. Et barn skal oprettes som en ny person.</p>".into(),
        Profile::Teen => select("Profil", "profile", &[("teen", "Unge (Børn og ungeafsnittet)"), ("kids", "Børn")], "teen"),
        Profile::Kids => select("Profil", "profile", &[("teen", "Unge (Børn og ungeafsnittet)"), ("kids", "Børn")], "kids"),
    };
    let dolby = p.dolby_vision.map_or("", |yes| if yes { "ja" } else { "nej" });
    let limits = [("0", "Ingen grænse"), ("1", "1"), ("2", "2"), ("3", "3"), ("4", "4"), ("5", "5")];
    let form = format!(
        "<form method=\"post\" action=\"{}\"><label>Navn<input name=\"name\" maxlength=\"40\" required value=\"{}\"></label>{profile}{}{}{}\
         <label>Gæst til og med<input type=\"date\" name=\"expires\" value=\"{}\"></label><p class=\"small\">Tom dato: adgangen udløber ikke.</p>\
         <button class=\"btn\">Gem</button></form>",
        esc(&action),
        esc(&p.name),
        select("Kan personens tv vise Dolby Vision?", "dolby_vision", &[("ja", "Ja"), ("nej", "Nej"), ("", "Ved ikke")], dolby),
        select(
            "Sprog",
            "language",
            &[("danish_audio", "Dansk tale"), ("danish_subtitles", "Dansk tekst"), ("", "Ingen krav")],
            &p.language
        ),
        select("Hvor meget må ses på samme tid?", "max_streams", &limits, &p.max_streams.to_string()),
        p.expires_at.map_or(String::new(), |end| danish(end).date_naive().to_string())
    );
    out += &section("Indstillinger", &form);
    let new = format!(
        "Den nuværende adresse holder op med at virke med det samme. {} beholder sine indstillinger og sin historik, men den nye adresse skal \
         sættes ind på personens enheder. Brug det, hvis adressen er blevet delt.",
        p.name
    );
    let gone = format!("{}s adresse holder op med at virke med det samme i Nuvio og Stremio. Det kan ikke fortrydes.", p.name);
    out + &section(
        "Adgang",
        &format!(
            "<p><a class=\"btn quiet\" href=\"/admin/historik?person={}\">Se historik</a></p>{}{}",
            esc(&p.id),
            ask("Lav ny adresse", &new, "Ja, lav ny adresse", &format!("{action}/ny-adresse"), ""),
            ask("Fjern person", &gone, "Ja, fjern", &format!("{action}/fjern"), "")
        ),
    )
}

pub fn history(watched: &[Watched], everybody: &[Person], person: &str, reports: &str, limit: u32, now: i64) -> String {
    let mut out = String::from("<h1>Historik</h1><div class=\"chips\">");
    let mut chip = |id: &str, name: &str| {
        let here = if id == person { " aria-current=\"true\"" } else { "" };
        let _ = write!(out, "<a href=\"/admin/historik?person={}\"{here}>{}</a>", esc(id), esc(name));
    };
    chip("", "Alle");
    everybody.iter().for_each(|p| chip(&p.id, &p.name));
    out += "</div>";
    out += reports;
    if watched.is_empty() {
        return out + "<section><p>Der er ikke set noget endnu.</p></section>";
    }
    let mut current = String::new();
    for w in watched {
        let day = day(w.last_at, now);
        if day != current {
            let end = if current.is_empty() { "" } else { "</ul></section>" };
            let _ = write!(out, "{end}<section><h2>{day}</h2><ul class=\"rows\">");
            current = day;
        }
        let episode = Target::parse("series", &w.target).map(|t| format!("Sæson {}, afsnit {}", t.season, t.episode));
        let seen = if w.percent >= 90 { "set færdig".into() } else { format!("{} % set", w.percent) };
        let facts = [episode.unwrap_or_default(), format!("kl. {}", clock(w.last_at)), seen, w.quality.clone()];
        let facts = facts.iter().filter(|f| !f.is_empty()).map(String::as_str).collect::<Vec<_>>().join(" · ");
        let _ = write!(
            out,
            "<li><div><strong>{}</strong> · {}<p>{}</p><progress max=\"100\" value=\"{}\"></progress><details><summary>Mere</summary>\
             <p class=\"tech\">{}<br>{}</p></details></div></li>",
            esc(&w.title),
            esc(&w.person),
            esc(&facts),
            w.percent.min(100),
            esc(&w.release_name),
            esc(&w.indexer)
        );
    }
    out += "</ul></section>";
    if watched.len() >= limit as usize && limit < 1000 {
        let _ =
            write!(out, "<a class=\"btn quiet\" href=\"/admin/historik?person={}&amp;antal={}\">Vis flere</a>", esc(person), limit + 150);
    }
    out
}

/// Each report with the time its upload is hidden until, if it still is.
pub fn problems(all: &[(&Problem, Option<i64>)], open: bool, now: i64) -> String {
    if all.is_empty() {
        return String::new();
    }
    let rows = all.iter().fold(String::new(), |rows, (p, hidden)| {
        let which =
            format!("<input type=\"hidden\" name=\"id\" value=\"{}\"><input type=\"hidden\" name=\"release\" value=\"{}\">", esc(&p.id), esc(&p.release_name));
        let message = if p.message.is_empty() { String::new() } else { format!("<p>“{}”</p>", esc(&p.message)) };
        let reply=super::problems::reply_form(p,&which);
        let (state, again, stays) = match hidden {
            Some(until) => (
                format!("Udgaven er skjult for denne titel til {}.", day(*until, now)),
                format!("<form method=\"post\" action=\"/admin/problem/vis\">{which}<button class=\"btn quiet\">Vis udgaven igen</button></form>"),
                " Udgaven bliver ved med at være skjult.",
            ),
            None => ("Udgaven er ikke skjult.".into(), String::new(), ""),
        };
        rows + &format!(
            "<li><div><strong>{}</strong> · {}<p>{} · {}</p>{message}<p class=\"small\">{state}</p><details><summary>Mere</summary>\
             <p class=\"tech\">{}<br>{}</p></details>{reply}{again}{}</div></li>",
            esc(&p.title),
            esc(&p.person),
            esc(&p.category),
            when(p.at, now),
            esc(&p.release_name),
            esc(&p.indexer),
            ask("Fjern", &format!("Fjern meldingen fra listen?{stays}"), "Ja, fjern", "/admin/problem/fjern", &which)
        )
    });
    let open = if open { " open" } else { "" };
    format!("<details class=\"card\"{open}><summary>Meldte problemer ({})</summary><ul class=\"rows\">{rows}</ul></details>", all.len())
}

pub fn operation(facts: &Facts, now: i64) -> String {
    let checks: String = facts.checks.iter().map(|c| row(c, "")).collect();
    let jobs = facts.jobs.iter().fold(String::new(), |all, job| {
        let button = match (job.running, job.asked) {
            (true, _) => String::new(),
            (_, true) => "<p>Venter på at starte.</p>".into(),
            _ => format!("<form method=\"post\" action=\"/admin/job/{}\"><button class=\"btn quiet\">Kør nu</button></form>", job.name),
        };
        all + &row(&job.check, &format!("<p class=\"small\">{}</p>{}{button}", job.what, details(job)))
    });
    let backups = facts.backups.iter().fold(String::new(), |all, (name, size, at)| {
        all + &format!("<li><div><strong>{}</strong><p>{} · {}</p></div></li>", when(*at, now), esc(name), gigabytes(*size))
    });
    let backups = if backups.is_empty() { "<p>Der er ingen endnu.</p>".into() } else { format!("<ul class=\"rows\">{backups}</ul>") };
    format!(
        "<h1>Drift</h1><a class=\"btn quiet\" href=\"/admin/forside/voksne\">Redigér forsiden i Nuvio</a> <a class=\"btn quiet\" href=\"/admin/katalog/voksne\">Katalogstudie</a> <a class=\"btn quiet\" href=\"/admin/klargoering/voksne\">Natlig klargøring</a> <a class=\"btn quiet\" href=\"/admin/indexere\">Udbytte af indexere</a> <a class=\"btn quiet\" href=\"/admin/driftslog\">Driftslog</a>{}",
        section("Systemet", &format!("<ul class=\"rows\">{checks}</ul>"))
    ) + &section("Job", &format!("<ul class=\"rows\">{jobs}</ul>"))
        + &section(
            "Sikkerhedskopier",
            &format!("{backups}<p class=\"small\">De ligger på denne server. Gem også en kopi et andet sted.</p>"),
        )
}
