//! Schedule one task at a time and show the evidence behind playback quality.
use super::{Form, health::JOBS, pages::esc};
use crate::{
    app::App,
    cards::has_danish,
    catalog::data::{self, plan::Filled},
    db::now,
    model::{Measured, Profile},
};
use anyhow::{Result, ensure};
use chrono::NaiveTime;
use std::fmt::Write;

pub fn save(app: &App, name: &str, form: &Form) -> Result<()> {
    let time = form.get("time").map_or("", String::as_str);
    let value = match form.get("action").map(String::as_str) {
        Some("off") => "",
        Some("save") => {
            ensure!(time.len() == 5 && NaiveTime::parse_from_str(time, "%H:%M").is_ok(), "Vælg et tidspunkt med timer og minutter.");
            time
        }
        _ => anyhow::bail!("Vælg Gem eller Slå fra."),
    };
    crate::setup::change(app, |config| {
        let slot = match name {
            "backup" => &mut config.backup_time,
            "catalog" => &mut config.catalog_time,
            "measure" => &mut config.measure_time,
            _ => anyhow::bail!("Ukendt job."),
        };
        *slot = value.into();
        Ok(())
    })
}

pub fn details(app: &App) -> String {
    let c = &app.config;
    let mut html = String::from(
        r#"<section class="card"><h2>Daglig tidsplan</h2><p>Dansk tid. Hvis tidspunktet er passeret, kan jobbet starte straks. Klargøring bruger opslag og kan hente udgivelser. Lokale sikkerhedskopier indeholder dine nøgler og er ukrypterede.</p>"#,
    );
    for ((id, label, _), time) in JOBS.into_iter().zip([&c.backup_time, &c.catalog_time, &c.measure_time]) {
        let off = if time.is_empty() {
            "<span>Slået fra</span>"
        } else {
            r#"<button class="btn quiet" name="action" value="off" formnovalidate>Slå fra</button>"#
        };
        let _ = write!(
            html,
            r#"<form method="post" action="/admin/tidsplan/{id}"><label>{label}<input type="time" required name="time" value="{}"></label><button class="btn" name="action" value="save">Gem</button> {off}</form>"#,
            esc(time)
        );
    }
    html.push_str("</section><section class=\"card\"><h2>Afspilning de sidste 7 dage</h2>");
    match playback(app) {
        Ok(text) => html.push_str(&text),
        Err(_) => html.push_str("<p>Målingerne kunne ikke læses.</p>"),
    }
    html.push_str("</section><section class=\"card\"><h2>Kataloger</h2><p>Faste rækker fra seneste katalog. Personlige rækker og afsnit beregnes separat.</p>");
    for (profile, name) in [(Profile::Main, "Voksne"), (Profile::Kids, "Børn og unge")] {
        html.push_str(&rows(&data::view(app, profile), name));
    }
    html + "</section>"
}

fn rows(view: &data::View, name: &str) -> String {
    let mut list = String::new();
    let (mut count, mut empty) = (0, 0);
    for row in view.plan.rows.iter().filter(|r| r.filled == Filled::Nightly) {
        count += 1;
        let size = view.row(&row.id).len();
        if size == 0 {
            empty += 1;
        }
        let _ = write!(list, "<li>{} · {} · {size} titler</li>", esc(&row.shelf), esc(&row.name));
    }
    if count == 0 {
        return format!("<p>{name} · Ingen faste rækker indlæst.</p>");
    }
    format!("<details><summary>{name} · {count} rækker · {empty} tomme</summary><ul>{list}</ul></details>")
}

