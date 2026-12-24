//! Release names from the old program's tests, one table per rule.
use super::*;
use crate::model::Resolution::{self, *};

mod real;

/// Runs a table and shows every row that differs, not only the first.
fn table<T: PartialEq + std::fmt::Debug>(rows: &[(&str, T)], read: impl Fn(&str) -> T) {
    let wrong: Vec<String> = rows
        .iter()
        .map(|(name, want)| (name, want, read(name)))
        .filter(|(_, want, got)| got != *want)
        .map(|(name, want, got)| format!("{name}\n    got {got:?}, want {want:?}"))
        .collect();
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}

/// "S1E1,2", "S1 pack", "S1-3 series", "" for a film.
fn scope(name: &str) -> String {
    let f = parse(name);
    let list = |numbers: &[u16]| numbers.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    let mut text = String::new();
    if !f.seasons.is_empty() {
        text += &format!("S{}", list(&f.seasons));
    }
    if !f.episodes.is_empty() {
        text += &format!("E{}", list(&f.episodes));
    }
    for (is, word) in [(f.season_pack, " pack"), (f.complete_series, " series"), (f.partial_season, " part"), (f.extras, " extras")] {
        if is {
            text += word;
        }
    }
    text
}

fn languages(name: &str) -> String {
    let f = parse(name);
    let mut text = f.audio.join(" ");
    if !f.subtitles.is_empty() {
        text += &format!(" / {}", f.subtitles.join(" "));
    }
    for (is, word) in [(f.nordic, " nordic"), (f.nordic_audio, " NORDIC-SPEECH")] {
        if is {
            text += word;
        }
    }
    text.trim_start().into()
}

#[test]
fn episodes() {
    table(
        &[
            ("Rivalerne.S01E04.DANiSH.1080p.WEB-DL.H.264.AAC2.0-GROUP", "S1E4".into()),
            ("Show.S09E01E02.1080p", "S9E1,2".into()),
            ("Show.S10E17-E18.1080p", "S10E17,18".into()),
            ("Show.S01E01-E08.1080p", "S1E1,2,3,4,5,6,7,8".into()),
            ("Show-1080p-S04E05.mkv", "S4E5".into()),
            ("Show.1998.-.S01E19.nzb-xpost", "S1E19".into()),
            ("Show.S02E01-03.1080p", "S2E1,2,3".into()),
            ("Show S1E6-10", "S1E6,7,8,9,10".into()),
            ("Show.S03E35-S03E36.1080p", "S3E35,36".into()),
            ("Show S22E12 - S22E15 H264", "S22E12,13,14,15".into()),
            ("Show.S01E01 - E03.1080p.WEB-DL", "S1E1,2,3".into()),
            ("Show.S02E32E33E34.720p", "S2E32,33,34".into()),
            ("Show.S01E01-02-03.4K", "S1E1,2,3".into()),
            ("Show.S01E11+E12.Title", "S1E11,12".into()),
            ("Show.S03E26.E27.720p", "S3E26,27".into()),
            ("Show.S01E01.S01E02.1080p", "S1E1,2".into()),
            // Two cartoon halves that are not neighbours, in either order.
            ("Show.S02E65E105.1080p", "S2E65,105".into()),
            ("Show.S03E25E23.HDTV", "S3E23,25".into()),
            ("Show.S04E19-20.Title.1080p", "S4E19,20".into()),
            ("Show.S05E05-06.Two.Stories.1080p", "S5E5,6".into()),
            ("Show.S01E01-03 (2019)", "S1E1,2,3".into()),
            ("Show.S01E01-04.DRTV.1080p.WEB-DL", "S1E1,2,3,4".into()),
            ("Show.S01E01-04.GERMAN.DL.720p", "S1E1,2,3,4".into()),
            ("Show.S01.E01-E03.1080p.WEB-DL", "S1E1,2,3".into()),
            ("Peaky.Blinders.S01.E02.REPACK.2160p.UPSCALE.BluRay.DV.HDR10.DTS-HD.MA.2.0.HEVC-RH", "S1E2".into()),
            ("Show S01 E08 1080p WEB-DL", "S1E8".into()),
            ("Broadchurch.S01.2013.E08.BluRay.1080p.LPCM2.0.x264-CHD", "S1E8".into()),
            ("Show_S07_E02_BluRay_720p", "S7E2".into()),
            ("show.s04.e30.720p.ws.bluray", "S4E30".into()),
            ("Show.S04.E20-Larrys.Birthday.1080p", "S4E20".into()),
            ("Show.1x02.1080p.WEB", "S1E2".into()),
            ("Show.Season.1.Episode.2.1080p", "S1E2".into()),
            ("Show Season 2 - 05 1080p", "S2E5".into()),
            ("[Group] Show S3 - 05 (1080p)", "S3E5".into()),
            ("Nyhederne.S2026E123.DANiSH.1080p.WEB", "S2026E123".into()),
            // One episode, whatever number follows it.
            ("Show.S01E05.1080p.WEB-DL", "S1E5".into()),
            ("Show.S01E06E06.German", "S1E6".into()),
            ("24.2001-S01E01-12-00.A.M", "S1E1".into()),
            ("Show.2025-S01E08-2-00.P.M", "S1E8".into()),
            ("Show.S01E12-08.18.Uhr", "S1E12".into()),
            ("show.s05e20.e603-GRP", "S5E20".into()),
            ("Show.S17E01-100.Years", "S17E1".into()),
            ("Show-S04E04-30.Days.Without.1080p", "S4E4".into()),
            ("Show-S01E01-24.Hours.1080p", "S1E1".into()),
            ("Show S09E12 - 22 Uhr", "S9E12".into()),
            ("Show.S01E01-1080p", "S1E1".into()),
            ("Show.S01E01-10bit.1080p.WEB-DL", "S1E1".into()),
            ("Show.S01E01-2024.1080p", "S1E1".into()),
            ("Show-S01E14-014-Title", "S1E14".into()),
            ("Show.2019-S03E04-037-Tonight", "S3E4".into()),
            ("Show.S01E05.Emma.1080p", "S1E5".into()),
            ("Show.S02E03.Extras.1080p", "S2E3".into()),
        ],
        scope,
    );
}

