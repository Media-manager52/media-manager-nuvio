use std::sync::Arc;

use super::*;
use crate::{
    catalog::{data::plan::Plan, settings},
    model::Person,
};

fn view(settings: &str, catalogs: Value) -> View {
    let snapshot = serde_json::from_value(json!({ "source": "test", "catalogs": catalogs })).unwrap();
    View::new(Arc::new(Plan::new(&serde_json::from_str(settings).unwrap())), Arc::new(snapshot))
}

fn item(id: &str, kind: &str, name: &str, year: &str, genres: &[&str]) -> Value {
    json!({ "id": id, "type": kind, "name": name, "releaseInfo": year, "genres": genres })
}

const LIBRARIES: &str = r#"{"libraries":[
    {"id":"danish-movies","name":"Danske film","type":"movie","rows":[
        {"id":"dk-new","name":"Nye danske film","home":true,"prefix":false},{"id":"dk-all","name":"Alle A–Å"},{"id":"dk-empty","name":"Tom"}]},
    {"id":"danish-series","name":"Danske serier","type":"series","rows":[
        {"id":"dks-new","name":"Nye afsnit","episodes":"new","days":30},{"id":"dks-all","name":"Alle A–Å"}]},
    {"id":"family","name":"Familien","type":"movie","rows":[{"id":"family-popular","name":"Populært i familien","home":true,"playback":"family_popular"}]}]}"#;

fn danish() -> View {
    let mut all = vec![
        item("tt1", "movie", "Druk", "2020", &["Drama", "Comedy"]),
        item("tt3", "movie", "Vildheks", "2018", &["Horror", "Fantasy"]),
        item("tt4", "movie", "Lille sommerfugl", "2012", &["Horror", "Komedie"]),
        item("tt5", "movie", "Klovn", "2010", &["Comedy"]),
        item("tt5", "movie", "Klovn igen", "2010", &["Comedy"]),
        item("tt6", "series", "Forkert type", "2010", &[]),
    ];
    all.extend((10..20).map(|n| item(&format!("tt{n}"), "movie", &format!("Film {n}"), "1999", &[])));
    view(
        LIBRARIES,
        json!({
            "dk-new": [item("tt1", "movie", "Druk", "2020", &["Drama", "Comedy"]), item("tt2", "movie", "Ondskaben", "2003", &["Drama"])],
            "dk-all": all,
            "dk-empty": [],
            "dks-all": [item("tt9", "series", "Borgen", "2010", &["Drama"])],
            "dk-switched-off": [item("tt7", "movie", "Gammel", "1960", &[])],
        }),
    )
}

fn films(count: usize) -> Vec<Item> {
    (0..count).map(|n| serde_json::from_value(item(&format!("tt{n}"), "movie", "Film", "2000", &[])).unwrap()).collect()
}

/// `type/id/name`, with `/home` when it is on the front page.
fn lines(catalogs: &[Value]) -> Vec<String> {
    let text = |entry: &Value, name: &str| entry[name].as_str().unwrap().to_string();
    let home = |entry: &Value| if entry["showInHome"] == true { "/home" } else { "" };
    catalogs.iter().map(|e| format!("{}/{}/{}{}", text(e, "type"), text(e, "id"), text(e, "name"), home(e))).collect()
}

#[test]
fn manifest_lists_every_row_once_in_todays_order() {
    let filled = HashMap::from([
        (WATCHLIST, films(1)),
        (READY_FOR_YOU, films(1)),
        (READY_FILMS, films(1)),
        (READY_SERIES, Vec::new()),
        ("family-popular", films(FAMILY_TITLES)),
    ]);
    let got = listed(&danish(), Profile::Main, true, 6, &filled);
    assert_eq!(
        lines(&got),
        [
            "movie/mm-min-liste/Min liste",
            "series/mm-min-liste/Min liste",
            "Familien/family-popular/Populært i familien/home",
            "Danske film/dk-new/Nye danske film/home",
            "Danske film/dk-all/Alle A–Å",
            "Danske serier/dks-new/Nye afsnit",
            "Danske serier/dks-all/Alle A–Å",
            "movie/danish-movies-search/Danske film",
            "series/danish-series-search/Danske serier",
            "movie/mm-klar-til-dig/Klar til dig",
            "series/new-episodes/Nye afsnit/home",
            "series/upcoming-episodes/Kommende afsnit/home",
            "movie/ready-movies/Klar med det samme · Film/home",
            "movie/tmdb-search-movie/Alle titler (TMDB)",
            "series/tmdb-search-series/Alle titler (TMDB)",
            "WWE/wrestling-wwe-events/Store shows",
            "WWE/wrestling-wwe-weekly/Ugentlige shows",
            "AEW/wrestling-aew-events/Store shows",
            "AEW/wrestling-aew-weekly/Ugentlige shows",
            "UFC/ufc-events/Store events",
            "UFC/ufc-fight-nights/Fight Nights",
            "Boksning/boxing-fights/Seneste kampe",
        ]
    );
    let extra = |id: &str| got.iter().find(|entry| entry["id"] == id).unwrap()["extra"].clone();
    let skip = json!({ "name": "skip", "isRequired": false });
    assert_eq!(extra("dk-new"), json!([skip]), "a short row has no genre picker");
    assert_eq!(extra("dk-all"), json!([skip, { "name": "genre", "isRequired": false, "options": ["Gyser", "Komedie"] }]));
    assert_eq!(extra("danish-movies-search"), json!([{ "name": "search", "isRequired": true }, skip]));
    assert_eq!(extra("tmdb-search-movie"), json!([{ "name": "search", "isRequired": true }]));
    assert_eq!(extra("mm-min-liste"), Value::Null);
}

