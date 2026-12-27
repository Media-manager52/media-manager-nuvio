//! Owner views over local records only. No stat calls on the mount, no searches.
use super::{
    Form,
    pages::{esc, gigabytes, select, when},
};
use crate::{
    app::App,
    catalog::{data, personal::episodes, settings},
    db::now,
    model::{Kind, Measured, Profile},
    nightly::readiness,
};
use anyhow::{Context, Result};
use chrono::{Days, NaiveDate, Utc};
use std::{collections::BTreeMap, fmt::Write};

const LIMIT: usize = 50;
const VIEWS: &[(&str, &str)] = &[
    ("filer", "Alle filer"),
    ("import", "Importerede"),
    ("klargjort", "Klargjorte"),
    ("kalender", "Kalender"),
    ("nat", "Natkørsel"),
    ("mangler", "Mangler"),
];

pub fn page(app: &App, query: &Form) -> Result<String> {
    let field = |key: &str| query.get(key).map_or("", String::as_str);
    let mode = VIEWS.iter().find(|(k, _)| *k == field("vis")).map_or("filer", |v| v.0);
    let skip = field("fra").parse::<usize>().unwrap_or_default().min(10_000_000);
    let q: String = field("q").trim().chars().take(100).collect();
    let mut html = String::from("<h1>Bibliotek</h1><p>");
    for (id, label) in VIEWS {
        if *id == mode {
            let _ = write!(html, "<strong>{label}</strong> ");
        } else {
            let _ = write!(html, r#"<a class="btn quiet" href="/admin/bibliotek?vis={id}">{label}</a> "#);
        }
    }
    let _ = write!(
        html,
        r#"</p><section><form method="get">{}<label>Titel eller id<input name="q" maxlength="100" value="{}"></label><button class="btn">Søg lokalt</button></form></section>"#,
        select("Vis", "vis", VIEWS, mode),
        esc(&q)
    );
    let more = match mode {
        "kalender" => calendar(app, &q, skip, &mut html)?,
        "nat" | "mangler" => night(app, &q, skip, mode == "mangler", &mut html)?,
        _ => files(app, mode, &q, skip, &mut html)?,
    };
    let encoded: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
    for (visible, offset, label) in [(skip > 0, skip.saturating_sub(LIMIT), "Forrige"), (more, skip + LIMIT, "Næste")] {
        if visible {
            let _ =
                write!(html, r#"<a class="btn quiet" href="/admin/bibliotek?vis={mode}&amp;q={encoded}&amp;fra={offset}">{label}</a> "#);
        }
    }
    Ok(html)
}

fn link(id: &str) -> String {
    let encoded: String = url::form_urlencoded::byte_serialize(id.as_bytes()).collect();
    format!(r#"<a href="/admin/bibliotek?vis=filer&amp;q={encoded}">{}</a>"#, esc(id))
}

fn files(app: &App, mode: &str, q: &str, skip: usize, out: &mut String) -> Result<bool> {
    // Resolve only exact part measurements. Never reuse another episode's audio.
    let rows=app.db.with(|c|{
        let mut stmt=c.prepare(
        "WITH files AS (
          SELECT id AS seq,title_id,title,name,season,episode,last_episode,size,'library|'||id AS upload,measured,0 AS at,0 AS prepared
          FROM library WHERE ?1!='klargjort'
          UNION ALL
          SELECT upload,title_id,'',name,season,episode,0,size,upload,NULL,prepared_at,1 FROM prepared WHERE ?1!='import'
        ), picked AS (
          SELECT * FROM files WHERE ?2='' OR title_id=?2 OR instr(lower(title),lower(?2)) OR instr(lower(name),lower(?2))
          ORDER BY at DESC,title_id,season,episode,prepared,seq LIMIT ?3 OFFSET ?4
        )
        SELECT f.title_id,f.title,f.name,f.season,f.episode,f.last_episode,f.size,f.at,f.prepared,coalesce(m.media,f.measured)
        FROM picked f LEFT JOIN measured m ON m.upload=f.upload AND m.part=CASE WHEN f.episode=0 AND f.season=0 THEN '' ELSE printf('S%02dE%02d',f.season,f.episode) END
        ORDER BY f.at DESC,f.title_id,f.season,f.episode,f.prepared,f.seq")?;
        stmt.query_map(rusqlite::params![mode,q,LIMIT+1,skip],|r|Ok((
            r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,u16>(3)?,r.get::<_,u16>(4)?,r.get::<_,u16>(5)?,r.get::<_,u64>(6)?,r.get::<_,i64>(7)?,r.get::<_,bool>(8)?,r.get::<_,Option<String>>(9)?
        )))?.collect::<rusqlite::Result<Vec<_>>>()
    })?;
    out.push_str("<p>Registrerede filer og afsnit. En sæsonpakke kan fylde flere linjer. Tilgængelighed på AltMount kontrolleres først ved brug.</p>");
    if rows.is_empty() {
        out.push_str("<p>Ingen filer fundet.</p>");
    }
    let more = rows.len() > LIMIT;
    let main = data::view(app, Profile::Main);
    let family = data::view(app, Profile::Teen);
    for (id, title, name, s, e, last, size, at, prepared, media) in rows.into_iter().take(LIMIT) {
        let kind = if e == 0 { Kind::Movie } else { Kind::Series };
        let display = if title.is_empty() {
            main.lookup(Profile::Main, kind, &id).or_else(|| family.lookup(Profile::Teen, kind, &id)).map_or(&name, |i| &i.name)
        } else {
            &title
        };
        let part = if e == 0 {
            String::new()
        } else if last > e {
            format!(" · S{s:02}E{e:02}–{last:02}")
        } else {
            format!(" · S{s:02}E{e:02}")
        };
        let source = if prepared { format!("Klargjort {}", when(at, now())) } else { "Importeret".into() };
        let _ = write!(out, "<section><h2>{}{part}</h2><p>{source} · {} · {}</p>", esc(display), gigabytes(size), link(&id));
        if display != &name {
            let _ = write!(out, "<p>{}</p>", esc(&name));
        }
        if let Some(m) = media.and_then(|m| serde_json::from_str::<Measured>(&m).ok()) {
            let mut audio = m.audio;
            if m.unnamed_audio || audio.is_empty() {
                audio.push("ukendt sprog".into());
            }
            let subs = if m.subtitles.is_empty() { "ingen oplyst".into() } else { m.subtitles.join(", ") };
            let _ = write!(out, "<p>Lyd · {}<br>Undertekster · {}</p>", esc(&audio.join(", ")), esc(&subs));
            if m.height > 0 && m.width > 0 {
                let _ = write!(out, "<p>{} × {} · {}</p>", m.width, m.height, esc(m.codec.as_deref().unwrap_or("ukendt format")));
            }
        } else {
            out.push_str("<p>Ingen måling for denne fil.</p>");
        }
        out.push_str("</section>");
    }
    Ok(more)
}

fn calendar(app: &App, q: &str, skip: usize, out: &mut String) -> Result<bool> {
    let today = episodes::today(Utc::now());
    let saved = episodes::saved(app);
    let mut events = BTreeMap::new();
    let search = q.to_lowercase();
    for profile in [Profile::Main, Profile::Teen] {
        let path = settings::path(app, profile);
        if !path.exists() {
            continue;
        }
        let rules = settings::load(&path)?;
        let snapshot = data::current(app, profile);
        for item in episodes::shows(&rules, &snapshot, profile, None) {
            if !item.name.to_lowercase().contains(&search) && item.id != q {
                continue;
            }
            let Some(show) = saved.get(&item.id) else { continue };
            for ep in show.last.iter().chain(&show.next) {
                if ep.air_date == NaiveDate::default() || ep.episode == 0 {
                    continue;
                }
                let date = episodes::out_on(ep.air_date, item);
                if date >= today - Days::new(7) && date <= today + Days::new(30) {
                    events.entry((date, item.name.clone(), item.id.clone(), ep.season, ep.episode)).or_insert(&ep.name);
                }
            }
        }
    }
    out.push_str(
        "<p>Seneste og næste kendte afsnit i serierækkerne fra syv dage tilbage til 30 dage frem. Datoen er et skøn for Danmark.</p>",
    );
    if events.len() <= skip {
        out.push_str("<p>Ingen kendte afsnit i perioden.</p>");
    }
    let more = events.len() > skip + LIMIT;
    for ((date, title, id, s, e), name) in events.into_iter().skip(skip).take(LIMIT) {
        let day = if date == today { "I dag".into() } else { date.format("%d.%m.%Y").to_string() };
        let _ = write!(out, "<section><h2>{day} · {}</h2><p>S{s:02}E{e:02} · {} · {}</p></section>", esc(&title), esc(name), link(&id));
    }
    Ok(more)
}

fn night(app: &App, q: &str, skip: usize, missing: bool, out: &mut String) -> Result<bool> {
    let batch = readiness::Batch::load(app)?;
    if batch.finished == 0 {
        out.push_str("<p>Ingen gemt natkørsel endnu.</p>");
        return Ok(false);
    }
    let pauses = readiness::pauses(app)?;
    let ready = batch.entries.iter().filter(|e| e.ready).count();
    let _ = write!(
        out,
        "<p>Seneste gennemgang sluttede {}. {ready} af {} var bekræftet klar. Mangler omfatter også titler, som ikke blev nået.</p>",
        when(batch.finished, now()),
        batch.entries.len()
    );
    let main = data::view(app, Profile::Main);
    let family = data::view(app, Profile::Teen);
    let search = q.to_lowercase();
    let mut n = 0;
    for entry in batch.entries {
        if missing && entry.ready {
            continue;
        }
        let t = &entry.target;
        let name = main
            .lookup(Profile::Main, t.kind, &t.id)
            .or_else(|| family.lookup(Profile::Teen, t.kind, &t.id))
            .map_or(t.id.as_str(), |i| i.name.as_str());
        if !name.to_lowercase().contains(&search) && t.id != q {
            continue;
        }
        n += 1;
        if n <= skip {
            continue;
        }
        if n > skip + LIMIT {
            return Ok(true);
        }
        let part = crate::measure::part(t);
        let source = if entry.personal { "Personlig prioritet" } else { "Katalogrække" };
        let audio = if entry.danish { " · Kræver dansk tale" } else { "" };
        let _ = write!(out, "<section><h2>{} {part}</h2><p>{source}{audio} · {}</p><p>{}</p>", esc(name), link(&t.id), esc(&entry.detail));
        if let Some(until) = pauses.get(&entry.key).filter(|_| !entry.ready) {
            let _ = write!(
                out,
                r#"<p>Pause indtil {}. Ophæv pausen for at tillade et nyt forsøg ved en kommende natkørsel. Spærrede udgaver forbliver spærret.</p><form method="post" action="/admin/bibliotek/genproev"><input type="hidden" name="key" value="{}"><input type="hidden" name="until" value="{until}"><button class="btn quiet">Ophæv pause</button></form>"#,
                when(*until, now()),
                esc(&entry.key)
            );
        }
        out.push_str("</section>");
    }
    if n <= skip {
        out.push_str("<p>Ingen matchende titler.</p>");
    }
    Ok(false)
}

pub fn retry(app: &App, form: &Form) -> Result<String> {
    let until = form.get("until").and_then(|v| v.parse().ok()).context("Pausen mangler.")?;
    readiness::retry(app, form.get("key").context("Titlen mangler.")?, until)?;
    Ok("/admin/bibliotek?vis=mangler&ok=genproev".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_part_private_fields_and_pagination() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::test(dir.path(), |_, _| {});
        app.db
            .with(|c| {
                for n in 1..=51 {
                    c.execute("INSERT INTO prepared VALUES('provider|secret',1,?1,'tt1','<Show>','{}','/private',123,1)", [n])?;
                }
                c.execute("INSERT INTO measured VALUES('provider|secret','S01E02','',123,'{\"audio\":[\"da\"]}',5)", [])?;
                Ok(())
            })
            .unwrap();
        let mut html = String::new();
        assert!(files(&app, "klargjort", "tt1", 0, &mut html).unwrap());
        assert_eq!(html.matches("Lyd · da").count(), 1);
        assert!(html.contains("&lt;Show&gt;") && !html.contains("<Show>"));
        assert!(!html.contains("secret") && !html.contains("private") && !html.contains("S01E51"));
        let mut next = String::new();
        assert!(!files(&app, "filer", "show", 50, &mut next).unwrap());
        assert!(next.contains("S01E51") && !next.contains("Lyd · da"));
        let mut empty = String::new();
        assert!(!files(&app, "import", "", 0, &mut empty).unwrap());
        assert!(empty.contains("Ingen filer"));
    }

    #[test]
    fn calendar_deduplicates_both_profiles_and_uses_danish_dates() {
        let dir = tempfile::tempdir().unwrap();
        let app = App::test(dir.path(), |_, _| {});
        for p in [Profile::Main, Profile::Teen] {
            std::fs::write(
                settings::path(&app, p),
                r#"{"libraries":[{"id":"s","type":"series","rows":[{"id":"show"},{"id":"new","episodes":"new"}]}]}"#,
            )
            .unwrap();
            std::fs::write(data::path(&app, p), r#"{"catalogs":{"show":[{"id":"tt2","name":"<Test>","type":"series","language":"en"}]}}"#)
                .unwrap();
        }
        let date = episodes::today(Utc::now()) - Days::new(1);
        app.db.set_setting("episodes", &serde_json::json!({"tt2":{"next":{"season":3,"episode":5,"air_date":date}}})).unwrap();
        let mut html = String::new();
        calendar(&app, "test", 0, &mut html).unwrap();
        assert_eq!(html.matches("I dag · &lt;Test&gt;").count(), 1, "{html}");
        assert!(html.contains("S03E05"));
    }
}