#[test]
fn seasons() {
    table(
        &[
            ("Show.S01.2160p.WEB-DL.HEVC", "S1 pack".into()),
            ("Example.Show.S002.2160p.WEB-DL", "S2 pack".into()),
            ("Show.S01.1080p.BluRay.Dts-HDMa2.0.AVC-PiR8", "S1 pack".into()),
            ("Show.S01.COMPLETE.1080p", "S1 pack".into()),
            ("Show.Season.01.1080p.WEB-DL", "S1 pack".into()),
            ("Show.Season.10.1080p", "S10 pack".into()),
            ("Show.Complete.Season.1.1080p.WEB-DL", "S1 pack".into()),
            ("Show.Season.1.Complete.1080p.WEB-DL", "S1 pack".into()),
            ("Show.The.Complete.First.Season.1080p", "S1 pack".into()),
            ("Show Season 1 - 1080p", "S1 pack".into()),
            ("Show.Season.1-720p", "S1 pack".into()),
            ("Show.S01.Complete.Series.1080p", "S1 pack".into()),
            ("Show.Season.1.Complete.Series.1080p", "S1 pack".into()),
            ("Extras.S01.1080p", "S1 pack".into()),
            ("Lucky.2026.DANiSH.S01.1080p", "S1 pack".into()),
            ("Lucky.2026.Season.1.1080p", "S1 pack".into()),
            ("Show.S04.Part.1.1080p.WEB-DL", "S4 part".into()),
            ("Show.S04.Vol.2.1080p.WEB-DL", "S4 part".into()),
            ("Pokemon_Staffel_24_Meister_Reisen_Folge_38_(German)_Deutsch_DL_dubbed_2160p_UHD", "S24 part".into()),
            ("Cyberpunk-Edgerunners [2022]-S01", "S1 pack".into()),
            ("Show.S02.EXTRAS.1080p.BluRay", "S2 extras".into()),
            ("Show-S02.EXTRAS.1080p", "S2 extras".into()),
            ("Show.S02.BONUS.MULTi", "S2 extras".into()),
            ("Show.S01-S05.1080p.BluRay", "S1,2,3,4,5 series".into()),
            ("Show.S01-05.1080p.BluRay", "S1,2,3,4,5 series".into()),
            ("Show.Season.1-3.1080p.BluRay", "S1,2,3 series".into()),
            ("Show Season 1 to Season 3 1080p", "S1,2,3 series".into()),
            ("Show.Seasons.1.to.3.1080p", "S1,2,3 series".into()),
            ("Show Seasons 1 - 3 1080p", "S1,2,3 series".into()),
            ("Show.S01.to.S03.1080p", "S1,2,3 series".into()),
            ("Show.S01.S02.S03.1080p", "S1,2,3 series".into()),
            ("The Show (1989) S01-S03 + Specials (1080p WEB-DL x265 EAC3 5.1 NUKE)", "S1,2,3 series".into()),
            ("Show.Complete.Series.1080p.BluRay", " series".into()),
            ("Show.The.Complete.Series.1080p.WEB-DL", " series".into()),
            // Films.
            ("Season.of.the.Witch.2011.1080p", "".into()),
            ("Open.Season.3.2010.1080p.BluRay", "".into()),
            ("Show.2025.1080p", "".into()),
            ("Film.2010.1080p.x264-S4", "".into()),
            ("Film.2010.1920x1080.DD5.1x264-GRP", "".into()),
        ],
        scope,
    );
    // A group that looks like a season does not make a second one.
    assert_eq!(scope("Show.S01.1080p.H.264-S02"), "S1 pack");
}

