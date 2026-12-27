use std::fs;

use serde_json::json;

use super::{
    library::{self, episode_of_part},
    *,
};
use crate::{config::Indexer, model::Measured};

fn old(kind: Kind, variant: &str, published: &str, path: &str, upload: Option<&str>) -> library::Old {
    let row = json!({"id": "1", "kind": kind, "title": "T", "title_id": "tt1", "variant": variant, "published": published, "path": path, "upload": upload});
    serde_json::from_value(row).unwrap()
}

#[test]
fn the_published_name_gives_the_episodes() {
    let pack = "season:01";
    for (variant, published, want) in [
        (pack, "Show (2026) - S01E03 - In the Valley [2160p MM-01 webdl].mkv", Some((1, 3, 0))),
        (pack, "Show (2026) - S01E01-E02 [1080p].mkv", Some((1, 1, 2))),
        (pack, "Show (2026) - S01E05.mkv", Some((1, 5, 0))),
        (pack, "Mystery Show S01E09 (2026) - S01E04 - Title.mkv", Some((1, 4, 0))),
        ("season:02", "X (2026) - S01E03 - T.mkv", None),
        (pack, "X (2026) - S02E03 - T.mkv", None),
        (pack, "anything.mkv", None),
        ("season:01:episode:03", "anything.mkv", Some((1, 3, 0))),
        ("season:01:episode:03", "X (2026) - S01E03-E04 - T.mkv", Some((1, 3, 4))),
        ("season:01:episode:03", "X (2026) - S01E07 - T.mkv", Some((1, 3, 0))),
        ("season:00:episode:112", "X (2026) - S00E112 - T.mkv", Some((0, 112, 0))),
        ("default", "X (2026) - S01E03 - T.mkv", None),
    ] {
        let got = library::file(&old(Kind::Series, variant, &format!("X (2026)/Season 01/{published}"), "a/b.mkv", None));
        assert_eq!(got.ok().map(|f| (f.season, f.first, f.last)), want, "{variant} {published}");
    }
}

#[test]
fn a_file_keeps_the_name_of_its_upload() {
    let (one, two) = ("S/X (2026) - S01E03 - T [1080p].mkv", "S/X (2026) - S01E03-E04 - T [1080p].mkv");
    for (published, path, upload, want) in [
        (one, "a/b.mkv", Some("X.S01.NORDiC.1080p.WEB-DL-GRP"), "X.S01E03.NORDiC.1080p.WEB-DL-GRP"),
        (two, "a/b.mkv", Some("X.S01.NORDiC.1080p"), "X.S01E03-E04.NORDiC.1080p"),
        (one, "a/b.mkv", Some("X.S01E03.DV.2160p-GRP"), "X.S01E03.DV.2160p-GRP"),
        (one, "a/b.mkv", Some("X.s1.720p"), "X.S01E03.720p"),
        (one, "a/b.mkv", Some("X.S2021.DANiSH.720p"), "X.S01E03.DANiSH.720p"),
        // Several seasons, or no season: the file's own name, else the published one.
        (one, "a/X.S01E03.1080p-GRP.mkv", Some("X.S01-S05.1080p-GRP"), "X.S01E03.1080p-GRP"),
        (one, "a/X.S01E03.1080p-GRP.mkv", Some("X.S01-05.1080p-GRP"), "X.S01E03.1080p-GRP"),
        (one, "a/9f8e.mkv", Some("X.S01.S02.1080p"), "X (2026) - S01E03 - T [1080p]"),
        (one, "a/9f8e.mkv", Some("X.S02.1080p"), "X (2026) - S01E03 - T [1080p]"),
        (one, "a/9f8e.mkv", Some("X.Complete.1080p"), "X (2026) - S01E03 - T [1080p]"),
        (one, "a/9f8e.mkv", None, "X (2026) - S01E03 - T [1080p]"),
    ] {
        let file = library::file(&old(Kind::Series, "season:01", published, path, upload)).unwrap();
        assert_eq!(file.name, want, "{upload:?}");
    }
    let dated = library::file(&old(Kind::Series, "season:01:episode:03", one, "a/b.mkv", Some("X.2025.11.12.DANiSH.1080p"))).unwrap();
    assert_eq!((dated.name.as_str(), dated.first), ("X.2025.11.12.DANiSH.1080p", 3));
    let film = library::file(&old(Kind::Movie, "default", "F/F (2020) [1080p].mkv", "a/b.mkv", Some("F.2020.NORDiC.1080p"))).unwrap();
    assert_eq!((film.name.as_str(), film.path.as_str(), film.first), ("F.2020.NORDiC.1080p", "/a/b.mkv", 0));
}

