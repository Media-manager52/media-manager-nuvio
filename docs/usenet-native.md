# Native Usenet-afspilning

Vælg afspilning i `config.toml`.

```toml
[usenet]
mode = "auto"
providers_file = ""
```

- `altmount` er standard og kræver ingen providerfil.
- `native` læser NZB-artikler direkte via NNTP. Biblioteksfiler bruger stadig mountet.
- `auto` prøver native først og falder tilbage til AltMount, hvis filen ikke kan åbnes. Der skiftes ikke midt i et svar.

## Klargøring og formatfejl

En interaktiv forespørgsel har samlet 130 sekunder til at finde og åbne en fil. Det giver plads til en stor koldstart, hvor AltMount alene kan bruge 100 sekunder. Begge motorer, ventetid og alle alternative udgivelser deler tiden. Ved udløb svarer MM med HTTP 504 og afbryder en igangværende AltMount-klargøring, hvis ingen andre venter på den. Grænsen gælder hverken selve afspilningen eller natjobbet.

Hvis motorerne afviser formatet, prøver MM ved afspilningsstart næste mulige udgivelse. Formatfejl giver ingen fælles spærring, fordi en anden motor kan understøtte filen. Kun natjobbet springer udgivelsen over i ét døgn. Manglende artikler på Usenet kan fortsat give syv dages spærring.

## Gem servere på Forbindelser

I `native` og `auto` bruger MM som standard `data_dir/providers.toml`. Gem en aktiv Usenet-server **med adgangskode** på Forbindelser. Efter en vellykket gemning i AltMount opretter eller opdaterer MM filen atomisk med rettighederne `0600`. Ændringer gælder ved næste afspilning. Mangler filen, er native utilgængelig, og `auto` bruger AltMount.

AltMount udleverer ikke gemte adgangskoder. Et tomt felt bevarer en eksisterende lokal adgangskode og opretter ingen ny post. Når du slår serveren fra eller fjerner den, fjernes den lokale post. Indtast derfor adgangskoden igen ved genaktivering. I `altmount` ændrer MM aldrig filen.

En eksplicit `providers_file` har altid forrang. MM skriver kun til almindelige `.toml`-filer under `data_dir`. En ekstern fil som `/run/secrets/providers.toml` skal vedligeholdes separat og kan monteres skrivebeskyttet. En skrivefejl giver en advarsel i loggen. Ændringen i AltMount gælder stadig.

## CLI uden AltMount

Kør i `native` eller `auto` som MM-brugeren. Angiv server, port og antal forbindelser. Send brugernavn og adgangskode på hver sin linje via en pipe eller en beskyttet fil. Kommandoen afviser direkte terminalinput og tester ikke forbindelsen.

```sh
mm usenet-providers set news.example.org 563 8 < /run/secrets/usenet-login
```

## Adgang og backup

Filen indeholder loginoplysninger i klartekst. MM's backup og krypterede eksport udelader den. Gem den separat eller genskab den efter en gendannelse via Forbindelser eller CLI. Hold også `data_dir/native/` med afledte RAR-nøgler ude af egne backups.

Ved manuel opsætning skal MM-brugeren (UID 1000 i Docker) kunne læse filen. Brug `chmod 600`. Native bruger TLS på port 563 og 443. På andre porte kræver TLS feltet `require_tls = true`, som CLI og spejling af TLS-servere automatisk sætter. Native kontrollerer altid TLS-certifikatet.

Providerfilen er TOML med én blok pr. server. Tilføj `user` og `password` lokalt i hver blok, hvis serveren kræver login.

```toml
[[providers]]
name = "primær"
host = "news.example.org"
port = 563
max_connections = 8
backup = false
```

## Formater og begrænsninger

- Direkte yEnc-video i MKV, MP4, AVI, M4V, MOV, TS, M2TS og WebM samt ukomprimeret RAR4/RAR5 (STORE), også fordelt på flere volumener. Segmentnumre skal følge yEnc-rækkefølgen.
- Krypterede RAR-arkiver kræver adgangskoden i NZB'en. RAR4-kryptering findes, men er kun testet syntetisk og ikke mod rigtige RAR4-udgivelser. Komprimeret RAR og 7z understøttes ikke; i `auto`-tilstand falder de tilbage til AltMount.
- PAR2-kontrol og reparation findes kun via `mm usenet-poc par2-check` og `par2-repair`. Afspilleren reparerer ikke manglende artikler.
- Docker-buildet bruger OpenSSL-udviklingspakker og libcrypto til RAR. Behold `openssl-dev` og `openssl-libs-static` i Alpine-byggelaget og `libcrypto3` i driftslaget.
- Ved afspilningsstart læser ffprobe i baggrunden fra en midlertidig HTTP-adresse på 127.0.0.1. Der skal ikke åbnes en Docker-port. Målingen gemmer billed- og sprogdata i `measured`. Manglende ffprobe eller en timeout forhindrer ikke afspilning.
