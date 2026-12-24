//! The old program's rules, as tables of names and the cards they give.
use super::*;
use crate::model::{Kind, Measured, NameFacts, Person, Profile, Release, Resolution};

mod real;

const GB: u64 = 1 << 30;

/// A choice with the facts these tests need from its name (`names::parse` has
/// its own tests).
fn copy(name: &str) -> Candidate {
    let low = name.to_lowercase();
    let has = |tags: &[&str]| tags.iter().any(|t| low.contains(t));
    let first = |table: &[(&str, &str)]| table.iter().find(|(tag, _)| low.contains(tag)).map(|(_, word)| word.to_string());
    let list = |table: &[(&str, &str)]| table.iter().filter(|(tag, _)| low.contains(tag)).map(|(_, code)| code.to_string()).collect();
    let nordic_audio = has(&["nordic.eng"]);
    let episodes = low.matches("e0").count();
    Candidate {
        id: name.into(),
        release: Release { name: name.into(), ..Default::default() },
        facts: NameFacts {
            resolution: match () {
                _ if has(&["2160p"]) => Resolution::P2160,
                _ if has(&["1080p", "1080i"]) => Resolution::P1080,
                _ if has(&["720p"]) => Resolution::P720,
                _ if has(&["480p", "576p"]) => Resolution::Sd,
                _ => Resolution::Unknown,
            },
            source: first(&[("remux", "Remux"), ("bluray", "BluRay"), ("webrip", "WEBRip"), ("web", "WEB-DL"), ("hdtv", "HDTV")]),
            dolby_vision: has(&[".dv."]),
            hdr10: has(&[".hdr."]),
            hdr10_plus: has(&["hdr10plus"]),
            three_d: has(&[".3d.", "sbs"]),
            cam: has(&[".cam."]),
            audio: list(&[("dkdub", "da"), (".danish.", "da"), ("english", "en"), ("german", "de"), ("french", "fr"), ("multi", "multi")]),
            subtitles: list(&[("dansub", "da")]),
            nordic_audio,
            nordic: has(&["nordic"]) && !nordic_audio,
            audio_format: first(&[
                ("truehd", "TrueHD"),
                ("dts-hd.ma", "DTS-HD MA"),
                ("dts", "DTS"),
                ("ddp", "EAC3"),
                ("eac3", "EAC3"),
                ("ac3", "AC3"),
                ("aac", "AAC"),
            ]),
            seasons: if has(&[".s01"]) { vec![1] } else { vec![] },
            episodes: (1..=episodes as u16).collect(),
            season_pack: has(&[".s01."]) && episodes == 0,
            complete_series: has(&["complete.series"]),
            partial_season: has(&[".part."]),
            ..Default::default()
        },
        ..Default::default()
    }
}

impl Candidate {
    fn gb(mut self, gb: u64) -> Self {
        self.release.size = gb * GB;
        self
    }
    /// The indexer lists these subtitles.
    fn subs(mut self, codes: &[&str]) -> Self {
        self.release.subtitles = strings(codes);
        self
    }
    /// The indexer lists this speech.
    fn audio(mut self, codes: &[&str]) -> Self {
        self.release.audio = strings(codes);
        self
    }
    fn ready(mut self) -> Self {
        self.ready = Some(format!("nuvio/{}/film.mkv", self.id));
        self
    }
    fn library(mut self) -> Self {
        self.library = true;
        self.ready()
    }
    /// Only the languages, as from another episode of the pack.
    fn measured(mut self, audio: &[&str], subtitles: &[&str]) -> Self {
        self.measured = Some(Measured { audio: strings(audio), subtitles: strings(subtitles), ..Default::default() });
        self
    }
    fn read(mut self, change: impl FnOnce(&mut Measured)) -> Self {
        let m = self.measured.get_or_insert_default();
        (m.width, m.height) = (1920, 1080);
        change(m);
        self
    }
    fn profile_5(self) -> Self {
        self.read(|m| (m.width, m.height, m.dolby_vision) = (3840, 2160, Some(5)))
    }
}

fn strings(codes: &[&str]) -> Vec<String> {
    codes.iter().map(|c| c.to_string()).collect()
}

