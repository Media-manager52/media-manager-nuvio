//! Real release names from the old program's tests. `names::parse` is another
//! part, so the facts are written by hand.
use super::*;

mod other_names;

fn film_title(name: &str, year: u16) -> Title {
    Title { name: name.into(), year, ..Default::default() }
}

fn upload(name: &str) -> Release {
    Release { name: name.into(), ..Default::default() }
}

fn movie(id: &str) -> Target {
    Target::parse("movie", id).unwrap()
}

fn part(season: u16, episode: u16) -> Target {
    Target { kind: Kind::Series, id: "tt0386676".into(), season, episode }
}

fn numbers(seasons: &[u16], episodes: &[u16]) -> NameFacts {
    NameFacts { seasons: seasons.into(), episodes: episodes.into(), season_pack: episodes.is_empty(), ..Default::default() }
}

fn danish(facts: NameFacts) -> NameFacts {
    NameFacts { audio: vec!["da".into()], ..facts }
}

fn is_film(title: &Title, name: &str) -> bool {
    let facts = if name.contains("DANiSH") { danish(Default::default()) } else { Default::default() };
    matches(&movie("tmdb:1"), title, &upload(name), &facts)
}

#[test]
fn a_film_is_its_title_and_year() {
    for (title, year, name, want) in [
        ("Logan", 2017, "Logan.2017.1080p.BluRay", true),
        ("Logan", 2017, "Logan.Lucky.2017.1080p.BluRay", false),
        ("Logan", 2017, "Logan.1080p.WEB-DL", false),
        ("Logan", 0, "Logan.2017.1080p.BluRay", false),
        ("Wonder", 2017, "Wonder.Woman.2017.2160p", false),
        ("Barbie", 2023, "Barbie.Skipper.and.the.Big.Babysitting.Adventure.2023.DANiSH.1080p", false),
        ("Pinocchio", 2022, "Pinocchio.A.True.Story.2022.1080p", false),
        ("The Danish Girl", 2015, "The.Danish.Girl.Spin.Off.2015.1080p", false),
        // Editions, languages and the first part belong to the film.
        ("F1", 2025, "F1.The.Movie.2025.2160p", true),
        ("Dune", 2021, "Dune.Part.One.2021.1080p", true),
        ("Dune", 2021, "Dune.Pt.1.2021.1080p", true),
        ("Dune", 2021, "Dune.Part.Two.2024.1080p", false),
        ("World War Z", 2013, "World.War.Z.EXTENDED.2013.1080p", true),
        ("The Third Man", 1949, "The.Third.Man.Criterion.Collection.1949.1080p", true),
        ("Bambi", 1942, "Bambi.DANiSH.1942.1080p", true),
        ("Toy Story", 1995, "Toy.Story.I.1995.720p", true),
        ("Flee", 2021, "Flee.aka.Flugt.2021.DANiSH.1080p", true),
        ("Avatar", 2009, "Avatar.Collectors.Edition.2009.1080p", true),
        ("Logan", 2017, "Logan.1080p.BluRay.DTS.5.1.x264.2017-GRP", true),
        // A Danish upload may carry the film's Danish subtitle.
        ("Barken Margrethe", 1934, "Barken.Margrethe.af.Danmark.1934.DANiSH.1080p", true),
        // Years in titles.
        ("1917", 2019, "1917.2019.1080p", true),
        ("2012", 2009, "2012.2009.1080p", true),
        ("Blade Runner 2049", 2017, "Blade.Runner.2049.2017.1080p", true),
        ("Blade Runner 2049", 2017, "Blade.Runner.1982.2160p", false),
        ("Blade Runner", 1982, "Blade.Runner.2049.2017.1080p", false),
        ("2001: A Space Odyssey", 1968, "2001.A.Space.Odyssey.1968.1080p", true),
        ("2001: A Space Odyssey", 1968, "A.Space.Odyssey.2001.1968.1080p", false),
        // Remakes, and a year too far or without an id.
        ("The Fantastic Four", 1994, "Fantastic.Four.2015.1080p", false),
        ("The Fantastic Four", 1994, "Fantastic.Four.1994.1080p", true),
        ("A Monster Calls", 2016, "A.Monster.Calls.2017.1080p.AMZN.WEB-DL", false),
        // Two films of the same year; longer names lose and gain a "The" freely.
        ("Runner", 2026, "The.Runner.2026.1080p.AMZN.WEB-DL.DDP.5.1.H264-SPWEB", false),
        ("The Runner", 2026, "Runner.2026.1080p.WEB-DL", false),
        ("The Runner", 2026, "The.Runner.2026.1080p.WEB-DL", true),
        ("The Passion of the Christ", 2004, "Passion.of.The.Christ.2004.720p.BluRay.DD.5.1.x264-playHD", true),
        ("Bride of Frankenstein", 1935, "The.Bride.of.Frankenstein.1935.REMUX.1080p", true),
        ("Finding \u{2bb}Ohana", 2021, "Finding.Ohana.2021.1080p.NF.WEB-DL.DDP5.1.H.264-GRP", true),
        ("Spy Kids 3-D: Game Over", 2003, "Spy.Kids.3D.Game.Over.2003.1080p.BluRay.x264-GRP", true),
    ] {
        assert_eq!(is_film(&film_title(title, year), name), want, "{name} for {title} ({year})");
    }
    let lucky = film_title("Lucky", 2026);
    for (name, facts) in [("Lucky.2026.DANiSH.S01E07.1080p", numbers(&[1], &[7])), ("Lucky.2026.Season.1.1080p", numbers(&[1], &[]))] {
        assert!(!matches(&movie("tmdb:1"), &lucky, &upload(name), &facts), "{name}: a series of the same name and year");
    }
}

