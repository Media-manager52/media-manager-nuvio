# Media Manager for Nuvio i Cosmos Cloud

Pakken er i beta. Den ligger i samme kilde som den gamle Media Manager. Tilføj
den i Cosmos under **Market → Sources**:

`https://raw.githubusercontent.com/Media-manager52/Media-manager/main/deploy/cosmos/index.json`

## Før installation

Brug Cosmos 0.23.4 eller nyere på Linux amd64 med `/dev/fuse` og HTTPS til
underdomæner. Peg et `*`-domæne eller to underdomæner på serveren: et til
Media Managers side og et til Nuvio.

Du skal selv have en konto hos en Usenet-udbyder, en gratis
[TMDB-nøgle](https://www.themoviedb.org/settings/api) og medlemskab af mindst
én indexer. TVDB og MDBList er valgfri.

## Installér

1. Vælg **Media Manager for Nuvio** i Cosmos' butik. Tryk **Install**, **Next**
   og **Create**. Du kan ændre de to adresser, men behøver det ikke.
2. Åbn Media Manager fra Cosmos' forside som administrator, og følg
   **Kom i gang**. Hver forbindelse bliver prøvet, før den gemmes.
3. Åbn **Personer → Hjem**, og kopiér adressen til Nuvio. Rækkerne bliver
   bygget af sig selv. Opret en person pr. seer.

Indexere skal have en HTTPS-adresse med et almindeligt gyldigt certifikat.

## Godt at vide

- Media Managers side kræver Cosmos' administratorlogin. Adressen til Nuvio har
  intet login, for det kan Nuvio ikke; hver persons hemmelige link er nøglen.
- AltMount følger med på pakkens eget netværk uden login og uden offentlig
  adresse. Sæt ikke andre containere på det netværk.
- Nøgler ligger i `/data/config.toml` (0600), Usenet-login hos AltMount. Hold
  profillinks, datavolumener og sikkerhedskopier private.
- Cosmos opdaterer begge dele automatisk. Det stopper en film, der er i gang.
- Installerer du igen med samme navn, beholder du alt. Vil du begynde forfra,
  så slet appen med dens volumener i Cosmos først. Cosmos sletter ikke den
  tomme mappe `<navn>/usenet` i sin datamappe.
- Ændrer du Nuvio-adressen i Cosmos efter installationen, skal `public_url` i
  `/data/config.toml` også rettes, og Media Manager genstartes.

## Hvorfor pakken ser sådan ud

Prøvet i Cosmos 0.24.2. Disse valg er lette at komme til at fjerne:

- `useHost: true` med `hostPrefix` giver Nuvio-adressen. Med `false` tømmer
  Cosmos værtsnavnet, og adressen virker ikke. `MM_PUBLIC_URL` læser den valgte
  adresse fra formularen (`Hostnames`), så en rettet adresse også bliver brugt.
- `network_mode` er pakkens eget netværk. Uden den sætter Cosmos også
  containerne på Dockers fælles `bridge`, hvor andre apps kan læse AltMounts
  indstillinger uden login.
- `stop_grace_period`: uden den giver Cosmos 0 sekunder, og begge programmer
  slås ihjel midt i det, de er i gang med.
- `/metadata` har et navn, ellers efterlader hver opdatering et navnløst volumen.
- `MM_COSMOS_TOKEN` står med vilje ikke i `cosmos-persistent-env`. Opdateringer
  beholder den alligevel. Ved geninstallation laver Cosmos en ny nøgle til
  ruten; var den gamle blevet i containeren, var ejeren låst ude.
- `sysctls` mod IPv6 er udeladt: programmet bruger selv kun IPv4, og på en
  server uden IPv6 kan containeren ikke starte med dem.
- `UID`/`GID` på hovedtjenesten er udeladt: `user` giver mappen samme ejer.

## Kontrol før udgivelse

Kør i projektets rod med Rust, Node og Playwright med tilhørende browsere.

```sh
cargo build --locked
unshare -Urn sh -ec 'ip link set lo up
  cargo test --locked --offline setup::
  for engine in chromium firefox webkit; do node tools/test-cosmos.cjs "$engine"; done'
```

Byg derefter imaget, og installer det fra en prøvebutik i en separat Cosmos.
Kontrollér begge adresser med og uden login, AltMounts drev i Media Manager,
afspilning med spring og en lang pause, genstart, opdatering, geninstallation
og sletning. DNS, et rigtigt certifikat og afspilning i Nuvio skal prøves på en
server med et rigtigt domæne.

## Udgivelse

En udgivet GitHub-release bygger imaget og flytter `stable`, som Cosmos opdaterer
fra. Pakken læses direkte herfra på `main`, så udgiv først imaget. Til
[Cosmos' officielle butik](https://github.com/azukaar/cosmos-servapps-official)
kopieres `servapps/MediaManagerNuvio`; kør der `npm ci` og
`node .github/scripts/validate-servapps.js MediaManagerNuvio`. Den butik kræver
sin egen ikonadresse i skabelonen; ret kun den, og kun i kopien.