#[test]
fn air_dates() {
    table(
        &[
            ("WWE.Raw.2026.11.21.1080p.WEB.h264-GRP", ("wwe raw".into(), Some("2026-11-21".into()))),
            ("WWE Raw 21.11.2026 1080p", ("wwe raw".into(), Some("2026-11-21".into()))),
            ("Show.2026-11-21.Guest.Name.720p.HDTV", ("show".into(), Some("2026-11-21".into()))),
            ("Show.03.04.2026.1080p", ("show".into(), Some("2026-04-03".into()))),
            // Only possible the American way.
            ("Show.11.21.2026.1080p", ("show".into(), Some("2026-11-21".into()))),
            ("Show.2026.13.45.1080p", ("show".into(), None)),
            ("Film.2026.1080p", ("film".into(), None)),
            // The day of the upload.
            ("Film (1995) - 2023-12-22 - HD-1080p", ("film".into(), None)),
            ("Film.2025.2160p.UHD.BluRay.x265.2025-06-29-j3rico", ("film".into(), None)),
        ],
        |name| {
            let f = parse(name);
            (f.title, f.air_date)
        },
    );
    assert_eq!(parse("WWE.Raw.2026.11.21.German.1080p.WEB").audio, ["de"]);
}

#[test]
fn titles_and_years() {
    table(
        &[
            ("Logan.2017.1080p.BluRay", ("logan", Some(2017))),
            ("Logan.1080p.WEB-DL", ("logan", None)),
            ("Logan.1080p.BluRay.DTS.5.1.x264.2017-GRP", ("logan", Some(2017))),
            ("Movie Name (2021) [1080p] [WEBRip] [5.1]", ("movie name", Some(2021))),
            ("[Moxie] Black Rock Shooter 2010 1080p BluRay", ("black rock shooter", Some(2010))),
            ("[REC] 2 2009 1080p", ("rec 2", Some(2009))),
            ("Movie.2026.UHD.WEB-DL", ("movie", Some(2026))),
            ("Bambi.DANiSH.1942.1080p", ("bambi", Some(1942))),
            ("Bambi.DKDUB.1942.1080p", ("bambi", Some(1942))),
            ("Frozen.DK.2013.1080p", ("frozen", Some(2013))),
            ("The.Danish.Girl.2015.1080p", ("the danish girl", Some(2015))),
            ("The.Italian.Job.1080i.HDTV.H264", ("the italian job", None)),
            // Years in titles.
            ("1917.2019.1080p", ("1917", Some(2019))),
            ("2012.2009.1080p", ("2012", Some(2009))),
            ("Blade.Runner.2049.2017.2160p", ("blade runner 2049", Some(2017))),
            ("SummerSlam.Sunday.2026.1080p", ("summerslam sunday", Some(2026))),
            // Several years.
            ("Toy Story (1995-1996) DVD", ("toy story", Some(1995))),
            ("Toy.Story.1995-2019.1080p", ("toy story", None)),
            ("Lucky.2026.DANiSH.S01E07.1080p", ("lucky", Some(2026))),
            ("The.Son.2025.S01E01.1080p", ("the son", Some(2025))),
            ("Show.S01E05.The.Day.1999.1080p", ("show", None)),
        ]
        .map(|(name, (title, year))| (name, (title_key(title), year))),
        |name| {
            let f = parse(name);
            (f.title, f.year)
        },
    );
}