#[test]
fn every_name_of_the_title_counts() {
    let druk = Title { danish_name: Some("Druk".into()), english_name: Some("Another Round".into()), ..film_title("Druk", 2020) };
    for (name, want) in [
        ("Another.Round.2020.1080p", true),
        ("Druk.2020.DANiSH", true),
        ("Druk.Another.Round.2020.DANiSH.1080p", true),
        ("Druk.Another.Story.2020.1080p", false),
        ("Another.Round.2011.1080p", false),
    ] {
        assert_eq!(is_film(&druk, name), want, "{name}");
    }
}

#[test]
fn other_spellings() {
    for (title, name, want) in [
        ("Forræder: Under kutten", "Forraeder.Under.Kutten.2020", true),
        ("Forræder: Under kutten", "Forræder.Under.Kutten.2020", true),
        ("Forræder: Under kutten", "Forraeder.2020", false),
        ("Forræder", "Forraederne.2020", false),
        ("Hjørring Revyen", "Hjoerring.Revyen.2020", true),
        ("Hjørring Revyen", "Hjorring.Revyen.2020", true),
        ("80 års fødselsdagen", "80.Aars.Foedselsdagen.2020", true),
        ("Mikkel Klint Thorius: 100% Måske", "Mikkel.Klint.Thorius.100.Maaske.2020", true),
        ("Don't Look Up", "Dont.Look.Up.2020", true),
        ("Shōgun", "Shogun.2020", true),
        ("Małgorzata", "Malgorzata.2020", true),
        ("PAW PATROL: LA PELÍCULA", "Paw.Patrol.La.Pelicula.2020", true),
        ("ガンダム", "ガンダム.2020", true),
        ("S.W.A.T.", "SWAT.2020", true),
        ("S.W.A.T.", "S.W.A.T.2020", true),
        ("S.W.A.T.", "Swatting.2020", false),
        ("R.I.P.D. 2", "RIPD.2.2020", true),
        ("The Man from U.N.C.L.E.", "The.Man.from.UNCLE.2020", true),
        ("L.A. Confidential", "LA.Confidential.2020", true),
        ("L.A. Confidential", "L.A.Confidential.2020", true),
        ("Rita & Krokodille", "Rita.og.Krokodille.2020", true),
        ("Rita & Krokodille", "Rita.and.Krokodille.2020", true),
        ("Law & Order", "Law &amp;amp; Order 2020", true),
    ] {
        assert_eq!(is_film(&film_title(title, 2020), name), want, "{name} for {title}");
    }
}

