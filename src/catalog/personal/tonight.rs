//! What people probably open tonight, for the nightly preparation.
use std::{collections::HashSet, time::Duration};

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{episodes, load, may_open, watchlist};
use crate::{
    app::App,
    catalog::{data, data::Item},
    db,
    meta::cinemeta,
    model::{Kind, Person, Profile, Target},
    people,
    playback::history,
};

const MOST: usize = 60;
const MOST_NEXT: usize = 30;
const MOST_NEW: usize = 15;
/// How long the episode lists may take together.
const PAGES_BUDGET: Duration = Duration::from_secs(120);

/// The next episode of each series in progress, then the episodes that are new
/// tonight, then what people saved. Best first, each once, at most 60.
pub async fn likely_tonight(app: &App) -> Vec<Target> {
    let now = Utc::now();
    let people = people::all(app).unwrap_or_else(|error| {
        tracing::warn!("likely tonight: {error:#}");
        Vec::new()
    });
    let people: Vec<Person> = people.into_iter().filter(|p| p.expires_at.is_none_or(|at| at > db::now())).collect();
    let shows = episodes::saved(app);
    let deadline = tokio::time::Instant::now() + PAGES_BUDGET;
    let (mut next, mut saved) = (Vec::new(), Vec::new());
    for person in &people {
        let mut mine = Vec::new();
        for seen in history::series_in_progress(app, &person.id).into_iter().take(MOST_NEXT) {
            if seen.kind != Kind::Series || !may_open(app, person.profile, Kind::Series, &seen.id) {
                continue;
            }
            let page = if seen.id.starts_with("tt") {
                tokio::time::timeout_at(deadline, cinemeta::meta(app, Kind::Series, &seen.id)).await.ok().and_then(Result::ok)
            } else {
                None
            };
            let item = data::lookup(app, person.profile, Kind::Series, &seen.id).unwrap_or_default();
            mine.extend(next_episode(&seen, page.as_ref(), shows.get(&seen.id), &item, now));
        }
        next.push(mine);
        saved.push(watchlist::saved(app, &person.id, person.profile));
    }
    let new = new_tonight(app, &shows, &saved, now);
    let saved = saved.iter().map(|items| items.iter().map(first_part).collect()).collect();
    put_together(next, new, saved)
}

