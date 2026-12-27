//! Local indexer contribution. Historical totals are never fed back into
//! pacing or selection. No people, URLs, release names or upload keys in HTML.
use super::{health, pages::esc};
use crate::{app::App, cards::has_danish, db::now, model::Measured};
use anyhow::Result;
use std::{collections::BTreeMap, fmt::Write};

const DAY: i64 = 86400;

#[derive(Default, Debug)]
struct Summary {
    searches: u64,
    grabs: u64,
    watched: u64,
    finished: u64,
    measured: u64,
    danish: u64,
    subtitles: u64,
    blocked: u64,
    dead: u64,
}

fn totals(app: &App, at: i64, days: i64) -> Result<BTreeMap<String, Summary>> {
    let first = at / DAY - days + 1;
    let since = first * DAY;
    let mut totals: BTreeMap<String, Summary> = BTreeMap::new();
    app.db.with(|c| {
        let mut daily = c.prepare(
            "SELECT indexer, sum(CASE WHEN kind='search' THEN requests ELSE 0 END),
        sum(CASE WHEN kind='grab' THEN requests ELSE 0 END) FROM indexer_daily WHERE day BETWEEN ?1 AND ?2 GROUP BY indexer",
        )?;
        let mut rows = daily.query([first, at / DAY])?;
        while let Some(row) = rows.next()? {
            let value = totals.entry(row.get(0)?).or_default();
            value.searches = row.get(1)?;
            value.grabs = row.get(2)?;
        }
        let mut history = c.prepare(
            "SELECT indexer,count(*),sum(size>0 AND position>=size*0.9)
            FROM history WHERE last_at BETWEEN ?1 AND ?2 AND failure='' AND sent>0 GROUP BY indexer",
        )?;
        let mut rows = history.query([since, at])?;
        while let Some(row) = rows.next()? {
            let value = totals.entry(row.get(0)?).or_default();
            value.watched = row.get(1)?;
            value.finished = row.get(2)?;
        }
        let mut bans = c.prepare(
            "SELECT substr(upload,1,instr(upload,'|')-1),
          count(DISTINCT CASE WHEN reason='dead' THEN upload END),
          count(DISTINCT CASE WHEN reason='failed' THEN upload END)
          FROM avoid WHERE until>?1 AND instr(upload,'|')>1 AND reason IN ('dead','failed') GROUP BY 1",
        )?;
        let mut rows = bans.query([at])?;
        while let Some(row) = rows.next()? {
            let value = totals.entry(row.get(0)?).or_default();
            value.dead = row.get(1)?;
            value.blocked = row.get(2)?;
        }
        Ok(())
    })?;
    // Process a bounded batch outside the connection lock. The newest known
    // part represents each upload, even for large season packs.
    let samples = app.db.with(|c| {
        c.prepare(
            "SELECT upload,media FROM measured WHERE measured_at BETWEEN ?1 AND ?2 AND instr(upload,'|')>1
         AND upload NOT LIKE 'library|%' ORDER BY measured_at DESC,upload,part LIMIT 10000",
        )?
        .query_map([since, at], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()
    })?;
    let mut seen = std::collections::HashSet::new();
    for (upload, text) in &samples {
        let Some((name, key)) = upload.split_once('|') else { continue };
        if key.is_empty() || seen.contains(upload) {
            continue;
        }
        let Ok(m) = serde_json::from_str::<Measured>(text) else { continue };
        seen.insert(upload);
        let value = totals.entry(name.into()).or_default();
        value.measured += 1;
        value.danish += u64::from(has_danish(&m.audio));
        value.subtitles += u64::from(has_danish(&m.subtitles));
    }
    Ok(totals)
}

pub fn page(app: &App, period: Option<&String>) -> Result<String> {
    let days = if period.is_some_and(|p| p == "7") { 7 } else { 30 };
    let mut html = format!(
        r#"<h1>Hvad bidrager indexerne med?</h1>
    <a class="btn quiet" href="/admin/indexere?dage=7">7 dage</a>
    <a class="btn quiet" href="/admin/indexere?dage=30">30 dage</a>
    <p>Seneste {days} kalenderdage inklusive i dag (UTC). Optælling af opslag og hentninger starter ved opdateringen. Hentninger tæller forsøg. Afspilninger tæller forløb med leverede data. Spoling kan få en titel til at nå 90 %.</p>
    <p>Højst 10.000 afsnits- og filmmålinger. Seneste måling pr. udgivelse tæller. Kvoter og fejlspærringer viser situationen lige nu.</p>"#
    );
    let list = health::indexers(app);
    if list.is_empty() {
        return Ok(html + "<p>Ingen indexere sat op endnu.</p>");
    }
    let mut all = totals(app, now(), days)?;
    for item in &list {
        let name = esc(&item.name);
        if list.iter().filter(|i| i.name == item.name).count() != 1 {
            let _ = write!(html, "<p>{name} · Flere indexere har dette navn. Tallene kan ikke fordeles sikkert.</p>");
            continue;
        }
        let v = all.remove(&item.name).unwrap_or_default();
        let state = if item.disabled { " · Slået fra" } else { "" };
        let quota = if item.disabled {
            String::new()
        } else {
            format!("<p>Seneste døgn · {} opslag og {} hentninger</p>", usage(item.searches), usage(item.grabs))
        };
        let _ = write!(
            html,
            "<section><h2>{name}{state}</h2><p>{} opslag · {} hentninger</p><p>{} af {} afspilninger nåede 90 %.</p>
        <p>Af {} målte udgivelser havde {} dansk tale og {} danske undertekster.</p>
        <p>Aktive spærringer · {} utilgængelige og {} med fejl</p>{quota}</section>",
            v.searches, v.grabs, v.finished, v.watched, v.measured, v.danish, v.subtitles, v.dead, v.blocked
        );
    }
    Ok(html)
}

fn usage((used, limit): (u32, u32)) -> String {
    if limit == 0 { used.to_string() } else { format!("{used} af {limit}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn totals_survive_quota_pruning_and_do_not_mix_uploads_or_people() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |c, _| c.indexers.push(crate::config::Indexer { name: "<A>".into(), ..Default::default() }));
        let at = now();
        app.db
            .with(|c| {
                for n in [30, 29, 8, 1, 1, 0] {
                    c.execute("INSERT INTO indexer_requests VALUES('<A>','search',?1)", [at - n * DAY])?;
                }
                c.execute("INSERT INTO indexer_requests VALUES('<A>','grab',?1)", [at])?;
                c.execute("DELETE FROM indexer_requests WHERE at<=?1", [at - DAY])?;
                for (upload, part, audio, age) in
                    [("<A>|private", "S01E01", "en", 30), ("<A>|private", "S01E02", "da", 1), ("B|private", "", "da", 1)]
                {
                    c.execute(
                        "INSERT INTO measured VALUES(?1,?2,'',0,?3,?4)",
                        (upload, part, serde_json::json!({"audio":[audio]}).to_string(), at - age),
                    )?;
                }
                c.execute(
                    "INSERT INTO history(id,person_id,person,target,title_id,title,indexer,sent,position,size,started_at,last_at)
            VALUES('x','p','private','tt1','tt1','private','<A>',100,90,100,?1,?1)",
                    [at],
                )?;
                c.execute("INSERT INTO avoid VALUES('<A>|a','','','dead',?1)", [at + 10])?;
                Ok(())
            })
            .unwrap();
        let all = totals(&app, at, 30).unwrap();
        let v = &all["<A>"];
        assert_eq!((v.searches, v.grabs, v.watched, v.finished, v.measured, v.danish, v.dead), (5, 1, 1, 1, 1, 1, 1));
        assert_eq!(totals(&app, at, 7).unwrap()["<A>"].searches, 3);
        let html = page(&app, None).unwrap();
        assert!(html.contains("&lt;A&gt;") && !html.contains("private") && !html.contains("<A>"));
    }
}