#[test]
fn ids_prove_or_refuse() {
    let title = |imdb: &str, name: &str, year| Title { imdb: Some(imdb.into()), tmdb: Some(263115), ..film_title(name, year) };
    let logan = title("tt3315342", "Logan", 2017);
    let monster = title("tt3416532", "A Monster Calls", 2016);
    for (title, name, imdb, tmdb, want) in [
        (&logan, "Logan.The.Wolverine.2017.German.DL.1080p", "3315342", 0, true),
        (&logan, "Logan.2017.1080p.BluRay", "5439796", 0, false),
        (&logan, "Logan.2017.1080p.BluRay", "0", 0, true),
        (&logan, "Logan.2017.1080p.BluRay", "003315342", 0, true),
        (&logan, "Logan.2017.1080p.BluRay", "tt3315342", 5, false),
        (&logan, "Logan.1080p.BluRay", "", 263115, true),
        (&logan, "Logan.Trilogy.1080p.BluRay", "3315342", 0, false),
        (&logan, "Another.Film.2017.1080p", "3315342", 0, false),
        // A wrong id can hide a remake; one year apart is the same film.
        (&monster, "A.Monster.Calls.2017.1080p", "tt3416532", 0, true),
        (&monster, "A.Monster.Calls.2015.1080p", "tt3416532", 0, true),
        (&monster, "A.Monster.Calls.1994.1080p", "tt3416532", 0, false),
        (&monster, "A.Monster.Calls.2017.1080p", "", 0, false),
    ] {
        let release = Release { imdb: Some(imdb.into()), tmdb: Some(tmdb), ..upload(name) };
        assert_eq!(matches(&movie("tmdb:263115"), title, &release, &NameFacts::default()), want, "{name} {imdb} {tmdb}");
    }
    // The asked id counts when the title page gave none.
    let release = Release { imdb: Some("tt9".into()), ..upload("Logan.2017.1080p") };
    assert!(!matches(&movie("tt3315342"), &film_title("Logan", 2017), &release, &NameFacts::default()));
}

#[test]
fn box_sets_are_not_one_film() {
    for (name, want) in [
        ("Toy.Story.Trilogy.1080p.BluRay", true),
        ("Toy.Story.Collection.1995-2019.2160p", true),
        ("Toy Story Complete Collection 1080p", true),
        ("Toy.Story.1995-2019.1080p", true),
        ("Toy.Story.Quadrilogie.German.DL.1080p", true),
        ("Toy.Story.The.Collection.1995.1080p", true),
        ("Toy.Story.4K.Collection.1995.2160p", true),
        ("Toy.Story.1-4.Collection.1080p.BluRay", true),
        ("Toy.Story.1995.Trilogy.1080p.BluRay", true),
        ("Toy.Story.1995.2019.Collection.1080p", true),
        ("Toy Story (1995) - 2023.12.22 - HD-1080p", false),
        ("Toy Story (1995) - 2023-12-22 - HD-1080p", false),
        ("Toy.Story.1995.1080p.BluRay", false),
        ("Toy.Story.1995.Criterion.Collection.1080p", false),
        ("Toy.Story.The.Criterion.Collection.1995.1080p", false),
        ("Toy Story (1995-1996) DVD", false),
        ("Toy.Story.1995.1080p.from.the.Trilogy.Box-GRP", false),
    ] {
        let release = Release { tmdb: Some(1), ..upload(name) };
        assert_eq!(!matches(&movie("tmdb:1"), &film_title("Toy Story", 1995), &release, &NameFacts::default()), want, "{name}");
    }
    assert!(is_film(&film_title("The Holiday Trilogy", 2020), "The.Holiday.Trilogy.2020.1080p"));
}

#[test]
fn the_right_episode() {
    let example = film_title("Example", 2020);
    let extras = NameFacts { extras: true, ..numbers(&[1], &[]) };
    let half = NameFacts { partial_season: true, ..numbers(&[1], &[]) };
    let half_listed = NameFacts { partial_season: true, ..numbers(&[1], &[1, 2, 3]) };
    let eight: Vec<u16> = (1..=8).collect();
    for (name, facts, episode, want) in [
        ("Example.2020.S01E02.1080p", numbers(&[1], &[2]), 2, true),
        ("Example.2020.S01.E03.1080p", numbers(&[1], &[3]), 2, false),
        ("Example.2020.S02E02.1080p", numbers(&[2], &[2]), 2, false),
        ("Example.2020.S01.1080p", numbers(&[1], &[]), 2, true),
        ("Example.2020.S02.1080p", numbers(&[2], &[]), 2, false),
        ("Example.2020.S01-S03.1080p", numbers(&[1, 2, 3], &[]), 2, true),
        ("Example.2020.S02-S03.1080p", numbers(&[2, 3], &[]), 2, false),
        ("Example.2020.S01E11E12.1080p", numbers(&[1], &[11, 12]), 12, true),
        ("Example.2020.S01E11E12.1080p", numbers(&[1], &[11, 12]), 13, false),
        ("Example.2020.S01E01-E08.1080p", numbers(&[1], &eight), 5, true),
        ("Example.2020.S01E01-E08.1080p", numbers(&[1], &eight), 9, false),
        ("Example.2020.S01.Specials.S00E01E02.1080p", numbers(&[0, 1], &[1, 2]), 2, false),
        ("Example.2020.S01.EXTRAS.1080p", extras, 1, false),
        ("Example.2020.S01.Part.1.1080p", half, 1, false),
        ("Example.2020.S01E01-E03.Part.1.1080p", half_listed, 1, true),
        ("Example.2020.Complete.Series.1080p", NameFacts { complete_series: true, ..Default::default() }, 1, false),
        ("Example.2020.1080p", NameFacts::default(), 1, false),
        ("Different.2020.S01E02.1080p", numbers(&[1], &[2]), 2, false),
    ] {
        assert_eq!(matches(&part(1, episode), &example, &upload(name), &facts), want, "{name} episode {episode}");
    }
}

