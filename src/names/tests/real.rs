//! Names found where the old and the new program disagreed on 1.6 million
//! real releases, and one of them was wrong.
use super::*;

/// "da / en nordic | P1080 WEB-DL EAC3"
fn read(name: &str) -> String {
    let f = parse(name);
    let video = [("DV", f.dolby_vision), ("HDR", f.hdr10)].into_iter().filter(|(_, is)| *is).map(|(word, _)| word);
    let words = video.chain([f.source.as_deref().unwrap_or("?"), f.audio_format.as_deref().unwrap_or("?")]).collect::<Vec<_>>();
    format!("{} | {:?} {}", languages(name), f.resolution, words.join(" ")).trim_start().into()
}

#[test]
fn names_the_two_programs_read_differently() {
    table(
        &[
            ("Laerkevej.S02.DANiSH.READNFO.1080p.WEB-DL.H.264-GROUP", "da | P1080 WEB-DL ?".into()),
            ("Stormester.S05E03.DANiSH.PREAiR.720p.WEB.H264-EGEN", "da | P720 WEB-DL ?".into()),
            ("Luksusfaelden.S19-S25.DANiSH.MIXED.720p.WEB-DL.H.264", "da | P720 WEB-DL ?".into()),
            ("Greys.Anatomy.S22E11.NORDiC.READNFO.1080p.WEB-DL.DDP5.1.H.264-GRANiTEN", "nordic | P1080 WEB-DL EAC3".into()),
            ("Billions.S05E06.The.Nordic.Model.1080p.WEBRip.H265-d3g", "| P1080 WEBRip ?".into()),
            ("Krummernes.Jul.S01.1080p.WEB-DL.AAC2.0.H.264-DANiSH", "da | P1080 WEB-DL AAC".into()),
            ("Descendants 2015 Dk Eng 1080p Web-Dl Dd5.1 h264-DDP", "da en | P1080 WEB-DL AC3".into()),
            ("Star.Wars.The.Bad.Batch.S03E12.DK.SV.ENG.1080p.WEB-DL.H.264.DDP5.1-BANDOLEROS", "da en | P1080 WEB-DL EAC3".into()),
            ("Fahrenheit.9.11.2004.Retail.DK.ENsubs.720p.WEB-DL.H.264.DD5.1-TWA", "/ da | P720 WEB-DL AC3".into()),
            ("12.Days.of.Giving.2017.Retail.DK.NOsubs.1080p.WEB-DL.H.264.DD2.0-TWA", "/ da | P1080 WEB-DL AC3".into()),
            ("The.Rookie.S07.DK.SV.FI.EN.subs.1080p.WEB-DL.H.264.DDP5.1-SHOWTiME", "/ da | P1080 WEB-DL EAC3".into()),
            ("Lassie.Come.Home.1943.DANiSH.SWEDiSH.Subs.1080p.WEBRip.DD2.0.x264-SbR", "/ da sv | P1080 WEBRip AC3".into()),
            ("Rejseholdet.S01E04.DANiSH.NORDiCSUBS.1080p.AMZN.WEB-DL.DDP2.0.H.265-BSE", "da | P1080 WEB-DL EAC3".into()),
            ("Oxen.S01.DANiSH.SWESUB.1080p.WEB-DL.H264-P2P", "da / sv | P1080 WEB-DL ?".into()),
            ("Terrifier.2016.NORDiC.1080pWEB-DL.DD5.1.H.264-GROUP", "nordic | P1080 WEB-DL AC3".into()),
            (
                "The.Hunchback.of.Notre.Dame.1996.1080pNORDiC.ENG.WEB-DL.DDP5.1.H.264-GRANiTEN",
                "en NORDIC-SPEECH | P1080 WEB-DL EAC3".into(),
            ),
            ("Dallas.Buyers.Club.2013.1080p.NOR.Blu-ray.Remux.AVC.DTS-HD.MA.5.1-KRaLiMaRKo", "| P1080 Remux DTS-HD MA".into()),
            ("Carrie.1976.2160p.GER.UHD.Blu-ray.REMUX.HEVC.DTS-HD.MA5.1-HDH", "| P2160 Remux DTS-HD MA".into()),
            ("Peacemaker.2022.S01E05.Monkey.Dory.1080p.ITA-ENG.BluRay.x265.AAC-V3SP4EV3R", "it en | P1080 BluRay AAC".into()),
            ("Otto.Er.Et.Naesehorn.2013.DANISH.NOR.1080p.BluRay.x264-VideoGod", "da no | P1080 BluRay ?".into()),
            ("Homeland.8x02.Il.Ricatto.ITA.WEBMux.x264-NovaRip", "it | Unknown WEB-DL ?".into()),
            ("WWE.Monday.Night.RAW.2021-09-06.German.HDTVRiP.x264-SPORTY", "de | Unknown HDTV ?".into()),
            ("Pokemon.S01E51.Bulbasaurs.Mysterious.Garden.NORWEGiAN.VHS-RiP-MoonOrAStar", "no | Unknown ? ?".into()),
            ("The Walking Dead The Ones Who Live s01E04 1080p web H264-GP-TV-Eng", "en | P1080 WEB-DL ?".into()),
            ("Better.Call.Saul.S02E09.Nailed.BluRay.1080pDts-HDMa5.1.AVC-PiR8", "| P1080 Disc DTS-HD MA".into()),
            ("Star.Trek.The.Next.Generation.S04E03.Brothers.1080pWEBRip.10Bit.HEVC.DDP2.0-d3g", "| P1080 WEBRip EAC3".into()),
            ("Downton.Abbey.S03E01.German.AC3.DL1080p.BluRay.x265-FuN", "de dual | P1080 BluRay AC3".into()),
            ("The.Grinch.20181080p.BluRay.x264-CMRG", "| P1080 BluRay ?".into()),
            (
                "Citizen.Kane.1941.Criterion.Collection.UHDBluRay.2160p.10bit.DoVi.2Audio.DTS-HD.MA.1.0.x265-beAst",
                "| P2160 DV BluRay DTS-HD MA".into(),
            ),
            ("Yellowstone.2018.S01E06.The.Remembering.1080p.BluRay.10Bir.AC-3TrueHD5.1.HEVC-d3g", "| P1080 BluRay TrueHD".into()),
            ("Seinfeld.S02E10.The.Baby.Shower.1991.Web.1080p.x264.FAAC-HDLB", "| P1080 WEB-DL AAC".into()),
            ("WWE.Friday.Night.SmackDown.2025.05.23.1080p.HDTV.MPEG-TS-Star", "| P1080 HDTV ?".into()),
            ("Escape.from.Planet.Earth.INTERNAL.CAM.XVID-SKA", "| Unknown CAM ?".into()),
            ("The.Batman.2022.German.HDTS.MD.x264-MEGA", "de | Unknown CAM ?".into()),
            (
                "Gladiator.2000.1080p.Remastered.Edition.Extended.Cut.Blu-ray.Remux.AVC.DTS-HD.MA.5.1-HDRemuX",
                "| P1080 Remux DTS-HD MA".into(),
            ),
            ("AEW.Dynamite.2026.04.08.1080p.WEB.TrillerTV.h264-SpaZe", "| P1080 WEB-DL ?".into()),
        ],
        read,
    );
}