fn adult() -> Viewer {
    Viewer { base_url: "https://addon.test/token".into(), ..Default::default() }
}
fn child() -> Viewer {
    with(|p| p.profile = Profile::Kids)
}
fn with(change: impl FnOnce(&mut Person)) -> Viewer {
    let mut viewer = adult();
    change(&mut viewer.person);
    viewer
}
fn film() -> Target {
    Target { kind: Kind::Movie, id: "tt1".into(), season: 0, episode: 0 }
}
fn episode(episode: u16) -> Target {
    Target { kind: Kind::Series, id: "tt2".into(), season: 1, episode }
}
fn english() -> Title {
    Title { name: "Film".into(), original_language: Some("en".into()), ..Default::default() }
}

fn order(viewer: &Viewer, target: &Target, list: &[Candidate]) -> Vec<String> {
    rank(viewer, target, &english(), list.to_vec()).into_iter().map(|c| c.id).collect()
}
/// The part after the last dash of each name, shown or not: "A B C".
fn letters(viewer: &Viewer, target: &Target, list: &[Candidate]) -> String {
    let Ranking { shown, rest } = rank_all(viewer, target, &english(), list.to_vec());
    shown
        .into_iter()
        .chain(rest)
        .map(|c| c.id)
        .collect::<Vec<_>>()
        .iter()
        .map(|n| n.rsplit('-').next().unwrap().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}
/// The two texts of every card on the TV.
fn screen(viewer: &Viewer, target: &Target, list: &[Candidate]) -> Vec<(String, String)> {
    let ranked = rank(viewer, target, &english(), list.to_vec());
    cards(viewer, target, &english(), &ranked).into_iter().map(|c| (c.name, c.title)).collect()
}
fn names(viewer: &Viewer, target: &Target, list: &[Candidate]) -> Vec<String> {
    screen(viewer, target, list).into_iter().map(|(name, _)| name).collect()
}
fn text(viewer: &Viewer, target: &Target, c: &Candidate) -> (String, String) {
    let card = card(viewer, target, &english(), c);
    (card.name, card.title)
}

#[test]
fn a_library_card_looks_as_it_always_has() {
    let mut file = copy("Film (2013) [1080p] BluRay Remux.mkv").gb(20).library().measured(&["en", "es"], &["da", "en"]);
    file.measured.as_mut().unwrap().audio_format = Some("ac3".into());
    let card = card(&adult(), &film(), &english(), &file);
    assert_eq!(card.name, "⚡ Klar · 1080p");
    assert_eq!(
        card.title,
        "I dit bibliotek · Engelsk og spansk tale · Danske undertekster\nDolby Digital · Blu-ray i fuld kvalitet · 20 GB"
    );
    assert_eq!(card.url, format!("https://addon.test/token/usenet/{}", file.id));
    assert_eq!(
        card.hints,
        serde_json::json!({"notWebReady": true, "filename": "Film (2013) [1080p] BluRay Remux.mkv", "videoSize": 20 * GB, "bingeGroup": "media-manager-1080p"})
    );
}

#[test]
fn card_texts() {
    for (c, name, body) in [
        (
            copy("Show.S01.2160p.NF.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-HONE").gb(62),
            "4K Dolby Vision",
            "Dolby Atmos 5.1 · Streamingtjeneste · Hele sæsonen i én pakke · 62 GB",
        ),
        (copy("Movie.1080p").audio(&["en", "de", "fr", "es"]).subs(&["en", "de"]), "1080p", "Engelsk tale (+3 sprog)"),
        (copy("Inside.Out.2.2024.DANiSH.HDR.2160p.WEB.H265-TOOSA"), "4K HDR", "Dansk tale\nStreamingtjeneste"),
        (copy("Movie.2024.1080p.WEB-DL.DKDUB.DDP5.1-GRP"), "1080p", "Dansk tale\nDolby Digital+ 5.1 · Streamingtjeneste"),
        (copy("Movie.2024.1080p.BluRay.AC3").audio(&["en", "de", "da"]), "1080p", "Dansk tale\nDolby Digital · Blu-ray"),
        (
            copy("Frozen.2013.NORDiC.ENG.2160p.BluRay.TrueHD.7.1.Atmos.x265-NorTekst"),
            "4K",
            "Engelsk og måske dansk tale · Sandsynligvis danske undertekster\nDolby Atmos 7.1 · Blu-ray",
        ),
        (copy("The.Girl.2015.1080p.BluRay.DTS-GRP"), "1080p", "DTS · Blu-ray"),
        (copy("Film.2020.1080p.WEBRip.HDR10Plus.NORDiC"), "1080p HDR10+", "Sandsynligvis danske undertekster\nOptaget fra streaming"),
        (copy("Film.2020.DANSUB.1080p").subs(&["en"]), "1080p", "Måske danske undertekster"),
        (copy("Film.2020.CAM.x264"), "Ukendt kvalitet", "Filmet i biografen"),
        (copy("Show.S01E01.1080i.HDTV"), "1080i", "Optaget fra tv"),
        (copy("Film.2021.GERMAN.1080p.WEB-B"), "1080p", "Kun tysk tale\nStreamingtjeneste"),
        (copy("Film.2021.3D.HSBS.1080p.BluRay-A"), "1080p", "3D-udgave, kræver 3D-tv\nBlu-ray"),
        (copy("Film.2002.2160p.WEB-DL.DV.H265").profile_5(), "4K Dolby Vision", "Kræver Dolby Vision-tv\nStreamingtjeneste"),
        (copy("UFC.322.Early.Prelims.720p.WEB.H264-RBB"), "🥊 Early Prelims · 720p", "Streamingtjeneste"),
        (copy("Show.S01.Part.1.1080p"), "1080p", "En del af sæsonen i én pakke"),
        (copy("Show.S01E01E02.1080p"), "1080p", "Flere afsnit i én pakke"),
        (copy("Show.Complete.Series.1080p"), "1080p", "Hele serien i én pakke"),
    ] {
        assert_eq!(text(&adult(), &episode(1), &c), (name.into(), body.into()), "{}", c.id);
    }
}

#[test]
fn speech_and_sound() {
    for (name, speech, sound) in [
        ("Show.S01E01.2160p.NF.WEB-DL.DV.HDR.DDP.Atmos.5.1.English-HONE", "Engelsk tale", "Dolby Atmos 5.1"),
        ("Monster.Story.S01E01.MULTi.DV.2160p.WEB.H265-HiggsBoson", "Flere sprog", ""),
        ("Movie.2020.1080p.BluRay.DUAL.DTS-HD.MA.5.1-X", "To sprog", "DTS-HD 5.1"),
        ("The.Job.2003.1080p.BluRay.English.MULTi.AC3.5.1-GRP", "Engelsk tale (+ flere sprog)", "Dolby Digital 5.1"),
        ("Movie.2020.1080p.WEB-DL.English.German.EAC3-GRP", "Engelsk og tysk tale", "Dolby Digital+"),
        ("The.Son.S01.GERMAN.DL.2160p.DV.HDR.WEB.H265-FX", "Tysk tale + originalsprog", ""),
        ("Movie.2020.GERMAN.ML.1080p.BluRay.x264-GRP", "Tysk tale (+ flere sprog)", ""),
        ("Movie.2020.German.1080p.WEB-DL.x264-GRP", "Tysk tale", ""),
        // "2015.1080p" is no 5.1.
        ("The.Girl.2015.1080p.BluRay.TrueHD7.1", "", "Dolby TrueHD 7.1"),
        ("The.Girl.2015.1080p.BluRay.DTS", "", "DTS"),
        ("Movie.2021.2160p.TrueHD.Atmos.7.1.4", "", "Dolby Atmos 7.1.4"),
    ] {
        let facts = Facts::read(&adult(), &film(), &english(), &copy(name));
        assert_eq!((facts.speech_text.as_str(), facts.sound.as_str()), (speech, sound), "{name}");
    }
    // The file's codec decides, but only the name tells which kind of it.
    for (name, codec, channels, want) in [
        ("Movie.DTS", "aac", 2, "AAC stereo"),
        ("Movie.DTS-HD.MA.5.1", "dts", 8, "DTS-HD 7.1"),
        ("Movie.DTS-HD.MA.5.1", "ac3", 6, "Dolby Digital 5.1"),
        ("Movie.DDP5.1.Atmos.x", "eac3", 6, "Dolby Atmos 5.1"),
        ("Movie.Atmos.x", "aac", 6, "AAC 5.1"),
        ("Movie", "truehd", 8, "Dolby TrueHD 7.1"),
    ] {
        let c = copy(name).read(|m| (m.audio_format, m.audio_channels) = (Some(codec.into()), Some(channels)));
        assert_eq!(Facts::read(&adult(), &film(), &english(), &c).sound, want, "{name} {codec}");
    }
}

#[test]
fn a_measured_file_overrules_its_name() {
    let facts = |c: Candidate| Facts::read(&adult(), &film(), &english(), &c);
    let dub = facts(copy("Klaus.2019.1080p.DKDUB-GRP").measured(&["en"], &[]));
    assert_eq!((dub.speech, dub.speech_text.as_str(), dub.danish()), (Speech::Other, "Engelsk tale", 0));
    assert_eq!(facts(copy("Klaus.2019.NORDiC.1080p").measured(&["en"], &["en"])).subtitles, Subtitles::No);
    // Tracks without a language: the indexer's word counts, the name's does not.
    let unnamed = copy("Klaus.2019.GERMAN.1080p").measured(&["und"], &[]);
    assert_eq!(facts(unnamed.clone()).speech_text, "");
    assert_eq!(facts(unnamed.audio(&["da"])).speech, Speech::Claimed);
    // A track that does not say its language leaves the answer open.
    let open = |c: Candidate| facts(c.read(|m| m.unnamed_audio = true));
    let half = open(copy("K.DKDUB.1080p").measured(&["en"], &[]));
    assert_eq!((half.speech, half.speech_text.as_str()), (Speech::Unknown, "Engelsk tale (+ ukendt sprog)"));
    assert_eq!(open(copy("K.1080p").measured(&["en"], &[]).audio(&["da"])).speech, Speech::Claimed);
    assert_eq!(open(copy("K.1080p").measured(&["da"], &[])).speech, Speech::Measured);
    assert_eq!(open(copy("K.GERMAN.1080p").measured(&["de"], &[])).unwanted, facts::Unwanted::No);
    // HDR10+ can be missed in the file; HDR on an SDR file is a wrong name.
    let hdr = copy("Film.2160p.HDR10Plus.x");
    assert_eq!(facts(hdr.clone().read(|m| m.hdr10 = true)).range, "HDR10+");
    assert_eq!(facts(hdr.clone().read(|_| ())).range, "");
    assert_eq!(facts(hdr.measured(&["en"], &[])).range, "HDR10+");
    // A 2160p name on a 1080p file, also widescreen.
    for (width, height, want) in [(1920, 800, "1080p"), (3840, 1600, "4K"), (1280, 534, "720p"), (720, 576, "576p")] {
        let mut c = copy("Film.2160p").measured(&["en"], &[]);
        let m = c.measured.as_mut().unwrap();
        (m.width, m.height) = (width, height);
        assert_eq!(quality(&c), want);
    }
    // An old library file whose picture was never read keeps what its name says.
    assert_eq!(quality(&copy("Film.2160p").measured(&["en"], &[])), "4K");
}

#[test]
fn sizes() {
    let mb = 1u64 << 20;
    for (bytes, want) in [
        (0, ""),
        (mb - 1, ""),
        (mb, "1 MB"),
        (850 * mb, "850 MB"),
        (1023 * mb + 615 * 1024, "1,0 GB"),
        (GB, "1,0 GB"),
        (42 * GB / 10, "4,2 GB"),
        (994 * GB / 100, "9,9 GB"),
        (996 * GB / 100, "10 GB"),
        (67_000_000_000, "62 GB"),
    ] {
        assert_eq!(text::size(bytes), want, "{bytes}");
    }
}

#[test]
fn danish_gives_the_first_card_and_resolution_the_rest() {
    let da: &[&str] = &["da", "en"];
    for (list, want) in [
        (
            vec![
                copy("M.2024.2160p.BluRay.REMUX-A"),
                copy("M.2024.1080p.BluRay.NORDiC-B"),
                copy("M.2024.1080p.WEB-DL-C").subs(da),
                copy("M.2024.720p.WEB-DL-D").subs(da),
            ],
            "C A B D",
        ),
        (vec![copy("M.1080p.BluRay-A").subs(da), copy("M.2160p.WEB-DL-B").subs(da)], "B A"),
        // Known to lack Danish: below unknown. With 4K first, the HD copy is second.
        (vec![copy("M.2160p.REMUX-A").subs(&["en"]), copy("M.2160p.WEB-DL-B"), copy("M.1080p.BluRay-C")], "B C A"),
        // Danish text does not lift a poor picture above a good one.
        (vec![copy("M.480p.WEB-A").subs(da), copy("M.1080p.WEB-DL-B"), copy("M.720p.WEB-DL-C").subs(da)], "C B A"),
        (vec![copy("M.2160p.CAM.x-A"), copy("M.720p.WEB-DL-B")], "B A"),
    ] {
        assert_eq!(letters(&adult(), &film(), &list), want);
    }
}

#[test]
fn a_season_pack_comes_before_single_episodes() {
    let da: &[&str] = &["da"];
    let list = [
        copy("Show.S01E01.2160p.WEB-A").subs(da),
        copy("Show.S01.1080p.WEB-B").subs(da),
        copy("Show.S01.480p.WEB-C").subs(da),
        copy("Show.S01E01E02.1080p.WEB-D").subs(da),
        copy("Show.Complete.Series.1080p.WEB-E").subs(da),
    ];
    assert_eq!(letters(&adult(), &episode(1), &list), "B A C D E");
    // Never at the cost of Danish.
    let list = [copy("Show.S01.1080p.WEB-A"), copy("Show.S01E01.1080p.WEB-B").subs(da)];
    assert_eq!(letters(&adult(), &episode(1), &list), "B A");
    // Nor a pack only a Dolby Vision TV shows right.
    let list = [copy("Show.S01.2160p.WEB-A").measured(&["en"], da).profile_5(), copy("Show.S01E01.1080p.WEB-B").subs(da)];
    assert_eq!(letters(&adult(), &episode(1), &list), "B A");
    // The pack that is already here leads, and says which season it is.
    let list = [copy("Show.S01E02.2160p.WEB-A").subs(da), copy("Show.S01.1080p.WEB-B").ready().measured(&["en"], da)];
    let cards = screen(&adult(), &episode(2), &list);
    assert_eq!(cards[0].0, "▶ Førstevalg · ⚡ Klar · 1080p");
    assert_eq!(cards[0].1, "Engelsk tale · Danske undertekster\nStreamingtjeneste · Hele sæson 1 i én pakke · Sprog fra sæsonpakken");
    assert_eq!(cards[1].0, "4K");
}

#[test]
fn children_get_danish_speech_first_and_never_guess() {
    let list = [
        copy("M.2020.2160p.REMUX-A").subs(&["da"]),
        copy("M.2020.720p.WEB-DL.DKDUB-B"),
        copy("M.2020.480p.WEB-DL-C").measured(&["da", "en"], &[]),
        copy("M.2020.NORDiC.ENG.720p.WEB-D"),
        copy("M.2020.2160p.REMUX-E").measured(&["en"], &["da"]),
        copy("M.2020.2160p.BluRay-F").library().measured(&["en"], &[]),
    ];
    assert_eq!(letters(&child(), &film(), &list), "C B F D E A");
    let list = [copy("Show.S01.1080p-A"), copy("Show.S01E01.1080p.DKDUB-B"), copy("Show.S01.720p.DKDUB-C")];
    assert_eq!(letters(&child(), &episode(1), &list), "C B A");

    for (c, number, name, body) in [
        (copy("K.1080p.WEB"), 1, "1080p", "Ukendt sprog\nStreamingtjeneste"),
        (copy("K.1080p.WEB").measured(&["en"], &[]).read(|_| ()), 1, "1080p", "Engelsk tale\nStreamingtjeneste"),
        (copy("K.1080p.DKDUB.WEB"), 1, "🇩🇰 Dansk tale · 1080p", "Streamingtjeneste"),
        (copy("K.1080p.WEB").measured(&["da"], &[]).read(|_| ()), 1, "🇩🇰 Dansk tale ✓ · 1080p", "Streamingtjeneste"),
        // Another episode was measured, so no tick for this one.
        (
            copy("K.S01.1080p.WEB").measured(&["da"], &[]).read(|_| ()),
            2,
            "🇩🇰 Dansk tale ✓ · 1080p",
            "Streamingtjeneste · Hele sæsonen i én pakke",
        ),
        (
            copy("K.S01.1080p.WEB").measured(&["da"], &[]),
            2,
            "🇩🇰 Dansk tale · 1080p",
            "Streamingtjeneste · Hele sæsonen i én pakke · Sprog fra sæsonpakken",
        ),
    ] {
        assert_eq!(text(&child(), &episode(number), &c), (name.into(), body.into()));
    }
}

#[test]
fn foreign_dubs() {
    for (c, original, want) in [
        (copy("F.2021.German.1080p"), "en", true),
        (copy("F.2021.German.1080p"), "de", false),
        (copy("F.2021.German.1080p"), "", false),
        (copy("F.2021.1080p"), "en", false),
        (copy("F.2021.German.DL.1080p"), "en", false),
        (copy("F.2021.German.1080p.WEB-DL"), "en", true),
        (copy("F.2021.MULTi.FRENCH.1080p"), "en", false),
        (copy("F.2021.ENGLISH.1080p"), "ko", false),
        (copy("F.2021.NORDiC.GERMAN.1080p"), "en", false),
        (copy("F.2021.German.1080p").subs(&["da"]), "en", false),
        (copy("F.2021.German.1080p").audio(&["de", "en"]), "en", false),
        (copy("F.2021.1080p").audio(&["ta"]), "en", true),
        (copy("F.2021.1080p").audio(&["cn"]), "zh", false),
        (copy("F.2021.1080p").audio(&["no"]), "nb", false),
        (copy("F.2021.German.1080p").measured(&["en"], &[]), "en", false),
        (copy("F.2021.1080p").measured(&["de"], &[]), "en", true),
    ] {
        let title = Title { original_language: Some(original.into()), ..english() };
        assert_eq!(last_resort(&adult(), &film(), &title, &c), want, "{} {original}", c.id);
    }
}

#[test]
fn foreign_and_3d_copies_come_last_even_when_ready() {
    let list = [
        copy("Film.2021.3D.HSBS.2160p.BluRay-A"),
        copy("Film.2021.German.2160p.BluRay-B").ready(),
        copy("Film.2021.1080p.WEB-DL-C"),
        copy("Film.2021.German.DL.720p.WEB-DL-D"),
    ];
    for viewer in [adult(), child(), with(|p| p.device = "4k".into())] {
        assert_eq!(letters(&viewer, &film(), &list), "C D B A");
    }
    // They are still offered when nothing else is there.
    assert_eq!(letters(&adult(), &film(), &list[1..2]), "B");
    // A film that is itself called 3D.
    let title = Title { name: "Spy Kids 3-D: Game Over".into(), ..english() };
    assert!(!last_resort(&adult(), &film(), &title, &copy("Spy.Kids.3D.Game.Over.2003.1080p")));
    assert!(last_resort(&adult(), &film(), &title, &copy("Spy.Kids.3D.HSBS.2003.1080p")));
}

#[test]
fn dolby_vision_without_fallback_follows_the_tv() {
    let list = [copy("F.2160p.DV.WEB-A").profile_5(), copy("F.1080p.WEB-B")];
    let viewer = |dv| with(|p| p.dolby_vision = dv);
    assert_eq!(letters(&viewer(Some(true)), &film(), &list), "A B");
    assert_eq!(letters(&viewer(None), &film(), &list), "B A");
    assert_eq!(letters(&viewer(Some(false)), &film(), &list), "B");
    assert_eq!(letters(&viewer(Some(false)), &film(), &list[..1]), "A");
    assert!(!text(&viewer(Some(true)), &film(), &list[0]).1.contains("Kræver"));
}

#[test]
fn prepared_copies_come_first() {
    let da: &[&str] = &["da"];
    let list = [
        copy("M.2020.2160p.BluRay.REMUX-A").gb(60),
        copy("M.2020.2160p.WEB-DL-B").subs(da).gb(20),
        copy("M.2020.1080p.BluRay-C").subs(da).gb(15),
        copy("M.2020.1080p.WEB-DL-D").subs(da).gb(6),
        copy("M.2020.1080p.WEB-DL-E").gb(3),
        copy("M.2020.720p.WEB-DL-F").gb(2).ready(),
    ];
    assert_eq!(letters(&adult(), &film(), &list), "F B D A C E");
    assert_eq!(names(&adult(), &film(), &list), ["▶ Førstevalg · ⚡ Klar · 720p", "4K", "1080p · Mindre fil", "4K"]);
    // The library before other prepared copies, and those before the search.
    let list = [copy("M.2160p.WEB-A"), copy("M.2160p.WEB-B").ready(), copy("M.1080p.WEB-C").library()];
    assert_eq!(letters(&adult(), &film(), &list), "C B A");
    // The best copy says it is ready in the text, as it always has.
    let one = [copy("M.1080p.WEB-A").subs(da).ready()];
    let want = ("▶ Førstevalg · 1080p".into(), "Starter med det samme · Danske undertekster\nStreamingtjeneste".into());
    assert_eq!(screen(&adult(), &film(), &one), [want]);
    let want = ("▶ Førstevalg · 🇩🇰 Dansk tale ✓ · 1080p".into(), "Starter med det samme\nStreamingtjeneste".into());
    let list = [copy("M.1080p.WEB-A").ready().measured(&["da"], &[]), copy("M.720p.WEB-B").ready(), copy("M.x-C")];
    let cards = screen(&child(), &film(), &list);
    assert_eq!(cards[0], want);
    assert_eq!((cards[1].0.as_str(), cards[2].0.as_str()), ("⚡ Klar · 720p", "Ukendt kvalitet"));
}

#[test]
fn a_4k_list_keeps_an_hd_copy_and_a_light_one() {
    let da: &[&str] = &["da"];
    // Beside a 4K copy a lighter one without Danish will do, and says so.
    let list = [copy("L.2160p.REMUX-A").subs(da).gb(61), copy("L.2160p.WEB-DL-B").subs(da).gb(18), copy("L.1080p.WEB-DL-C").gb(6)];
    let cards = screen(&adult(), &film(), &list);
    assert_eq!(cards[1], ("1080p · Mindre fil".into(), "Dansk tekst ikke bekræftet\nStreamingtjeneste · 6,0 GB".into()));
    // The HD copy second, the best 4K third, the light one fourth.
    let list = [
        copy("M.2160p.HDR.x-library").library().gb(50),
        copy("M.2160p.REMUX-best").gb(60),
        copy("M.2160p.WEB-other").gb(20),
        copy("M.1080p.WEB-light").gb(5),
        copy("M.1080p.BluRay-hd").subs(&["en"]).gb(40),
    ];
    assert_eq!(letters(&adult(), &film(), &list), "library hd best light other");
    // Four 4K copies do not push the only HD ones out; 1080p before 720p.
    let mut four: Vec<Candidate> = ["AAC", "AC3", "DTS", "TrueHD"].iter().map(|s| copy(&format!("M.2160p.WEB.{s}-{s}"))).collect();
    let mut list = four.clone();
    list.extend([copy("M.720p.WEB-hd"), copy("M.1080p.WEB-full")]);
    assert_eq!(letters(&adult(), &film(), &list), "TrueHD full DTS AC3 AAC hd");
    // An unknown quality is no HD copy.
    list.truncate(4);
    list.push(copy("M.WEB-unknown"));
    assert_eq!(letters(&adult(), &film(), &list), "TrueHD DTS AC3 AAC unknown");
    // A child keeps Danish speech before an English HD copy.
    four.iter_mut().for_each(|c| c.facts.audio = strings(&["da"]));
    four.push(copy("M.1080p.English.WEB-english"));
    assert_eq!(letters(&child(), &film(), &four), "TrueHD DTS AC3 AAC english");
}

#[test]
fn the_persons_own_tv_and_language() {
    let list = [
        copy("M.1080p.BluRay.DTS-large").gb(12),
        copy("M.2160p.WEB.Atmos-uhd").gb(22),
        copy("M.1080p.WEB.AAC-hd").gb(6),
        copy("M.720p.WEB.AAC-small").gb(2),
        copy("M.720p.CAM.x-cam").gb(1),
        copy("M.480p.WEB.DKDUB-dub").gb(1),
        copy("M.480p.HDTV-text").subs(&["da"]).gb(3),
    ];
    for (device, language, want) in
        [("4k", "", "uhd"), ("hd", "", "hd"), ("mobile", "", "small"), ("", "danish_audio", "dub"), ("4k", "danish_subtitles", "text")]
    {
        let viewer = with(|p| (p.device, p.language) = (device.into(), language.into()));
        let order = letters(&viewer, &film(), &list);
        assert_eq!(order.split(' ').next(), Some(want), "{device} {language}: {order}");
    }
}

#[test]
fn one_card_per_file() {
    let size = |name: &str, bytes: u64| {
        let mut c = copy(name);
        c.release.size = bytes;
        c
    };
    let ranking = rank_all(
        &adult(),
        &film(),
        &english(),
        vec![
            size("B.2023.BluRay.1080p.REMUX-Aisha", 37551405274),
            size("B.2023.BluRay.1080p.REMUX-Aisha@RFX", 37551060719).subs(&["da"]),
            size("B.2023.1080p.BluRay.x264.HiDt", 17542566552).ready(),
            size("B.2023.1080p.BluRay.x264", 17542566552).subs(&["da"]),
            size("B.2023.2160p.BluRay.REMUX", 37551405274), // another resolution
            size("B.2023.1080p.WEB-DL", 37400000000),       // 0.4 % smaller: another file
        ],
    );
    let ids = |list: &[Candidate]| list.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
    assert_eq!(
        ids(&ranking.shown),
        ["B.2023.1080p.BluRay.x264.HiDt", "B.2023.BluRay.1080p.REMUX-Aisha@RFX", "B.2023.2160p.BluRay.REMUX", "B.2023.1080p.WEB-DL"]
    );
    // The other copies stay behind them for when one cannot play.
    assert_eq!(ids(&ranking.rest), ["B.2023.1080p.BluRay.x264", "B.2023.BluRay.1080p.REMUX-Aisha"]);
    // What was read beats what a name or an indexer claims.
    let list = [copy("F.1080p.WEB-A").gb(8).subs(&["da"]), copy("F.1080p.WEB-B").gb(8).measured(&["en"], &[]), copy("F.1080p.WEB-C").gb(5)];
    assert_eq!(letters(&adult(), &film(), &list), "C B A");
    for (a, b, cards) in [
        // A season and an episode are never one file.
        ("S.S01.1080p.WEB-A", "S.S01E01.1080p.WEB-A", 2),
        ("F.GERMAN.1080p.WEB-A", "F.FRENCH.1080p.WEB-A", 2),
        ("F.GERMAN.1080p.WEB-A", "F.1080p.WEB-B", 2),
        ("F.NORDiC.1080p.WEB-A", "F.1080p.WEB", 1),
    ] {
        assert_eq!(order(&adult(), &film(), &[copy(a).gb(8), copy(b).gb(8)]).len(), cards, "{a} {b}");
    }
}

#[test]
fn a_tv_shows_four_cards_that_differ() {
    let list: Vec<Candidate> = ["AAC", "AC3", "DTS", "TrueHD", "FLAC"].iter().map(|s| copy(&format!("M.1080p.WEB.{s}"))).collect();
    let ranking = rank_all(&adult(), &film(), &english(), list);
    assert_eq!((ranking.shown.len(), ranking.rest.len()), (4, 1));
    // Alike on the screen: the best and one more. The others wait behind.
    let alike: Vec<Candidate> = (1..6).map(|i| copy(&format!("M.720p.WEB-{i}")).gb(i)).collect();
    assert_eq!(order(&adult(), &film(), &alike), ["M.720p.WEB-5", "M.720p.WEB-4"]);
    assert_eq!(letters(&adult(), &film(), &alike), "5 4 3 2 1");
    // The main card of a fight night first, whatever the prelims offer.
    let night = ["UFC.325.Early.Prelims.1080p.x-C", "UFC.325.Prelims.2160p.x-B", "UFC.325.720p.WEB-A"].map(copy);
    assert_eq!(letters(&adult(), &film(), &night), "A B C");
}

#[test]
fn fight_night_parts() {
    for (name, part) in [
        ("UFC.322.PPV.Jack.vs.Islam.1080p.WEB.h264-Star", 0),
        ("UFC.322.Prelims.1080p.WEB.H264-RBB", 1),
        ("UFC.Fight.Night.293.Preliminary.HDTV.H264-RBB", 1),
        ("UFC.322.Early.Prelims.720p.WEB.H264-RBB", 2),
        ("The.Preliminaries.2026.1080p.WEB-DL", 0),
    ] {
        assert_eq!(Facts::read(&adult(), &film(), &english(), &copy(name)).fight_part, part, "{name}");
    }
}