#[test]
fn the_indexers_own_numbers() {
    let example = film_title("Example", 2020);
    for (name, facts, season, episode, want) in [
        ("Example.2020.S01E11E12.1080p", numbers(&[1], &[11, 12]), Some(1), Some(11), true),
        ("Example.2020.S01E12.1080p", numbers(&[1], &[12]), Some(1), Some(11), false),
        ("Example.2020.S01E12.1080p", numbers(&[1], &[12]), Some(2), Some(12), false),
        ("Example.2020.S01.1080p", numbers(&[1], &[]), Some(1), Some(0), true),
        ("Example.2020.S01-S03.1080p", numbers(&[1, 2, 3], &[]), Some(3), None, true),
    ] {
        let release = Release { season, episode, ..upload(name) };
        assert_eq!(matches(&part(1, 12), &example, &release, &facts), want, "{name} {season:?} {episode:?}");
    }
    // A name without numbers needs both of them, and an id.
    let named = Release { season: Some(1), episode: Some(12), imdb: Some("0386676".into()), ..upload("Example.The.Wedding.1080p") };
    let matched = |release: &Release| matches(&part(1, 12), &example, release, &NameFacts::default());
    assert!(matched(&named));
    assert!(!matched(&Release { episode: None, ..named.clone() }));
    assert!(!matched(&Release { imdb: None, ..named }));
}

#[test]
fn a_series_needs_more_than_its_name() {
    let office = Title { tvdb: Some(73244), ..film_title("The Office", 2005) };
    let two = || numbers(&[1], &[2]);
    let subtitled = NameFacts { subtitles: vec!["da".into()], ..two() };
    for (name, facts, tvdb, want) in [
        ("The.Office.S01E02.1080p", two(), 0, false),
        ("The.Office.S01E02.1080p", two(), 73244, true),
        ("The.Office.S01E02.1080p", two(), 99999, false),
        ("The.Office.2005.S01E02.1080p", two(), 0, true),
        ("The.Office.US.2005.S01E02.1080p", two(), 0, true),
        ("The.Office.Special.2005.S01E02.1080p", two(), 0, false),
        ("The.Office.S01E02.DANiSH.720p.WEB.h264", danish(two()), 0, true),
        ("The.Office.S01E02.DANiSH.SUBS.1080p", subtitled, 0, true),
        ("The.Office.S01E02.DANiSH.720p", danish(two()), 99999, false),
        ("The.Office.Special.S01E02.DANiSH.720p", danish(two()), 0, false),
        ("The.Office.2001.S01E02.DANiSH.720p", danish(two()), 0, false),
        ("The.Office.S01E02.NORDiC.720p", NameFacts { nordic: true, ..two() }, 0, false),
    ] {
        let release = Release { tvdb: Some(tvdb), ..upload(name) };
        assert_eq!(matches(&part(1, 2), &office, &release, &facts), want, "{name} {tvdb}");
    }
}

#[test]
fn real_series_uploads_without_an_id() {
    let named = |name: &str, english: &str, year, language: &str| Title {
        english_name: Some(english.into()),
        original_language: Some(language.into()),
        ..film_title(name, year)
    };
    let dna = || named("DNA", "DNA", 2019, "da");
    let borgen = || named("Borgen", "Borgen (2010)", 2010, "da");
    let kriger = || named("Kriger", "Warrior", 2018, "da");
    let mash = || named("M*A*S*H", "M*A*S*H", 1972, "en");
    let bridgerton = || named("Bridgerton", "Bridgerton", 2020, "en");
    let broadchurch = || named("Broadchurch", "Broadchurch", 2013, "en");
    // The last two: anywhere, and at OldBoys, which has only Danish and Nordic uploads.
    for (title, name, any, oldboys) in [
        (dna(), "DNA.DK.S01E02.1080p.WEBRip.x264-CBFM", true, true),
        (named("DNA", "DNA", 2019, "en"), "DNA.DK.S01E02.1080p.WEBRip.x264-CBFM", false, false),
        (borgen(), "Borgen.(2010).S01.(1080p.NF.WEB-DL.DUAL.DDP5.1.AV1).-.Vialle", true, true),
        (kriger(), "Warrior.AKA.Kriger.2018.S01.1080p.NF.WEB-DL.DD5.1.x264-TrollHD", true, true),
        (kriger(), "Warrior.Nun.2018.S01.1080p.NF.WEB-DL.DD5.1.x264-GRP", false, false),
        (mash(), "MASH.S01.1972.1080p.WEB-DL.H.264-GRP", true, true),
        (bridgerton(), "Bridgerton.S01.NORDiC.1080p.WEB-DL.DDP5.1.Atmos.H.264-BANDOLEROS", false, true),
        (bridgerton(), "Bridgerton.Behind.The.Scenes.S01.NORDiC.1080p.WEB-DL.H.264-GRP", false, false),
        (broadchurch(), "Broadchurch.S01.2013.E02.BluRay.1080p.LPCM2.0.x264-CHD", true, true),
        (broadchurch(), "Broadchurch.S01.2013.E03.BluRay.1080p.LPCM2.0.x264-CHD", false, false),
    ] {
        let facts = crate::names::parse(name);
        assert_eq!(matches(&part(1, 2), &title, &upload(name), &facts), any, "{name}");
        assert_eq!(matches_oldboys(&part(1, 2), &title, &upload(name), &facts), oldboys, "{name} at OldBoys");
    }
}