#[test]
fn title_spellings() {
    for (title, others) in [
        ("Forræder: Under kutten", &["Forraeder.Under.Kutten", "Forræder.Under.Kutten"][..]),
        ("Hjørring Revyen", &["Hjoerring.Revyen", "Hjorring.Revyen"]),
        ("80 års fødselsdagen", &["80.Aars.Foedselsdagen", "80.Ars.Fodselsdagen"]),
        ("Mikkel Klint Thorius: 100% Måske", &["Mikkel.Klint.Thorius.100.Maaske"]),
        ("Don't Look Up", &["Dont.Look.Up", "Don’t Look Up"]),
        ("Law & Order", &["Law.and.Order", "Law &amp; Order", "Law.&amp;amp;.Order"]),
        ("Rita & Krokodille", &["Rita.og.Krokodille", "Rita.and.Krokodille"]),
        ("Shōgun", &["Shogun"]),
        ("PAW PATROL: LA PELÍCULA", &["Paw.Patrol.La.Pelicula"]),
        ("Miś", &["Mis"]),
        ("Małgorzata", &["Malgorzata"]),
        ("Pokémon", &["Pokemon", "Poke\u{301}mon"]),
        ("S.W.A.T.", &["SWAT", "S W A T"]),
        ("R.I.P.D. 2", &["RIPD.2"]),
        ("The Man from U.N.C.L.E.", &["The.Man.from.UNCLE"]),
        ("L.A. Confidential", &["LA.Confidential", "L.A.Confidential"]),
        ("Müller", &["Mueller", "Muller"]),
    ] {
        for other in others {
            assert_eq!(title_key(title), title_key(other), "{title} / {other}");
        }
    }
    for (a, b) in [("S.W.A.T.", "Swatting"), ("The Bear", "The Bears"), ("The Bear", "Bear"), ("Mr. T", "MrT"), ("Forræder", "Forræderne")]
    {
        assert_ne!(title_key(a), title_key(b));
    }
    // Marks in other scripts are part of the letter.
    assert_ne!(title_key("ガンダム"), title_key("カンタム"));
    assert!(!title_key("Кино").is_empty());
}

#[test]
fn speech_and_subtitles() {
    table(
        &[
            ("Film.2021.DANiSH.1080p", "da".into()),
            ("Film.2021.DANSK.1080p", "da".into()),
            ("Show.S01E04.DANiSH.1080p.WEB-DL", "da".into()),
            ("Bambi.DANiSH.1942.1080p", "da".into()),
            ("Movie-Dansk-2026", "da".into()),
            ("Film.2024.1080p.WEB-DL.DKDUB.DDP5.1", "da".into()),
            ("Film.2024.DK.DUB.1080p.WEB-DL", "da".into()),
            ("Movie.2026.DANISH.AUDIO.2160p.WEB-DL", "da".into()),
            ("Film.2024.1080p.dansk.tale.WEB", "da".into()),
            // About subtitles, so not speech.
            ("Dexter.S02.Retail.DKsubs.1080p.WEB-DL", "/ da".into()),
            ("NCIS.S19.DANiSH.SUBS.1080p.WEB-DL", "/ da".into()),
            ("Movie.2026.da-subtitle.2160p.WEB-DL", "/ da".into()),
            ("Movie.2026.dansk_undertekster.2160p.WEB-DL", "/ da".into()),
            ("Film.2021.DANSUB.1080p", "/ da".into()),
            ("Film.2021.DAN-SUB.1080p", "/ da".into()),
            ("Movie.DKsubs.2026", "/ da".into()),
            ("Movie.2026.NLSubs.1080p.WEB-DL", "/ nl".into()),
            ("Movie.2026.MULTISUBS.2160p.WEB-DL-DANiSHBiTS", "/ multi".into()),
            ("Movie.2026.SUBPACK.1080p.WEB-DL", "".into()),
            ("Film.2016.1080p.BluRay.Multi.Subs", "/ multi".into()),
            ("Film.2010.BRRip.HC.Eng.SUBS.720p", "/ en".into()),
            ("Film.2013.1080p.ita.eng.AC3.5.1.sub.ita.eng-GRP", "it en / it en".into()),
            ("Show.S01E05.SUB.ITA.1080p.WEB-DL", "/ it".into()),
            ("Show.S01E05.SUBTITLES.ITA.DVDRip.XviD-GRP", "/ it".into()),
            ("Show.S01E05.ENG.SUBTITLES.ITA.DVDRip.XviD-GRP", "it / en".into()),
            ("Film.2021.VOSTFR.1080p.WEB", "/ fr".into()),
            // Nordic.
            ("Film.2021.NORDiC.1080p", "nordic".into()),
            ("Film.2021.nordic.1080p", "nordic".into()),
            ("Show.S01E01.NORDiC", "nordic".into()),
            ("Film.Nordic.2002.1080p", "nordic".into()),
            ("Film Nordic (2021) 1080p", "nordic".into()),
            ("Film.Dansk.(2021).1080p", "da".into()),
            ("Film.Nordic.Retail.2021.1080p", "nordic".into()),
            ("Film.NORDiC.1080p", "nordic".into()),
            ("Movie.2026.1080p.WEB-DL-NORTEKST", "nordic".into()),
            ("Film.2021.NORDiC.ENG.1080p.WEB-DL", "en NORDIC-SPEECH".into()),
            ("Film.2021.ENGLiSH.NORDiC.1080p", "en NORDIC-SPEECH".into()),
            ("Film.2021.NORDiC.ENG.SUBS.1080p", "/ en nordic".into()),
            ("Film.2021.NORDiC.GERMAN.1080p", "de nordic".into()),
            // Several.
            ("Film.2016.MULTi.1080p.BluRay", "multi".into()),
            ("Film.2016.DUAL.1080p.BluRay", "dual".into()),
            ("Film.2021.iTA.ENG.1080p.BluRay", "it en".into()),
            ("Film.2021.German.DL.1080p.WEB-DL", "de dual".into()),
            ("Film.2021.German.DTS.DL.1080p.BluRay", "de dual".into()),
            ("Film.2021.German.AC3.DL.1080p", "de dual".into()),
            ("Film.2021.German.AC3D.ML.1080p.BluRay", "de multi".into()),
            ("Film.2021.German.1080p.WEB-DL", "de".into()),
            ("Show.S01E02.French.Connection.German.DD51.DL.1080p", "de dual".into()),
            ("Show.S02E20.GERMAN.DL.ANiME.1080p.WEB", "de dual".into()),
            ("Show.S01E05.ENG.1080.GERMAN.WEB-DL", "en de".into()),
            ("Show.S01E05.MULTi.1080.GERMAN.WEB-DL", "multi de".into()),
            ("Show.S01E05.GERMAN.HDTV.x264-GRP", "de".into()),
            ("Film.2021.NORWEGiAN.1080p.WEB", "no".into()),
            ("Film.2021.CHINESE.1080p.WEB", "zh".into()),
        ],
        languages,
    );
}

