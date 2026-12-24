//! Real lists where this program and the old one chose differently.
use super::*;

/// A choice as the search makes it from this name.
fn real(name: &str) -> Candidate {
    Candidate { facts: crate::names::parse(name), ..copy(name) }
}

#[test]
fn real_lists_start_with_the_copy_a_family_wants() {
    let da: &[&str] = &["da", "en", "sv"];
    let en: &[&str] = &["en"];
    for (viewer, target, list) in [
        // A name silent about speech is no better for a child than English
        // with Danish text.
        (
            child(),
            film(),
            vec![
                real("Let.It.Snow.2019.2160p.NF.WEB-DL.Hybrid.H265.DV.HDR.DDP.5.1.English-HONE").audio(en).subs(da),
                real("Let.It.Snow.2019.2160p.NF.WEB-DL.DDP5.1.DV.MP4.x265-DVSUX"),
                real("Let.It.Snow.2019.720p.NF.WEBRip.DDP5.1.x264-LAZY").subs(da),
            ],
        ),
        // Still before both: probably Danish speech.
        (
            child(),
            film(),
            vec![
                real("Titan.A.E.2000.NORDiC.ENG.1080p.WEB-DL.H.264-RAPiDCOWS"),
                real("Titan.A.E..2000.Upscaled.WEB-DL.2160p.HDR10.DDP.5.1.x265-E-xpost"),
            ],
        ),
        // The indexer lists only English text: no reason for a phone copy.
        (adult(), episode(6), vec![real("PJ.Masks.S02E06.1080p.WEB.h264-SALT").audio(en).subs(en), real("PJ.Masks.S02E06.AAC.MP4-Mobile")]),
        // In the same resolution a copy nobody has read may have Danish text.
        (
            adult(),
            episode(5),
            vec![
                real("Wolf.Creek.S02E05.1080p.WEB.h264-CONVOY"),
                real("Wolf.Creek.S02E05.1080p.BluRay.x264.AVC.DTS.5.1").audio(en).subs(en),
            ],
        ),
        // Both are here: then the best of them, not the other one, is first.
        (
            adult(),
            film(),
            vec![
                real("Make.the.Yuletide.Gay.2009.BluRay.Remux.1080p.AVC.FLAC-XZ-AsRequested").ready(),
                real("Make.the.Yuletide.Gay.2009.1080p.BluRay.x264-OFT").ready(),
                real("Make.the.Yuletide.Gay.2009.BluRay.1080p.x264.FLAC-XZ"),
            ],
        ),
    ] {
        let want = list[0].id.clone();
        let mut turned = list.clone();
        turned.reverse();
        for list in [list, turned] {
            assert_eq!(order(&viewer, &target, &list)[0], want);
        }
    }
}

#[test]
fn sound_that_only_the_indexer_tells() {
    let told = |name: &str, format: &str, channels: u8| {
        let mut c = real(name);
        c.facts.audio_format = c.facts.audio_format.or(Some(format.into()));
        (c.release.audio_format, c.release.audio_channels) = (Some(format.into()), Some(channels));
        Facts::read(&adult(), &film(), &english(), &c).sound
    };
    for (name, format, channels, want) in [
        ("Under.Wraps.2021.1080p.WEB.h264-KOGi", "EAC3", 6, "Dolby Digital+ 5.1"),
        ("PJ.Masks.S02E06.1080p.WEB.h264-SALT", "AAC", 2, "AAC stereo"),
        ("Titan.A.E.2000.1080p.BluRay.DTS.x264-GRP", "DTS", 6, "DTS 5.1"),
        ("Titan.A.E.2000.1080p.WEB-DL.DDP5.1.H.264-GRP", "EAC3", 2, "Dolby Digital+ 5.1"),
        // The first track is not the one in the name.
        ("Titan.A.E.2000.1080p.BluRay.TrueHD.x264-GRP", "AC3", 2, "Dolby TrueHD"),
    ] {
        assert_eq!(told(name, format, channels), want, "{name} {format} {channels}");
    }
}