#[test]
fn programmes_by_date() {
    let title = |aired: &str, language: &str| Title {
        aired_at: Some(aired.into()),
        original_language: Some(language.into()),
        ..film_title("Operation X", 2004)
    };
    let danish_day = title("2026-06-10T00:00:00Z", "da");
    let american = title("2026-06-10T00:00:00Z", "en");
    let afternoon = title("2026-06-10T18:00:00Z", "sv");
    let unknown = Title { aired_at: None, ..danish_day.clone() };
    for (title, name, want) in [
        (&danish_day, "Operation.X.2026.06.10.DANiSH", true),
        (&danish_day, "Operation.X.2004.2026.06.10.DANiSH", true),
        (&danish_day, "Operation.X.2026.06.10.Flaaet.Af.Skat.DANiSH", true),
        (&danish_day, "Operation.X.2026.06.11.DANiSH", false),
        (&danish_day, "Operation.X.2026.06.09.DANiSH", false),
        (&danish_day, "Operation.X.2026.06.10.E01.DANiSH", false),
        (&danish_day, "Operation.X.Extra.2026.06.10.DANiSH", false),
        (&american, "Operation.X.2026.06.10.DANiSH", false),
        (&american, "Operation.X.2026.06.09.DANiSH", false),
        (&afternoon, "Operation.X.2026.06.10.DANiSH", true),
        (&unknown, "Operation.X.2026.06.10.DANiSH", false),
    ] {
        assert_eq!(matches(&part(23, 2), title, &upload(name), &danish(NameFacts::default())), want, "{name} {:?}", title.aired_at);
    }
    // The indexer's own numbers decide when the day is uncertain, not against it.
    let numbered = Release { season: Some(23), episode: Some(2), ..upload("Operation.X.2026.06.09.DANiSH") };
    assert!(matches(&part(23, 2), &american, &numbered, &danish(NameFacts::default())));
    assert!(!matches(&part(23, 2), &danish_day, &numbered, &danish(NameFacts::default())));
}

#[test]
fn programmes_by_year_and_number() {
    let title = |first: u16, aired: &str| Title {
        aired_at: Some(aired.into()),
        original_language: Some("da".into()),
        ..film_title("Operation X", first)
    };
    let yearly = title(2004, "2026-06-10T00:00:00Z");
    for (title, season, name, episodes, want) in [
        (&yearly, 23, "Operation.X.S2026E02.DANiSH", vec![2], true),
        (&yearly, 23, "Operation.X.S2026E03.DANiSH", vec![3], false),
        (&yearly, 23, "Operation.X.S2025E02.DANiSH", vec![2], false),
        (&yearly, 23, "Operation.X.S2026E01-E02.DANiSH", vec![1, 2], false),
        (&yearly, 23, "Operation.X.S2026E02.2026.06.10.DANiSH", vec![2], false),
        (&yearly, 23, "Operation.X.Extra.S2026E02.DANiSH", vec![2], false),
        (&yearly, 23, "Operation.X.S2026.DANiSH", vec![], false),
        // Not one season a year: the second of two in 2026, a skipped year, and
        // a season that began the year before.
        (&title(2026, "2026-10-10T00:00:00Z"), 2, "Operation.X.S2026E02.DANiSH", vec![2], false),
        (&title(2004, "2026-06-10T00:00:00Z"), 20, "Operation.X.S2026E02.DANiSH", vec![2], false),
        (&title(2025, "2026-01-03T00:00:00Z"), 1, "Operation.X.S2026E02.DANiSH", vec![2], false),
        (&title(2026, "2026-06-10T00:00:00Z"), 1, "Operation.X.S2026E02.DANiSH", vec![2], true),
        (&Title { aired_at: None, ..yearly.clone() }, 23, "Operation.X.S2026E02.DANiSH", vec![2], false),
    ] {
        // The same answer whether or not `names::parse` reads a year as a season.
        for facts in [NameFacts::default(), numbers(&[name.split(".S").nth(1).unwrap()[..4].parse().unwrap()], &episodes)] {
            assert_eq!(matches(&part(season, 2), title, &upload(name), &danish(facts)), want, "{name} season {season}");
        }
    }
}

