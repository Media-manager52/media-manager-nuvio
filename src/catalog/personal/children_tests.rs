//! The rows as a child, a teenager and an adult get them.
use serde_json::json;

use super::*;
use crate::{db::now, people};

fn item(id: &str, kind: &str) -> serde_json::Value {
    json!({"id":id,"type":kind,"name":format!("T {id}"),"language":"da"})
}

#[tokio::test]
#[ignore = "needs catalog::data and altmount; passes with their branches merged"]
async fn children_get_only_their_own() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |c, _| c.keys.tmdb = "k".into());
    let ids = |n: u32, count: u32, kind: &str| (n..n + count).map(|n| item(&format!("tt{n:07}"), kind)).collect::<Vec<_>>();
    std::fs::write(folder.path().join("catalogs-kids.json"), json!({"libraries":[
        {"id":"k","name":"K","type":"movie","rows":[{"id":"k-all","name":"A"}]},
        {"id":"ks","name":"KS","type":"series","rows":[{"id":"ks-all","name":"A"},{"id":"ks-new","name":"N","episodes":"new","days":30}]},
        {"id":"u","name":"U","type":"movie","teen":true,"rows":[{"id":"u-all","name":"A"}]},
        {"id":"us","name":"US","type":"series","teen":true,"rows":[{"id":"us-all","name":"A"},{"id":"us-new","name":"N","episodes":"new","days":30}]},
        {"id":"f","name":"F","type":"movie","rows":[{"id":"family-popular","name":"P","playback":"family_popular"}]}]}).to_string()).unwrap();
    std::fs::write(
        folder.path().join("catalog-snapshot-kids.json"),
        json!({"catalogs":{
        "k-all": ids(1, 6, "movie"), "ks-all": ids(21, 1, "series"), "u-all": ids(11, 2, "movie"), "us-all": ids(31, 1, "series"),
        "family-popular": ids(90, 1, "movie")}})
        .to_string(),
    )
    .unwrap();
    std::fs::write(folder.path().join("catalogs.json"), json!({"libraries":[{"id":"m","name":"M","type":"series","rows":[{"id":"m-all","name":"A"},{"id":"m-new","name":"N","episodes":"new","days":30}]}]}).to_string()).unwrap();
    std::fs::write(folder.path().join("catalog-snapshot.json"), json!({"catalogs":{"m-all": ids(41, 2, "series")}}).to_string()).unwrap();
    let kid = people::add(&app, "Barn", Profile::Kids, None).unwrap();
    let teen = people::add(&app, "Ung", Profile::Teen, None).unwrap();
    let adult = people::add(&app, "Voksen", Profile::Main, None).unwrap();
    std::fs::create_dir_all(folder.path().join("mount/nuvio/x")).unwrap();
    std::fs::write(folder.path().join("mount/nuvio/x/a.mkv"), "x").unwrap();
    let today = episodes::today(chrono::Utc::now());
    let show = |e: u16| episodes::Show {
        next: Some(episodes::Episode { season: 1, episode: e, air_date: today, ..Default::default() }),
        ..Default::default()
    };
    app.db
        .set_setting(
            "episodes",
            &episodes::Shows::from([("tt0000021".into(), show(2)), ("tt0000031".into(), show(3)), ("tt0000041".into(), show(4))]),
        )
        .unwrap();
    for id in (1..7).chain([11, 12, 90, 99]) {
        let id = format!("tt{id:07}");
        app.db
            .with(|c| {
                for p in [&kid, &teen] {
                    c.execute("INSERT INTO watchlist VALUES (?1,?2,'movie','x',NULL,0,1)", [&p.id, &id])?;
                }
                c.execute(
                    "INSERT INTO prepared(upload,title_id,name,candidate,path,prepared_at) VALUES(?1,?1,'n','{}','/nuvio/x/a.mkv',1)",
                    [&id],
                )?;
                c.execute("INSERT INTO library(id,title_id,kind,title,name,path) VALUES(?1,?1,'movie','x','n','/nuvio/x/a.mkv')", [&id])?;
                c.execute(
                    "INSERT INTO history(id,person_id,person,target,title_id,title,started_at,last_at) VALUES(?1,?2,'p',?1,?1,'x',?3,?3)",
                    rusqlite::params![id, teen.id, now()],
                )
            })
            .unwrap();
    }
    let view = |p: &crate::model::Person| Viewer { person: p.clone(), base_url: "https://a.test/t".into(), address: String::new() };
    for (who, id, want) in [
        (&kid, MY_LIST, "6 5 4 3 2 1"),
        (&teen, MY_LIST, "90 12 11 6 5 4 3 2 1"),
        (&kid, "family-popular", "1 2 3 4 5 6"),
        (&teen, "family-popular", "1 2 3 4 5 6 11 12 90"),
        (&adult, "family-popular", "-"),
        (&kid, NEW_EPISODES, "21"),
        (&teen, NEW_EPISODES, "21 31"),
        (&adult, NEW_EPISODES, "41"),
        (&kid, "us-new", ""),
        (&teen, "us-new", "31"),
        (&kid, "ks-new", "21"),
        (&kid, "k-all", "-"),
        (&kid, READY_MOVIES, "1 2 3 4 5 6"),
        (&teen, READY_MOVIES, "1 2 3 4 5 6 11 12 90"),
        (&kid, READY_FOR_YOU, ""),
    ] {
        let got = row(&app, &view(who), id)
            .await
            .map(|r| r.iter().map(|i| i.id[2..].trim_start_matches('0').to_string()).collect::<Vec<_>>().join(" "));
        assert_eq!(got.as_deref().unwrap_or("-"), want, "{} {id}", who.name);
    }
    assert_eq!(watchlist(&app, &kid.id).len(), 6);
    let adult_film = data::Item { id: "tt0000099".into(), r#type: "movie".into(), name: "x".into(), ..Default::default() };
    assert!(watchlist_set(&app, &kid.id, &adult_film, true).is_err());
    let tonight: Vec<_> = likely_tonight(&app).await.iter().map(|t| t.stremio_id()).collect();
    assert_eq!(tonight[..3], ["tt0000041:1:4", "tt0000021:1:2", "tt0000031:1:3"]);
    assert!(!tonight.contains(&"tt0000099".to_string()), "an adult film on a child's list");
}
