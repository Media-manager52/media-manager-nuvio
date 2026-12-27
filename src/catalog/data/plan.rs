//! The rows the settings ask for, as the TV sees them.
use crate::{catalog::settings::Settings, model::Kind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filled {
    /// From the nightly built catalog.
    Nightly,
    /// New or coming episodes.
    Episodes,
    /// From what people watched; films and series together.
    Playback,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub id: String,
    /// Without the library's name in front.
    pub name: String,
    pub kind: Kind,
    /// The library's name. It is also the row's type in the manifest, so each
    /// library is one Type in Nuvio's Discover.
    pub shelf: String,
    pub library: String,
    pub teen: bool,
    pub filled: Filled,
    pub wide: bool,
    home: bool,
    pub(crate) home_months: Vec<u32>,
}

impl Row {
    pub fn in_season(&self, month: u32) -> bool {
        self.home_months.is_empty() || self.home_months.contains(&month)
    }

    pub fn on_home(&self, month: u32) -> bool {
        self.home && self.in_season(month)
    }

    /// A row answers to its library's name and to `movie`/`series`: links
    /// saved before rows had libraries still use the latter.
    pub fn answers(&self, kind: &str) -> bool {
        kind == self.kind.as_str() || kind == self.shelf
    }
}

/// One search per library, so a search does not show the same title once for
/// every row it is in.
#[derive(Clone, Debug)]
pub struct Search {
    pub id: String,
    pub library: String,
    pub name: String,
    pub kind: Kind,
    pub teen: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub(super) subsets: Vec<crate::catalog::settings::Row>,
    pub rows: Vec<Row>,
    pub searches: Vec<Search>,
    /// Ids in the order of the front page; empty: the order of `rows`.
    pub front_page: Vec<String>,
}

impl Plan {
    pub fn new(settings: &Settings) -> Plan {
        let mut plan = Plan { front_page: settings.front_page.clone(), ..Default::default() };
        for library in &settings.libraries {
            let kind = match library.r#type.as_str() {
                "movie" => Kind::Movie,
                "series" => Kind::Series,
                _ => continue,
            };
            let (key, shelf) = (library.id.trim(), library.name.trim());
            if key.is_empty() || shelf.is_empty() {
                tracing::warn!("catalog settings: a library without id or name is left out");
                continue;
            }
            let mut searchable = false;
            for row in library.rows.iter().filter(|row| row.enabled) {
                let id = row.id.trim();
                let filled = match (row.episodes.trim(), row.playback.trim()) {
                    ("", "") => Filled::Nightly,
                    ("new" | "upcoming", _) if kind == Kind::Series => Filled::Episodes,
                    ("", "family_popular") => Filled::Playback,
                    _ => {
                        tracing::warn!("catalog settings: row {id:?} has an unknown source and is left out");
                        continue;
                    }
                };
                let twice = plan.rows.iter_mut().find(|row| row.id == id);
                if id.is_empty() || twice.is_some() {
                    tracing::warn!("catalog settings: row id {id:?} is missing or used twice");
                    if let Some(first) = twice {
                        first.teen |= library.teen;
                    }
                    continue;
                }
                if !row.studio_source.is_empty() {
                    let source = &row.studio_source;
                    let unique =
                        |wanted: &str| settings.libraries.iter().flat_map(|l| &l.rows).filter(|r| r.id.trim() == wanted).count() == 1;
                    if !id.starts_with("local-")
                        || !unique(id)
                        || !unique(source)
                        || !library.rows.iter().any(|r| {
                            r.id.trim() == source
                                && r.enabled
                                && r.studio_source.is_empty()
                                && r.episodes.is_empty()
                                && r.playback.is_empty()
                                && !r.union
                        })
                    {
                        continue;
                    }
                    plan.subsets.push(row.clone());
                }
                searchable |= filled == Filled::Nightly;
                let name = row.name.trim();
                let short = name.strip_prefix(shelf).and_then(|rest| rest.strip_prefix(" · ")).unwrap_or(name);
                plan.rows.push(Row {
                    id: id.into(),
                    name: short.into(),
                    kind,
                    shelf: shelf.into(),
                    library: key.into(),
                    teen: library.teen,
                    filled,
                    wide: row.wide,
                    home: row.home && (settings.front_page.is_empty() || settings.front_page.iter().any(|front| front == id)),
                    home_months: row.home_months.clone(),
                });
            }
            if searchable {
                let (id, library_id) = (format!("{key}-search"), key.to_string());
                plan.searches.push(Search { id, library: library_id, name: shelf.into(), kind, teen: library.teen });
            }
        }
        // A row may already use a search's id; the row wins.
        let rows = std::mem::take(&mut plan.rows);
        plan.searches.retain(|search| rows.iter().all(|row| row.id != search.id));
        plan.rows = rows;
        plan
    }

    pub fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|row| row.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(json: &str) -> Plan {
        Plan::new(&serde_json::from_str(json).unwrap())
    }

    #[test]
    fn names_and_left_out_rows() {
        let plan = plan(
            r#"{"libraries":[
            {"id":"dk","name":"Danske film","type":"movie","rows":[
                {"id":"one","name":"Danske film · Nye film"},{"id":"two","name":"Skjult","enabled":false},{"id":"one","name":"Igen"},
                {"id":"three","name":"Krimi"},{"id":"four","name":"Nye afsnit","episodes":"new"},{"id":"dk-search","name":"Søg"}]},
            {"id":"fam","name":"Familien","type":"movie","rows":[{"id":"family-popular","name":"Populært","playback":"family_popular"}]},
            {"id":"tv","name":"Serier","type":"series","rows":[{"id":"tv-new","name":"Nye afsnit","episodes":"new"},{"id":"tv-all","name":"Alle"}]},
            {"id":"odd","name":"Andet","type":"music","rows":[{"id":"x","name":"X"}]}]}"#,
        );
        let rows: Vec<_> = plan.rows.iter().map(|r| (r.id.as_str(), r.name.as_str(), r.filled)).collect();
        assert_eq!(
            rows,
            [
                ("one", "Nye film", Filled::Nightly),
                ("three", "Krimi", Filled::Nightly),
                ("dk-search", "Søg", Filled::Nightly),
                ("family-popular", "Populært", Filled::Playback),
                ("tv-new", "Nye afsnit", Filled::Episodes),
                ("tv-all", "Alle", Filled::Nightly),
            ]
        );
        assert_eq!(plan.searches.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["tv-search"]);
    }

    #[test]
    fn christmas_rows_are_on_the_front_page_only_at_christmas() {
        let plan = plan(
            r#"{"libraries":[{"id":"jul","name":"Julefilm","type":"movie","rows":[
            {"id":"a","name":"A","home":true,"home_months":[11,12]},{"id":"b","name":"B","home":true},{"id":"c","name":"C","home_months":[12]}]}]}"#,
        );
        let home = |month| plan.rows.iter().map(|r| r.on_home(month)).collect::<Vec<_>>();
        assert_eq!(home(12), [true, true, false]);
        assert_eq!(home(1), [false, true, false]);
    }

    /// An app that ignores `showInHome` shows a row listed twice two times.
    #[test]
    fn todays_settings_list_each_row_once() {
        for (file, teen) in [("catalogs.json", false), ("catalogs-kids.json", true)] {
            let settings = crate::catalog::settings::load(&std::path::Path::new("assets").join(file)).unwrap();
            let plan = Plan::new(&settings);
            let enabled: usize = settings.libraries.iter().map(|l| l.rows.iter().filter(|r| r.enabled).count()).sum();
            assert_eq!(plan.rows.len(), enabled, "{file}");
            assert_eq!(plan.rows.iter().any(|r| r.teen), teen, "{file}");
            assert!(plan.rows.iter().any(|r| r.on_home(6)), "{file}");
            // A typing mistake would quietly leave the row out.
            let personal = ["mm-til-dig", "new-episodes", "upcoming-episodes", "ready-movies", "ready-series"];
            let known = |id: &String| {
                let parts = crate::catalog::settings::made_of(id);
                let made = !parts.is_empty() && parts.iter().all(|part| plan.row(part).is_some_and(|row| !row.on_home(12)));
                made || personal.contains(&id.as_str()) || plan.row(id).is_some_and(|row| row.on_home(12))
            };
            assert_eq!(plan.front_page.iter().find(|id| !known(id)), None, "{file}");
        }
    }
}