#[test]
fn wrestling_events() {
    let crown = film_title("WWE Crown Jewel 2026", 2026);
    let revolution = film_title("AEW Revolution 2026", 2026);
    let slam = film_title("WWE SummerSlam 2026: Sunday", 2026);
    let main_event = film_title("WWE Saturday Night's Main Event 2026", 2026);
    for (id, title, name, want) in [
        ("tt44954660", &crown, "WWE.Crown.Jewel.2026.NF.iNT.1080p.WEB.H.265-HEEL", true),
        ("tt44954660", &crown, "WWE.Crown.Jewel.2026.Post.Show.1080p.WEB.h264-HEEL", false),
        ("tt44954660", &crown, "WWE.Crown.Jewel.2026.Kickoff.720p.WEB.h264-HEEL", false),
        ("tt44954660", &crown, "WWE.Countdown.to.Crown.Jewel.2026.1080p.WEB.h264-HEEL", false),
        ("tt44954660", &crown, "WWE.Crown.Jewel.2025.1080p.WEB.h264-HEEL", false),
        ("tt1", &revolution, "AEW.Revolution.2026.Zero.Hour.1080p.WEB.h264-TRILLERtV", false),
        ("tt1", &revolution, "AEW.Revolution.2026.PPV.with.Zero.Hour.1080p.WEB.h264-MyAEW", true),
        ("tt1", &revolution, "AEW.Revolution.2026.Buy.In.720p.WEB.h264-GRP", false),
        ("tt1", &slam, "WWE.SummerSlam.Sunday.2026.1080p.WEB", true),
        ("tt1", &slam, "WWE.SummerSlam.2026.Sunday.1080p", true),
        ("tt1", &slam, "WWE.SummerSlam.Saturday.2026.1080p", false),
        ("tt1", &slam, "WWE.SummerSlam.Sunday.2025.1080p", false),
        ("tt1", &slam, "WWE.SummerSlam.Sunday.1080p", false),
        ("tt1", &slam, "SummerSlam.WWE.Sunday.2026.1080p", false),
        ("wwe:2026-05-23", &main_event, "WWE.Saturday.Nights.Main.Event.2026.05.23.YT.WEB.H264-RBB", true),
        ("wwe:2026-05-23", &main_event, "WWE Saturday Nights Main Event 2026 05 24 1080p WEB", true),
        ("wwe:2026-05-23", &main_event, "WWE.Saturday.Nights.Main.Event.2026.07.18.WEB.H264-RBB", false),
        ("wwe:2026-05-23-2", &main_event, "WWE.Saturday.Nights.Main.Event.2026.07.18.WEB.H264-RBB", false),
    ] {
        assert_eq!(matches(&movie(id), title, &upload(name), &NameFacts::default()), want, "{name}");
    }
    assert!(is_film(&film_title("Example", 2026), "Example.2026.Post.Show.1080p.WEB-DL"), "only events have extras");
}

