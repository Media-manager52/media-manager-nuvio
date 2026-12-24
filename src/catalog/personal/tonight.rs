//! What people probably open tonight, for the nightly preparation.
use std::{collections::HashSet, time::Duration};

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde_json::Value;

use super::{episodes, load, may_open, watchlist};
use crate::{
    app::App,
    catalog::{data, data::Item},
    db,
    meta::{cinemeta, tmdb},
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
            // Without a known next episode that is out there is nothing to prepare.
            let found = tokio::time::timeout_at(deadline, next_episode(app, person.profile, &seen, &shows, now)).await;
            mine.extend(found.ok().flatten());
        }
        next.push(mine);
        saved.push(watchlist::saved(app, &person.id, person.profile));
    }
    let new = new_tonight(app, &shows, &saved, now);
    let saved = saved.iter().map(|items| items.iter().map(first_part).collect()).collect();
    put_together(next, new, saved)
}

/// An episode's season, number and whether it is out.
type Listed = (u16, u16, bool);

/// Cinemeta's list, and TMDB's when that one does not have the episode just
/// seen, as with many Danish series.
async fn next_episode(app: &App, profile: Profile, seen: &Target, shows: &episodes::Shows, now: DateTime<Utc>) -> Option<Target> {
    let item = data::lookup(app, profile, Kind::Series, &seen.id).unwrap_or_default();
    if seen.id.starts_with("tt")
        && let Ok(page) = cinemeta::meta(app, Kind::Series, &seen.id).await
        && let Some(answer) = after(seen, cinemeta_list(&page, &item, now))
    {
        return answer;
    }
    let saved = shows.get(&seen.id).map_or(0, |show| show.tmdb_id);
    let id = episodes::tmdb_id(app, &Item { id: seen.id.clone(), ..item.clone() }, saved).await.ok().filter(|id| *id > 0)?;
    let mut list = Vec::new();
    for season in [seen.season, seen.season + 1] {
        // The season after the last one does not exist.
        if let Ok(page) = tmdb::get(app, &format!("/tv/{id}/season/{season}"), &[("language", "da-DK")], 6 * 3600).await {
            list.extend(tmdb_list(&page, season, &item, episodes::today(now)));
        }
    }
    after(seen, list).flatten()
}

fn number(value: &Value, key: &str) -> Option<u16> {
    value[key].as_u64().and_then(|n| n.try_into().ok())
}

/// A time of exactly midnight only means that the day is known.
fn cinemeta_list(page: &Value, item: &Item, now: DateTime<Utc>) -> Vec<Listed> {
    let videos = page["videos"].as_array().into_iter().flatten();
    let read = |v: &Value| {
        let released = v["released"].as_str().or(v["firstAired"].as_str()).unwrap_or_default();
        let out = DateTime::parse_from_rfc3339(released).is_ok_and(|at| match at.to_utc() {
            at if at.time() == NaiveTime::MIN => episodes::out_on(at.date_naive(), item) <= episodes::today(now),
            at => at <= now,
        });
        Some((number(v, "season")?, number(v, "episode").or_else(|| number(v, "number"))?, out))
    };
    videos.filter_map(read).collect()
}

fn tmdb_list(page: &Value, season: u16, item: &Item, today: NaiveDate) -> Vec<Listed> {
    let list = page["episodes"].as_array().into_iter().flatten();
    let read = |v: &Value| {
        let day = v["air_date"].as_str().and_then(|day| day.parse().ok());
        Some((season, number(v, "episode_number")?, day.is_some_and(|day| episodes::out_on(day, item) <= today)))
    };
    list.filter_map(read).collect()
}

/// None when the list does not have the episode just seen, so it cannot tell.
/// Else the one after it, when that one is out.
fn after(seen: &Target, mut list: Vec<Listed>) -> Option<Option<Target>> {
    let here = (seen.season, seen.episode);
    list.sort();
    list.iter().find(|(season, episode, _)| (*season, *episode) == here)?;
    let next = list.into_iter().find(|(season, episode, _)| (*season, *episode) > here);
    Some(next.filter(|(_, _, out)| *out).map(|(season, episode, _)| Target { season, episode, ..seen.clone() }))
}

