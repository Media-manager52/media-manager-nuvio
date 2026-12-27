use super::*;

#[tokio::test]
async fn reports_and_the_uploads_they_hid() {
    let site = Site::new();
    let cookie = site.log_in().await;
    let head = [OURS, ("cookie", cookie.as_str())];
    let report = |id: &str, release: &str, target: &str| Problem {
        id: id.into(),
        at: now() - 60,
        person: "Liv".into(),
        title: "Frost".into(),
        target: target.into(),
        category: "Forkert sprog".into(),
        release_name: release.into(),
        indexer: "nzb".into(),
        hidden: true,
        ..Default::default()
    };
    site.0.db.set_setting("problems", &[report("1", "Frost.A", "tt1:1:2"), report("1", "Frost.B", "tt1:1:2")]).unwrap();
    let hide = |upload: &str, title: &str, name: &str, until: i64| {
        site.0.db.with(|c| c.execute("INSERT INTO avoid VALUES(?1,?2,?3,'x',?4)", (upload, title, name, until))).unwrap();
    };
    hide("nzb|a", "tt1", "Frost.A", now() + 9_000);
    hide("nzb|b", "tt1", "Frost.B", now() - 1); // its time is over
    let others = [("nzb|a", "", "Frost.A"), ("nzb|a", "tt9", "Frost.A"), ("nzb2|a", "tt1", "Frost.A")];
    others.iter().for_each(|(upload, title, name)| hide(upload, title, name, now() + 9_000));

    assert_eq!(problems::unread(&site.0).unwrap(), 2);
    let page = site.ask("GET", "/admin/historik", &head, "").await.text;
    assert_eq!((page.matches("Forkert sprog").count(), page.matches("Vis udgaven igen").count()), (2, 1), "{page}");
    assert_eq!(problems::unread(&site.0).unwrap(), 0);

    let done = site.ask("POST", "/admin/problem/vis", &head, "id=1&release=Frost.A").await;
    assert_eq!(done.head("location"), "/admin/historik?ok=vist");
    let left: Vec<(String, String)> = site
        .0
        .db
        .with(|c| {
            c.prepare("SELECT upload, title_id FROM avoid WHERE name='Frost.A' ORDER BY 1, 2")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .unwrap();
    assert_eq!(left, [("nzb2|a", "tt1"), ("nzb|a", ""), ("nzb|a", "tt9")].map(|(a, b)| (a.to_string(), b.to_string())));
    assert!(!site.ask("GET", "/admin/historik", &head, "").await.text.contains("Vis udgaven igen"));

    site.ask("POST", "/admin/problem/fjern", &head, "id=1&release=Frost.A").await;
    assert_eq!(reported(&site.0).unwrap().iter().map(|p| p.release_name.as_str()).collect::<Vec<_>>(), ["Frost.B"]);
    assert_eq!(site.ask("POST", "/admin/problem/vis", &head, "id=1&release=Frost.A").await.status, 422, "already gone");
    site.0.db.set_setting("problems", &"damaged").unwrap();
    assert_eq!(site.ask("POST", "/admin/problem/fjern", &head, "id=1&release=Frost.B").await.status, 422);
    assert_eq!(site.0.db.setting::<String>("problems").unwrap().unwrap(), "damaged", "never overwritten");
}

#[tokio::test]
async fn reply_is_private_versioned_and_independent_of_upload_bans() {
    let site = Site::new();
    let cookie = site.log_in().await;
    let headers = [OURS, ("cookie", cookie.as_str())];
    let a = people::add(&site.0, "Anna", Profile::Main, None).unwrap();
    let b = people::add(&site.0, "Bo", Profile::Main, None).unwrap();
    let p = Problem {
        id: "1".into(),
        at: 12,
        person_id: a.id.clone(),
        person: a.name,
        title: "Test".into(),
        target: "tt1".into(),
        release_name: "Film".into(),
        indexer: "ix".into(),
        hidden: true,
        hidden_upload: Some("ix|first".into()),
        ..Default::default()
    };
    site.0.db.set_setting("problems", &[p]).unwrap();
    for upload in ["ix|first", "ix|other"] {
        site.0.db.with(|c| c.execute("INSERT INTO avoid VALUES(?1,'tt1','Film','x',?2)", (upload, now() + 3600))).unwrap();
    }
    let post = "id=1&release=Film&at=12&revision=0&reply=%3Cprivat%3E&action=resolve";
    let path = "/admin/problem/svar";
    assert_eq!(site.ask("POST", path, &[("cookie", &cookie)], post).await.status, 403);
    assert_eq!(site.ask("POST", path, &headers, post).await.status, 303);
    assert_eq!(site.ask("POST", path, &headers, post).await.status, 422);
    let list = site.ask("GET", "/admin/historik?sager=loeste", &headers, "").await.text;
    assert!(list.contains("Genåbn sag") && !list.contains("ix|first"));
    let mine = site.ask("GET", &format!("/{}/min-side", a.token), &[], "").await.text;
    assert!(mine.contains("Løst") && mine.contains("&lt;privat&gt;") && !mine.contains("<privat>") && !mine.contains("ix|first"));
    assert!(!site.ask("GET", &format!("/{}/min-side", b.token), &[], "").await.text.contains("privat&gt;"));
    let reopen = post.replace("revision=0", "revision=1").replace("resolve", "reopen");
    assert_eq!(site.ask("POST", path, &headers, &reopen).await.status, 303);
    assert!(!reported(&site.0).unwrap()[0].resolved);
    let bans = || {
        site.0
            .db
            .with(|c| {
                c.prepare("SELECT upload FROM avoid ORDER BY upload")?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
    };
    assert_eq!(bans().len(), 2);
    assert_eq!(site.ask("POST", "/admin/problem/vis", &headers, "id=1&release=Film").await.status, 303);
    assert_eq!(bans(), ["ix|other"]);
}

#[test]
fn legacy_report_with_two_matching_uploads_cannot_release_both() {
    let site = Site::new();
    let p = Problem {
        id: "one".into(),
        target: "tt1".into(),
        release_name: "Film".into(),
        indexer: "ix".into(),
        hidden: true,
        ..Default::default()
    };
    site.0.db.set_setting("problems", &[p]).unwrap();
    for upload in ["ix|a", "ix|b"] {
        site.0.db.with(|c| c.execute("INSERT INTO avoid VALUES(?1,'tt1','Film','x',?2)", (upload, now() + 3600))).unwrap();
    }
    let form = Form::from([("id".into(), "one".into()), ("release".into(), "Film".into())]);
    assert!(problems::show_again(&site.0, &form).is_err());
    assert_eq!(site.0.db.with(|c| c.query_row("SELECT count(*) FROM avoid", [], |r| r.get::<_, usize>(0))).unwrap(), 2);
}
