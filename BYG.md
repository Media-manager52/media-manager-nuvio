# Byggeregler

The goal: the smallest program that gives Nuvio what it has today, so that as
little as possible can break. One program, one SQLite file, one settings file.

The old program is Go and lives in `/home/vps/media-manager` (READ ONLY; never
edit, never run anything against its database, containers or API).

1. **Own only your files.** Shared files (`model.rs`, `config.rs`, `db.rs`,
   `schema.sql`, `app.rs`, `server.rs`, `main.rs`, `jobs.rs`, `Cargo.toml`,
   `catalog/settings.rs`, other parts' files) are fixed. Keep the public
   signatures of your stub. You may add public functions and split your part
   into submodules in a folder. Needing a change elsewhere: do not make it,
   write it in your final report. Need a function of another part that is still
   `todo!()`? Call it, and give your own logic as a pure function you can test
   without it.
2. **Port the behaviour, not the structure.** Read the old code and its tests,
   find the rules that matter to a person in front of the TV, and write them
   plainly. The old code is large because of Plex, PostgreSQL, background
   queues, migrations and old formats. Leave all of that out. Aim for a fifth
   of the lines. No traits with one implementation, no layers, no options
   nobody sets, no speculative caches.
3. **Never lose these:** Danish text to the person; Danish speech and subtitles
   first; NORDiC.ENG = Nordic speech and subtitles besides English, NORDiC
   alone = probably Nordic subtitles; a season pack before single episodes;
   children only open what their catalog holds; a wrong film is worse than none.
4. **Honest:** a failure is never shown as success. Unknown stays unknown. A
   claim in a name is not a measurement.
5. **Secrets** (indexer keys and links, AltMount key, person tokens) never
   reach a log, an error text or another person. Log with `tracing`. Strip the
   query from an address before it goes in an error; reqwest errors include the
   address, so use `error.without_url()`.
6. **No real network.** Never contact an indexer, AltMount, TMDB, MDBList or
   the running Media Manager. Tests use `wiremock` and `App::test`, which points
   every host at nowhere. Do not read `.env` files, `config.yaml`, tokens or
   `/home/vps/nuvio-account-manager`. This server has ONE address the indexers
   know; a stray request can get it banned.
7. **Tests:** port the old test cases that describe a rule (tables of real
   release names are gold) as compact table tests in the same file or in
   `tests.rs` beside it. No test may sleep for long or depend on today's date.
8. Never hold a lock across `.await`. No `unwrap()` on outside data. Limit every
   answer you read and every wait. No new dependencies.
9. Comments say what the code cannot say. Files under about 500 lines.
10. Done means: `cargo fmt`, `cargo clippy --all-targets` without warnings in
    your files, `cargo test` for your part green, committed on your branch with
    a short message ending in
    `Co-Authored-By: Claude Code <noreply@anthropic.com>`. Do not push, merge or
    touch other branches.

Put `. "$HOME/.cargo/env"` first in each shell command. Twelve cores are shared:
use `cargo test -j 3`, and test only your own part (`cargo test -j 3 names::`).
