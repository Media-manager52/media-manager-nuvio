//! Builds both snapshots from TMDB and MDBList each night. A failed row keeps
//! yesterday's titles, and a failed build changes nothing.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use chrono::{Datelike, NaiveDate, Utc};
use futures::StreamExt;
use sha2::{Digest, Sha256};

use super::{
    data::{Item, Snapshot},
    settings::{self, Library, Row, Settings},
};
use crate::{app::App, model::Kind, model::Profile};

mod available;
mod discover;
mod filter;
mod rows;
mod services;
mod sources;
pub mod studio;
mod title;

use available::Availability;
use rows::Rows;
use sources::{MdbList, Tmdb};
use title::Title;
pub use title::age_rating;

/// Questions to TMDB at the same time.
const AT_ONCE: usize = 8;
const PROFILES: [Profile; 2] = [Profile::Main, Profile::Kids];

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Report {
    pub finished_at: i64,
    pub rows: u32,
    pub titles: u32,
    pub problems: Vec<String>,
}

/// Builds both catalogs. An error means that at least one of them is still
/// yesterday's, and says which and why.
pub async fn run(app: &App) -> Result<Report> {
    let today = Utc::now().with_timezone(&chrono_tz::Europe::Copenhagen).date_naive();
    install_settings(app)?;
    let tmdb = Tmdb::live(app);
    let built = build(app, &tmdb, &PROFILES, today).await;
    // Last: the first time it takes half an hour, and nobody waits for it.
    // Also when one catalog failed: these rows do not depend on it.
    let filled = services::run(app, &tmdb, today).await;
    let problems = filled.unwrap_or_else(|error| vec![format!("Streamingtjenesternes titler: {error:#}")]);
    for problem in &problems {
        tracing::warn!("streaming services: {problem}");
    }
    let mut report = built?;
    report.problems.extend(problems);
    Ok(report)
}

/// At the start of the program: should the catalogs be built before tonight?
pub fn wanted(app: &App) -> Result<bool> {
    install_settings(app)?;
    let no_services = !app.config.keys.tmdb.is_empty() && super::services::unfinished(app);
    Ok(missing(app) || no_services || PROFILES.iter().any(|profile| settings_changed(app, *profile)))
}

/// A profile still has no titles at all, and there is a key to get some with.
pub fn missing(app: &App) -> bool {
    let empty = |profile: &Profile| super::data::current(app, *profile).catalogs.values().all(Vec::is_empty);
    !app.config.keys.tmdb.is_empty() && PROFILES.iter().any(empty)
}

fn label(profile: Profile) -> &'static str {
    if profile.children() { "Børn" } else { "Voksne" }
}

fn hash(text: &[u8]) -> String {
    hex::encode(Sha256::digest(text))
}

/// Puts the built-in settings in place, and follows them in a new version as
/// long as the owner has not changed the file.
pub fn install_settings(app: &App) -> Result<()> {
    let _saving = app.saving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let built_in =
        [(Profile::Main, include_str!("../../assets/catalogs.json")), (Profile::Kids, include_str!("../../assets/catalogs-kids.json"))];
    for (profile, text) in built_in {
        let (path, key) = (settings::path(app, profile), format!("catalog:builtin:{}", label(profile)));
        let current = match std::fs::read(&path) {
            Ok(current) => Some(hash(&current)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
        };
        let latest = hash(text.as_bytes());
        let installed: Option<String> = app.db.setting(&key)?;
        if current.is_none() || current == installed && installed.as_ref() != Some(&latest) {
            write(&path, text.as_bytes())?;
        } else if current.as_ref() != Some(&latest) {
            continue; // the owner's own
        }
        app.db.set_setting(&key, &latest)?;
    }
    Ok(())
}

fn built_with(profile: Profile) -> String {
    format!("catalog:settings:{}", label(profile))
}

/// The settings are not those the snapshot was built with. Unknown (an
/// imported snapshot) counts as unchanged.
fn settings_changed(app: &App, profile: Profile) -> bool {
    let before: Option<String> = app.db.setting(&built_with(profile)).ok().flatten();
    let now = std::fs::read(settings::path(app, profile)).map(|raw| hash(&raw));
    before.is_some_and(|before| now.is_ok_and(|now| now != before))
}

pub fn snapshot_path(app: &App, profile: Profile) -> PathBuf {
    app.config.data_dir.join(if profile.children() { "catalog-snapshot-kids.json" } else { "catalog-snapshot.json" })
}

/// The snapshot in use; None when there is none that can be used.
fn previous(app: &App, profile: Profile) -> Option<Rows> {
    let raw = std::fs::read(snapshot_path(app, profile)).ok()?;
    let snapshot: Snapshot = serde_json::from_slice(&raw).ok()?;
    Some(snapshot.catalogs).filter(|rows| rows.values().any(|items| !items.is_empty()))
}

/// Written beside the file and renamed, so a reader never sees half of it.
fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let temporary = path.with_extension("json.new");
    let mut file = std::fs::File::create(&temporary).with_context(|| format!("write {}", temporary.display()))?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&temporary, path).with_context(|| format!("replace {}", path.display()))
}