#[test]
fn manifest_without_personal_titles_or_tmdb() {
    let four = HashMap::from([("family-popular", films(FAMILY_TITLES - 1))]);
    let got = lines(&listed(&danish(), Profile::Main, false, 6, &four));
    assert_eq!(got.len(), 8, "{got:?}");
    assert!(
        !got.iter().any(|line| line.contains("mm-") || line.contains("wrestling") || line.contains("episodes") || line.contains("family"))
    );
}

const KIDS: &str = r#"{"libraries":[
    {"id":"born","name":"Børnefilm","type":"movie","rows":[{"id":"born-pop","name":"Populære","home":true}]},
    {"id":"unge","name":"Serier for unge","type":"series","teen":true,"rows":[{"id":"unge-pop","name":"Populære","home":true}]}]}"#;

fn kids() -> View {
    let klump = item("tt0000001", "movie", "Rasmus Klump", "2026", &[]);
    view(
        KIDS,
        json!({
            "born-pop": [klump],
            "unge-pop": [item("tt0388595", "series", "EMHE", "2003", &[])],
            "just-switched-off": [item("tt0000001", "movie", "Rasmus Klump", "2026", &[]), item("tt0000666", "movie", "For store", "2020", &[])],
        }),
    )
}

#[test]
fn children_do_not_see_the_teen_section() {
    let view = kids();
    let none = HashMap::new();
    let born = ["Børnefilm/born-pop/Populære/home", "movie/born-search/Børnefilm"];
    assert_eq!(lines(&listed(&view, Profile::Kids, true, 6, &none)), born);
    let teen = lines(&listed(&view, Profile::Teen, true, 6, &none));
    assert_eq!(teen, [born[0], "Serier for unge/unge-pop/Populære/home", born[1], "series/unge-search/Serier for unge"]);

    for (id, kind) in [("unge-pop", "series"), ("unge-pop", "Serier for unge"), ("unge-search", "series")] {
        assert_eq!(source(&view, Profile::Kids, true, kind, id), Some(Source::Empty), "{id}");
        assert_ne!(source(&view, Profile::Teen, true, kind, id), Some(Source::Empty), "{id}");
    }
    let row =
        |profile| titles(&view, profile, Kind::Movie, &["just-switched-off"], &Extra::default()).map(|i| i.id.as_str()).collect::<Vec<_>>();
    assert_eq!(row(Profile::Kids), ["tt0000001"]);
    assert_eq!(row(Profile::Teen), ["tt0000001", "tt0000666"]);
    // Neither sport nor a search of everything.
    for profile in [Profile::Kids, Profile::Teen] {
        for (kind, id) in [("movie", SEARCH_FILMS), ("UFC", "ufc-events"), ("WWE", "wrestling-wwe-events"), ("movie", "boxing-fights")] {
            assert_eq!(source(&view, profile, true, kind, id), None, "{id}");
        }
    }
}

/// A personal row may hold a title that has left the children's catalog.
#[test]
fn personal_rows_are_checked_for_children() {
    let view = kids();
    let check = |profile, id: &str, kind: &str| allowed(&view, profile, &serde_json::from_value(item(id, kind, "X", "", &[])).unwrap());
    assert!(check(Profile::Kids, "tt0000001", "movie"));
    assert!(!check(Profile::Kids, "tt0388595", "series"));
    assert!(!check(Profile::Kids, "tt0000001", "series"));
    assert!(check(Profile::Teen, "tt0388595", "series"));
    assert!(!check(Profile::Teen, "tt0133093", "movie"));
    assert!(check(Profile::Main, "tt0133093", "movie"));
}

