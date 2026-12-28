use super::*;

fn target(kind: Kind, id: &str, season: u16, episode: u16) -> Target {
    Target { kind, id: id.into(), season, episode }
}

fn text(requests: &[Request]) -> Vec<String> {
    let one = |r: &Request| r.params.iter().fold(r.mode.to_string(), |text, (name, value)| format!("{text}&{name}={value}"));
    requests.iter().map(one).collect()
}

fn takes(names: &str) -> Vec<String> {
    names.split(' ').filter(|n| !n.is_empty()).map(String::from).collect()
}

#[test]
fn a_film_by_the_ids_the_indexer_takes() {
    let klaus = Title { name: "Klaus".into(), year: 2019, tmdb: Some(508965), tvdb: Some(1), ..Default::default() };
    for (movie, want) in [
        ("q imdbid tmdbid tvdbid year", "movie&q=Klaus&imdbid=4729430&tmdbid=508965&year=2019"),
        ("imdbid", "movie&imdbid=4729430"),
        ("q", "movie&q=Klaus"),
        ("genre", "search&q=Klaus 2019&cat=2000"),
        ("", "search&q=Klaus 2019&cat=2000"),
    ] {
        let modes = Modes { movie: takes(movie), series: vec![] };
        assert_eq!(text(&requests(&target(Kind::Movie, "tt4729430", 0, 0), &klaus, &modes)), [want], "{movie}");
    }
}

#[test]
fn the_season_before_the_episode() {
    let title = Title { name: "Rivalerne".into(), year: 2026, tvdb: Some(481455), ..Default::default() };
    let all = Modes { movie: vec![], series: takes("q tvdbid season ep year") };
    let none = Modes { movie: vec![], series: vec![] };
    let ask = |season, episode, modes: &Modes| text(&requests(&target(Kind::Series, "tmdb:9", season, episode), &title, modes));
    let common = "tvsearch&q=Rivalerne&tvdbid=481455";
    assert_eq!(ask(1, 4, &all), [format!("{common}&season=1&year=2026"), format!("{common}&season=1&ep=4&year=2026")]);
    assert_eq!(ask(1, 4, &none), ["search&q=Rivalerne S01&cat=5000", "search&q=Rivalerne S01E04&cat=5000"]);
    // Specials have no packs.
    assert_eq!(ask(0, 2, &all), [format!("{common}&season=0&ep=2&year=2026")]);
}

#[test]
fn names_are_written_as_uploads_write_them() {
    for (name, first, second) in [
        ("Forræder: Under kutten", "Forraeder Under kutten", "Forraeder Under kutten"),
        ("Søndergaard", "Soendergaard", "Sondergaard"),
        ("Hjørring å Ärlig", "Hjoerring aa Aerlig", "Hjorring a Arlig"),
        ("Don’t Look Up", "Dont Look Up", "Dont Look Up"),
        ("Amélie & Śląsk", "Amelie Slask", "Amelie Slask"),
        ("Ōkami", "Okami", "Okami"),
        ("ガンダム", "ガンダム", "ガンダム"),
    ] {
        assert_eq!((scene_spelling(name).as_str(), single_letters(name).as_str()), (first, second), "{name}");
    }
    let title = Title { name: "千と千尋の神隠し".into(), english_name: Some("Spirited Away".into()), ..Default::default() };
    assert_eq!(search_name(&title), "Spirited Away");
}

#[test]
fn sports_are_asked_for_as_they_are_uploaded() {
    for (id, name, year, want) in [
        ("tt1", "UFC 322: Della Maddalena vs. Makhachev", 2025, "UFC 322"),
        ("ufc:2026-11-21", "UFC Fight Night: Cortes-Acosta vs. Walker", 2026, "UFC Fight Night acosta walker"),
        ("tt1", "UFC Fight Night: Procházka vs. Stirling", 2026, "UFC Fight Night prochazka stirling"),
        ("tt1", "UFC Fight Night: Rosas Jr. vs. Barcelos", 2026, "UFC Fight Night rosas barcelos"),
        ("tt1", "UFC on ESPN: Taira vs. Park", 2025, "UFC taira park"),
        ("tt1", "UFC Freedom 250", 2026, "UFC freedom 250"),
        ("tt1", "UFC: Fight Night 7", 2006, "UFC Fight Night 7"),
        ("tt1", "UFC Fight Night", 2006, "UFC Fight Night 2006"),
        ("wwe:x", "WWE Crown Jewel", 2026, "WWE Crown Jewel 2026"),
        ("tt1", "AEW Revolution 2026", 2026, "AEW Revolution 2026"),
        ("boxing:2026-10-31", "Canelo Álvarez vs. Christian Mbilli", 2026, "alvarez mbilli"),
    ] {
        let title = Title { name: name.into(), year, ..Default::default() };
        let category = if id.starts_with("boxing") { "5000,2000" } else { "5000" };
        let got = text(&requests(&target(Kind::Movie, id, 0, 0), &title, &Modes::default()));
        assert_eq!(got, [format!("search&q={want}&cat={category}")], "{name}");
    }
    assert!(!is_sport(&target(Kind::Movie, "tmdb:5", 0, 0), &Title { name: "The UFC Story".into(), ..Default::default() }));
}

#[test]
fn weekly_wrestling_by_date_the_american_one_first() {
    let mut title = Title { name: "Raw".into(), original_name: Some("WWE Friday Night SmackDown".into()), ..Default::default() };
    let show = target(Kind::Series, "tt0227972", 27, 48);
    assert!(!is_sport(&show, &title));
    title.aired_at = Some("2026-11-28T01:00:00Z".into());
    let ask = |title: &Title| text(&requests(&show, title, &Modes::default()));
    assert_eq!(ask(&title), ["search&q=WWE SmackDown 2026 11 27&cat=5000", "search&q=WWE SmackDown 2026 11 28&cat=5000"]);
    title.aired_at = Some("2026-11-27T20:00:00Z".into());
    assert_eq!(ask(&title), ["search&q=WWE SmackDown 2026 11 27&cat=5000"]);
    // A date without a time is saved as midnight UTC.
    title.aired_at = Some("2026-11-28T00:00:00Z".into());
    assert_eq!(ask(&title), ["search&q=WWE SmackDown 2026 11 27&cat=5000", "search&q=WWE SmackDown 2026 11 28&cat=5000"]);
    // Every series has a date; only these shows are uploaded by it.
    title.original_name = None;
    assert_eq!(ask(&title), ["tvsearch&q=Raw&season=27", "tvsearch&q=Raw&season=27&ep=48"]);
}

#[test]
fn a_very_short_name_is_not_searched_alone() {
    let it = Title { name: "It".into(), year: 2017, tvdb: Some(5), ..Default::default() };
    let ask = |kind, title: &Title, movie: &str, series: &str| {
        let season = u16::from(kind == Kind::Series);
        text(&requests(&target(kind, "tt1396484", season, season), title, &Modes { movie: takes(movie), series: takes(series) }))
    };
    assert_eq!(ask(Kind::Movie, &it, "q imdbid", ""), ["movie&q=It 2017&imdbid=1396484"]);
    let no_year = Title { year: 0, ..it.clone() };
    assert_eq!(ask(Kind::Movie, &no_year, "q imdbid", ""), ["movie&imdbid=1396484"]);
    // Episodes carry no year, so the number of the series has to do.
    assert_eq!(ask(Kind::Series, &it, "", "q tvdbid season ep"), ["tvsearch&tvdbid=5&season=1", "tvsearch&tvdbid=5&season=1&ep=1"]);
}