#[test]
fn paths_stay_below_the_mount() {
    for (path, want) in [
        ("media-manager/x/y.mkv", Some("/media-manager/x/y.mkv")),
        ("/nuvio/x/y..z.mkv", Some("/nuvio/x/y..z.mkv")),
        ("x/../y.mkv", None),
        ("../y.mkv", None),
        ("x//y.mkv", None),
        ("", None),
        ("x\ny.mkv", None),
    ] {
        assert_eq!(library::path(path).as_deref(), want, "{path}");
    }
    assert_eq!(episode_of_part("S01E112"), Some((1, 112)));
    assert_eq!((episode_of_part("S01E00"), episode_of_part("x")), (None, None));
}

fn measured(row: serde_json::Value) -> Option<Measured> {
    serde_json::from_value::<media::Old>(row).unwrap().measured()
}

#[test]
fn measurements_of_uploads() {
    let of = |audio: serde_json::Value, subtitles: serde_json::Value, nfo: serde_json::Value| {
        let row = json!({"width": 1920, "height": 1080, "audio": audio, "subtitles": subtitles, "nfo_audio": nfo["audio"].as_array().cloned().unwrap_or_default(),
            "nfo_subtitles": nfo["subtitles"].as_array().cloned().unwrap_or_default()});
        let m = measured(row).unwrap();
        (m.audio.join(","), m.subtitles.join(","))
    };
    let none = json!({});
    for (what, audio, subtitles, nfo, want) in [
        ("default first", json!([{"language":"en"},{"language":"da","default":true}]), json!([]), &none, ("da,en", "")),
        (
            "commentary",
            json!([{"language":"en"},{"language":"da","title":"Kommentarspor"},{"language":"sv","extra":true}]),
            json!([]),
            &none,
            ("en", ""),
        ),
        ("title beats English", json!([{"language":"en","title":"Dansk"}]), json!([{"title":"Czech"}]), &none, ("da", "cs")),
        ("doubtful English", json!([{"language":"en"}]), json!([]), &json!({"audio":["da"]}), ("", "")),
        (
            "NFO for an unnamed track",
            json!([{"codec":"aac"}]),
            json!([{}]),
            &json!({"audio":["da"],"subtitles":["da","sv"]}),
            ("da", "da,sv"),
        ),
        (
            "NFO adds nothing to named tracks",
            json!([{"language":"en"}]),
            json!([{"language":"en"}]),
            &json!({"audio":["en"],"subtitles":["da"]}),
            ("en", "en"),
        ),
        (
            "forced and beside the file",
            json!([]),
            json!([{"language":"da","forced":true},{"language":"da","external":true},{"language":"sv","title":"Forced"}]),
            &none,
            ("", ""),
        ),
    ] {
        let got = of(audio, subtitles, nfo.clone());
        assert_eq!((got.0.as_str(), got.1.as_str()), want, "{what}");
    }
    for (range, profile, compatibility, want) in [
        ("pq", None, None, (true, false, None)),
        ("hlg", None, None, (false, true, None)),
        ("pq", Some(8), Some(1), (true, false, Some(8))),
        ("pq", Some(5), None, (false, false, Some(5))),
        ("pq", Some(8), Some(0), (false, false, Some(5))),
    ] {
        let m = measured(json!({"width":3840,"height":2160,"dynamic_range":range,"dv_profile":profile,"dv_compatibility":compatibility}))
            .unwrap();
        assert_eq!((m.hdr10, m.hlg, m.dolby_vision), want);
    }
    for (audio, nfo, want) in [
        (json!([{"language":"da"},{}]), json!([]), true),
        (json!([{"language":"da"},{}]), json!(["da", "en"]), false),
        (json!([{"language":"en"}]), json!(["da"]), true),
        (json!([{"language":"da"},{"extra":true}]), json!([]), false),
    ] {
        let m = measured(json!({"width":1920,"height":1080,"audio":audio,"nfo_audio":nfo})).unwrap();
        assert_eq!(m.unnamed_audio, want, "{audio}");
    }
    assert!(measured(json!({"audio":[{"language":"da"}]})).is_none(), "no picture was read");
}