#[test]
fn wrestling_shows_by_air_date() {
    let show = |name: &str, aired: &str| Title { aired_at: Some(aired.into()), ..film_title(name, 1999) };
    let smackdown = show("WWE Friday Night SmackDown", "2026-11-28T04:00:00.000Z");
    let raw = Title { original_name: Some("WWE Monday Night RAW".into()), ..show("Raw", "2026-11-24T04:00:00.000Z") };
    let dated = show("WWE Monday Night RAW", "2027-01-04T00:00:00.000Z");
    for (title, name, want) in [
        (&smackdown, "WWE.SmackDown.2026.11.27.1080p.WEB.h264-HEEL", true),
        (&smackdown, "WWE.Friday.Night.Smackdown.2026.11.27.1080p.WEB-DL.MULTi-SkY", true),
        (&smackdown, "WWE.Friday.Night.SmackDown.2026.11.28.1080p.WEB.h264-HEEL", true),
        (&smackdown, "WWE.SmackDown.2026.11.20.1080p.WEB.h264-HEEL", false),
        (&smackdown, "WWE.Monday.Night.RAW.2026.11.27.1080p.WEB.h264-HEEL", false),
        (&smackdown, "WWE.SmackDown.2026.11.27.Pre.Show.1080p.WEB.h264-HEEL", false),
        (&smackdown, "WWE.Main.Event.SmackDown.Extra.Words.2026.11.27.1080p.WEB-HEEL", false),
        (&smackdown, "WWE.SmackDown.LowDown.2026.11.27.1080p.WEB.h264-HEEL", false),
        (&smackdown, "WWE.SmackDown.Live.2026.11.27.1080p.WEB.h264-HEEL", false),
        (&raw, "WWE.RAW.2026.11.23.NF.iNT.1080p.WEB-DL.HFR.H.265-PNiX", true),
        (&raw, "WWE.Monday.Night.RAW.2026.11.23.480p.WEBRip.H.264-Star", true),
        (&raw, "WWE.RAW.2026.11.16.1080p.WEB.h264-HEEL", false),
        (&dated, "WWE.RAW.2027.01.04.1080p.WEB.h264-HEEL", true),
    ] {
        assert_eq!(matches(&part(28, 48), title, &upload(name), &NameFacts::default()), want, "{name}");
    }
    let numbered = Release { imdb: Some("0386676".into()), ..upload("WWE.Friday.Night.SmackDown.S28E48.1080p.WEB.h264-GRP") };
    assert!(matches(&part(28, 48), &smackdown, &numbered, &numbers(&[28], &[48])));
    // Season 20 was 2018; the indexer calls 2019 season 20.
    let undated = Title { aired_at: None, ..smackdown.clone() };
    let shifted = Release {
        imdb: Some("0386676".into()),
        season: Some(20),
        episode: Some(47),
        ..upload("WWE.Friday.Night.Smackdown.2019.11.22.HDTV.x264-NWCHD")
    };
    assert!(!matches(&part(20, 47), &undated, &shifted, &NameFacts::default()));
    let other = Release { imdb: Some("0000001".into()), ..upload("WWE.SmackDown.2026.11.27.1080p.WEB.h264-HEEL") };
    assert!(!matches(&part(28, 48), &smackdown, &other, &NameFacts::default()));
}

#[test]
fn ufc_cards() {
    let numbered = "UFC 322: Della Maddalena vs. Makhachev";
    let acosta = "UFC Fight Night: Cortes-Acosta vs. Walker";
    let stirling = "UFC Fight Night: Procházka vs. Stirling";
    let espn = "UFC on ESPN: Taira vs. Park";
    for (title, name, want) in [
        (numbered, "UFC.322.PPV.Jack.Della.Maddalena.vs.Islam.Makhachev.1080p.WEB.h264-Star", true),
        (numbered, "UFC.322.Early.Prelims.720p.WEB.H264-RBB", true),
        (numbered, "UFC.322.Embedded-Vlog.Series-Episode.6.1080p.WEB.h264-Star", false),
        (numbered, "UFC.322.Press.Conference.1080p.WEB.h264-Star", false),
        (numbered, "UFC.322.Ceremonial.Weigh-Ins.1080p.WEB.h264-Star", false),
        (numbered, "UFC.3220.Something.1080p", false),
        (numbered, "UFC.Fight.Night.322.Someone.vs.Other.1080p.WEB-FBB", false),
        (numbered, "UFC.32.1080p.WEB-FBB", false),
        (acosta, "UFC.Fight.Night.293.Cortes-Acosta.vs.Walker.Prelims.WEB.H264-RBB", true),
        (acosta, "UFC.Fight.Night.Cortes.Acosta.vs.Walker.1080p.WEB.h264-GRP", true),
        (acosta, "UFC.Fight.Night.294.Prochazka.vs.Stirling.WEB-DL.H.264-FBB", false),
        (acosta, "UFC.Fight.Night.293.Pre-Show.HDTV.H264-RBB", false),
        (acosta, "UFC.293.Cortes-Acosta.vs.Walker.WEB-DL.H264-FBB", false),
        (stirling, "UFC.Fight.Night.294.Prochazka.vs.Stirling.WEB-DL.H.264-FBB", true),
        (stirling, "UFC.Fight.Night.Procházka.vs.Stirling.1080p.WEB.h264-GRP", true),
        ("UFC Fight Night: Rosas Jr. vs. Barcelos", "UFC.Fight.Night.291.Rosas.Jr.vs.Barcelos.1080p.WEB.h264-GRP", true),
        (espn, "UFC.on.ESPN.70.Taira.vs.Park.1080p.WEB.h264-GRP", true),
        (espn, "UFC.Fight.Night.Taira.vs.Park.Prelims.720p.WEB.h264-GRP", true),
        (espn, "UFC.on.ABC.9.Taira.vs.Park.1080p.WEB.h264-GRP", false),
        (espn, "UFC.322.Taira.vs.Park.1080p.WEB.h264-GRP", false),
        ("UFC Freedom 250", "UFC.Freedom.250.Topuria.vs.Gaethje.PPV.1080p.WEB.h264-TRUMP", true),
        ("UFC Freedom 250", "UFC.Freedom.25.Topuria.vs.Gaethje.1080p", false),
        ("UFC Freedom 250", "UFC.334.Gane.vs.Hokit.1080p.WEB-DL", false),
        ("UFC: Fight Night 7", "UFC.Fight.Night.7.DVDRip.x264-GRP", true),
        ("UFC: Fight Night 7", "UFC.Fight.Night.70.DVDRip.x264-GRP", false),
        ("UFC Fight Night", "UFC.Fight.Night.70.DVDRip.x264-GRP", false),
    ] {
        let got = matches(&movie("ufc:2025-11-15"), &film_title(title, 2025), &upload(name), &NameFacts::default());
        assert_eq!(got, want, "{name} for {title}");
    }
    let dated = upload("UFC.Fight.Night.2024.03.02.Cortes-Acosta.vs.Walker.1080p");
    assert!(!matches(&movie("ufc:2025-11-15"), &film_title(acosta, 2025), &dated, &NameFacts::default()), "an earlier fight");
}

