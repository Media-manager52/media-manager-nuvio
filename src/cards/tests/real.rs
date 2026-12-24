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