#[test]
fn measurements_of_library_files() {
    let m = measured(json!({"duration_seconds": 60.5, "subtitle_tracks": null,
        "video_tracks": [{"codec":"png","width":4000,"height":6000},{"codec":"hevc","width":3840,"height":1600,"color_transfer":"smpte2084"}],
        "audio_tracks": [{"codec":"eac3","channels":6,"language":"dan","canonical_language":"da"},{"codec":"aac","channels":2,"language":"und","canonical_language":"und"}]}))
    .unwrap();
    assert_eq!((m.width, m.height, m.codec.as_deref(), m.hdr10), (3840, 1600, Some("hevc"), true));
    assert_eq!(
        (m.audio, m.audio_format.as_deref(), m.audio_channels, m.duration_seconds),
        (vec!["da".into()], Some("eac3"), Some(6), 60.5)
    );
}

/// An export with a little of everything.
fn export(folder: &Path) {
    let write = |name: &str, rows: &[serde_json::Value]| {
        fs::write(folder.join(name), rows.iter().map(|r| format!("{r}\n")).collect::<String>()).unwrap();
    };
    let file = |id: &str, title: Option<&str>| {
        json!({"id":id,"kind":"series","title":"Serie","year":2020,"title_id":title,"variant":"season:01","size":7,
            "published":"S (2020)/S (2020) - S01E02 - T.mkv","path":"media-manager/s/2.mkv","upload":"S.S01.NORDiC.1080p",
            "media":{"video_tracks":[{"width":1920,"height":1080}],"audio_tracks":[{"language":"dan"}]}})
    };
    write("library.jsonl", &[file("l1", Some("tt5")), file("l2", None)]);
    let upload = |guid: &str, part: &str, outcome: &str, title: Option<&str>| {
        json!({"indexer":"Geek {DK}","guid":guid,"part":part,"name":"S.S01.1080p","size":9,"outcome":outcome,"at":1000,"title_id":title,
            "media":{"file":"/nuvio/s/3.mkv","width":1920,"height":1080,"audio":[{"language":"da"}]}})
    };
    write(
        "measured.jsonl",
        &[upload("g1", "S01E03", "measured", Some("tt5")), upload("g2", "", "measured", None), upload("g3", "", "unreadable", None)],
    );
    let avoid = |indexer: Option<&str>, guid: Option<&str>, title: Option<&str>, until: Option<i64>, disabled: bool| json!({"indexer":indexer,"guid":guid,"name":"Bad|Name","reason":"dead","until":until,"disabled":disabled,"title_id":title});
    write(
        "avoid.jsonl",
        &[
            avoid(Some("Geek {DK}"), Some("b1"), Some(""), Some(FOREVER - 1), false),
            avoid(None, None, Some("tt5"), None, false),
            avoid(None, None, None, None, false),
            avoid(Some("Geek {DK}"), None, Some(""), None, false),
            avoid(Some("Geek {DK}"), Some("b2"), Some(""), None, true),
            avoid(Some("Geek {DK}"), Some("b3"), Some(""), Some(1), false),
        ],
    );
    let viewer = |id: &str, name: &str, profile: &str, token: &str| json!({"id":id,"name":name,"profile":profile,"token_sha256":hex::encode(Sha256::digest(token))});
    write(
        "viewers.jsonl",
        &[viewer("v1", "Åse", "main", "token-a"), viewer("v2", "Barn", "kids", "token-b"), viewer("v3", "Gæst", "main", "token-c")],
    );
    let watched = |id: &str, viewer: (&str, &str), kind: &str, title: &str| {
        json!({"id":id,"viewer_id":viewer.0,"viewer":viewer.1,"kind":kind,"imdb_id":title,"season":1,"episode":2,"title":"Serie","year":2020,"poster":null,
            "release_title":"S.S01.1080p","indexer_name":"Geek {DK}","quality":"1080p","size_bytes":100,"position_bytes":50,"bytes_sent":60,
            "duration_seconds":1.5,"ttfb_ms":3,"address":"","device":"","failure_code":"","started_at":10,"last_at":20})
    };
    write(
        "history.jsonl",
        &[
            watched("h1", ("v1", "Åse"), "series", "tt5"),
            watched("h2", ("v2", "Barn"), "movie", "tmdb:6"),
            watched("h3", ("v3", "Gæst"), "movie", "tt7"),
            watched("h4", ("v1", "Åse"), "", ""),
        ],
    );
    let saved = |viewer: &str, name: &str| json!({"viewer_id":viewer,"viewer":name,"imdb_id":"tt5","kind":"series","title":"Serie","poster":null,"year":2020,"added_at":5});
    write("watchlist.jsonl", &[saved("v1", "Åse"), saved("v3", "Gæst")]);
}