#[test]
fn which_row_answers() {
    let view = danish();
    let nightly = |id| Some(Source::Nightly(Kind::Movie, vec![id]));
    for (kind, id, want) in [
        ("Danske film", "dk-all", nightly("dk-all")),
        ("movie", "dk-all", nightly("dk-all")),
        ("series", "dk-all", None),
        ("Danske serier", "dk-all", None),
        ("movie", "dk-empty", nightly("dk-empty")),
        ("movie", "dk-switched-off", nightly("dk-switched-off")),
        ("Danske film", "dk-switched-off", None),
        ("movie", "unknown", None),
        ("movie", "danish-movies-search", Some(Source::LibrarySearch(Kind::Movie, vec!["dk-new", "dk-all"]))),
        ("Danske film", "danish-movies-search", None),
        ("Danske serier", "dks-new", Some(Source::Personal(Some(Kind::Series)))),
        ("Familien", "family-popular", Some(Source::Personal(None))),
        ("series", "family-popular", Some(Source::Personal(Some(Kind::Series)))),
        ("Danske film", "family-popular", None),
        ("movie", "mm-min-liste", Some(Source::Personal(Some(Kind::Movie)))),
        ("Danske film", "mm-min-liste", None),
        ("series", "ready-movies", None),
        ("movie", "new-episodes", None),
        ("series", "tmdb-search-series", Some(Source::TitleSearch(Kind::Series))),
        ("movie", "tmdb-search-series", None),
        ("UFC", "ufc-events", Some(Source::Sports)),
        ("movie", "ufc-events", Some(Source::Sports)),
        ("movie", "wrestling-aew-weekly", None),
        ("series", "wrestling-aew-weekly", Some(Source::Sports)),
    ] {
        assert_eq!(source(&view, Profile::Main, true, kind, id), want, "{kind}/{id}");
    }
}

#[test]
fn genre_paging_and_search() {
    let view = danish();
    let ids = |rows: &[&str], extra: &str| {
        let extra = Extra::parse(extra);
        let metas = page(titles(&view, Profile::Main, Kind::Movie, rows, &extra), Some(Kind::Movie), extra.skip);
        metas.iter().map(|meta| meta["id"].as_str().unwrap().to_string()).collect::<Vec<_>>().join(",")
    };
    for (rows, extra, want) in [
        (&["dk-all"][..], "genre=Gyser", "tt3,tt4"),
        (&["dk-all"], "genre=Horror", "tt3,tt4"),
        (&["dk-all"], "genre=Komedie&skip=1", "tt4,tt5"),
        (&["dk-all"], "skip=12", "tt18,tt19"),
        (&["dk-all"], "skip=500", ""),
        (&["dk-all"], "skip=-1&genre=Gyser", "tt3,tt4"),
        (&["dk-new", "dk-all"], "search=DRUK", "tt1"),
        (&["dk-new", "dk-all"], "search=druk 2020", "tt1"),
        (&["dk-new", "dk-all"], "search=druk+(2020)", "tt1"),
        (&["dk-new", "dk-all"], "search=druk 2019", ""),
        (&["dk-new"], "search=d&skip=1", "tt2"),
        (&["dk-new", "dk-all"], "search=2020", ""),
    ] {
        assert_eq!(ids(rows, extra), want, "{extra}");
    }
    let film: Item = serde_json::from_value(item("tt0133093", "movie", "The Matrix", "1999", &[])).unwrap();
    for (search, want) in [
        ("tt0133093", true),
        ("https://www.imdb.com/title/tt0133093/?ref_=nv", true),
        ("https:/m.imdb.com/title/tt0133093", true),
        ("tt0133094", false),
        ("imdb.com/name/tt0133093", false),
    ] {
        assert_eq!(matches(&film, search), want, "{search}");
    }
    let many = films(PAGE + 5);
    assert_eq!(page(many.iter(), None, 0).len(), PAGE);
}