/// The wrong language is worse than none.
#[test]
fn words_of_a_title_are_no_languages() {
    let names = [
        "Show.S01E05.The.German.Doctor.1080p.WEB-DL",
        "Show.S01E05.The.German.Doctor.HDTV.x264-GRP",
        "Show.S02E11.The.Chinese.Restaurant.1080p.AMZN.WEB-DL",
        "The.Italian.Job.1080i.HDTV.H264",
        "The.English.Patient.1996.1080p",
        "The.Danish.Girl.2015.1080p",
        "Nordic.Noir.1080i.HDTV",
        "Nordic.The.Rain.S01E01.1080p",
        "Dansk.Melodi.Grand.Prix.2026.1080p",
        "Nordicland.2026",
        "Movie.Danishness.2026",
        "Film.2021.1080p.WEB-DL.DDP5.1.H.264-DANiSHBiTS",
    ];
    table(&names.map(|name| (name, String::new())), languages);
    assert_eq!(languages("The.Nordic.Murders.S01E01.GERMAN.1080p.WEB"), "de");
}

#[test]
fn pictures() {
    let read = |name: &str| parse(name).resolution;
    let rows: &[(&str, Resolution)] = &[
        ("Movie.2026.2160p.WEB-DL", P2160),
        ("Movie.2026.UHD.WEB-DL", P2160),
        ("Movie.2026.4K.UHD.WEB-DL", P2160),
        ("Movie.2026.4K.Remaster.2160p.WEB-DL", P2160),
        ("The Matrix 1999 4K Remaster 1080p BluRay DTS x264-Geek", P1080),
        ("Movie.2026.1920x1080.WEB-DL", P1080),
        ("Movie.2026.1440p.WEB-DL", P1080),
        ("Movie.2026.m1080p.BluRay", P1080),
        // Interlaced TV ranks below 1080p, but is good enough to watch.
        ("Show.S01E01.DANiSH.1080i.HDTV.H264", P720),
        ("Show.S01E01.720p", P720),
        ("Show.S01E01.576p", Sd),
        ("Movie.2026.DVDRip.XviD", Unknown),
        ("Movie.2026.WEB-DL", Unknown),
    ];
    table(rows, read);

    let range = |name: &str| {
        let f = parse(name);
        let marks = [(f.dolby_vision, "dv"), (f.hdr10_plus, "10+"), (f.hdr10, "hdr"), (f.hlg, "hlg")];
        marks.iter().filter(|m| m.0).map(|m| m.1).collect::<Vec<_>>().join(" ")
    };
    table(
        &[
            ("Movie.2020.HDRip.XviD-GRP", "".into()),
            ("Movie.2020.2160p.WEB-DL.DV.HEVC-GRP", "dv".into()),
            ("Movie.2020.2160p.WEB-DL.DoVi.HEVC-GRP", "dv".into()),
            ("Movie 2020 2160p Dolby Vision WEB-DL", "dv".into()),
            ("Movie.2020.2160p.DV.HDR.WEB.H265-GRP", "dv hdr".into()),
            ("Movie.2020.2160p.DV+HDR10.WEB.H265-GRP", "dv hdr".into()),
            ("Movie.2020.2160p.UHD.BluRay.HDR10+.x265", "10+ hdr".into()),
            ("Movie.2020.2160p.WEB-DL.HDR10Plus.HEVC", "10+ hdr".into()),
            ("Movie.2020.2160p.WEB-DL.HDR10P.HEVC", "10+ hdr".into()),
            ("Movie.2020.2160p.HDR10.PROPER.x265", "hdr".into()),
            ("Movie.2020.2160p.WEB-DL.HDR.HEVC-GRP", "hdr".into()),
            ("Movie.2020.2160p.HLG.WEB", "hlg".into()),
            ("Movie.2020.1080p.WEB-DL.DD5.1.H.264-DVSUX", "".into()),
        ],
        range,
    );
    table(
        &[
            ("Movie.2020.1080p.WEB-DL.DD5.1.H.264-GRP", Some("AVC".into())),
            ("Movie.2020.2160p.WEB-DL.DDP5.1.H.265-GRP", Some("HEVC".into())),
            ("Movie.2020.1080p.WEB-DL.x264-GRP", Some("AVC".into())),
            ("Movie.2020.1080p.WEB-DL.H265-GRP", Some("HEVC".into())),
            ("Movie.2020.1080p.WEB-DL.AV1-GRP", Some("AV1".into())),
            ("Movie.2020.DVDRip.XviD-GRP", Some("XviD".into())),
            ("Hava1.Movie.2020.1080p.WEB-DL-GRP", None),
        ],
        |name| parse(name).codec,
    );
}