fn people(folder: &Path, child: &str) {
    // The first has a new id and is found by name, however it is written.
    let list =
        json!([{"id":"n1","name":"åse","profile":"main","token":"token-a"},{"id":"v2","name":"Barnet","profile":child,"token":"other"}]);
    fs::write(folder.join("people.json"), list.to_string()).unwrap();
}

fn app(folder: &Path) -> App {
    App::test(folder, |config, _| config.indexers = vec![Indexer { name: "geek".into(), ..Default::default() }])
}

fn dump(app: &App) -> Vec<String> {
    let tables = [
        "SELECT id||'|'||name||'|'||profile||'|'||token FROM people ORDER BY id",
        "SELECT id||'|'||title_id||'|'||kind||'|'||season||'|'||episode||'|'||last_episode||'|'||name||'|'||path||'|'||size FROM library",
        "SELECT upload||'|'||part||'|'||name||'|'||size||'|'||measured_at FROM measured ORDER BY upload",
        "SELECT upload||'|'||season||'|'||episode||'|'||title_id||'|'||path||'|'||size||'|'||candidate FROM prepared ORDER BY upload",
        "SELECT upload||'~'||title_id||'~'||until FROM avoid ORDER BY upload",
        "SELECT id||'|'||person_id||'|'||person||'|'||target||'|'||title_id||'|'||indexer||'|'||position FROM history ORDER BY id",
        "SELECT person_id||'|'||title_id FROM watchlist",
    ];
    let read =
        |sql: &&str| app.db.with(|c| c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()).unwrap();
    tables.iter().flat_map(read).collect()
}

fn go(app: &App, folder: &Path) -> Result<String> {
    Ok(move_rows(app, folder, |_| NameFacts::default())?.join("\n"))
}