fn playback(app: &App) -> Result<String> {
    let since = now() - 7 * 86400;
    let (mut times, media) = app.db.with(|c| {
        let times = c
            .prepare(
                "SELECT first_byte_ms FROM history WHERE last_at>=?1 AND started_at>=?1
             AND first_byte_ms>=0 AND failure='' ORDER BY last_at DESC LIMIT 1000",
            )?
            .query_map([since], |r| r.get::<_, u64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let media = c
            .prepare("SELECT media FROM measured WHERE measured_at>=?1 ORDER BY measured_at DESC,upload,part LIMIT 1000")?
            .query_map([since], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((times, media))
    })?;
    let mut html = timings(&mut times);
    let (mut total, mut audio, mut subs) = (0, 0, 0);
    for raw in media {
        if let Ok(m) = serde_json::from_str::<Measured>(&raw) {
            total += 1;
            audio += usize::from(has_danish(&m.audio));
            subs += usize::from(has_danish(&m.subtitles));
        }
    }
    let _ = write!(
        html,
        "<p>Af {total} film- og afsnitsmålinger har {audio} dansk tale og {subs} danske undertekster. Kun målte spor tæller. Begge opgørelser viser højst de seneste 1.000 målinger.</p>"
    );
    let accuracy = crate::nightly::accuracy::Accuracy::load(app)?;
    if !accuracy.counts.is_empty() {
        html.push_str("<h3>Hvor tit passer oplysningerne om dansk tale?</h3><p>Kun udgivelser med kendt lydsprog, hvor indexeren selv har angivet dansk tale. En sæsonpakke tæller én gang.</p><ul>");
        for (name, (hits, n)) in accuracy.counts {
            let _ = write!(html, "<li>{} · {hits} af {n} bekræftet</li>", esc(&name));
        }
        html.push_str("</ul>");
    }
    let mut groups: Vec<_> = accuracy.groups.into_iter().filter(|(_, (_, n))| *n >= 5).collect();
    groups.sort_by_key(|(_, (_, n))| std::cmp::Reverse(*n));
    if !groups.is_empty() {
        html.push_str("<details><summary>Dansk tale pr. udgivergruppe</summary><p>Op til 30 grupper med mindst fem forskellige målte udgivelser med kendt lydsprog. Gruppen kommer fra udgivelsens navn.</p><ul>");
        for (name, (hits, n)) in groups.into_iter().take(30) {
            let _ = write!(html, "<li>{} · {hits} af {n} med dansk tale</li>", esc(&name));
        }
        html.push_str("</ul></details>");
    }
    Ok(html)
}

fn timings(times: &mut [u64]) -> String {
    if times.is_empty() {
        return "<p>Ingen målte starttider endnu.</p>".into();
    }
    times.sort_unstable();
    let n = times.len();
    let median = (times[(n - 1) / 2] as f64 + times[n / 2] as f64) / 2.0;
    let p95 = times[(n * 95).div_ceil(100) - 1];
    format!("<p>Tid til første byte for {n} afspilninger uden registreret fejl. Median {median:.0} ms · 95 % inden for {p95} ms.</p>")
}

pub fn sharing(app: &App) -> String {
    let now = now();
    let mut list = String::new();
    for p in crate::people::all(app).unwrap_or_default() {
        let Ok(Some(at)) = app.db.setting::<i64>(&format!("sharing:{}", p.id)) else { continue };
        if (0..7 * 86400).contains(&(now - at)) {
            let _ =
                write!(list, r#"<li><a href="/admin/personer/{}">{}</a> · {}</li>"#, esc(&p.id), esc(&p.name), super::pages::when(at, now));
        }
    }
    if list.is_empty() {
        return list;
    }
    format!(
        r#"<section class="card"><h2>Flere netværk på samme tid</h2><p>Samme personlige link blev brugt fra flere offentlige IP-adresser. Det kan skyldes et netværksskift. Ingen er blokeret. Du kan udstede en ny adresse under personen.</p><ul>{list}</ul></section>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distribution() {
        assert!(timings(&mut []).contains("Ingen"));
        assert!(timings(&mut [200, 30, 20, 10]).contains("Median 25 ms · 95 % inden for 200 ms"));
        assert!(timings(&mut (1..=100).rev().collect::<Vec<_>>()).contains("inden for 95 ms"));
    }
    #[test]
    fn schedules_are_independent_and_need_an_explicit_action() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("config.toml");
        let app = App::test(folder.path(), |c, _| {
            c.path = path.clone();
            c.catalog_time = "05:10".into();
        });
        std::fs::write(&path, toml::to_string(&*app.config).unwrap()).unwrap();
        let mut form = Form::from([("action".into(), "save".into()), ("time".into(), "03:30".into())]);
        save(&app, "backup", &form).unwrap();
        form.insert("time".into(), "25:60".into());
        assert!(save(&app, "backup", &form).is_err());
        assert_eq!(app.current().config.backup_time, "03:30");
        form.insert("action".into(), "off".into());
        save(&app, "backup", &form).unwrap();
        assert_eq!(app.current().config.backup_time, "");
        assert_eq!(app.current().config.catalog_time, "05:10");
    }
}
