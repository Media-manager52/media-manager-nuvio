//! Which titles a row may hold. Children's age limits live here.
use serde_json::Value;

use super::title::Title;
use crate::catalog::settings::Filter;

pub fn norm(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

pub fn country_key(value: &str) -> String {
    match norm(value).as_str() {
        "denmark" | "danmark" => "dk".into(),
        "united states" | "united states of america" | "usa" => "us".into(),
        "united kingdom" | "great britain" | "uk" => "gb".into(),
        other => other.into(),
    }
}

pub fn number(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|n| n.try_into().ok()).or_else(|| value.as_str()?.trim().parse().ok())
}

fn same(have: &[String], wanted: &[String]) -> bool {
    have.iter().any(|h| wanted.iter().any(|w| norm(h) == norm(w)))
}

fn contains(have: &[String], wanted: &[String]) -> bool {
    have.iter().any(|h| wanted.iter().any(|w| norm(h).contains(&norm(w))))
}

pub fn matches(f: &Filter, t: &Title) -> bool {
    f.all.iter().all(|child| matches(child, t))
        && (f.any.is_empty() || f.any.iter().any(|child| matches(child, t)))
        && !f.not.as_ref().is_some_and(|child| matches(child, t))
        && facts(f, t)
        && ages(f, t)
}

fn facts(f: &Filter, t: &Title) -> bool {
    let one = std::slice::from_ref;
    // An unknown year or runtime never satisfies a limit.
    let year = |ok: &dyn Fn(i32) -> bool| t.year != 0 && ok(t.year);
    let runtime = |ok: &dyn Fn(u32) -> bool| t.runtime != 0 && ok(t.runtime);
    f.year.is_none_or(|y| t.year == y)
        && f.year_min.is_none_or(|min| year(&|y| y >= min))
        && f.year_max.is_none_or(|max| year(&|y| y <= max))
        && f.runtime_min.is_none_or(|min| runtime(&|r| r >= min))
        && f.runtime_max.is_none_or(|max| runtime(&|r| r <= max))
        && f.rating_min.is_none_or(|min| t.best_rating() > 0.0 && t.best_rating() >= min)
        && f.votes_min.is_none_or(|min| t.best_votes() >= min)
        && (f.countries_any.is_empty() || f.countries_any.iter().any(|c| t.countries.contains(&country_key(c))))
        && (f.original_language_any.is_empty() || same(one(&t.language), &f.original_language_any))
        && (f.genres_any.is_empty() || same(&t.genres, &f.genres_any))
        && !same(&t.genres, &f.genres_none)
        && (f.keywords_any.is_empty() || same(&t.keywords, &f.keywords_any))
        && (f.companies_any.is_empty() || contains(&t.companies, &f.companies_any))
        && (f.networks_any.is_empty() || contains(&t.networks, &f.networks_any))
        && (f.status_any.is_empty() || same(one(&t.status), &f.status_any))
        && (f.collections_any.is_empty() || f.collections_any.iter().any(|c| number(c) == Some(t.collection)))
        && (f.tmdb_ids_any.is_empty() || f.tmdb_ids_any.contains(&t.tmdb_id))
        && (f.title_contains_any.is_empty() || contains(one(&t.name), &f.title_contains_any))
        && !contains(one(&t.name), &f.title_not_contains_any)
}

fn ages(f: &Filter, t: &Title) -> bool {
    let young_enough = |max: u8| match t.age {
        Some(age) => age <= max,
        // Without a rating: picked by hand, from a channel trusted for this
        // age, or of a trusted genre ("Kids") and not from a channel for
        // older children (DR Ultra).
        None => {
            t.curated
                || same(&t.networks, &f.unrated_networks_ok)
                || same(&t.genres, &f.unrated_genres_ok) && !same(&t.networks, &f.unrated_networks_not_ok)
        }
    };
    f.max_age.is_none_or(young_enough)
        && f.min_age.is_none_or(|min| t.age.is_some_and(|age| age >= min))
        && f.commonsense.is_none_or(|wanted| t.commonsense == wanted)
}
