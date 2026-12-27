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
    distinct: u64,
    missing: u64,
    failed: u64,
    measured: u64,
    danish: u64,
    subtitles: u64,
    blocked: u64,
    dead: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Yield {
    High,
    Some,
    Activity,
    None,
}

impl Summary {
    fn verdict(&self) -> Yield {
        if self.distinct >= 3 {
            Yield::High
        } else if self.distinct > 0 || self.danish > 0 {
            Yield::Some
        } else if [self.searches, self.grabs, self.watched, self.measured, self.missing, self.failed].iter().any(|&v| v > 0) {
            Yield::Activity
        } else {
            Yield::None
        }
    }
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
            "SELECT indexer,count(*),sum(size>0 AND position>=size*0.9),
            count(DISTINCT CASE WHEN size>0 AND position>=size*0.9 THEN
              CASE WHEN trim(release_name)='' THEN 'session:'||id ELSE 'release:'||release_name END END)
            FROM history WHERE last_at BETWEEN ?1 AND ?2 AND failure='' AND sent>0 GROUP BY indexer",
        )?;
        let mut rows = history.query([since, at])?;
        while let Some(row) = rows.next()? {
            let value = totals.entry(row.get(0)?).or_default();
            value.watched = row.get(1)?;
            value.finished = row.get(2)?;
            value.distinct = row.get(3)?;
        }
        let mut failures = c.prepare(
            "SELECT indexer,sum(reason='dead'),sum(reason='failed') FROM indexer_failures
             WHERE last_at BETWEEN ?1 AND ?2 GROUP BY indexer",
        )?;
        let mut rows = failures.query([since, at])?;
        while let Some(row) = rows.next()? {
            let value = totals.entry(row.get(0)?).or_default();
            value.missing = row.get(1)?;
            value.failed = row.get(2)?;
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
    let mut list = health::indexers(app);
    if list.is_empty() {
        return Ok(html + "<p>Ingen indexere sat op endnu.</p>");
    }
    html.push_str("<p>Tre forskellige udgivelser med mindst 90 % afspillet giver den højeste vurdering. Én eller to, eller målt dansk tale, giver den næste. Samme udgivelsesnavn tæller én gang. Uden navn tæller hver afspilning særskilt.</p>
    <p>Fejl i perioden tælles fra opdateringen, én gang pr. upload og fejltype, også efter en spærring er ophævet.</p>");
    let mut all = totals(app, now(), days)?;
    // Avoid attributing evidence to either integration when names collide.
    let mut names = std::collections::HashSet::new();
    for item in &list {
        if !names.insert(&item.name) {
            all.remove(&item.name);
        }
    }
    list.sort_by_key(|item| {
        use std::cmp::Reverse;
        let empty = Summary::default();
        let v = all.get(&item.name).unwrap_or(&empty);
        (v.verdict(), Reverse(v.distinct), Reverse(v.danish), Reverse(v.searches), item.name.clone())
    });
    for item in &list {
        let name = esc(&item.name);
        if list.iter().filter(|i| i.name == item.name).count() != 1 {
            let _ = write!(html, "<p>{name} · Flere indexere har dette navn. Tallene kan ikke fordeles sikkert.</p>");
            continue;
        }
        let v = all.remove(&item.name).unwrap_or_default();
        let verdict = match v.verdict() {
            Yield::High => "Giver meget",
            Yield::Some => "Giver lidt",
            Yield::Activity => "Aktivitet uden bekræftet udbytte",
            Yield::None => "Ingen data i perioden",
        };
        let state = if item.disabled { " · Slået fra" } else { "" };
        let quota = if item.disabled {
            String::new()
        } else {
            format!("<p>Seneste døgn · {} opslag og {} hentninger</p>", usage(item.searches), usage(item.grabs))
        };
        let _ = write!(
            html,
            "<section><h2>{name}{state}</h2><p><strong>{verdict}</strong></p><p>{} opslag · {} hentninger</p><p>{} af {} afspilninger nåede 90 %. Forskellige udgivelser ved 90 % · {distinct}</p>
        <p>Af {} målte udgivelser havde {} dansk tale og {} danske undertekster.</p>
        <p>Fejl i perioden · {missing} utilgængelige udgivelser og {failed} med startfejl</p>
        <p>Aktive spærringer · {} utilgængelige og {} med fejl</p>{quota}</section>",
            v.searches, v.grabs, v.finished, v.watched, v.measured, v.danish, v.subtitles, v.dead, v.blocked,distinct=v.distinct,missing=v.missing,failed=v.failed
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

    #[test]
    fn repeat_views_do_not_promote_a_provider_and_failed_sessions_never_count() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |c, _| {
            for name in ["Empty", "Other", "Active"] {
                c.indexers.push(crate::config::Indexer { name: name.into(), ..Default::default() });
            }
        });
        let at = now();
        app.db.with(|c| {
            for (id,release,pos,age,failure) in [
                ("a","private",90,0,""),("b","private",100,1,""),("c","private",95,2,""),
                ("d","two",89,1,""),("e","three",100,1,"failed"),
                ("f","two",99,8,""),("g","",100,9,""),("h","four",100,30,"")
            ] {
                c.execute("INSERT INTO history(id,person_id,person,target,title_id,title,indexer,sent,position,size,started_at,last_at,release_name,failure)
                VALUES(?1,'p','private','tt1','tt1','private','Active',100,?2,100,?3,?3,?4,?5)",
                (id,pos,at-age*DAY,release,failure))?;
            }
            c.execute("INSERT INTO indexer_requests VALUES('Other','search',?1)",[at])?;
            Ok(())
        }).unwrap();
        let week = totals(&app, at, 7).unwrap();
        let v = &week["Active"];
        assert_eq!((v.watched, v.finished, v.distinct, v.verdict()), (4, 3, 1, Yield::Some));
        assert_eq!(week["Other"].verdict(), Yield::Activity);
        assert_eq!(Summary { danish: 1, ..Default::default() }.verdict(), Yield::Some);
        let month = totals(&app, at, 30).unwrap();
        assert_eq!((month["Active"].distinct, month["Active"].verdict()), (3, Yield::High));
        let html = page(&app, None).unwrap();
        assert!(html.find(">Active<").unwrap() < html.find(">Other<").unwrap());
        assert!(html.find(">Other<").unwrap() < html.find(">Empty<").unwrap());
        assert!(html.contains("Giver meget") && !html.contains("private"));
    }

    #[test]
    fn historical_failures_survive_unblocking_but_expire_and_do_not_affect_bans() {
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |_, _| {});
        let mut release = crate::model::Release { indexer: "A".into(), guid: "private".into(), ..Default::default() };
        for reason in ["dead", "dead", "failed", "banned"] {
            crate::altmount::avoid(&app, &release, "", reason, 100);
        }
        release.indexer = "B".into();
        crate::altmount::avoid(&app, &release, "", "failed", 100);
        app.db.with(|c| c.execute("DELETE FROM avoid", [])).unwrap();
        let at = now();
        let week = totals(&app, at, 7).unwrap();
        let a = &week["A"];
        assert_eq!((a.dead, a.blocked, a.missing, a.failed), (0, 0, 1, 1));
        assert_eq!(week["B"].failed, 1);
        assert!(!totals(&app, at + 7 * DAY, 7).unwrap().contains_key("A"));
        assert_eq!(totals(&app, at + 7 * DAY, 30).unwrap()["A"].failed, 1);
        app.db.with(|c| c.execute("DROP TABLE indexer_failures", [])).unwrap();
        crate::altmount::avoid(&app, &release, "", "dead", 100);
        assert_eq!(app.db.with(|c| c.query_row("SELECT count(*) FROM avoid", [], |r| r.get::<_, i64>(0))).unwrap(), 1);
    }
}