/// None when nothing newer is out. Without an episode list that knows the
/// episode just seen, the next number is a guess that TMDB's schedule can veto.
fn next_episode(seen: &Target, page: Option<&Value>, show: Option<&episodes::Show>, item: &Item, now: DateTime<Utc>) -> Option<Target> {
    let at = |season, episode| Some(Target { season, episode, ..seen.clone() });
    let page = page.map(|p| p.get("meta").unwrap_or(p));
    let number = |v: &Value, key: &str| v[key].as_u64().and_then(|n| u16::try_from(n).ok());
    let mut list: Vec<(u16, u16, &Value)> = page
        .and_then(|p| p["videos"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| Some((number(v, "season")?, number(v, "episode").or_else(|| number(v, "number"))?, v)))
        .filter(|(season, _, _)| *season > 0)
        .collect();
    list.sort_by_key(|(season, episode, _)| (*season, *episode));
    let here = (seen.season, seen.episode);
    if list.iter().any(|(season, episode, _)| (*season, *episode) == here) {
        let (season, episode, video) = list.into_iter().find(|(season, episode, _)| (*season, *episode) > here)?;
        let released = video["released"].as_str().or(video["firstAired"].as_str())?;
        let out = DateTime::parse_from_rfc3339(released).is_ok_and(|at| at <= now);
        return if out { at(season, episode) } else { None };
    }
    let newest = show.and_then(|s| s.latest(item, episodes::today(now)));
    if newest.is_some_and(|e| (e.season, e.episode) <= here) { None } else { at(seen.season, seen.episode + 1) }
}

/// Episodes out in Denmark today: the series people saved first, then the rest
/// in catalog order, Danish before English.
fn new_tonight(app: &App, shows: &episodes::Shows, saved: &[Vec<Item>], now: DateTime<Utc>) -> Vec<Target> {
    let today = episodes::today(now);
    let mut items: Vec<Item> = saved.iter().flatten().filter(|i| i.r#type == "series").cloned().collect();
    for profile in [Profile::Main, Profile::Teen] {
        if let Some(settings) = load(app, profile) {
            let snapshot = data::current(app, profile);
            items.extend(episodes::shows(&settings, &snapshot, profile, None).into_iter().cloned());
        }
    }
    let target = |item: &Item| {
        let episode = shows.get(&item.id)?.out_today(item, today)?;
        Some(Target { kind: Kind::Series, id: item.id.clone(), season: episode.season, episode: episode.episode })
    };
    items.iter().filter_map(target).collect()
}

fn first_part(item: &Item) -> Target {
    let (kind, part) = if item.r#type == "series" { (Kind::Series, 1) } else { (Kind::Movie, 0) };
    Target { kind, id: item.id.clone(), season: part, episode: part }
}

/// Takes one from each person in turn, so nobody's long list pushes the others
/// out. A saved series that is already there with a later episode is left out.
fn put_together(next: Vec<Vec<Target>>, new: Vec<Target>, saved: Vec<Vec<Target>>) -> Vec<Target> {
    fn in_turn(lists: Vec<Vec<Target>>) -> Vec<Target> {
        let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
        (0..longest).flat_map(|n| lists.iter().filter_map(move |list| list.get(n)).cloned()).collect()
    }
    let mut seen = HashSet::new();
    let mut out: Vec<Target> = in_turn(next).into_iter().filter(|t| seen.insert(t.clone())).take(MOST_NEXT).collect();
    out.extend(new.into_iter().filter(|t| seen.insert(t.clone())).take(MOST_NEW));
    let mut titles: HashSet<String> = out.iter().map(|t| t.id.clone()).collect();
    out.extend(in_turn(saved).into_iter().filter(|t| titles.insert(t.id.clone())));
    out.truncate(MOST);
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        episodes::{Episode, Show},
        *,
    };

    fn part(id: &str, season: u16, episode: u16) -> Target {
        Target { kind: if season > 0 { Kind::Series } else { Kind::Movie }, id: id.into(), season, episode }
    }

    #[test]
    fn next_episode_crosses_seasons_and_stops_when_caught_up() {
        let now = "2026-12-16T03:00:00Z".parse().unwrap();
        let video = |s: u16, e: u16, day: &str| json!({"season": s, "episode": e, "released": format!("{day}T00:00:00.000Z")});
        let finale = json!({"meta": {"videos": [video(2, 1, "2020-02-01"), video(1, 8, "2020-01-01"), video(0, 9, "2020-01-02")]}});
        let not_yet = json!({"videos": [video(1, 8, "2026-12-10"), video(1, 9, "2026-12-17")]});
        let all_seen = json!({"videos": [video(1, 7, "2020-01-01"), video(1, 8, "2020-01-08")]});
        let other = json!({"videos": [video(1, 1, "2020-01-01")]});
        let show = |last: u16, next: Option<&str>| Show {
            last: Some(Episode { season: 1, episode: last, air_date: "2026-12-09".parse().unwrap(), ..Default::default() }),
            next: next.map(|day| Episode { season: 1, episode: last + 1, air_date: day.parse().unwrap(), ..Default::default() }),
            ..Default::default()
        };
        for (name, page, show, want) in [
            ("season boundary", Some(&finale), None, Some((2, 1))),
            ("not out yet", Some(&not_yet), None, None),
            ("caught up", Some(&all_seen), None, None),
            ("no list", None, None, Some((1, 9))),
            ("a list without the episode", Some(&other), None, Some((1, 9))),
            ("TMDB: nothing newer", None, Some(show(8, Some("2026-12-17"))), None),
            ("TMDB: one more", None, Some(show(8, Some("2026-12-15"))), Some((1, 9))),
        ] {
            let got = next_episode(&part("tt0000401", 1, 8), page, show.as_ref(), &Item::default(), now);
            assert_eq!(got.map(|t| (t.season, t.episode)), want, "{name}");
        }
    }

    #[test]
    fn everybody_gets_a_turn_and_nothing_twice() {
        let got = put_together(
            vec![vec![part("tt1", 2, 3), part("tt2", 1, 5)], vec![part("tt3", 1, 2), part("tt1", 2, 3)]],
            vec![part("tt4", 1, 1), part("tt3", 1, 2)],
            vec![vec![part("tt9", 0, 0), part("tt1", 1, 1)], vec![part("tt9", 0, 0), part("tt5", 1, 1)]],
        );
        let want = ["tt1:2:3", "tt3:1:2", "tt2:1:5", "tt4:1:1", "tt9", "tt5:1:1"];
        assert_eq!(got.iter().map(Target::stremio_id).collect::<Vec<_>>(), want);
    }

    #[test]
    fn a_long_list_leaves_room_for_the_others() {
        let many = |from: u32, series: u16| (from..from + 100).map(|n| part(&format!("tt{n}"), series, series)).collect::<Vec<_>>();
        let got = put_together(vec![many(1000, 1)], many(2000, 1), vec![many(3000, 0)]);
        let count = |first: &str| got.iter().filter(|t| t.id.starts_with(first)).count();
        assert_eq!((count("tt1"), count("tt2"), count("tt3")), (MOST_NEXT, MOST_NEW, MOST - MOST_NEXT - MOST_NEW));
    }
}