#[test]
fn three_d() {
    table(
        &[
            ("Film.2014.3D.1080p.BluRay", true),
            ("Film.2014.1080p.Half-SBS.BluRay", true),
            ("Film.2014.1080p.HOU.BluRay", true),
            ("Texas.Chainsaw.3D.2013.HSBS.1080p", true),
            ("Film.2014.Auro.3D.1080p", false),
            ("Alone.Australia.S01E01.1080p.SBS.WEB-DL.H.264", false),
            ("Film.2014.1080p.AC3D", false),
            ("Show.S01E05.In.3D.Glasses.1080p", false),
        ],
        |name| parse(name).three_d,
    );
}

#[test]
fn cinema_copies() {
    table(
        &[
            ("Film.2024.1080p.HDTC.x264", true),
            ("Film.2024.TELECINE.x264", true),
            ("Film.2024.HQCAM.x264", true),
            ("Film.2024.HDTSRip.x264", true),
            ("Film.2024.TSRip.x264", true),
            ("Film.2024.DVDSCR.XviD", true),
            ("Film.2024.SCREENER.x264", true),
            ("Film.2024.PreDVD.x264", true),
            ("Film.2024.CAM.x264", true),
            ("Film.2024.TS.x264", true),
            ("Film.2024.TS", true),
            ("Film.HD-TS.x264.720p.2016", true),
            ("Film.2024.1080p.TC.x264", true),
            ("Film.2024.SCR.XviD", true),
            ("Film.2024.TS.1080p.mkv", true),
            ("Modern.Family.S03E04.Cam.and.Mitchell.1080p.WEB-DL", false),
            ("Film.2024.1080p.WEB-DL.x264-SCR", false),
            ("Film.2007.TC.1080p.BDRip.x264", false),
            ("Cam.2018.German.DL.1080p.WEB", false),
            ("Film.1993.720p.BluRay.x264-TS", false),
            ("Film.1993.720p.BluRay.x264-TS.mkv", false),
            ("Film.2007.DC.TC.1080p.BluRay", false),
            ("Film.2024.1080p.WEB-DL", false),
            ("Film (2013) - 1080i HDTV.ts", false),
        ],
        |name| parse(name).cam,
    );
}

