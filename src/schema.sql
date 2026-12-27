-- The whole database. Every statement can run again on an existing file.
CREATE TABLE IF NOT EXISTS people (
  id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, profile TEXT NOT NULL,
  token TEXT NOT NULL UNIQUE, dolby_vision INTEGER, device TEXT NOT NULL DEFAULT '',
  language TEXT NOT NULL DEFAULT '', max_streams INTEGER NOT NULL DEFAULT 0,
  expires_at INTEGER, created_at INTEGER NOT NULL
) STRICT;
-- Settings the owner changes on the page, and small saved states, as JSON.
CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
-- Files from the old library that AltMount still serves.
CREATE TABLE IF NOT EXISTS library (
  id TEXT PRIMARY KEY, title_id TEXT NOT NULL, kind TEXT NOT NULL, season INTEGER NOT NULL DEFAULT 0,
  episode INTEGER NOT NULL DEFAULT 0, last_episode INTEGER NOT NULL DEFAULT 0,
  title TEXT NOT NULL, year INTEGER NOT NULL DEFAULT 0, name TEXT NOT NULL,
  path TEXT NOT NULL, size INTEGER NOT NULL DEFAULT 0, measured TEXT
) STRICT;
CREATE INDEX IF NOT EXISTS library_title ON library(title_id, season, episode);
-- A choice shown to a viewer, so its address still plays after a restart.
CREATE TABLE IF NOT EXISTS choices (
  id TEXT PRIMARY KEY, target TEXT NOT NULL, title TEXT NOT NULL, candidate TEXT NOT NULL,
  list_id TEXT NOT NULL DEFAULT '', rank INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS choices_created ON choices(created_at);
-- Prepared files. A season pack has one row per episode.
CREATE TABLE IF NOT EXISTS prepared (
  upload TEXT NOT NULL, season INTEGER NOT NULL DEFAULT 0, episode INTEGER NOT NULL DEFAULT 0,
  title_id TEXT NOT NULL, name TEXT NOT NULL, candidate TEXT NOT NULL, path TEXT NOT NULL,
  size INTEGER NOT NULL DEFAULT 0, prepared_at INTEGER NOT NULL, PRIMARY KEY (upload, season, episode)
) STRICT;
CREATE INDEX IF NOT EXISTS prepared_title ON prepared(title_id, season, episode);
-- ffprobe's answer for one exact upload (indexer + guid) and part.
CREATE TABLE IF NOT EXISTS measured (
  upload TEXT NOT NULL, part TEXT NOT NULL DEFAULT '', name TEXT NOT NULL, size INTEGER NOT NULL DEFAULT 0,
  media TEXT NOT NULL, measured_at INTEGER NOT NULL, PRIMARY KEY (upload, part)
) STRICT;
CREATE INDEX IF NOT EXISTS measured_name ON measured(name);
-- Uploads not to offer until `until` (Unix seconds): dead, failing or banned.
-- `upload` is Release::upload_key ("indexer|guid"). Without a `|` the row bans `name` at every indexer.
-- `title_id` '' means for every title.
CREATE TABLE IF NOT EXISTS avoid (
  upload TEXT NOT NULL, title_id TEXT NOT NULL DEFAULT '', name TEXT NOT NULL, reason TEXT NOT NULL,
  until INTEGER NOT NULL, PRIMARY KEY (upload, title_id)
) STRICT;
CREATE TABLE IF NOT EXISTS history (
  id TEXT PRIMARY KEY, person_id TEXT NOT NULL, person TEXT NOT NULL, target TEXT NOT NULL,
  title_id TEXT NOT NULL, title TEXT NOT NULL, year INTEGER NOT NULL DEFAULT 0, poster TEXT,
  release_name TEXT NOT NULL DEFAULT '', indexer TEXT NOT NULL DEFAULT '', quality TEXT NOT NULL DEFAULT '',
  size INTEGER NOT NULL DEFAULT 0, position INTEGER NOT NULL DEFAULT 0, sent INTEGER NOT NULL DEFAULT 0,
  duration_seconds REAL NOT NULL DEFAULT 0, first_byte_ms INTEGER, address TEXT NOT NULL DEFAULT '',
  device TEXT NOT NULL DEFAULT '', failure TEXT NOT NULL DEFAULT '',
  started_at INTEGER NOT NULL, last_at INTEGER NOT NULL
) STRICT;
CREATE INDEX IF NOT EXISTS history_person ON history(person_id, last_at DESC);
CREATE INDEX IF NOT EXISTS history_last ON history(last_at DESC);
CREATE TABLE IF NOT EXISTS watchlist (
  person_id TEXT NOT NULL, title_id TEXT NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL,
  poster TEXT, year INTEGER NOT NULL DEFAULT 0, added_at INTEGER NOT NULL, PRIMARY KEY (person_id, title_id)
) STRICT;
-- Requests sent to each indexer, so the daily limits survive a restart.
CREATE TABLE IF NOT EXISTS indexer_requests (indexer TEXT NOT NULL, kind TEXT NOT NULL, at INTEGER NOT NULL) STRICT;
CREATE INDEX IF NOT EXISTS indexer_requests_at ON indexer_requests(indexer, kind, at);
-- Answers from TMDB, TVDB, Cinemeta, Wikipedia and others.
CREATE TABLE IF NOT EXISTS cache (key TEXT PRIMARY KEY, value BLOB NOT NULL, expires_at INTEGER NOT NULL) STRICT;
-- What the indexers answered for a title, packed; not in the backup. `whole`: every one answered.
CREATE TABLE IF NOT EXISTS searches (
  id TEXT NOT NULL, kind TEXT NOT NULL, at INTEGER NOT NULL, until INTEGER NOT NULL, whole INTEGER NOT NULL,
  answer BLOB NOT NULL, PRIMARY KEY (id, kind)
) STRICT;
CREATE INDEX IF NOT EXISTS searches_until ON searches(until, at, kind, id);
-- Only server-decoded collection pictures. The original filenames and metadata
-- never enter the database, and a normal backup includes the private images.
CREATE TABLE IF NOT EXISTS collection_images (
  profile TEXT NOT NULL, tile TEXT NOT NULL, slot TEXT NOT NULL,
  digest TEXT NOT NULL, mime TEXT NOT NULL, picture BLOB NOT NULL,
  PRIMARY KEY(profile,tile,slot)
) STRICT;
CREATE INDEX IF NOT EXISTS collection_image_lookup ON collection_images(profile,digest);
-- The rolling quota ledger keeps 24 hours. Historical totals contain neither
-- search terms nor release identifiers, and never decide whether to send.
CREATE TABLE IF NOT EXISTS indexer_daily (
    day INTEGER NOT NULL, indexer TEXT NOT NULL, kind TEXT NOT NULL,
    requests INTEGER NOT NULL, PRIMARY KEY(day,indexer,kind)
) STRICT;
CREATE TRIGGER IF NOT EXISTS indexer_daily_record AFTER INSERT ON indexer_requests
BEGIN
    INSERT INTO indexer_daily VALUES (NEW.at / 86400,NEW.indexer,NEW.kind,1)
    ON CONFLICT(day,indexer,kind) DO UPDATE SET requests=requests+1;
    DELETE FROM indexer_daily WHERE day < NEW.at / 86400 - 29;
END;
-- Last observed failure per upload and reason, independent of active bans.
-- No title, viewer, URL or provider GUID is needed for this report.
CREATE TABLE IF NOT EXISTS indexer_failures (
    indexer TEXT NOT NULL, digest BLOB NOT NULL, reason TEXT NOT NULL, last_at INTEGER NOT NULL,
    PRIMARY KEY(indexer,digest,reason)
) STRICT;
CREATE INDEX IF NOT EXISTS indexer_failures_last ON indexer_failures(last_at);
