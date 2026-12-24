//! `mm import <folder>`: one-time move from the old Media Manager. Reads the
//! files `tools/export-old.sh` wrote. Running it twice changes nothing.
mod files;
mod library;
mod media;
#[cfg(test)]
mod tests;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::File,
    io::{BufRead, BufReader, ErrorKind},
    path::Path,
};

use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use crate::{
    app::App,
    db::now,
    model::{Candidate, Kind, NameFacts, Person, Profile, Release, Target},
    names, people, sports,
};

/// A ban without an end: the last second of the year 9999.
const FOREVER: i64 = 253_402_300_799;

pub fn run(app: &App, folder: &Path) -> Result<String> {
    let mut lines = move_rows(app, folder, names::parse)?;
    people::reload(app)?;
    sports::import(app, &folder.join("files"))?;
    lines.extend(
        files::put(&folder.join("files"), &app.config.data_dir)
            .context("Filerne kunne ikke lægges på plads. Resten er flyttet; kør igen.")?,
    );
    lines.push("Kører Media Manager allerede, skal det genstartes nu, ellers kender det ikke de flyttede personer.".into());
    lines.push("Slet mappen bagefter: den viser, hvem der har set hvad, og people.json giver adgang.".into());
    Ok(lines.join("\n"))
}

/// The summary's lines. Everything in one transaction.
fn move_rows(app: &App, folder: &Path, parse: fn(&str) -> NameFacts) -> Result<Vec<String>> {
    let mut summary = Ok(Vec::new());
    app.db.with(|c| {
        let tx = c.transaction()?;
        summary = Import { tx: &tx, folder, parse, names: indexer_names(app), unknown: BTreeSet::new(), skipped: BTreeMap::new() }.all();
        // Without a commit everything rolls back.
        if summary.is_ok() { tx.commit() } else { Ok(()) }
    })?;
    summary
}

/// The indexers' names in config.toml, by the name without case and `{DK}`.
fn indexer_names(app: &App) -> HashMap<String, String> {
    app.config.indexers.iter().map(|i| (plain(&i.name), i.name.clone())).collect()
}

fn plain(indexer: &str) -> String {
    indexer.trim().trim_end_matches("{DK}").trim_end().to_lowercase()
}

struct Import<'a> {
    tx: &'a Transaction<'a>,
    folder: &'a Path,
    parse: fn(&str) -> NameFacts,
    names: HashMap<String, String>,
    /// Indexers in the old data that config.toml does not have.
    unknown: BTreeSet<String>,
    /// What was left out, and how many.
    skipped: BTreeMap<&'static str, usize>,
}

#[derive(Deserialize)]
struct OldMeasured {
    indexer: String,
    guid: String,
    part: String,
    name: String,
    size: i64,
    outcome: String,
    media: media::Old,
    at: i64,
    title_id: Option<String>,
}

#[derive(Deserialize)]
struct OldAvoid {
    indexer: Option<String>,
    guid: Option<String>,
    name: String,
    reason: String,
    until: Option<i64>,
    disabled: bool,
    title_id: Option<String>,
}

#[derive(Deserialize)]
struct OldViewer {
    id: String,
    name: String,
    profile: Profile,
    token_sha256: String,
}

#[derive(Deserialize)]
struct OldHistory {
    id: String,
    viewer_id: String,
    viewer: String,
    kind: String,
    imdb_id: String,
    season: i64,
    episode: i64,
    title: String,
    year: i64,
    poster: Option<String>,
    release_title: String,
    indexer_name: String,
    quality: String,
    size_bytes: i64,
    position_bytes: i64,
    bytes_sent: i64,
    duration_seconds: f64,
    ttfb_ms: Option<i64>,
    address: String,
    device: String,
    failure_code: String,
    started_at: i64,
    last_at: i64,
}

#[derive(Deserialize)]
struct OldSaved {
    viewer_id: String,
    viewer: String,
    imdb_id: String,
    kind: String,
    title: String,
    poster: Option<String>,
    year: i64,
    added_at: i64,
}