#[test]
fn boxing_by_fighters() {
    let fight = film_title("Canelo Álvarez vs. Christian Mbilli", 2026);
    for (name, want) in [
        ("Boxing.2026.10.31.Canelo.Alvarez.vs.Christian.Mbilli.1080p.WEB.h264-VERUM", true),
        ("Boxing.2026.11.01.Canelo.Alvarez.vs.Christian.Mbilli.720p.WEB.h264-VERUM", true),
        ("Boxing.2026.05.02.Canelo.Alvarez.vs.Christian.Mbilli.720p.WEB.h264-VERUM", false),
        ("Canelo.Alvarez.vs.Christian.Mbilli.2026.1080p.NF.WEB-DL.DDP5.1.H.264-GRP", true),
        ("Canelo.Alvarez.vs.Christian.Mbilli.2024.1080p.NF.WEB-DL.DDP5.1.H.264-GRP", false),
        ("DAZN.Boxing.Alvarez.vs.Mbilli.2026.1080p.WEB.h264-GRP", true),
        ("Zuffa.Boxing.13.Canelo.Alvarez.vs.Christian.Mbilli.1080p.WEB.h264-GRP", true),
        ("Boxing.2026.10.31.Canelo.Alvarez.vs.Christian.Mbilli.Press.Conference.1080p", false),
        ("Boxing.2026.10.31.Canelo.Alvarez.vs.William.Scull.1080p.WEB.h264-VERUM", false),
        ("Canelo.Alvarez.Mbilli.Highlights.2026.1080p", false),
    ] {
        assert_eq!(matches(&movie("boxing:2026-10-31"), &fight, &upload(name), &NameFacts::default()), want, "{name}");
    }
    let numbered = Title { aired_at: Some("2026-10-31T12:00:00Z".into()), ..fight.clone() };
    for (name, want) in [
        ("Boxing.2026.10.31.Canelo.Alvarez.vs.Christian.Mbilli.1080p.WEB.h264-VERUM", true),
        ("Boxing.2026.05.02.Canelo.Alvarez.vs.Christian.Mbilli.720p.WEB.h264-VERUM", false),
    ] {
        assert_eq!(matches(&movie("boxing:3002"), &numbered, &upload(name), &NameFacts::default()), want, "{name}");
        assert!(!matches(&movie("boxing:3002"), &fight, &upload(name), &NameFacts::default()), "no known day: {name}");
    }
    let court = upload("Divorce.Court.S20E01.Alvarez.vs.Mbilli.1080p.HULU.WEB-DL.AAC2.0.H.264-QOQ");
    assert!(!matches(&movie("boxing:2026-10-31"), &fight, &court, &numbers(&[20], &[1])));
    for (id, title) in [("boxing:latest", "Canelo Álvarez vs. Christian Mbilli"), ("boxing:2026-10-31", "Canelo Night")] {
        let name = upload("Boxing.2026.10.31.Canelo.Alvarez.vs.Christian.Mbilli.1080p");
        assert!(!matches(&movie(id), &film_title(title, 2026), &name, &NameFacts::default()), "{id} {title}");
    }
}