#[test]
fn cards() {
    let item = |value: Value| serde_json::from_value::<Item>(value).unwrap();
    let full = item(
        json!({ "id": "tt0111161", "tmdb_id": 278, "type": "movie", "name": "En verden udenfor", "poster": "https://p.test/p.jpg",
        "background": "https://p.test/b.jpg", "releaseInfo": "1994", "imdbRating": 9.0, "genres": ["Crime", "Drama"], "description": "To mænd." }),
    );
    assert_eq!(
        card(&full, Some(Kind::Movie)),
        json!({ "id": "tt0111161", "type": "movie", "name": "En verden udenfor", "poster": "https://p.test/p.jpg", "background": "https://p.test/b.jpg",
            "releaseInfo": "1994", "imdbRating": "9.0", "genres": ["Krimi", "Drama"], "description": "To mænd." })
    );
    assert_eq!(
        card(&item(json!({ "id": "tt0068646", "name": "The Godfather", "imdbRating": null })), Some(Kind::Movie)),
        json!({ "id": "tt0068646", "type": "movie", "name": "The Godfather", "poster": "https://images.metahub.space/poster/medium/tt0068646/img" })
    );
    let event = card(&item(json!({ "id": "ufc:2026-11-21", "type": "movie", "name": "UFC 330", "genres": ["UFC"] })), None);
    assert_eq!(event["released"], "2026-11-21T00:00:00.000Z");
    assert_eq!(event["genres"], json!(["UFC"]));
    assert_eq!(card(&item(json!({ "id": "boxing:1234567890", "type": "movie" })), None)["released"], Value::Null);
}

#[test]
fn addon_identity_per_profile() {
    let main = describe(Profile::Main, true, "https://addon.test/assets/logo.png", Vec::new());
    assert_eq!((main["id"].as_str(), main["name"].as_str()), (Some("community.media-manager.private"), Some("Media Manager")));
    assert_eq!(main["idPrefixes"], json!(["tt", "tmdb:", "ufc:", "boxing:", "wwe:", "nxt:", "aew:"]));
    assert_eq!(main["resources"][1]["idPrefixes"], main["idPrefixes"]);
    assert_eq!(main["logo"], "https://addon.test/assets/logo.png");
    for profile in [Profile::Teen, Profile::Kids] {
        let kids = describe(profile, true, "https://addon.test/assets/logo.png", Vec::new());
        assert_eq!((kids["id"].as_str(), kids["name"].as_str()), (Some("community.media-manager.kids"), Some("Media Manager Børn")));
        assert_eq!(kids["idPrefixes"], json!(["tt", "tmdb:"]));
    }
}

#[tokio::test]
async fn a_row_from_the_files() {
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let viewer = Viewer { person: Person { profile: Profile::Kids, ..Default::default() }, ..Default::default() };
    assert_eq!(catalog(&app, &viewer, "movie", "born-pop", "").await.unwrap(), None, "no files yet");
    std::fs::write(settings::path(&app, Profile::Kids), KIDS).unwrap();
    std::fs::write(data::path(&app, Profile::Kids), serde_json::to_string(&*kids().snapshot).unwrap()).unwrap();
    let ids = async |kind: &str, id: &str, extra: &str| {
        let answer = catalog(&app, &viewer, kind, id, extra).await.unwrap()?;
        Some(answer["metas"].as_array().unwrap().iter().map(|meta| meta["id"].as_str().unwrap().to_string()).collect::<Vec<_>>())
    };
    assert_eq!(ids("Børnefilm", "born-pop", "skip=0").await.unwrap(), ["tt0000001"]);
    assert_eq!(ids("movie", "born-search", "search=rasmus").await.unwrap(), ["tt0000001"]);
    assert_eq!(ids("movie", "born-search", "").await.unwrap(), [""; 0]);
    assert_eq!(ids("series", "unge-pop", "").await.unwrap(), [""; 0]);
    assert_eq!(ids("movie", "mm-movies", "").await, None);
}