/// Episodes out in Denmark today: the series people saved first, then the rest
/// in catalog order, Danish before English.
fn new_tonight(app: &App, shows: &episodes::Shows, saved: &[Vec<Item>], now: DateTime<Utc>) -> Vec<Target> {
    let today = episodes::today(now);
    let shows_today = |item: &Item| shows.get(&item.id).is_some_and(|show| show.out_today(item, today).is_some());
    let mut items: Vec<Item> = saved.iter().flatten().filter(|i| i.r#type == "series").cloned().collect();
    for profile in [Profile::Main, Profile::Teen] {
        if let Some(settings) = load(app, profile) {
            let snapshot = data::current(app, profile);
            let listed = episodes::shows(&settings, &snapshot, profile, None).into_iter();
            let today = listed.filter(|item| shows_today(item) && may_open(app, profile, Kind::Series, &item.id));
            items.extend(today.cloned());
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

    use super::*;

    fn part(id: &str, season: u16, episode: u16) -> Target {
        Target { kind: if season > 0 { Kind::Series } else { Kind::Movie }, id: id.into(), season, episode }
    }

    #[test]
    fn next_episode_crosses_seasons_and_stops_when_caught_up() {
        let now = "2026-12-16T03:00:00Z".parse().unwrap();
        let seen = part("tt0000401", 1, 8);
        let video = |s: u16, e: u16, day: &str| json!({"season": s, "episode": e, "released": format!("{day}T00:00:00.000Z")});
        for (name, videos, want) in [
            ("season boundary", vec![video(2, 1, "2020-02-01"), video(1, 8, "2020-01-01"), video(0, 9, "2020-01-02")], Some(Some((2, 1)))),
            ("not out yet", vec![video(1, 8, "2026-12-10"), video(1, 9, "2026-12-17")], Some(None)),
            ("tonight in America", vec![video(1, 8, "2026-12-09"), video(1, 9, "2026-12-16")], Some(None)),
            ("last night in America", vec![video(1, 8, "2026-12-08"), video(1, 9, "2026-12-15")], Some(Some((1, 9)))),
            (
                "with a time",
                vec![video(1, 8, "2026-12-09"), json!({"season": 1, "episode": 9, "released": "2026-12-16T02:00:00Z"})],
                Some(Some((1, 9))),
            ),
            ("no date", vec![video(1, 8, "2026-12-10"), json!({"season": 1, "episode": 9})], Some(None)),
            ("caught up", vec![video(1, 7, "2020-01-01"), video(1, 8, "2020-01-08")], Some(None)),
            ("a list without the episode", vec![video(1, 1, "2020-01-01"), video(2, 1, "2020-01-01")], None),
            ("no list", vec![], None),
        ] {
            let got = after(&seen, cinemeta_list(&json!({ "videos": videos }), &Item::default(), now));
            assert_eq!(got.map(|next| next.map(|t| (t.season, t.episode))), want, "{name}");
        }
    }

    #[test]
    fn tmdbs_seasons_follow_the_danish_day() {
        let today = "2026-12-16".parse().unwrap();
        let page = json!({"episodes": [{"episode_number": 8, "air_date": "2026-12-09"}, {"episode_number": 9, "air_date": "2026-12-16"}, {"episode_number": 10, "air_date": null}]});
        for (language, seen, want) in [("da", 8, Some(9)), ("en", 8, None), ("da", 9, None), ("da", 10, None)] {
            let item = Item { language: language.into(), ..Default::default() };
            let got = after(&part("tt1", 1, seen), tmdb_list(&page, 1, &item, today)).flatten();
            assert_eq!(got.map(|t| t.episode), want, "{language} {seen}");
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
