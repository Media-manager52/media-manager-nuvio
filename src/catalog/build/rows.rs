//! From titles to the finished rows of one catalog.
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, HashSet},
};

use chrono::NaiveDate;

use super::{
    available::Availability,
    filter::{matches, norm},
    title::{Title, sort_name},
};
use crate::catalog::{
    data::Item,
    settings::{self, Filter, Library, Row, Settings},
};

pub type Rows = HashMap<String, Vec<Item>>;

/// Gives a row without an id the same one the addon reads it by.
pub fn fill_ids(settings: &mut Settings) {
    for library in &mut settings.libraries {
        library.id = library.id.trim().into();
        for row in &mut library.rows {
            row.id = row.id.trim().into();
            if row.id.is_empty() {
                let words = row.name.to_lowercase();
                let words = words.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>();
                row.id = format!("{}-{}", library.id, words.join("-"));
            }
        }
    }
}

/// The rule for the whole catalog, without its languages where they do not
/// count (Danish productions in another language, Studio Ghibli).
pub fn every(settings: &Settings, library: &Library, row: &Row) -> Filter {
    let mut every = settings.filter.clone();
    if library.all_languages || row.all_languages {
        every.original_language_any.clear();
    }
    every
}

fn compare(sort: &str, a: &Title, b: &Title) -> Ordering {
    let name = || sort_name(a).cmp(&sort_name(b));
    let popular = || b.popularity.total_cmp(&a.popularity);
    let votes = || b.best_votes().cmp(&a.best_votes());
    let newest = || b.year.cmp(&a.year);
    match sort {
        "rating_desc" => b.best_rating().total_cmp(&a.best_rating()).then_with(votes),
        "most_voted" => votes().then_with(popular),
        "votes_desc" => popular().then_with(votes),
        "year_asc" => newest().reverse(),
        "year_desc" => newest().then_with(popular).then_with(votes),
        "title" => Ordering::Equal,
        _ => popular().then_with(newest),
    }
    .then_with(name)
}

/// The row's titles: filtered, sorted and cut to its limit. `titles` are its
/// candidates in list order.
pub fn select(
    settings: &Settings,
    library: &Library,
    row: &Row,
    titles: impl Iterator<Item = Title>,
    available: &Availability,
    today: NaiveDate,
) -> Vec<Item> {
    let every = every(settings, library, row);
    // A hand-made list is taken as it is: "Julefilm" wants "jul" in the title
    // and would drop Nøddebo præstegård. The other two rules still apply.
    let trusted = row.trust_list && row.mdblist.is_some();
    let curated: HashSet<u32> = library.curated.iter().filter_map(super::filter::number).collect();
    let today = today.to_string();
    let mut seen = HashSet::new();
    let mut chosen: Vec<Title> = titles
        .filter_map(|mut t| {
            t.curated = curated.contains(&t.tmdb_id);
            t.dress(settings);
            // Not out yet, unless picked by hand: this year's julekalender is
            // listed before it starts.
            let out = t.released <= today || t.curated;
            let ok = t.year != 0
                && out
                && !(row.wide && t.wide.is_empty() && t.background.is_empty())
                && matches(&every, &t)
                && (trusted || matches(&library.filter, &t))
                && matches(&row.filter, &t);
            (ok && seen.insert(t.imdb.clone())).then_some(t)
        })
        .collect();
    match row.sort.as_str() {
        "list" => {}
        "available_desc" => chosen.sort_by(|a, b| available.compare(a, b, &row.available_in)),
        sort => chosen.sort_by(|a, b| compare(sort, a, b)),
    }
    if row.sort != "available_desc" {
        // The most talked about films are often still in the cinemas only.
        chosen.sort_by_key(|title| !available.at_home(title));
    }
    chosen.iter().take(limit(row)).map(|title| Item { cinema: !available.at_home(title), ..title.item() }).collect()
}

/// Titles of a row seen without scrolling.
const SEEN: usize = 12;