#[test]
fn the_front_page_has_its_own_order() {
    let settings = LIBRARIES.replacen('{', r#"{"front_page":["new-episodes","dk-all","ready-movies","dk-new"],"#, 1);
    let path = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(&path, settings).unwrap();
    let mut view = danish();
    view.plan = crate::catalog::data::plan::Plan::new(&crate::catalog::settings::load(path.path()).unwrap()).into();
    let filled = HashMap::from([(WATCHLIST, films(1)), (READY_FILMS, films(1))]);
    let got = lines(&listed(&view, Profile::Main, true, 6, &filled));
    let want = ["movie/mm-min-liste/Min liste", "series/mm-min-liste/Min liste", "series/new-episodes/Nye afsnit/home"];
    assert_eq!(got[..3], want);
    let home: Vec<_> = got.iter().filter(|line| line.ends_with("/home")).map(|line| line.split('/').nth(1).unwrap()).collect();
    assert_eq!(home, ["new-episodes", "dk-all", "ready-movies", "dk-new"], "only the ones it names");
}

#[test]
fn a_wide_card_has_its_own_picture() {
    let at = |file: &str| format!("https://image.tmdb.org/t/p/w500/{file}");
    let item = Item {
        id: "tt1".into(),
        name: "N".into(),
        poster: at("p.jpg"),
        wide: at("w.jpg"),
        background: at("b.jpg"),
        logo: at("l.png"),
        ..Default::default()
    };
    let picked = |item: &Item, badge: &str| {
        let meta = wide_card(item, Kind::Movie, "https://addon.test/t", badge);
        (meta["poster"].as_str().unwrap().replace("https://addon.test/t/card/", "card:"), meta["posterShape"] == "landscape")
    };
    assert_eq!(picked(&item, ""), ("card:wide/b.jpg/l.png/N/-.jpg".into(), true));
    assert_eq!(picked(&item, "I dag"), ("card:wide/b.jpg/l.png/N/I%20dag.jpg".into(), true));
    let item = Item { logo: String::new(), ..item };
    assert_eq!(picked(&item, ""), (at("w.jpg"), true), "TMDB's own has the title in it");
    assert_eq!(picked(&item, "I dag"), ("card:wide/b.jpg/-/N/I%20dag.jpg".into(), true));
    let item = Item { wide: String::new(), background: String::new(), ..item };
    assert_eq!(picked(&item, "I dag"), (at("p.jpg"), false));
}

#[tokio::test]
async fn rows_put_together_from_others() {
    let films = |id: &str, count: usize| {
        (0..count)
            .map(|n| json!({ "id": format!("tt{id}{n}"), "type": "movie", "name": "F", "poster": format!("https://image.tmdb.org/t/p/w500/{n}.jpg"), "cinema": n == 1 }))
            .collect::<Vec<_>>()
    };
    let shows = [json!({ "id": "tt90", "type": "series", "name": "S" })];
    let settings = json!({ "front_page": [DANISH, TOP], "libraries": [
        { "id": "e", "name": "Engelske film", "type": "movie", "rows": [{ "id": "english-movies-populre-film-lige-nu", "name": "Populære" }] },
        { "id": "d", "name": "Danske film", "type": "movie", "rows": [{ "id": "danish-movies-nye-danske-film", "name": "Nye" }] },
        { "id": "s", "name": "Danske serier", "type": "series", "rows": [{ "id": "danish-series-nyeste-danske-serier", "name": "Nye" }] }] });
    let folder = tempfile::tempdir().unwrap();
    let app = App::test(folder.path(), |_, _| {});
    let viewer = Viewer { base_url: "https://addon.test/t".into(), ..Default::default() };
    std::fs::write(settings::path(&app, Profile::Main), settings.to_string()).unwrap();
    let catalogs = json!({ "catalogs": {
        "english-movies-populre-film-lige-nu": films("1", 14), "danish-movies-nye-danske-film": films("2", 3), "danish-series-nyeste-danske-serier": shows } });
    std::fs::write(data::path(&app, Profile::Main), catalogs.to_string()).unwrap();

    let home: Vec<String> =
        lines(manifest(&app, &viewer).await["catalogs"].as_array().unwrap()).into_iter().filter(|l| l.ends_with("/home")).collect();
    assert_eq!(
        home,
        ["Danske film/mm-dansk/Nye danske film og serier/home", "movie/mm-top-10/Top 10 lige nu/home"],
        "not the rows they are made of"
    );
    let metas = async |kind: &str, id: &str, extra: &str| {
        catalog(&app, &viewer, kind, id, extra).await.unwrap().unwrap()["metas"].as_array().unwrap().clone()
    };
    let top = metas("movie", TOP, "").await;
    assert_eq!((top.len(), &top[1]["id"], &top[1]["posterShape"]), (10, &json!("tt12"), &json!("square")), "none from the cinemas");
    assert_eq!(top[9]["poster"], "https://addon.test/t/card/top/10/10.jpg.jpg");
    let danish = metas(DANISH_SHELF, DANISH, "").await;
    assert_eq!(
        danish.iter().map(|m| (m["id"].as_str().unwrap(), m["type"].as_str().unwrap())).collect::<Vec<_>>(),
        [("tt20", "movie"), ("tt90", "series"), ("tt21", "movie"), ("tt22", "movie")]
    );
    assert!(metas(DANISH_SHELF, DANISH, "skip=100").await.is_empty());
}