/// One build at a time for each data folder.
struct Busy(PathBuf);

static BUILDING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

impl Busy {
    fn new(app: &App) -> Result<Busy> {
        let folder = app.config.data_dir.clone();
        let mut building = BUILDING.lock().unwrap_or_else(|e| e.into_inner());
        if building.contains(&folder) {
            bail!("Katalogerne bliver allerede bygget");
        }
        building.push(folder.clone());
        Ok(Busy(folder))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUILDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|folder| *folder != self.0);
    }
}

/// Titles by number. None: TMDB does not have it, or it cannot be played.
type Titles = HashMap<(Kind, u32), Option<Title>>;

async fn build(app: &App, tmdb: &Tmdb, profiles: &[Profile], today: NaiveDate) -> Result<Report> {
    let _busy = Busy::new(app)?;
    let state = app.config.data_dir.join("availability.json");
    let mut available = Availability::load(&state, today);
    // Shared: many titles are in both catalogs.
    let mut titles = Titles::new();
    let (mut report, mut failed) = (Report::default(), Vec::new());
    // A new install gets its front page in minutes; all rows take much longer.
    for profile in profiles.iter().filter(|p| previous(app, **p).is_none()) {
        if let Err(error) = build_one(app, tmdb, *profile, true, today, &mut titles, &mut available).await {
            tracing::warn!("catalog: the first rows for {}: {error:#}", label(*profile));
        }
    }
    for profile in profiles {
        let name = label(*profile);
        match build_one(app, tmdb, *profile, false, today, &mut titles, &mut available).await {
            Ok(one) => {
                report.rows += one.rows;
                report.titles += one.titles;
                report.problems.extend(one.problems.iter().map(|p| format!("{name}: {p}")));
                if let Err(error) = available.save(&state) {
                    report.problems.push(format!("Datoerne for nye film kunne ikke gemmes: {error:#}"));
                }
            }
            Err(error) => failed.push(format!("{name}: {error:#}. Det nuværende katalog er beholdt")),
        }
    }
    for problem in &report.problems {
        tracing::warn!("catalog: {problem}");
    }
    if !failed.is_empty() {
        bail!("{}", failed.join(". "));
    }
    report.finished_at = crate::db::now();
    Ok(report)
}

/// One row and the titles that may be in it, in list order.
struct Work<'a> {
    kind: Kind,
    library: &'a Library,
    row: &'a Row,
    ids: Vec<u32>,
    failed: bool,
}

/// The rows built here; episode and playback rows are filled when asked for.
fn work<'a>(settings: &'a Settings, problems: &mut Vec<String>) -> Vec<Work<'a>> {
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    for library in &settings.libraries {
        let kind = match library.r#type.as_str() {
            "movie" => Kind::Movie,
            "series" => Kind::Series,
            _ => {
                problems.push(format!("Biblioteket {} skal være movie eller series", library.name));
                continue;
            }
        };
        for row in library.rows.iter().filter(|r| r.enabled && r.studio_source.is_empty() && r.episodes.is_empty() && r.playback.is_empty())
        {
            if seen.insert(&row.id) {
                all.push(Work { kind, library, row, ids: Vec::new(), failed: false });
            } else {
                problems.push(format!("To rækker har samme id ({})", row.id));
            }
        }
    }
    all
}

type Lists = HashMap<(Kind, String), Option<Vec<u32>>>;

