//! Derive a row only from titles already visible in its source. No provider
//! calls or extra on-disk snapshots. Rebuild on settings and catalog changes.
use super::{Item, Plan, Snapshot, genres};
use crate::catalog::settings::Row;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

pub(super) fn rebuild(snapshot: &mut Arc<Snapshot>, old: &Plan, new: &Plan) {
    if old.subsets.is_empty() && new.subsets.is_empty() {
        return;
    }
    let snapshot = Arc::make_mut(snapshot);
    for row in old.subsets.iter().chain(&new.subsets) {
        snapshot.catalogs.remove(&row.id);
    }
    for row in &new.subsets {
        let Some(items) = snapshot.catalogs.get(&row.studio_source) else { continue };
        let chosen = select(row, items);
        if !chosen.is_empty() {
            snapshot.catalogs.insert(row.id.clone(), chosen);
        }
    }
}

fn select(row: &Row, items: &[Item]) -> Vec<Item> {
    let f = &row.filter;
    let year = |item: &Item| item.release_info.get(..4).and_then(|n| n.parse::<i32>().ok());
    let order: HashMap<_, _> = row.studio_ids.iter().enumerate().rev().map(|(i, id)| (id, i)).collect();
    let rank = |i: &Item| {
        order
            .get(&i.id)
            .copied()
            .into_iter()
            .chain((i.tmdb_id != 0).then(|| order.get(&format!("tmdb:{}", i.tmdb_id)).copied()).flatten())
            .min()
    };
    let mut seen = HashSet::new();
    let mut selected: Vec<_> = items
        .iter()
        .filter(|i| {
            !i.id.is_empty()
                && (order.is_empty() || rank(i).is_some())
                && f.year_min.is_none_or(|n| year(i).is_some_and(|y| y >= n))
                && f.year_max.is_none_or(|n| year(i).is_some_and(|y| y <= n))
                && f.rating_min.is_none_or(|n| i.imdb_rating.is_some_and(|r| r >= n))
                && f.runtime_max.is_none_or(|n| i.runtime.is_some_and(|m| m > 0 && m <= n))
                && (f.original_language_any.is_empty() || f.original_language_any.iter().any(|l| l.eq_ignore_ascii_case(&i.language)))
                && (f.genres_any.is_empty() || f.genres_any.iter().any(|g| genres::has(&i.genres, g)))
                && seen.insert(&i.id)
        })
        .collect();
    match row.sort.as_str() {
        "rating_desc" => selected.sort_by(|a, b| b.imdb_rating.partial_cmp(&a.imdb_rating).unwrap_or(std::cmp::Ordering::Equal)),
        "year_desc" => selected.sort_by_key(|i| std::cmp::Reverse(year(i))),
        "year_asc" => selected.sort_by_key(|i| (year(i).is_none(), year(i))),
        "title" => selected.sort_by_cached_key(|i| genres::danish_order(&i.name)),
        "list" if !order.is_empty() => selected.sort_by_cached_key(|i| rank(i)),
        _ => {}
    }
    selected.into_iter().take(if row.limit == 0 { 30 } else { row.limit.min(3000) as usize }).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::settings::Settings;
    use serde_json::json;
    #[test]
    fn subset_cannot_import_from_teen_or_another_local_row() {
        let settings: Settings = serde_json::from_value(json!({"libraries":[
            {"id":"kids","name":"Børn","type":"movie","rows":[
                {"id":"films"},{"id":"local-a","studio_source":"films","studio_ids":["tt9","tt2","tt1","tt3"],"sort":"list",
                "match":{"genres_any":["Komedie"],"original_language_any":["da"],"runtime_max":120,"year_min":2010,"rating_min":6.0}},
                {"id":"local-b","studio_source":"teen"},{"id":"local-c","studio_source":"local-a"}]},
            {"id":"teens","name":"Unge","type":"movie","teen":true,"rows":[{"id":"teen"}]}
        ]}))
        .unwrap();
        let plan = Plan::new(&settings);
        assert!(plan.row("local-b").is_none() && plan.row("local-c").is_none());
        let film = |id: &str| Item {
            id: id.into(),
            language: "da".into(),
            genres: vec!["Comedy".into()],
            release_info: "2020".into(),
            runtime: Some(90),
            imdb_rating: Some(7.5),
            ..Default::default()
        };
        let mut snapshot = Arc::new(Snapshot::default());
        let map = &mut Arc::make_mut(&mut snapshot).catalogs;
        map.insert("teen".into(), vec![film("tt9")]);
        map.insert("films".into(), vec![film("tt1"), film("tt2"), Item { runtime: None, ..film("tt3") }, film("tt4")]);
        rebuild(&mut snapshot, &Plan::default(), &plan);
        let ids: Vec<_> = snapshot.catalogs["local-a"].iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["tt2", "tt1"]);
        rebuild(&mut snapshot, &plan, &Plan::default());
        assert!(!snapshot.catalogs.contains_key("local-a"));
    }
}
