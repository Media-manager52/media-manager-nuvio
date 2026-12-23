#!/usr/bin/env bash
# Reads what the new Media Manager keeps out of the old PostgreSQL database.
#   tools/export-old.sh <database container> <folder> [old catalog data]
# Only reads: one read-only transaction, so every row is from the same moment.
# The old catalog data is the folder with state/, state-kids/ and config/. Its
# pictures, catalogs and settings go to <folder>/files as the new program has them.
# The folder holds names and what people watched. Delete it after the import.
set -euo pipefail
[ $# -eq 2 ] || [ $# -eq 3 ] || { echo "usage: $0 <database container> <folder> [old catalog data]" >&2; exit 2; }
container=$1 folder=$2 old=${3:-}
[ -z "$old" ] || [ -d "$old" ] || { echo "$old is not a folder" >&2; exit 2; }
umask 077
mkdir -p "$folder"
rm -rf "$folder"/{library,measured,avoid,viewers,history,watchlist}.jsonl "$folder/files"

if ! docker exec -i -e PGOPTIONS='-c default_transaction_read_only=on' "$container" \
  sh -c 'exec psql -X -q -At -v ON_ERROR_STOP=1 -U "${POSTGRES_USER:-media_manager}" -d "${POSTGRES_DB:-media_manager}"' <<'SQL' |
BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY;

\echo #library
SELECT row_to_json(t) FROM (
  SELECT v.id, m.kind, m.title, m.year,
    COALESCE((SELECT min(value) FROM external_identities e WHERE e.media_id=m.id AND e.namespace='imdb'),
      (SELECT 'tmdb:' || min(value) FROM external_identities e WHERE e.media_id=m.id AND e.namespace='tmdb')) AS title_id,
    w.variant, l.destination_relative AS published, v.source_relative AS path, c.title AS upload,
    a.size_bytes AS size, a.media_info - 'facts' AS media
  FROM library_link_versions v
  JOIN library_links l ON l.id=v.library_link_id
  JOIN workflows w ON w.id=v.workflow_id
  JOIN media_items m ON m.id=w.media_id
  LEFT JOIN altmount_output_assets a ON a.id=v.source_asset_id
  LEFT JOIN altmount_jobs j ON j.id=v.altmount_job_id
  LEFT JOIN release_candidates c ON c.id=j.candidate_id
  WHERE v.state='current' ORDER BY v.id) t;

\echo #measured
-- The title is known when the upload was offered or played for exactly one.
SELECT row_to_json(t) FROM (
  SELECT i.name AS indexer, s.native_guid AS guid, s.part, s.title AS name, s.file_size AS size, s.outcome, s.media,
    extract(epoch FROM s.measured_at)::bigint AS at,
    (SELECT CASE WHEN count(DISTINCT known.id)=1 THEN min(known.id) END FROM (
      SELECT s.media->'selection'->>'id' AS id
      UNION ALL SELECT c.request->>'imdb_id' FROM streaming_choices c WHERE c.integration_id=s.integration_id AND c.native_guid=s.native_guid
      UNION ALL SELECT h.imdb_id FROM streaming_playback_history h WHERE h.release_title=s.title AND h.indexer_name=i.name
    ) known WHERE known.id<>'') AS title_id
  FROM stream_media_measurements s JOIN integration_instances i ON i.id=s.integration_id
  ORDER BY i.name, s.native_guid, s.part) t;

\echo #avoid
-- Without an indexer: a ban on the name. A title_id of null: the ban was for
-- one title, but which one is not known. Without a guid: the exact upload is
-- not known; the old key holds only its name and size.
WITH health AS (
  SELECT DISTINCT ON (health_key) health_key, indexer_name, release_title, status, expires_at, split_part(health_key,'|',3) AS size
  FROM stream_release_health WHERE status IN ('dead','blocked') AND expires_at>now() AND release_title<>''
  ORDER BY health_key, expires_at DESC
), exact AS MATERIALIZED (
  SELECT DISTINCT h.health_key, o.native_guid FROM health h
  JOIN integration_instances i ON i.name=h.indexer_name
  JOIN release_observations o ON o.indexer_instance_id=i.id AND o.title=h.release_title
  WHERE h.size ~ '^[1-9]' AND o.raw_fields @> jsonb_build_array(jsonb_build_object('name','size','value',h.size))
)
SELECT row_to_json(t) FROM (
  SELECT NULL AS indexer, NULL AS guid, release_title AS name, reason, NULL::bigint AS until, false AS disabled,
    CASE WHEN scope_imdb='' AND scope_kind || scope_title<>'' THEN NULL ELSE scope_imdb END AS title_id
  FROM streaming_release_bans
  UNION ALL
  SELECT NULL, NULL, release_title, reason, extract(epoch FROM expires_at)::bigint, false, NULLIF(scope_imdb,'')
  FROM streaming_release_failures WHERE expires_at>now()
  UNION ALL
  SELECT i.name, b.native_key, b.release_title, b.reason, extract(epoch FROM b.expires_at)::bigint, NOT i.enabled, ''
  FROM release_blocks b JOIN integration_instances i ON i.id=b.indexer_instance_id
  WHERE b.scope='native_release' AND (b.expires_at IS NULL OR b.expires_at>now())
  UNION ALL
  SELECT NULL, NULL, b.release_title, b.reason, extract(epoch FROM b.expires_at)::bigint, false,
    COALESCE((SELECT min(value) FROM external_identities e WHERE e.media_id=b.media_id AND e.namespace='imdb'),
      (SELECT 'tmdb:' || min(value) FROM external_identities e WHERE e.media_id=b.media_id AND e.namespace='tmdb'))
  FROM release_blocks b WHERE b.scope='pack_release' AND (b.expires_at IS NULL OR b.expires_at>now())
  UNION ALL
  SELECT h.indexer_name, x.native_guid, h.release_title, h.status, extract(epoch FROM h.expires_at)::bigint, false, ''
  FROM health h LEFT JOIN exact x USING (health_key)) t;

\echo #viewers
-- The hash only checks that people.json has the same address as before.
SELECT row_to_json(t) FROM (
  SELECT id, name, profile, encode(token_hash,'hex') AS token_sha256 FROM streaming_viewers
  WHERE expires_at IS NULL OR expires_at>now() ORDER BY created_at) t;

\echo #history
SELECT row_to_json(t) FROM (
  SELECT h.id, COALESCE(h.viewer_id::text,'') AS viewer_id, COALESCE(v.name, h.viewer) AS viewer, h.kind, h.imdb_id, h.season, h.episode,
    h.title, h.year, NULLIF(h.poster,'') AS poster, h.release_title, h.indexer_name, h.quality, h.size_bytes, h.position_bytes, h.bytes_sent,
    h.duration_seconds, h.ttfb_ms, h.address, h.device, h.failure_code,
    extract(epoch FROM h.started_at)::bigint AS started_at, extract(epoch FROM h.last_activity)::bigint AS last_at
  FROM streaming_playback_history h LEFT JOIN streaming_viewers v ON v.id=h.viewer_id
  WHERE h.last_activity>now()-interval '1 year' ORDER BY h.last_activity, h.id) t;

\echo #watchlist
SELECT row_to_json(t) FROM (
  SELECT w.viewer_id, COALESCE(v.name,'') AS viewer, w.imdb_id, w.kind, w.title, NULLIF(w.poster,'') AS poster, w.year,
    extract(epoch FROM w.added_at)::bigint AS added_at
  FROM viewer_watchlist w LEFT JOIN streaming_viewers v ON v.id=w.viewer_id ORDER BY w.viewer_id, w.added_at, w.imdb_id) t;
COMMIT;
SQL
  awk -v folder="$folder" '/^#/ { file = folder "/" substr($0, 2) ".jsonl"; printf "" > file; next } { print > file }'
then
  rm -f "$folder"/{library,measured,avoid,viewers,history,watchlist}.jsonl
  echo "The export failed; nothing was kept." >&2
  exit 1
fi
wc -l "$folder"/*.jsonl

[ -n "$old" ] || exit 0
mkdir -p "$folder/files/art/kids"
# Each picture folder has its own art.json, so the two are never mixed.
for pair in state/art:art state-kids/art:art/kids; do
  find "$old/${pair%%:*}" -maxdepth 1 -type f \( -name '*.jpg' -o -name '*.png' -o -name art.json \) \
    -exec cp -t "$folder/files/${pair#*:}" {} + || echo "No pictures in ${pair%%:*}" >&2
done
for file in catalog/catalog-snapshot.json kids-catalog/catalog-snapshot-kids.json config/catalogs.json config/catalogs-kids.json availability.json \
  state/ufc-artwork.json state/boxing-days.json; do
  if [ -f "$old/$file" ]; then cp "$old/$file" "$folder/files/"; else echo "No $file" >&2; fi
done
find "$folder/files" -type f | wc -l