/// Every list the settings name; None for one that could not be read.
async fn read_lists(app: &App, tmdb: &Tmdb, work: &[Work<'_>], problems: &mut Vec<String>) -> Lists {
    let mut mdblist = MdbList::new(app, tmdb.patience);
    let mut lists = Lists::new();
    for w in work {
        for value in w.row.mdblist.iter().chain(&w.library.mdblist) {
            let key = (w.kind, value.to_string());
            if lists.contains_key(&key) {
                continue;
            }
            let found = match sources::list_name(value) {
                Some((user, slug)) => mdblist.list(w.kind, &user, &slug).await,
                None => Err(anyhow::anyhow!("skal skrives som bruger/liste")),
            };
            if let Err(error) = &found {
                problems.push(format!("MDBList-listen {value} kunne ikke læses: {error:#}"));
            }
            lists.insert(key, found.ok());
        }
    }
    lists
}

/// The ids that may be in the row, and whether a source failed.
async fn candidates(tmdb: &Tmdb, settings: &Settings, w: &Work<'_>, lists: &Lists, today: NaiveDate) -> (Vec<u32>, bool) {
    let (library, row) = (w.library, w.row);
    let list = |value: &serde_json::Value| lists.get(&(w.kind, value.to_string())).cloned().flatten();
    if let Some(value) = &row.mdblist {
        let ids = list(value);
        return (ids.clone().unwrap_or_default(), ids.is_none());
    }
    if row.union && row.candidates == 0 {
        return (Vec::new(), false);
    }
    let every = rows::every(settings, library, row);
    let query = discover::query(&every, library, row, w.kind, today);
    let mut ids = Vec::new();
    let mut failed = false;
    let mut note = |error: anyhow::Error| {
        tracing::warn!(row = row.id, "TMDB: {error:#}");
        failed = true;
    };
    if let Err(error) = tmdb.discover(w.kind, &query, discover::wanted(library, row), &mut ids).await {
        note(error);
    }
    let (words, series) = discover::searches([&every, &library.filter, &row.filter]);
    for words in words {
        tmdb.search(w.kind, &words).await.map_or_else(&mut note, |found| ids.extend(found));
    }
    for id in series.into_iter().filter(|_| w.kind == Kind::Movie) {
        tmdb.film_series(id).await.map_or_else(&mut note, |found| ids.extend(found));
    }
    for value in &library.mdblist {
        match list(value) {
            Some(found) => ids.extend(found),
            None => failed = true,
        }
    }
    ids.extend(library.curated.iter().filter_map(filter::number));
    let mut seen = HashSet::new();
    ids.retain(|id| *id > 0 && seen.insert(*id));
    (ids, failed)
}

async fn build_one(
    app: &App,
    tmdb: &Tmdb,
    profile: Profile,
    front_page_only: bool,
    today: NaiveDate,
    titles: &mut Titles,
    available: &mut Availability,
) -> Result<Report> {
    if app.config.keys.tmdb.is_empty() {
        bail!("Der mangler en TMDB-nøgle i indstillingerne");
    }
    let path = settings::path(app, profile);
    let raw = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
    let mut settings = settings::load(&path)?;
    rows::fill_ids(&mut settings);
    if front_page_only {
        settings.libraries.iter_mut().for_each(|library| library.rows.retain(|row| row.home));
    }
    let before = previous(app, profile);
    let old = before.clone().unwrap_or_default();
    let mut problems = Vec::new();

    let mut work = work(&settings, &mut problems);
    let lists = read_lists(app, tmdb, &work, &mut problems).await;
    let found: Vec<(Vec<u32>, bool)> = {
        let ask = work.iter().map(|w| Box::pin(candidates(tmdb, &settings, w, &lists, today)) as futures::future::BoxFuture<_>);
        futures::stream::iter(ask.collect::<Vec<_>>()).buffered(AT_ONCE).collect().await
    };
    for (w, (ids, failed)) in work.iter_mut().zip(found) {
        (w.ids, w.failed) = (ids, failed);
        if failed {
            // Yesterday's titles are candidates again, so each one is looked
            // up and has to pass today's rules, a child's age among them.
            let have: HashSet<u32> = w.ids.iter().copied().collect();
            let yesterday = old.get(&w.row.id).into_iter().flatten().map(|i| i.tmdb_id);
            w.ids.extend(yesterday.filter(|id| *id > 0 && !have.contains(id)));
        }
    }
    let failed: Vec<&str> = work.iter().filter(|w| w.failed).map(|w| w.row.id.as_str()).collect();
    if !failed.is_empty() {
        problems.push(format!("Rækker, der ikke fik svar på alt og beholder gårsdagens titler: {}", failed.join(", ")));
    }

    let missing = look_up(tmdb, &work, titles).await;
    if tmdb.down() {
        bail!("TMDB svarer ikke");
    }
    if !missing.is_empty() {
        problems.push(format!("{} titler kunne ikke slås op", missing.len()));
    }
    let ours: HashSet<(Kind, u32)> = work.iter().flat_map(|w| w.ids.iter().map(|id| (w.kind, *id))).collect();
    if !app.config.keys.mdblist.is_empty() {
        let mut ask: Vec<&mut Title> = titles.iter_mut().filter(|(key, _)| ours.contains(key)).filter_map(|(_, t)| t.as_mut()).collect();
        if !MdbList::new(app, tmdb.patience.min(Duration::from_millis(1100))).enrich(&mut ask).await {
            // Yesterday's ages were confirmed; tonight's would lack Common
            // Sense and could let in a title it had kept out.
            if profile.children() && before.is_some() {
                bail!("MDBList svarer ikke, så børnenes aldersgrænser kan ikke bekræftes");
            }
            problems.push("MDBList svarer ikke; vurderinger og aldre kommer kun fra TMDB".into());
        }
    }
    if !available.observe(ours.iter().filter_map(|key| titles.get(key)?.as_ref())) {
        problems.push("TMDB mangler oplysninger om, hvor film kan ses; nye film er ikke noteret".into());
    }

    let mut new = Rows::new();
    for w in &work {
        let known = w.ids.iter().filter_map(|id| titles.get(&(w.kind, *id))?.clone());
        let mut items = rows::select(&settings, w.library, w.row, known, available, today);
        if !profile.children() {
            keep_unanswered(&mut items, old.get(&w.row.id), w, &missing);
        }
        rows::put(&mut new, &w.row.id, items);
    }
    rows::extend(&settings, &mut new);
    rows::unions(&settings, &mut new);
    rows::vary(&settings, &mut new, today.month());

    if new.is_empty() {
        bail!("Der kom ingen titler");
    }
    if rows::lost_too_much(&old, &new) && !settings_changed(app, profile) {
        bail!(
            "Det nye katalog mistede for meget (rækker {} -> {}, titler {} -> {})",
            old.len(),
            new.len(),
            rows::count_titles(&old),
            rows::count_titles(&new)
        );
    }
    problems.extend(rows::shrunk(&old, &new).into_iter().map(|(id, was, now)| format!("Rækken {id} skrumpede fra {was} til {now} titler")));
    let empty: Vec<&str> = work.iter().map(|w| w.row.id.as_str()).filter(|id| !new.contains_key(*id)).collect();
    if !empty.is_empty() {
        problems.push(format!("Tomme rækker: {}", empty.join(", ")));
    }
    let report = Report { finished_at: crate::db::now(), rows: new.len() as u32, titles: rows::count_titles(&new) as u32, problems };
    let snapshot = Snapshot { generated_at: Utc::now().to_rfc3339(), source: "tmdb+mdblist".into(), catalogs: new };
    write(&snapshot_path(app, profile), &serde_json::to_vec(&snapshot)?)?;
    app.db.set_setting(&built_with(profile), &hash(&raw))?;
    super::picture::tidy(app);
    Ok(report)
}

/// Looks up the titles not known yet and returns those that got no answer.
async fn look_up(tmdb: &Tmdb, work: &[Work<'_>], titles: &mut Titles) -> HashSet<(Kind, u32)> {
    let mut wanted: HashSet<(Kind, u32)> = work.iter().flat_map(|w| w.ids.iter().map(|id| (w.kind, *id))).collect();
    wanted.retain(|key| !titles.contains_key(key));
    let mut answers =
        futures::stream::iter(wanted).map(|(kind, id)| async move { ((kind, id), tmdb.title(kind, id).await) }).buffer_unordered(AT_ONCE);
    let mut missing = HashSet::new();
    while let Some((key, answer)) = answers.next().await {
        match answer {
            Ok(title) => _ = titles.insert(key, title),
            Err(error) => {
                tracing::debug!(id = key.1, "TMDB: {error:#}");
                missing.insert(key);
            }
        }
    }
    missing
}

/// Adults only: a title that got no answer tonight stays where it was.
fn keep_unanswered(items: &mut Vec<Item>, old: Option<&Vec<Item>>, w: &Work, missing: &HashSet<(Kind, u32)>) {
    for (place, item) in old.into_iter().flatten().enumerate() {
        let asked = missing.contains(&(w.kind, item.tmdb_id)) && w.ids.contains(&item.tmdb_id);
        if asked && !items.iter().any(|i| i.id == item.id) {
            // The child rule reads the type; an old file may lack it.
            let item = Item { r#type: w.kind.as_str().into(), ..item.clone() };
            items.insert(place.min(items.len()), item);
        }
    }
    items.truncate(rows::limit(w.row));
}

#[cfg(test)]
mod rules_tests;
#[cfg(test)]
mod tests;