#[test]
fn sources() {
    table(
        &[
            ("Movie.2001.2160p.UHD.BluRay.REMUX.HEVC-GRP", "Remux"),
            ("Movie.2001.1080p.Blu-ray.RemuxAVC.DTS-HD.MA-GRP", "Remux"),
            ("Movie.2001.1080p.BluRay.x264-GRP", "BluRay"),
            ("Movie.2001.1080p.BDRip.x264-GRP", "BluRay"),
            ("Movie.2001.1080p.Blu-ray.x265.10bit-GRP", "BluRay"),
            ("Movie.2001.German.DL.1080p.HDR.UHDBDRip.AV1-GRP", "BluRay"),
            ("Movie.2001.1080p.BluRay.H.264.DTS-HD.MA.5.1-GRP", "BluRay"),
            ("Movie.2001.NORDiC.1080p.HDR.BluRay.HEVC.TrueHD.7.1-GRP", "BluRay"),
            ("Movie.2001.1080p.BluRay.HDR10.HEVC.10bit.DTS-HD.MA-GRP", "BluRay"),
            ("Movie.2001.German.DL.1080p.BluRay.VC1-GRP", "BluRay"),
            ("Movie.2001.1080p.Bluray.Half-SBS.DTSHD-MA.5.1-GRP", "BluRay"),
            ("Movie.2001.2160p.UHD.BluRay.x265.HDR-GRP", "BluRay"),
            ("Isolation.2005.1080p.BluRay.x264-GRP", "BluRay"),
            ("Movie.2001.1080p.WEB-DL.AVC.DDP5.1-GRP", "WEB-DL"),
            ("Movie.2001.1080p.WEB.h264-GRP", "WEB-DL"),
            ("Movie.2001.1080p.WEBRip.x264-GRP", "WEBRip"),
            ("Show.S01E01.Web.of.Lies.720p.HDTV.x264-GRP", "HDTV"),
            ("Movie.2001.DVDRip.XviD-GRP", "DVD"),
            ("Movie.2001.DANiSH.720p.DVDr.H.264.DD2.0-GRP", "DVD"),
            ("Movie.2001.1080p.CAM.x264-GRP", "CAM"),
            ("Movie.2001.1080p", ""),
            // Untouched discs.
            ("Movie.2001.1080p.Blu-ray.AVC.DTS-HD.MA.5.1-GRP", "Disc"),
            ("Movie.2001.1080p.Blu-ray.DTS-HD.MA.2.0", "Disc"),
            ("Movie 2001 1080p USA Blu-ray VC-1 DTS-HD MA 5.1", "Disc"),
            ("Movie.2001.1080p.BluRay.AVC.LPCM.1.0-GRP", "Disc"),
            ("Movie.2001.2160p.UHD.Blu-ray.DV.HDR.HEVC.TrueHD.Atmos.7.1", "Disc"),
            ("Movie.2001.2160p.UHD.BluRay.HEVC.TrueHD-GRP", "Disc"),
            ("Movie.2001.NORDiC.COMPLETE.BLURAY-GRP", "Disc"),
            ("Movie.2001.COMPLETE.UHD.BLURAY-GRP", "Disc"),
            ("Movie.2001.1080p.BluRay.MVC.DTS-HDMA-GRP", "Disc"),
            ("Movie.2001.German.DL.1080p.Untouched.BluRay-GRP", "Disc"),
            ("Movie.2001.NTSC.DVD5.DD2.0", "Disc"),
            ("Movie.2001.WIDESCREEN.NTSC.USA.DVD9-GRP", "Disc"),
            ("Movie.2001.PAL.DVDR-GRP", "Disc"),
            ("Movie.2001.BDMV-GRP", "Disc"),
            ("Movie.2001.BD50-GRP", "Disc"),
            ("Movie.2001.VIDEO_TS", "Disc"),
            ("Movie 2001 ISO", "Disc"),
        ]
        .map(|(name, source)| (name, source.to_string())),
        |name| parse(name).source.unwrap_or_default(),
    );
}

