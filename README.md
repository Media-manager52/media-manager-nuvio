# Media Manager

Dansk nedenfor · [English](#english)

Media Manager giver Nuvio og Stremio film, serier og sport fra Usenet, med dansk
tale og danske undertekster først. Det er ét program, én databasefil og én fil
med indstillinger. Videoen kommer gennem [AltMount](https://github.com/Media-manager52/altmount).

**Cosmos Cloud** · [Pakken til Nuvio](deploy/cosmos/README.md) indeholder
AltMount og en dansk opsætningsguide. Pakken er endnu ikke udgivet.

## Manuel installation

Du skal have Docker med Compose, AltMount kørende med sin mappe under `/mnt`,
mindst én indexer, en TMDB-nøgle og en https-adresse, der peger på
`127.0.0.1:7000`.

## Installér

1. Lav mappen og filen med indstillinger. Mappen skal ejes af bruger 1000:

   ```sh
   mkdir -m 700 data && cp config.example.toml data/config.toml && chmod 600 data/config.toml
   sudo chown -R 1000:1000 data
   ```

2. Udfyld `data/config.toml`. Hver linje er forklaret i filen.
3. Start programmet, og byg rækkerne første gang:

   ```sh
   docker compose up -d --build
   docker compose exec mm mm build-catalog
   ```

Åbn derefter `https://din-adresse/admin`, og opret en person. Hver person får sin
egen adresse til Nuvio.

AltMount skal være på Docker-netværket `media-manager`. Hedder dit noget andet,
eller er port 7000 optaget, så skriv `MEDIA_NETWORK=...` eller `MM_PORT=...` i en
fil, der hedder `.env`.

## Opdatér

```sh
docker compose exec mm mm backup
git pull
docker compose up -d --build
```

## Backup

Hver nat gemmes databasen, `config.toml` og begge katalogfiler i én fil i
`data/backups`. Filen bliver åbnet og kontrolleret, før den tæller, og de 7
nyeste gemmes. Den er ikke krypteret og indeholder dine nøgler, så pas på den.
Kopiér den gerne til et andet sted: går serveren tabt, gør filerne på den også.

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
`data/backups`, gendan, og kør `build-catalog` til sidst.

## English

Media Manager gives Nuvio and Stremio films, series and sport from Usenet, with
Danish speech and subtitles first. It is one program, one database file and one
settings file. The video comes through [AltMount](https://github.com/Media-manager52/altmount).
The pages are in Danish.

You need Docker with Compose, AltMount running with its folder below `/mnt`, at
least one indexer, a TMDB key and an https address that points to
`127.0.0.1:7000`.

### Install

1. Make the folder and the settings file. User 1000 must own the folder:

   ```sh
   mkdir -m 700 data && cp config.example.toml data/config.toml && chmod 600 data/config.toml
   sudo chown -R 1000:1000 data
   ```

2. Fill in `data/config.toml`. Each line is explained in the file.
3. Start the program and build the rows the first time:

   ```sh
   docker compose up -d --build
   docker compose exec mm mm build-catalog
   ```

Then open `https://your-address/admin` and add a person. Each person gets their
own address for Nuvio.

AltMount must be on the Docker network `media-manager`. If yours has another
name, or port 7000 is taken, put `MEDIA_NETWORK=...` or `MM_PORT=...` in a file
called `.env`.

### Update

```sh
docker compose exec mm mm backup
git pull
docker compose up -d --build
```

### Backup

Every night the database, `config.toml` and both catalog files are saved as one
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
server: make `data` as in step 1, put the backup in `data/backups`, restore, and
run `build-catalog` at the end.