/// The biggest films would be first in half the rows of the front page. Each
/// title is among the first of one row only; further on it is in all of them.
/// Films only in the cinemas stay last.
pub fn vary(settings: &Settings, rows: &mut Rows, month: u32) {
    let known: HashMap<&str, &Row> = settings.libraries.iter().flat_map(|l| &l.rows).map(|r| (r.id.as_str(), r)).collect();
    let mut seen = HashSet::new();
    for id in &settings.front_page {
        for part in settings::made_of(id) {
            seen.extend(rows.get(*part).into_iter().flat_map(|items| items.iter().take(SEEN)).map(|item| item.id.clone()));
        }
        let row = known.get(id.as_str());
        // Christmas films are not on the front page in March.
        if row.is_some_and(|row| !row.home_months.is_empty() && !row.home_months.contains(&month)) {
            continue;
        }
        let Some(items) = rows.get_mut(id) else { continue };
        let other = items.iter().filter(|item| !seen.contains(&item.id) && !item.cinema).count();
        // A row of new films keeps its order.
        if other >= SEEN && row.is_none_or(|row| row.sort != "available_desc") {
            let mut first = 0;
            let (mut front, rest): (Vec<Item>, Vec<Item>) = std::mem::take(items).into_iter().partition(|item| {
                let new = first < SEEN && !seen.contains(&item.id) && !item.cinema;
                first += usize::from(new);
                new
            });
            front.extend(rest);
            *items = front;
        }
        seen.extend(items.iter().take(SEEN).map(|item| item.id.clone()));
    }
}

pub fn limit(row: &Row) -> usize {
    if row.limit == 0 { 30 } else { row.limit as usize }
}

/// A row with `extend_from_snapshot` also takes titles of its language and
/// genre that other rows found.
pub fn extend(settings: &Settings, rows: &mut Rows) {
    let languages = &settings.filter.original_language_any;
    let mut all: BTreeMap<(String, String), Item> = BTreeMap::new();
    for item in rows.values().flatten().filter(|i| languages.is_empty() || languages.contains(&i.language)) {
        all.entry((item.r#type.clone(), item.id.clone())).or_insert_with(|| item.clone());
    }
    for library in &settings.libraries {
        for row in library.rows.iter().filter(|r| r.enabled && r.extend_from_snapshot) {
            let genres: HashSet<String> = row.filter.genres_any.iter().map(|g| norm(g)).collect();
            let speaks = |item: &Item| row.filter.original_language_any.contains(&item.language);
            let mut items = rows.remove(&row.id).unwrap_or_default();
            items.retain(speaks);
            let have: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
            let mut more: Vec<&Item> = all
                .values()
                .filter(|i| i.r#type == library.r#type && !have.contains(&i.id) && speaks(i))
                .filter(|i| i.genres.iter().any(|g| genres.contains(&norm(g))))
                .collect();
            let rating = |i: &Item| i.imdb_rating.unwrap_or(0.0);
            more.sort_by(|a, b| {
                rating(b).total_cmp(&rating(a)).then_with(|| norm(&a.name).cmp(&norm(&b.name))).then_with(|| a.id.cmp(&b.id))
            });
            items.extend(more.into_iter().cloned());
            items.sort_by_key(|item| item.cinema);
            items.truncate(limit(row));
            put(rows, &row.id, items);
        }
    }
}

/// A `union` row ("Alle A–Å") holds every title of its library's other rows,
/// and its own when it asks TMDB itself (`candidates`).
pub fn unions(settings: &Settings, rows: &mut Rows) {
    for library in &settings.libraries {
        for row in library.rows.iter().filter(|r| r.enabled && r.union) {
            let mut items = rows.remove(&row.id).unwrap_or_default();
            let mut seen: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
            for sibling in library.rows.iter().filter(|r| !r.union) {
                for item in rows.get(&sibling.id).into_iter().flatten() {
                    if seen.insert(item.id.clone()) {
                        items.push(item.clone());
                    }
                }
            }
            items.sort_by_cached_key(|i| norm(&i.name));
            items.truncate(if row.limit == 0 { 3000 } else { row.limit as usize });
            put(rows, &row.id, items);
        }
    }
}

pub fn put(rows: &mut Rows, id: &str, items: Vec<Item>) {
    if !items.is_empty() {
        rows.insert(id.into(), items);
    }
}

pub fn count_titles(rows: &Rows) -> usize {
    rows.values().flatten().map(|i| i.id.as_str()).collect::<HashSet<_>>().len()
}

/// Too much is gone to be true: a tenth of the rows or a fifth of the titles.
/// It usually means that a source was down.
pub fn lost_too_much(old: &Rows, new: &Rows) -> bool {
    new.len() * 10 < old.len() * 9 || count_titles(new) * 10 < count_titles(old) * 8
}

/// Rows that fell to under a quarter: a filter or a source broke.
pub fn shrunk(old: &Rows, new: &Rows) -> Vec<(String, usize, usize)> {
    let now = |id: &str| new.get(id).map_or(0, Vec::len);
    let mut rows: Vec<_> = old.iter().map(|(id, items)| (id.clone(), items.len(), now(id))).collect();
    rows.retain(|(_, before, now)| *before >= 20 && now * 4 < *before);
    rows.sort();
    rows
}