#[test]
fn moves_everything_once() {
    let (data, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let app = app(data.path());
    export(from.path());
    people(from.path(), "kids");
    let text = go(&app, from.path()).unwrap();
    let rows = dump(&app);
    let without_candidates: Vec<&str> = rows.iter().map(|r| r.split("|{").next().unwrap()).collect();
    assert_eq!(
        without_candidates,
        [
            "n1|åse|main|token-a",
            "v2|Barnet|kids|other",
            "l1|tt5|series|1|2|0|S.S01E02.NORDiC.1080p|/media-manager/s/2.mkv|7",
            "geek|g1|S01E03|S.S01.1080p|0|1000",
            "geek|g2||S.S01.1080p|0|1000",
            "geek|g1|1|3|tt5|/nuvio/s/3.mkv|9",
            "geek|g2|0|0||/nuvio/s/3.mkv|9",
            "Bad Name~tt5~253402300799",
            "geek|b1~~253402300798",
            "h1|n1|Åse|tt5:1:2|tt5|geek|50",
            "h2|v2|Barn|tmdb:6|tmdb:6|geek|50",
            "h3|v3|Gæst|tt7|tt7|geek|50",
            "n1|tt5",
        ]
    );
    let candidate: Candidate = serde_json::from_str(rows[5].split_once("|{").map(|(_, c)| format!("{{{c}")).unwrap().as_str()).unwrap();
    assert_eq!((candidate.release.upload_key().as_str(), candidate.ready.as_deref()), ("geek|g1", Some("/nuvio/s/3.mkv")));
    assert_eq!(
        (candidate.measured.unwrap().audio, candidate.release.size),
        (vec!["da".to_string()], 0),
        "the size of the whole pack is not known"
    );
    for part in [
        "2 flyttet, 0 var her",
        "1 mangler i people.json",
        "1 har en anden adresse",
        "biblioteket: 1",
        "uploads: 2",
        "tilbydes: 2",
        "år: 3",
        "liste: 1",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    assert!(!text.contains("token-a") && !text.contains("Åse") && !text.contains("ikke findes i config.toml"), "{text}");
    assert_eq!(text.lines().skip_while(|l| *l != "Ikke flyttet:").skip(1).filter(|l| l.starts_with("  1: ")).count(), 8, "{text}");

    // Again: nothing changes, also not a person who got a new address since.
    app.db.with(|c| c.execute("UPDATE people SET token='newer' WHERE id='n1'", [])).unwrap();
    let before = dump(&app);
    assert!(go(&app, from.path()).unwrap().contains("0 flyttet, 2 var her i forvejen"));
    assert_eq!(dump(&app), before);
}

#[test]
fn people_can_come_later() {
    let (data, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let app = app(data.path());
    export(from.path());
    assert!(go(&app, from.path()).unwrap().contains("3 mangler i people.json"));
    people(from.path(), "kids");
    go(&app, from.path()).unwrap();
    assert!(dump(&app).contains(&"h1|n1|Åse|tt5:1:2|tt5|geek|50".to_string()));
}

#[test]
fn a_failure_moves_nothing_and_tells_no_secret() {
    let (data, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let app = app(data.path());
    assert!(go(&app, from.path()).unwrap_err().to_string().contains("export-old.sh"));
    export(from.path());
    // Without a profile a child would become an adult.
    people(from.path(), "main");
    assert!(go(&app, from.path()).unwrap_err().to_string().contains("profil"));
    fs::write(from.path().join("people.json"), r#"[{"id":"v1","name":"Åse","token":["secret"]}]"#).unwrap();
    assert!(!format!("{:?}", go(&app, from.path()).unwrap_err()).contains("secret"));
    people(from.path(), "kids");
    fs::write(from.path().join("history.jsonl"), "{\"id\":\"Åse\"}\n").unwrap();
    let error = format!("{:?}", go(&app, from.path()).unwrap_err());
    assert!(error.contains("linje 1") && !error.contains("Åse"), "{error}");
    assert!(dump(&app).is_empty());
}

#[test]
fn pictures_and_catalogs_go_to_their_own_place() {
    let (data, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let put = || files::put(from.path(), data.path()).unwrap().join("\n");
    assert_eq!(put().matches("mangler").count(), 2);
    assert_eq!(fs::read_dir(data.path()).unwrap().count(), 0);

    fs::create_dir_all(from.path().join("art/kids")).unwrap();
    for (file, text) in [
        ("art/a.jpg", "adult"),
        ("art/art.json", "adults"),
        ("art/kids/a.jpg", "child"),
        ("art/kids/a-logo.png", "logo"),
        ("art/kids/art.json", "children"),
        ("catalogs.json", "old"),
        ("catalog-snapshot-kids.json", "{}"),
    ] {
        fs::write(from.path().join(file), text).unwrap();
    }
    let read = |file: &str| fs::read_to_string(data.path().join(file)).unwrap();
    fs::write(data.path().join("catalogs.json"), "edited here").unwrap();
    let text = put();
    assert!(text.contains("(voksne): 1") && text.contains("(Børn): 2") && text.contains("(catalogs.json): findes her"), "{text}");
    assert_eq!(
        [read("art/a.jpg"), read("art/art.json"), read("art/kids/a.jpg"), read("art/kids/art.json")],
        ["adult", "adults", "child", "children"]
    );
    assert_eq!([read("catalogs.json"), read("catalog-snapshot-kids.json")], ["edited here", "{}"]);

    fs::write(data.path().join("art/a.jpg"), "drawn tonight").unwrap();
    assert_eq!(put().matches("i forvejen").count(), 3);
    assert_eq!(read("art/a.jpg"), "drawn tonight");
}

#[test]
fn a_reused_name_cannot_claim_another_viewers_history_or_list() {
    let (data, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let app = app(data.path());
    export(from.path());
    let path = from.path().join("people.json");
    fs::write(&path, r#"[{"id":"other","name":"åse","profile":"main","token":"different"}]"#).unwrap();
    let error = go(&app, from.path()).unwrap_err().to_string();
    assert!(error.contains("navnet alene") && !error.contains("different"));
    assert!(dump(&app).is_empty());
    fs::remove_file(path).unwrap();
    app.db
        .with(|c| c.execute("INSERT INTO people(id,name,profile,token,created_at) VALUES('other','åse','main','different',1)", []))
        .unwrap();
    go(&app, from.path()).unwrap();
    let rows = dump(&app);
    assert!(rows.iter().any(|r| r.starts_with("h1|v1|")));
    assert!(!rows.iter().any(|r| r.starts_with("h1|other|") || r == "other|tt5"));
}

#[test]
fn an_existing_child_profile_cannot_receive_an_adults_history() {
    let (data, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let app = app(data.path());
    export(from.path());
    app.db
        .with(|c| c.execute("INSERT INTO people(id,name,profile,token,created_at) VALUES('v1','Barn','kids','different',1)", []))
        .unwrap();
    let before = dump(&app);
    assert!(go(&app, from.path()).unwrap_err().to_string().contains("profil"));
    assert_eq!(dump(&app), before);
}