impl Import<'_> {
    fn all(mut self) -> Result<Vec<String>> {
        let people = self.people()?;
        let library = self.library()?;
        let (measured, prepared, untitled) = self.measured()?;
        let avoid = self.avoid()?;
        let history = self.history()?;
        let watchlist = self.watchlist()?;
        let mut lines = vec![
            "Flytningen fra det gamle Media Manager er færdig.".to_string(),
            people,
            format!("Filer i biblioteket: {library}"),
            format!("Målte uploads: {measured}"),
            format!("Klargjorte filer: {prepared} ({untitled} uden kendt titel)"),
            format!("Uploads, der ikke skal tilbydes: {avoid}"),
            format!("Afspilninger det seneste år: {history}"),
            format!("Titler på Min liste: {watchlist}"),
        ];
        if !self.skipped.is_empty() {
            lines.push("Ikke flyttet:".into());
            lines.extend(self.skipped.iter().map(|(why, count)| format!("  {count}: {why}")));
        }
        if !self.unknown.is_empty() {
            let names = self.unknown.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
            lines.push(format!(
                "Indexere, der ikke findes i config.toml: {names}. Deres gamle målinger bruges først, når navnet er det samme."
            ));
        }
        Ok(lines)
    }

    fn skip(&mut self, why: &'static str) {
        *self.skipped.entry(why).or_default() += 1;
    }

    fn indexer(&mut self, old: &str) -> String {
        match self.names.get(&plain(old)) {
            Some(name) => name.clone(),
            None => {
                self.unknown.insert(old.into());
                old.into()
            }
        }
    }

    /// One JSON row per line. An error names only the line: it holds what
    /// people watched.
    fn rows<T: DeserializeOwned>(&mut self, name: &str, mut each: impl FnMut(&mut Self, T) -> Result<()>) -> Result<()> {
        let file = File::open(self.folder.join(name)).with_context(|| format!("{name} mangler. Kør tools/export-old.sh først."))?;
        for (number, line) in BufReader::new(file).lines().enumerate() {
            let row = serde_json::from_str(&line?).map_err(|_| anyhow::anyhow!("{name}: linje {} kan ikke læses", number + 1))?;
            each(self, row)?;
        }
        Ok(())
    }

    fn people(&mut self) -> Result<String> {
        let mut old = Vec::new();
        self.rows("viewers.jsonl", |_, v: OldViewer| {
            old.push(v);
            Ok(())
        })?;
        let new: Vec<Person> = match File::open(self.folder.join("people.json")) {
            Ok(file) => serde_json::from_reader(BufReader::new(file))
                .map_err(|e| anyhow::anyhow!("people.json kan ikke læses ved linje {} tegn {}", e.line(), e.column()))?,
            Err(e) if e.kind() == ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e).context("people.json kan ikke åbnes"),
        };
        let (mut added, mut kept, mut other_address) = (0, 0, 0);
        for person in &new {
            if person.id.is_empty() || person.name.trim().is_empty() || person.token.is_empty() {
                bail!("people.json: en person mangler id, navn eller adresse");
            }
            if let Some(before) = old.iter().find(|v| v.id == person.id || same_name(&v.name, &person.name)) {
                // A missing profile reads as an adult one, which would open
                // everything to a child.
                if before.profile != person.profile {
                    bail!("people.json: en person har en anden profil end i det gamle Media Manager");
                }
                other_address += usize::from(hex::encode(Sha256::digest(&person.token)) != before.token_sha256);
            }
            // A person who is here already may have a new address or name.
            if self.person_id(&person.id, &person.name)?.is_some() {
                kept += 1;
                continue;
            }
            let profile = serde_json::to_value(person.profile)?;
            self.tx
                .execute(
                    "INSERT INTO people(id,name,profile,token,dolby_vision,device,language,max_streams,expires_at,created_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        person.id,
                        person.name.trim(),
                        profile.as_str(),
                        person.token,
                        person.dolby_vision,
                        person.device,
                        person.language,
                        person.max_streams,
                        person.expires_at,
                        if person.created_at > 0 { person.created_at } else { now() }
                    ],
                )
                .context("people.json: to personer har samme adresse")?;
            added += 1;
        }
        let mut missing = 0;
        for viewer in &old {
            missing += usize::from(self.person_id(&viewer.id, &viewer.name)?.is_none());
        }
        let mut line = format!("Personer: {added} flyttet, {kept} var her i forvejen");
        if missing > 0 {
            line += &format!("\n  OBS: {missing} mangler i people.json. Deres adresser virker ikke, før de er med.");
        }
        if other_address > 0 {
            line += &format!("\n  OBS: {other_address} har en anden adresse end før. Den gamle adresse virker ikke.");
        }
        Ok(line)
    }

    /// The person with the old id, else the one with that name.
    fn person_id(&self, id: &str, name: &str) -> Result<Option<String>> {
        let known: Option<String> = self.tx.query_row("SELECT id FROM people WHERE id=?1", [id], |r| r.get(0)).optional()?;
        if known.is_some() {
            return Ok(known);
        }
        let mut query = self.tx.prepare_cached("SELECT id, name FROM people")?;
        let all = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(all.into_iter().find(|(_, n)| same_name(n, name)).map(|(id, _)| id))
    }

    /// Only the import fills this table, so it becomes exactly the old library.
    fn library(&mut self) -> Result<usize> {
        self.tx.execute("DELETE FROM library", [])?;
        let mut count = 0;
        self.rows("library.jsonl", |me, old: library::Old| {
            let file = match library::file(&old) {
                Ok(file) => file,
                Err(why) => {
                    me.skip(why);
                    return Ok(());
                }
            };
            let measured = old.media.and_then(media::Old::measured).map(|m| serde_json::to_string(&m)).transpose()?;
            count += me
                .tx
                .prepare_cached(
                    "INSERT INTO library(id,title_id,kind,season,episode,last_episode,title,year,name,path,size,measured)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
                )?
                .execute(params![
                    old.id,
                    file.title_id,
                    old.kind.as_str(),
                    file.season,
                    file.first,
                    file.last,
                    old.title,
                    old.year.unwrap_or(0),
                    file.name,
                    file.path,
                    old.size.unwrap_or(0),
                    measured
                ])?;
            Ok(())
        })?;
        Ok(count)
    }

    /// Every measurement also names the prepared file it was read from.
    fn measured(&mut self) -> Result<(usize, usize, usize)> {
        let (mut measurements, mut files, mut untitled) = (0, 0, 0);
        self.rows("measured.jsonl", |me, old: OldMeasured| {
            let path = library::path(old.media.file());
            let media = if old.outcome == "measured" { old.media.measured() } else { None };
            let Some(media) = media else {
                me.skip("målinger, hvor filen ikke kunne læses");
                return Ok(());
            };
            let mut release = Release { indexer: me.indexer(&old.indexer), guid: old.guid, name: old.name, ..Default::default() };
            let upload = release.upload_key();
            // `measured.size` stays 0: it is the upload's size, and the old row has the file's.
            me.tx
                .prepare_cached(
                    "INSERT INTO measured(upload,part,name,media,measured_at) VALUES(?1,?2,?3,?4,?5)
                     ON CONFLICT(upload,part) DO UPDATE SET name=excluded.name, media=excluded.media, measured_at=excluded.measured_at
                     WHERE excluded.measured_at>measured.measured_at",
                )?
                .execute(params![upload, old.part, release.name, serde_json::to_string(&media)?, old.at])?;
            measurements += 1;

            let place = if old.part.is_empty() { Some((0, 0)) } else { library::episode_of_part(&old.part) };
            let (Some(path), Some((season, episode))) = (path, place) else {
                me.skip("klargjorte filer uden en brugbar placering");
                return Ok(());
            };
            if old.part.is_empty() {
                release.size = old.size.try_into().unwrap_or(0);
            }
            untitled += usize::from(old.title_id.is_none());
            let candidate = Candidate {
                id: uuid::Uuid::new_v4().to_string(),
                facts: (me.parse)(&release.name),
                measured: Some(media),
                ready: Some(path.clone()),
                sources: 1,
                release,
                library: false,
            };
            me.tx
                .prepare_cached(
                    "INSERT INTO prepared(upload,season,episode,title_id,name,candidate,path,size,prepared_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
                     ON CONFLICT(upload,season,episode) DO UPDATE SET title_id=excluded.title_id, name=excluded.name,
                       candidate=excluded.candidate, path=excluded.path, size=excluded.size, prepared_at=excluded.prepared_at
                     WHERE excluded.prepared_at>prepared.prepared_at",
                )?
                .execute(params![
                    upload,
                    season,
                    episode,
                    old.title_id.unwrap_or_default(),
                    candidate.release.name,
                    serde_json::to_string(&candidate)?,
                    path,
                    old.size,
                    old.at
                ])?;
            files += 1;
            Ok(())
        })?;
        Ok((measurements, files, untitled))
    }

    fn avoid(&mut self) -> Result<usize> {
        let mut count = 0;
        self.rows("avoid.jsonl", |me, old: OldAvoid| {
            let until = old.until.unwrap_or(FOREVER);
            let why = match (&old.indexer, &old.guid, &old.title_id) {
                _ if until <= now() => Some("spærringer, der er udløbet"),
                _ if old.disabled => Some("spærringer hos en indexer, der er slået fra"),
                (Some(_), None, _) => Some("fejlede uploads, hvor kun navnet er kendt; en god kopi med samme navn må ikke forsvinde"),
                (_, _, None) => Some("spærringer for en titel uden kendt id"),
                _ => None,
            };
            if let Some(why) = why {
                me.skip(why);
                return Ok(());
            }
            let upload = match (old.indexer, old.guid) {
                (Some(indexer), Some(guid)) => Release { indexer: me.indexer(&indexer), guid, ..Default::default() }.upload_key(),
                // Without a `|` the row bans the name at every indexer.
                _ => old.name.replace('|', " "),
            };
            count += 1;
            me.tx
                .prepare_cached(
                    "INSERT INTO avoid(upload,title_id,name,reason,until) VALUES(?1,?2,?3,?4,?5)
                     ON CONFLICT(upload,title_id) DO UPDATE SET reason=excluded.reason, until=excluded.until WHERE excluded.until>avoid.until",
                )?
                .execute(params![upload, old.title_id, old.name, old.reason, until])?;
            Ok(())
        })?;
        Ok(count)
    }

    fn history(&mut self) -> Result<usize> {
        let mut count = 0;
        self.rows("history.jsonl", |me, old: OldHistory| {
            let id =
                if old.kind == Kind::Series.as_str() { format!("{}:{}:{}", old.imdb_id, old.season, old.episode) } else { old.imdb_id };
            let Some(target) = Target::parse(&old.kind, &id) else {
                me.skip("afspilninger uden en kendt titel");
                return Ok(());
            };
            // Kept under the old id, so a later import with people.json finds them.
            let person = me.person_id(&old.viewer_id, &old.viewer)?.unwrap_or(old.viewer_id);
            count += me
                .tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO history(id,person_id,person,target,title_id,title,year,poster,release_name,indexer,quality,size,
                       position,sent,duration_seconds,first_byte_ms,address,device,failure,started_at,last_at)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
                )?
                .execute(params![
                    old.id,
                    person,
                    old.viewer,
                    target.stremio_id(),
                    target.id,
                    old.title,
                    old.year,
                    old.poster,
                    old.release_title,
                    me.names.get(&plain(&old.indexer_name)).unwrap_or(&old.indexer_name),
                    old.quality,
                    old.size_bytes,
                    old.position_bytes,
                    old.bytes_sent,
                    old.duration_seconds,
                    old.ttfb_ms,
                    old.address,
                    old.device,
                    old.failure_code,
                    old.started_at,
                    old.last_at
                ])?;
            Ok(())
        })?;
        Ok(count)
    }

    fn watchlist(&mut self) -> Result<usize> {
        let mut count = 0;
        self.rows("watchlist.jsonl", |me, old: OldSaved| {
            let Some(person) = me.person_id(&old.viewer_id, &old.viewer)? else {
                me.skip("titler på Min liste hos en person, der ikke er flyttet");
                return Ok(());
            };
            count += 1;
            me.tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO watchlist(person_id,title_id,kind,title,poster,year,added_at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                )?
                .execute(params![person, old.imdb_id, old.kind, old.title, old.poster, old.year, old.added_at])?;
            Ok(())
        })?;
        Ok(count)
    }
}

/// Åse and åse are one name.
fn same_name(a: &str, b: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let key = |name: &str| name.trim().nfc().collect::<String>().to_lowercase();
    !a.trim().is_empty() && key(a) == key(b)
}
