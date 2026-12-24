//! Real uploads named after what a title is called elsewhere.
use super::*;
use crate::names;

fn called(name: &str, year: u16, others: &[&str]) -> Title {
    Title { other_names: others.iter().map(|n| n.to_string()).collect(), imdb: Some("tt0000001".into()), ..film_title(name, year) }
}

fn known(target: &Target, title: &Title, name: &str, imdb: Option<&str>) -> bool {
    matches(target, title, &Release { imdb: imdb.map(Into::into), ..upload(name) }, &names::parse(name))
}

#[test]
fn a_film_under_another_name() {
    let own = Some("tt0000001");
    let pinocchio = called("Guillermo del Toro's Pinocchio", 2022, &["Pinocchio", "Pinocchio di Guillermo del Toro"]);
    let nordwand = called("North Face", 2008, &["Nordwand", "The North Face"]);
    let gromit = called("A Matter of Loaf and Death", 2008, &["Wallace & Gromit: A Matter of Loaf and Death"]);
    let cop = called("Cop & ½", 1993, &["Cop and a Half"]);
    let water = called("The Water Horse", 2007, &["The Water Horse: Legend of the Deep"]);
    for (title, name, imdb, want) in [
        (&gromit, "Wallace.and.Gromit.A.Matter.of.Loaf.and.Death.2008.1080p.BluRay.x264-GRP", None, true),
        (&cop, "Cop.and.a.Half.1993.1080p.BluRay.H264.AAC-RARBG", None, true),
        (&water, "The.Water.Horse.Legend.of.the.Deep.2007.720p.HMAX.WEB-DL.DD5.1.H.264-NINJACENTRAL", None, true),
        // No year, another year, or something other than the film.
        (&water, "The.Water.Horse.Legend.of.the.Deep.720p.BluRay.x264-REF", None, false),
        (&cop, "Cop.and.a.Half.New.Recruit.2017.1080p.WEB-DL.DD5.1.H264-FGT", None, false),
        (&water, "The.Water.Horse.Legend.of.the.Deep.2007.EXTRAS.DVDRip.x264-GRP", own, false),
        // Disney's film of the same year has the short name.
        (&pinocchio, "Pinocchio.2022.1080p.Web.DDP5.1.Atmos.HEVC.x265-CiNELiTE", None, false),
        (&pinocchio, "Pinocchio.2022.1080p.Web.DDP5.1.Atmos.HEVC.x265-CiNELiTE", Some("tt4593060"), false),
        (&pinocchio, "Pinocchio.2022.1080p.NF.WEB-DL.DDP5.1.Atmos.H.264-GRP", own, true),
        (&nordwand, "Nordwand.2008.1080p.BluRay.x264-GRP", None, false),
        (&nordwand, "Nordwand.2008.1080p.BluRay.x264-GRP", own, true),
    ] {
        assert_eq!(known(&movie("tt0000001"), title, name, imdb), want, "{name} {imdb:?}");
    }
}

#[test]
fn a_series_under_another_name() {
    let ninjago = called("Ninjago: Masters of Spinjitzu", 2012, &["LEGO Ninjago", "LEGO Ninjago: Masters of Spinjitzu"]);
    let princess = called("Little Princess", 2007, &["Den Lille Prinsesse"]);
    let killer = called("Darkness: Those Who Kill", 2019, &["Those Who Kill"]);
    let cosmos = called("Cosmos: A Personal Voyage", 1980, &["Cosmos"]);
    let csi = called("CSI: Crime Scene Investigation", 2000, &["CSI: Las Vegas"]);
    let from = called("FROM", 2022, &["Desde", "From (2022)"]);
    let own = Some("tt0000001");
    for (title, part, name, imdb, want) in [
        (&ninjago, (3, 5), "LEGO.NinjaGo.Masters.Of.Spinjitzu.S03E05.DANiSH.PDTV.x264-DKiDS", None, true),
        (&princess, (4, 28), "Den.Lille.Prinsesse.S04E28.Skyfiskeri.DANiSH.WEB.H264-DKiDS", None, true),
        (&csi, (2, 3), "CSI.Las.Vegas.S02E03.GERMAN.DL.720p.WEB.x264-GRP", own, true),
        // The name alone says too little without a Danish tag.
        (&csi, (2, 3), "CSI.Las.Vegas.S02E03.GERMAN.DL.720p.WEB.x264-GRP", None, false),
        (&ninjago, (3, 6), "LEGO.NinjaGo.Masters.Of.Spinjitzu.S03E05.DANiSH.PDTV.x264-DKiDS", own, false),
        // Another series has the shorter name.
        (&killer, (1, 2), "Those.Who.Kill.S01E02.DANiSH.720p.WEB.x264-GRP", None, false),
        (&killer, (1, 2), "Those.Who.Kill.S01E02.DANiSH.720p.WEB.x264-GRP", own, true),
        (&cosmos, (1, 1), "Cosmos.S01E01.DANiSH.1080p.WEB.x264-GRP", None, false),
        (&from, (1, 5), "From.Scratch.2022.S01E05.AAC.MP4-Mobile", None, false),
    ] {
        assert_eq!(known(&self::part(part.0, part.1), title, name, imdb), want, "{name} {imdb:?}");
    }
}
