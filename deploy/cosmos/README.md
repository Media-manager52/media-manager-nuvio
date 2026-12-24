# Media Manager for Nuvio i Cosmos Cloud

Pakken er under udvikling. Docker-imaget og butikspakken er endnu ikke udgivet.

## Før installation

Brug Cosmos 0.23.4 eller nyere på Linux amd64 med HTTPS til to underdomæner,
et til administration og et til Nuvio. AltMount kræver `/dev/fuse`,
`SYS_ADMIN` og en tom mappe på et delt mount. Cosmos skal kunne oprette
og skrive til datamapperne som bruger 1000. Pakken starter sin egen AltMount.

Find din Usenet-udbyders servernavn, TLS-port, forbindelsesgrænse, brugernavn
og adgangskode. Du skal også bruge [en TMDB-nøgle](https://www.themoviedb.org/settings/api)
og mindst én søgekilde. Newznab kræver HTTPS-adressen til API'et og en separat
nøgle. OldBoys kræver token og PID. TVDB og MDBList er valgfri.

## Når pakken er udgivet

1. Vælg **Media Manager for Nuvio** i Cosmos. Vælg mappen til AltMount,
   og behold Cosmos' administratorlogin på den private adresse.
2. Åbn Media Manager fra Cosmos som administrator. Udfyld felterne,
   og vælg **Kontrollér og opret min profil**. Guiden kontrollerer TMDB,
   søgemuligheder hos Newznab og den nye Usenet-forbindelse. Nogle indexere
   oplyser søgemuligheder uden at kontrollere nøglen. OldBoys, TVDB og
   MDBList kontrolleres først ved brug.
3. Åbn **Personer → Hjem**, og kopiér profilens link til Nuvio.
   Kataloget bygges i baggrunden. Opret en profil pr. seer.

Hold profillinks, Docker-indstillinger, datamapper og sikkerhedskopier private.
Media Manager gemmer nøgler i `/data/config.toml` med filrettigheder 0600.
Usenet-login gemmes hos AltMount. AltMount har ingen offentlig port eller
eget login. Behold det private netværk. Kun administratorruten må tilføje
Cosmos' genererede Authorization-header. Guiden vises kun ved første opsætning.

## Kontrol før udgivelse

Kør i projektets rod med Rust, Node og Playwright med tilhørende browsere.

```sh
cargo build --locked
unshare -Urn sh -ec 'ip link set lo up
  cargo test --locked --offline setup::
  for engine in chromium firefox webkit; do node tools/test-cosmos.cjs "$engine"; done'
```

Byg og test `ghcr.io/media-manager52/media-manager-nuvio:stable` fra
projektets Dockerfile på en separat Cosmos-server med nye datavolumener.
Kontrollér DNS, TLS, adgang fra begge adresser, FUSE, afspilning i Nuvio og
genstart med bevaret profil, inden pakken frigives.

Kopiér `servapps/MediaManagerNuvio` til `servapps/` i en arbejdskopi af
[Cosmos' officielle butik](https://github.com/azukaar/cosmos-servapps-official).
Kør `npm ci` og `node .github/scripts/validate-servapps.js MediaManagerNuvio`
der. Ikonadressen i skabelonen peger på den officielle butik efter optagelse.
`index.json` er til en separat markedskilde under `deploy/cosmos-nuvio/`
i Media Manager-projektet. Ved selvstændig udgivelse før optagelse skal
skabelonens ikonadresse pege på det udgivne ikon fra dette indeks.
Bevar den eksisterende Plex-pakke og dens indeks.