#[test]
fn sound() {
    table(
        &[
            ("Movie.2026.2160p.Remux.TrueHD.7.1.Atmos", "TrueHD Atmos"),
            ("Movie.1080p.TrueHD.Atmos.7.1", "TrueHD Atmos"),
            ("Movie.1080p.DTS.X.7.1", "DTS:X"),
            ("Movie.1080p.DTS.x264-GRP", "DTS"),
            ("Movie.2026.2160p.BluRay.DTS-HD.MA.7.1", "DTS-HD MA"),
            ("Movie.2026.2160p.BluRay.DTS-HD.MA5.1", "DTS-HD MA"),
            ("Show.S01.1080p.BluRay.Dts-HDMa2.0.AVC-PiR8", "DTS-HD MA"),
            ("Movie.2001.1080p.Bluray.DTSHD-MA.5.1-GRP", "DTS-HD MA"),
            ("Movie.2026.2160p.BluRay.DTS-HD.5.1", "DTS-HD"),
            ("Movie.2026.2160p.WEB-DL.DDP5.1.Atmos", "EAC3 Atmos"),
            ("Movie.2026.2160p.WEB-DL.DDPA5.1", "EAC3 Atmos"),
            ("Movie.1080p.DDP5.1", "EAC3"),
            ("Movie.DTS-HD.MA.5.1", "DTS-HD MA"),
            ("Movie.1080p.DD+5.1", "EAC3"),
            ("Movie.2026.1080p.WEB-DL.E-AC-3.5.1", "EAC3"),
            ("Movie.2026.1080p.WEB-DL.DD5.1.H.264", "AC3"),
            ("Movie.2026.1080p.BluRay.FLAC.2.0", "FLAC"),
            ("Movie.2026.1080p.WEB-DL.AAC2.0", "AAC"),
            ("Mr.Hollands.Opus.1995.1080p", ""),
            ("Movie.2026.1080p.WEB-DL.Without.Audio.Metadata", ""),
        ]
        .map(|(name, format)| (name, format.to_string())),
        |name| parse(name).audio_format.unwrap_or_default(),
    );
}

#[test]
fn groups() {
    table(
        &[
            ("Show.S01E01.1080p.WEB-DL-NTb", "ntb"),
            ("Show.S01E01.1080p.WEB.h264-SALT.mkv", "salt"),
            ("Show S01E01 1080p WEB-DL DDP2.0-MeGusta", "megusta"),
            ("Show.S01E01.1080p.WEB.h264-SALT-xpost", "salt"),
            ("Rugrats.S09E14.German.FS.dTV.XviD", ""),
            ("Show.S01E01.1080p.WEB-DL-", ""),
            ("Show.S01E01.1080p.WEB-DL", ""),
            ("Show.S01E01-GRP[rarbg]", ""),
            ("Show-1080p-S04E05.mkv", ""),
            ("Film.2010.1080p.x264-S4", "s4"),
            ("Spider-Man", ""),
        ]
        .map(|(name, group)| (name, group.to_string())),
        |name| parse(name).group.unwrap_or_default(),
    );
}

#[test]
fn the_same_upload_at_two_indexers() {
    let key = same_upload_key("Film.2021.1080p.WEB-DL.DDP5.1-GRP");
    for other in ["Film 2021 1080p WEB-DL DDP5 1-GRP", "film.2021.1080p.web-dl.ddp5.1-grp.mkv", " Film.2021.1080p.WEB-DL.DDP5.1-GRP.nzb"] {
        assert_eq!(same_upload_key(other), key, "{other}");
    }
    assert_ne!(same_upload_key("Film.2021.2160p.WEB-DL.DDP5.1-GRP"), key);
    assert_ne!(same_upload_key("..."), same_upload_key("---"));
}

/// Names come from outside: nothing in them may stop the program.
#[test]
fn odd_names_do_not_panic() {
    for name in [
        "",
        " ",
        ".",
        "-",
        "---",
        "S01",
        "2024",
        "1080p",
        "é",
        ".mkv",
        "ø.ts",
        "&amp;",
        "S99999E99999",
        "日本語.2024.S01E0１.1080p-Ω",
        "S01E01-E9999",
    ] {
        parse(name);
        same_upload_key(name);
        title_key(name);
    }
    let name = "[A] Film.S01E01-E02.2026.11.21.NORDiC.ENG.1080p.DV+HDR10.Blu-ray.H.264.DTS-HD.MA5.1-GRP.mkv-xpost";
    for at in 0..name.len() {
        parse(&name[at..]);
        parse(&name[..at]);
        // Letters of more than one byte, everywhere.
        parse(&format!("{}ø{}", &name[..at], &name[at..]));
        parse(&format!("{}ø{}", &name[..at], &name[at + 1..]));
    }
}
