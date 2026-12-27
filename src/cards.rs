//! Orders the choices and writes the Danish cards. Pure.
mod facts;
pub(crate) use facts::has_danish;
mod order;
#[cfg(test)]
mod tests;
mod text;

use crate::model::{Candidate, Card, Target, Title, Viewer};
use facts::{Facts, Speech, Subtitles};
use text::Role;

/// The most cards a list shows.
const MAX_CARDS: usize = 4;

/// Everything that can play, best first.
#[derive(Debug, Default)]
pub struct Ranking {
    /// What the TV shows.
    pub shown: Vec<Candidate>,
    /// Not shown, but good for when a shown one cannot play.
    pub rest: Vec<Candidate>,
}

pub fn rank_all(viewer: &Viewer, target: &Target, title: &Title, candidates: Vec<Candidate>) -> Ranking {
    order::rank(viewer, target, title, candidates)
}

/// Best first, duplicates merged, already limited to what a TV shows.
pub fn rank(viewer: &Viewer, target: &Target, title: &Title, candidates: Vec<Candidate>) -> Vec<Candidate> {
    rank_all(viewer, target, title, candidates).shown
}

/// The cards of a ranked list. Only a whole list knows which card is first
/// ("▶ Førstevalg") and which is the lighter copy ("Mindre fil").
pub fn cards(viewer: &Viewer, target: &Target, title: &Title, ranked: &[Candidate]) -> Vec<Card> {
    let facts: Vec<Facts> = ranked.iter().map(|c| Facts::read(viewer, target, title, c)).collect();
    let roles = order::roles(&facts.iter().zip(ranked).collect::<Vec<_>>(), target, viewer.person.profile.children());
    let mut cards: Vec<Card> =
        ranked.iter().zip(&facts).zip(roles).map(|((candidate, facts), role)| write(viewer, target, candidate, facts, role)).collect();
    for (i, card) in cards.iter_mut().enumerate() {
        if i == 0 {
            card.name = text::join(" · ", ["▶ Førstevalg", &card.name]);
        } else if card.name.is_empty() {
            card.name = "Ukendt kvalitet".into();
        }
    }
    cards
}

/// One card on its own, without the marks only a list can give (see `cards`).
pub fn card(viewer: &Viewer, target: &Target, title: &Title, candidate: &Candidate) -> Card {
    let facts = Facts::read(viewer, target, title, candidate);
    let role = if facts.starts_at_once(candidate) { Role::Ready } else { Role::Plain };
    write(viewer, target, candidate, &facts, role)
}

fn write(viewer: &Viewer, target: &Target, candidate: &Candidate, facts: &Facts, role: Role) -> Card {
    let kids = viewer.person.profile.children();
    Card {
        name: text::name(facts, role, kids),
        title: text::body(target, candidate, facts, role, kids),
        url: format!("{}/usenet/{}", viewer.base_url, candidate.id),
        hints: text::hints(candidate, facts),
    }
}

/// `1080p`, `4K`, … for history and the live view. Empty when unknown.
pub fn quality(candidate: &Candidate) -> String {
    facts::picture(candidate).shown().into()
}

/// Danish speech, as the card says it: 2 yes, 1 maybe, 0 nothing points to it.
pub fn danish_speech(title: &Title, candidate: &Candidate) -> u8 {
    match facts::speech(title, candidate) {
        facts::Speech::Claimed | facts::Speech::Measured => 2,
        facts::Speech::Maybe => 1,
        _ => 0,
    }
}

/// A copy that is only right when nothing else is there: a foreign dub, a 3D
/// copy, or Dolby Vision this person's TV may show in purple and green. It must
/// never take over by itself for a copy that is not.
pub fn last_resort(viewer: &Viewer, target: &Target, title: &Title, candidate: &Candidate) -> bool {
    Facts::read(viewer, target, title, candidate).unwanted != facts::Unwanted::No
}
