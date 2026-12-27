# Media Manager for Nuvio

Dansk nedenfor · [English](#english)

Media Manager giver Nuvio og Stremio film, serier og sport fra Usenet, med dansk
tale og danske undertekster først. Det er ét program, én databasefil og én fil
med indstillinger. Videoen kommer gennem [AltMount](https://github.com/Media-manager52/altmount).

**Cosmos Cloud** · [Pakken til Nuvio](deploy/cosmos/README.md) indeholder
AltMount. Det er den lette vej: alt udfyldes på en dansk hjemmeside bagefter.

Programmet er i **beta**.

**Forbindelser** · Efter installationen åbner du Media Manager og følger “Kom i
gang”. På siden **Forbindelser** indsætter du dine egne oplysninger til
Usenet-server, TMDB og indexere, og du kan altid ændre dem der. Hver del bliver
prøvet, før den gemmes, og virker med det samme uden genstart.

Forsiden har få rækker, og hver har et formål: nye afsnit med dag og nummer på
billedet og dine egne serier først, forslag ud fra det, hver person har set,
en top 10, nye film, dansk lige nu og film, der starter med det samme.

**Lister klar på forhånd** · Programmet slår titlerne i dine rækker op i
baggrunden, så listerne åbner med det samme. De første dage er det kun nogle af
dem. Det bruger aldrig hele dagens antal opslag hos en indexer: nogle er altid
gemt til dem, der ser tv. Skriv din grænse på siden Forbindelser.

[Nuvio i hverdagen](NUVIO.md) viser, hvordan du redigerer forsiden, bruger
QR-koder, følger starttider, gennemgår biblioteket og besvarer fejlmeldinger. Her finder du også
det valgfrie relay til genstart og krypteret eksport af sikkerhedskopier.

[Fra Go til Nuvio](GO-NUVIO.md) viser, hvor du finder de kendte funktioner,
hvad importen læser, og hvilke forskelle der er mellem versionerne.

## Manuel installation

Du skal have Docker med Compose, AltMount kørende med sin mappe under `/mnt`, og
en https-adresse, der peger på `127.0.0.1:7000`.

## Installér

1. Lav mappen og filen med indstillinger. Mappen skal ejes af bruger 1000:

   ```sh
   mkdir -m 700 data && cp config.example.toml data/config.toml && chmod 600 data/config.toml
   sudo chown -R 1000:1000 data
   ```

2. Skriv `public_url` og `admin_password` i `data/config.toml`. Resten kan du
   udfylde på siden Forbindelser. Når siden gemmer, forsvinder kommentarerne i
   filen, men alle indstillinger bliver.
3. Start programmet:

   ```sh
   docker compose up -d
   ```

Åbn derefter `https://din-adresse/admin`, og følg “Kom i gang”. Rækkerne bliver
bygget af sig selv, og hver person får sin egen adresse til Nuvio. Har din
AltMount sit eget login, skal Usenet-serverne rettes i AltMount og dens nøgle
skrives i filen.

AltMount skal være på Docker-netværket `media-manager`. Hedder dit noget andet,
eller er port 7000 optaget, så skriv `MEDIA_NETWORK=...` eller `MM_PORT=...` i en
fil, der hedder `.env`.

## Opdatér

```sh
docker compose exec mm mm backup
docker compose pull
docker compose up -d
```

## Backup

Når natlig backup er slået til, gemmes databasen, `config.toml` og begge katalogfiler i én fil i
`data/backups`. Filen bliver åbnet og kontrolleret, før den tæller, og de 7
nyeste gemmes. Den er ikke krypteret og indeholder dine nøgler, så pas på den.
Se [krypteret eksport og fjernkopi](NUVIO.md) for S3 og WebDAV.
Kontrollér en ukrypteret kopi med `mm verify-backup <fil>` før gendannelse.

## Gendan

```sh
ls data/backups
docker compose stop
docker compose run --rm mm restore /data/backups/mm-20261223T023000Z.backup
docker compose up -d
```

Tiden i navnet er UTC (dansk tid minus 1 time om vinteren, 2 om sommeren). Det,
der var før, bliver lagt i `data/foer-gendannelse-...`; slet mappen, når alt
virker. På en ny server: lav `data` som i trin 1, læg backuppen i
`data/backups`, og gendan. Rækkerne bliver bygget af sig selv.

## English

Media Manager gives Nuvio and Stremio films, series and sport from Usenet, with
Danish speech and subtitles first. It is one program, one database file and one
settings file. The video comes through [AltMount](https://github.com/Media-manager52/altmount).
The pages are in Danish. This is a beta. The easy way is the
[Cosmos Cloud package](deploy/cosmos/README.md), which includes AltMount.

The front page has few rows, each with a purpose: new episodes with day and
number in the picture and your own series first, suggestions from what each
person has watched, a top ten, new films, new Danish titles, and films that
start at once.

The titles in your rows are looked up in the background, so their lists open at
once. In the first days that is only some of them. It never uses all of an
indexer's daily searches: some are always kept for people. Write your limit on
the page Forbindelser.

You need Docker with Compose, AltMount running with its folder below `/mnt`, and
an https address that points to `127.0.0.1:7000`.

### Install

1. Make the folder and the settings file. User 1000 must own the folder:

   ```sh
   mkdir -m 700 data && cp config.example.toml data/config.toml && chmod 600 data/config.toml
   sudo chown -R 1000:1000 data
   ```

2. Write `public_url` and `admin_password` in `data/config.toml`. The rest can be
   filled in on the page Forbindelser. Saving there removes the comments from
   the file but keeps every setting.
3. Start the program:

   ```sh
   docker compose up -d
   ```

Then open `https://your-address/admin` and follow “Kom i gang”: your own Usenet
server, TMDB key and indexers. Each is tested before it is saved and works at
once. The rows are built by themselves, and each person gets their own address
for Nuvio. If your AltMount has its own login, change its Usenet servers there
and write its key in the file.

AltMount must be on the Docker network `media-manager`. If yours has another
name, or port 7000 is taken, put `MEDIA_NETWORK=...` or `MM_PORT=...` in a file
called `.env`.

### Update

```sh
docker compose exec mm mm backup
docker compose pull
docker compose up -d
```

### Backup

When nightly backups are enabled, the database, `config.toml` and both catalog files are saved as one
file in `data/backups`. It is opened and checked before it counts, and the 7
newest are kept. It is not encrypted and holds your keys, so look after it. Do
copy it somewhere else: if the server is lost, so are the files on it.

### Restore

```sh
ls data/backups
docker compose stop
docker compose run --rm mm restore /data/backups/mm-20261223T023000Z.backup
docker compose up -d
```

The time in the name is UTC. What was there before is moved to
`data/foer-gendannelse-...`; delete that folder once everything works. On a new
server: make `data` as in step 1, put the backup in `data/backups`, and restore.
The rows are built by themselves.

## Licens / License

AGPL-3.0-only, se / see [LICENSE](LICENSE) og / and
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Brug kun indhold, du har ret til.
Only use content you have the right to.
