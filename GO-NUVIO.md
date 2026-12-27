# Fra Media Manager i Go til Nuvio i Rust

Sammenligningen tager udgangspunkt i Go-versionen ved `0673302f`, især
`web/src/pages`, `internal/stremio` og `internal/postgres/indexer_roi.go`.
Se [Nuvio i hverdagen](NUVIO.md) for betjening, opsætning og begrænsninger.

| Funktion fra Go | Hvor findes den i Rust? | Hvad skal du være opmærksom på? |
| --- | --- | --- |
| Personlig portal og historik | [Min side](src/web/min_side) med Min liste, Fortsæt hvor du slap, Din uge og valg af skærm og sprog | Afspilningsprocenten er et skøn ud fra filposition. Alle med det personlige link har adgang. |
| Enheder og deling | [Personer](src/people) og Min side med personlig QR-kode | Samtidig brug fra forskellige offentlige adresser kan skyldes skift af netværk. Beskeden afbryder ingen afspilninger. |
| Fejlmeldinger | [Historik](src/web/owner/problems.rs) med søgning, svar, afslutning og genåbning | En afsluttet sag ophæver ingen spærring. Kun en entydigt identificeret upload kan frigives fra sagen. |
| Personlige rækker og samlinger | [Forside](src/web/owner/front.rs) og [samlinger](src/catalog/collections) med rækkefølge og billeder | Voksne, Unge og Børn har hver sin forside. Genindlæs i Nuvio for at se ændringer. |
| Katalogstudie og lister | [Katalogstudie](src/web/owner/studio.rs) med filtre, egne udvalg og fortrydelse | Egne udvalg bruger én eksisterende række. Børn og unge deler katalog og fortrydelse. |
| Bibliotek og filer | [Bibliotek](src/web/owner/inventory.rs) med søgning, filstatus og målinger | Oversigten viser registrerede filer. Den bekræfter ikke, at en montering er tilgængelig. |
| Kalender | Bibliotek → Kalender | Seneste og næste kendte afsnit i serierækkerne fra syv dage tilbage til 30 dage frem. |
| Klargøring og mangler | [Natlig klargøring](src/web/owner/scope.rs) og Bibliotek → Natkørsel | Rapporten viser seneste gennemgang. Ophæv en pause for at tillade et senere forsøg. Sprogkrav, spærringer og kvoter gælder stadig. |
| Valg af udgave | [Natkørsel](src/nightly) og [målinger](src/measure) | Tidligere fund af dansk tale kan afgøre et ellers lige valg. Ukendt lydsprog tæller ikke som en afvisning. |
| Afspilningskvalitet og kilder | [Drift](src/web/owner/insights.rs) med starttider, udgivergrupper og udbytte pr. indexer | Tid til første byte er målt på serveren. Forbrug over 7 og 30 dage opsamles fra opdateringen pr. indexernavn. |
| Genstart under afspilning | [Valgfrit relay](src/relay.rs) | Kræver en separat proces og opsætning af reverse proxy. |
| Job og fejllog | [Driftslog](src/web/owner/journal.rs) med filtre og tekstfil | De seneste 200 job vises med status, tal og tidspunkter. Rå svar fra leverandører er udeladt. |
| Sikkerhedskopier | [Backup](src/backup.rs) og Drift med tidsplan og status | Kryptering med age og overførsel med rclone kræver særskilt opsætning. Gem den private nøgle adskilt fra kopien. |

## Hvad følger med ved en flytning?

[Importen](src/import.rs) læser en eksisterende eksportmappe med bl.a.
personer, bibliotek, målinger, fravalg, historik og Min liste. En eksport kan
indeholde personlige adgangslinks og skal behandles fortroligt. Kontrollér
oversigten over importerede og oversprungne poster i en isoleret prøve først.
Hvis et person-id er ændret, skal det gamle navn entydigt passe til den samme
personlige adresse og profil. Et genbrugt navn er utilstrækkeligt. Ved konflikt
om profiltype afbrydes importen, før ændringerne gemmes. Bevar det oprindelige
person-id, hvis en adresse skal udskiftes under importen.

En Go-eksport og en Rust-sikkerhedskopi har forskellige formater.
`mm verify-backup <fil>` kontrollerer en ukrypteret eller dekrypteret
Rust-kopi uden at gendanne den.

Seerr og Plex er udeladt, inklusive anmodninger gennem Seerr, publicering,
samlinger og biblioteksscanning i Plex. Automatiseringer, der bruger Go-API'et,
kan ikke forventes at virke uændret. Oversigten dokumenterer funktioner og
arbejdsgange. Hastighed og ressourceforbrug på samme server er ikke sammenlignet.

## Sådan er overgangen testet

[Offlineprøven](tools/test-offline.py) importerer kunstige data to gange,
afviser en beskadiget import og kontrollerer historik, fremskridt og Min liste
for tre profiler. Den afprøver også afspilning ved genstart og gendannelse.
Med browser og `--rclone` kontrolleres også ejerens svar, billeder, lokale
testservere til S3 og WebDAV samt bevarelse af en brugbar krypteret kopi ved
overførselsfejl. [Cosmos-prøven](tools/test-cosmos.cjs) simulerer AltMount.
Begge prøver bruger kun loopback. De flytter ingen data fra en installation.
