//! "Til dig": films that go with what this person watched.
use std::{collections::HashMap, time::Duration};

use crate::{
    app::App,
    catalog::data::{self, Item},
    meta::tmdb,
    model::{Kind, Person},
    playback::history,
};
use futures::{StreamExt, stream};

const WATCHED: usize = 12;
const LIMIT: usize = 40;
/// A row with fewer titles than this stays away.
const LEAST: usize = 5;
/// Opened and left again says nothing about taste.
const PERCENT: u8 = 10;
const RATING: f64 = 6.0;
const WEEK: i64 = 7 * 86400;
const PATIENCE: Duration = Duration::from_secs(2);

/// Asks TMDB about the newest films this person watched, once a week each.
pub async fn row(app: &App, person: &Person) -> Vec<Item> {
    let history = history::recent(app, &person.id, 1000);
    let view = data::view(app, person.profile);
    let find = |id: &str| view.lookup(person.profile, Kind::Movie, id);
    let mut watched: Vec<u32> = Vec::new();
    for seen in history.iter().filter(|seen| seen.percent >= PERCENT) {
        let number = find(&seen.title_id).map_or(0, |item| item.tmdb_id);
        if number > 0 && !watched.contains(&number) && watched.len() < WATCHED {
            watched.push(number);
        }
    }
    let ask = |number: u32| async move {
        let path = format!("/movie/{number}/recommendations");
        // The front page waits for this row: go on without a slow answer.
        let answer = tokio::time::timeout(PATIENCE, tmdb::get(app, &path, &[], WEEK)).await;
        let answer = answer.ok().and_then(Result::ok).unwrap_or_default();
        answer["results"].as_array().into_iter().flatten().filter_map(|film| film["id"].as_u64()).collect::<Vec<_>>()
    };
    let answers = stream::iter(watched).map(ask).buffered(WATCHED).collect::<Vec<_>>().await;
    let new = |id: &u64| {
        let item = find(&format!("tmdb:{id}"))?;
        (!item.cinema && !history.iter().any(|seen| seen.title_id == item.id)).then_some(item)
    };
    let films = answers.iter().map(|ids| ids.iter().map(new).collect()).collect::<Vec<Vec<_>>>();
    let mut items = order(&films);
    items.truncate(LIMIT);
    if items.len() < LEAST { Vec::new() } else { items.into_iter().cloned().collect() }
}

/// `films`: for each watched film, newest first, what goes with it, best
/// first. The best three of each film come before the next three, so one
/// Spider-Man does not fill the screen.
fn order<'a>(films: &[Vec<Option<&'a Item>>]) -> Vec<&'a Item> {
    struct Tally<'a> {
        item: &'a Item,
        /// The first film that led here.
        from: usize,
        score: f64,
    }
    let mut found: HashMap<&str, Tally> = HashMap::new();
    for (from, films) in films.iter().enumerate() {
        for (place, item) in films.iter().enumerate() {
            let Some(item) = item else { continue };
            let Some(rating) = item.imdb_rating.filter(|rating| *rating >= RATING) else { continue };
            let score = (rating - 4.0) / ((from + 4) * (place + 10)) as f64;
            found.entry(&item.id).or_insert(Tally { item, from, score: 0.0 }).score += score;
        }
    }
    let mut found: Vec<Tally> = found.into_values().collect();
    found.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.item.id.cmp(&b.item.id)));
    let mut used: HashMap<usize, usize> = HashMap::new();
    let mut placed: Vec<(usize, &Item)> = found
        .into_iter()
        .map(|tally| {
            let used = used.entry(tally.from).or_default();
            *used += 1;
            ((*used - 1) / 3, tally.item)
        })
        .collect();
    placed.sort_by_key(|(round, _)| *round);
    placed.into_iter().map(|(_, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{model::Profile, people};

    fn film(n: u32, rating: f64) -> Item {
        Item {
            id: format!("tt{n:07}"),
            tmdb_id: n,
            r#type: "movie".into(),
            name: format!("F{n}"),
            imdb_rating: Some(rating),
            ..Default::default()
        }
    }

    #[test]
    fn three_from_each_film_first() {
        let films: Vec<Item> = (0..12).map(|n| film(n, if n == 3 { 5.9 } else { 7.0 })).collect();
        let pick = |ids: std::ops::Range<usize>| ids.map(|n| Some(&films[n])).collect::<Vec<_>>();
        let got = |lists: &[Vec<Option<&Item>>]| order(lists).iter().map(|item| item.tmdb_id).collect::<Vec<_>>();
        assert_eq!(got(&[pick(0..6), pick(6..12)]), [0, 1, 2, 6, 7, 8, 4, 5, 9, 10, 11]);
        // Two watched films agree on number 11.
        assert_eq!(got(&[pick(0..3), pick(10..12), vec![Some(&films[11])]])[..1], [11]);
        assert_eq!(got(&[vec![Some(&films[0]), None, Some(&films[11])], vec![Some(&films[11])]]), [11, 0]);
        assert!(got(&[]).is_empty());
    }

    #[tokio::test]
    async fn the_row_has_neither_seen_films_nor_films_from_the_cinemas() {
        let server = wiremock::MockServer::start().await;
        let answer = json!({ "results": (2..12).map(|n| json!({ "id": n })).collect::<Vec<_>>() });
        wiremock::Mock::given(wiremock::matchers::path("/movie/1/recommendations"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(answer))
            .expect(1)
            .mount(&server)
            .await;
        let folder = tempfile::tempdir().unwrap();
        let app = App::test(folder.path(), |config, hosts| {
            config.keys.tmdb = "k".into();
            hosts.tmdb = server.uri();
        });
        let mut films: Vec<Item> = (1..10).map(|n| film(n, 7.0)).collect();
        films[3].cinema = true;
        std::fs::write(folder.path().join("catalog-snapshot.json"), json!({ "catalogs": { "a": films } }).to_string()).unwrap();
        let person = people::add(&app, "Voksen", Profile::Main, None).unwrap();
        let watch = |id: &str, percent: i64| {
            app.db
                .with(|c| {
                    c.execute(
                        "INSERT INTO history(id,person_id,person,target,title_id,title,year,release_name,indexer,quality,size,position,sent,duration_seconds,address,device,failure,started_at,last_at)
                         VALUES (?1,?2,'Voksen',?1,?1,'x',2000,'','','',100,?3,?3,0,'','','',1,1)",
                        rusqlite::params![id, person.id, percent],
                    )
                })
                .unwrap()
        };
        watch("tt0000002", 5);
        assert!(row(&app, &person).await.is_empty(), "only opened");
        watch("tt0000001", 80);
        let names = row(&app, &person).await.into_iter().map(|item| item.name).collect::<Vec<_>>();
        assert_eq!(names, ["F3", "F5", "F6", "F7", "F8", "F9"]);
        // One slow answer does not empty the row.
        let slow = wiremock::ResponseTemplate::new(200).set_delay(Duration::from_secs(9));
        wiremock::Mock::given(wiremock::matchers::path("/movie/9/recommendations")).respond_with(slow).mount(&server).await;
        watch("tt0000009", 90);
        assert_eq!(row(&app, &person).await.len(), 5);
    }
}
