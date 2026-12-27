# Nuvio i hverdagen

## På tv og telefon

Under **Min side** findes afspilninger, Min liste, valg af skærm og sprog,
fejlmeldinger og **Din uge**. Ugen starter mandag ved midnat dansk tid.
Opgørelsen bruger de seneste 300 historikposter for personen, samler afsnit
af samme serie og viser op til tre titler. Spilletid er et skøn ud fra
filposition og kendt varighed. Spoling og afspillerens buffer påvirker tallet.
En måling af et andet afsnit kan ikke afkræfte en fejlmelding om sprog.

Under **Brug en ny enhed** kan man vise en QR-kode. Den laves lokalt og
indeholder hele den personlige adresse, også når man bruger linket uden unge.
Behandl et billede af koden som en adgangskode. Ejeren kan også vise koden
under **Personer** og udstede en ny adresse.

## Fejlmeldinger og svar

Under **Historik** kan ejeren søge i fejlmeldinger, filtrere åbne og løste
sager, svare og genåbne. Personen ser sit senest gemte svar under **Min side
→ Dine fejlmeldinger**, så længe profilen har adgang til titlen. Alle med
personens link har samme adgang. Undlad private oplysninger i svarene.
Listen rummer de seneste 200 meldinger i husstanden.

Sagens status ændrer ingen spærringer. Brug **Vis udgaven igen** særskilt.
Ved ældre meldinger uden et entydigt match bevares spærringerne.

## Bibliotek

**Bibliotek** er ejerens lokale oversigt. Søg efter filnavn, importeret titel
eller præcist titel-id. Vælg importerede eller klargjorte filer. Målinger
knyttes til den konkrete fil og det konkrete afsnit. Listen kontrollerer
ikke montering, tilgængelighed eller afspilning og bruger ingen indexerkvote.

**Kalender** viser seneste og næste kendte afsnit i serierækkerne fra syv dage
tilbage til 30 dage frem med samme danske datoer som i Nuvio.

**Natkørsel** gemmer resultatet pr. titel fra seneste gennemgang efter
opdateringen. **Mangler** viser dem, der ikke blev bekræftet klar, også dem
der ikke blev nået. En ophævet pause gør titlen mulig at prøve ved en senere
natkørsel, hvis den stadig er relevant. Det starter ingen job. Spærringer af
udgaver, sprogkrav og kvoter gælder fortsat.

## Hos ejeren

* **Drift → Redigér forsiden i Nuvio** giver en særskilt rækkefølge til
  Voksne, Unge og Børn. Flyt, tilføj og skjul rækker, eller gendan standarden.
  Valget gemmes i databasen. Det ændrer hverken katalogfiler, aldersfiltre
  eller sæsoner. Nuvio skal hente manifestet igen. Appens egen rækkefølge kan
  have forrang. Tomme rækker forbliver skjult.
* Under **Billeder til samlinger** kan du vælge direkte HTTPS-adresser til
  omslag, logo og baggrund for hvert felt. Adresserne bliver en del af
  profilens samlinger. Vælg en udbyder, du har tillid til, da Nuvio selv
  henter billederne. Undlad private links og adgangsnøgler. Tøm felterne
  for at bruge de oprindelige billeder.
  Du kan også uploade PNG og JPEG på højst 2560 × 2560 pixel og 2 MiB før
  og efter genkodning. Upload har forrang for feltets adresse. Fjern uploaden
  for at bruge adressen igen. Billeder gemmes pr. profil i databasen og
  følger med i backup. Importér samlingerne igen i Nuvio. Billedlinks
  indeholder personlig adgang og skal holdes private.
* **Drift → Katalogstudie** viser op til 12 aktuelle titler pr. fast række.
  Redigér navn, antal, sortering, årstal og mindste bedømmelse. Filtre slår
  igennem ved næste katalogbygning. Børn og unge deler katalog og fortrydelse.
  Aldersregler og kilder bevares. Fortryd gendanner seneste ændring af hele
  det valgte katalog. En tilpasset katalogfil følger ikke længere automatisk
  ændringer i programmets standardfil.
* **Katalogstudie → Opret eget udvalg** giver en ny række i samme bibliotek.
  Den bruger kun kilderækkens aktuelle titler. Vælg genre, originalsprog,
  maksimal spilletid, årstal og bedømmelse. Tilføj enkelte titler med
  knapperne eller angiv op til 200 id’er i den ønskede rækkefølge og vælg
  sortering efter id-listen. Et tomt id-felt medtager alle titler, der
  matcher filtrene. Titler uden den ønskede oplysning udelades.
  Ændringer vises straks på serveren. Tilføj eventuelt udvalget på
  forsideeditoren og genindlæs i Nuvio. Udvalget følger kilderækken ved
  næste katalogbygning. Fjernelse ændrer hverken mediefiler eller kilderække.
* **Drift → Natlig klargøring** styrer hvilke faste rækker og hvor mange
  titler pr. række der klargøres om natten. Standard er de første 20 titler
  i forsidens rækker. Familiekataloget bruger rækker fra både Børns og
  Unges forside. Vælg 1–100 titler og eventuelt enkelte rækker, hele
  kataloget eller kun personlige valg. Sæsonmåneder respekteres.
  Personlige valg kommer først, og tilgængelige kvoter begrænser omfanget.
  Valget gælder fra næste kørsel. Det ændrer hverken genopfriskning af
  søgninger i baggrunden eller klargøring under afspilning.
* **Drift → Daglig tidsplan** styrer backup, katalog og klargøring hver for sig.
  Tidspunkterne er danske. Et job kan starte kort efter, at man gemmer et
  passeret tidspunkt. Hvis jobbet er i gang, vil Slå fra kun påvirke fremtidige
  kørsler. Klargøring kan bruge opslag og hente udgivelser.
* **Drift** viser faste katalogrækker og starttider frem til første byte.
  Ventetiden på selve tv'et kan være længere. Tallene dækker op til 1.000
  målinger over syv dage. Oplysninger fra indexere sammenholdes med målte
  lydspor fra samme upload og afsnit. Ved mindst fem forskellige udgivelser
  kan træfsikkerheden afgøre et ellers lige valg om natten. Ud over indexerens
  egne angivelser vægtes udgivergruppe og kombinationen af kilde og opløsning.
  De sidste to sammenlignes separat for film og serier med samme slags dansk
  eller nordisk sprogmarkering. Hver upload tæller én gang. Ukendt lyd tæller
  ikke som en afvisning. Listen over klargjorte filer, kvoter og afspillerens
  krav gælder fortsat.
* **Drift → Driftslog** viser op til 200 kørsler af sikkerhedskopi, katalog
  og klargøring fra opdateringen. Filtrér på job eller resultat og hent
  udvalget som tekst. Loggen bruger statuskoder, tidspunkter og optællinger.
  Fritekst fra leverandører, titler og personoplysninger indgår ikke.
  En kørsel uden gemt afslutning før en genstart står som afbrudt.
* **Drift → Udbytte af indexere** viser opslag, hentninger, afspilninger
  og målte danske spor for 7 eller 30 kalenderdage (UTC). Forbrug gemmes
  som daglige totaler fra opdateringen. Indexerne med størst udbytte står
  først. **Giver meget** kræver tre forskellige udgivelser med mindst 90 %
  afspillet i perioden. **Giver lidt** kræver mindst én sådan udgivelse eller
  målt dansk tale. Gentagne afspilninger med samme udgivelsesnavn tæller én
  gang pr. indexer i vurderingen. Mangler navnet, tælles hver afspilning.
  Fejl i perioden tælles én gang pr. upload og fejltype fra opdateringen.
  En ophævet spærring fjerner ikke den registrerede fejl. Vurderingen har
  ingen indflydelse på valg af udgivelse eller kvoter.
  Hentninger tæller forsøg og ikke
  nødvendigvis færdige filer. Optællinger følger indexerens navn. Omdøbning
  eller genbrug af navne kan derfor påvirke historikken. Aktuelle kvoter og
  spærringer vises separat. **Drift** viser også de hyppigste udgivergrupper
  med mindst fem målte udgivelser med kendt lydsprog i den seneste uge.
* **Oversigt** og **Personer** kan vise, at et link blev brugt samtidig fra
  forskellige offentlige adresser inden for en uge. Kun seneste tidspunkt
  gemmes særskilt. Et netværksskift kan give samme signal. Afspilning fortsætter.
  En ny adresse nulstiller beskeden.

## Valgfrit relay ved opdatering

Kør samme Rust-program som en separat proces på værten. I dette eksempel
lytter Media Manager allerede på 127.0.0.1 port 7077, og 7078 er ledig.

```sh
mm relay 7078 7077
```

Relayet binder kun til 127.0.0.1 og behøver ingen konfiguration eller database.
Lad det blive kørende, når hovedprogrammet genstartes. I den eksisterende
reverse proxy skal kun GET og HEAD for /{token}/usenet/{id} og
/{token}/uden-unge/usenet/{id} gå til relayet med uændret sti. Behold
adgangskontrollen. Sæt X-Forwarded-For til den verificerede klientadresse,
undgå logning af personlige stier, slå videobuffering fra og tillad lange
læsepauser. Alle andre stier går til hovedprogrammet som før.

Ved afbrydelse beder relayet om resten af præcis det oprindelige interval.
Det prøver højst tre genoptagelser og venter ved forbindelsesfejl op til
cirka to minutter pr. forsøg. Adgang kontrolleres igen. Filens sti på det
skrivebeskyttede mount, størrelse og ændringstid identificerer filen. Hvis
oplysningerne ændrer sig, eller svaret mangler det præcise byteinterval,
afbrydes forbindelsen. En pause kan stadig mærkes på tv'et. Ved tilbagerulning
peger man de to stier direkte på hovedprogrammet igen.

## Valgfri krypteret kopi

Den normale, kontrollerede backup ligger stadig ukrypteret i data/backups.
Der gemmes op til syv lokale kopier. Til en ekstra kopi kan programmet bruge
værktøjet age og en separat monteret mappe. age skal findes i programmets
PATH. Projektets Dockerfile installerer age og rclone.

1. Opret et nøglepar med age-keygen på en separat maskine. Opbevar den
   private nøgle sikkert uden for serveren.
2. Sæt MM_BACKUP_AGE_RECIPIENT til den offentlige age1-nøgle og
   MM_BACKUP_EXPORT_DIR til den absolutte sti til en eksisterende mappe, som
   programmet kan skrive til. Filsystemet skal understøtte hardlinks. Brug
   et separat lager med egen politik for opbevaring og overvåg ledig plads.
3. Ved næste backup sendes den kontrollerede lokale kopi gennem age. Kun det
   krypterede resultat skrives til eksportmappen. Eksisterende eksportfiler
   overskrives eller slettes ikke. Hvis eksport fejler, vises jobbet som
   mislykket, og den lokale kopi bevares.
4. Afprøv gendannelse separat. Brug en privat mappe og en ny destinationsfil.

```sh
umask 077
age --decrypt -i identity.txt -o recovered.backup kopi.backup.age
mm verify-backup recovered.backup
```

Kontrollen læser database, indstillinger og medfølgende katalogfiler lokalt
uden at åbne den installerede database. Den kræver hverken netværk eller
en fungerende installation. Den kontrollerer ikke eksterne forbindelser
eller om mediefiler kan afspilles. Afprøv også en fuld gendannelse.

Følg derefter afsnittet Gendan i README med den dekrypterede fil. Brug kun
Rust-formatet til denne gendannelse. Gamle Go-backupper har et andet format.

## Valgfri fjernkopi med S3 eller WebDAV

Aktivér først age-eksporten ovenfor. Begge værktøjer skal være i programmets PATH. Opret en separat rclone-fil
med en navngivet S3- eller WebDAV-forbindelse over HTTPS. Begræns adgang
til backupmappen og giv programmet læseadgang til konfigurationsfilen.
Hold filen uden for Git og backupmappen. Rclone får kun PATH fra miljøet.
Angiv f.eks. disse to ekstra miljøvariable ved S3.

```sh
MM_BACKUP_RCLONE_CONFIG=/run/secrets/rclone.conf
MM_BACKUP_REMOTE=s3store:my.bucket/media-manager
```

Til WebDAV kan målet eksempelvis være `webdav:backups`. Navnet før
kolon skal svare til forbindelsen i filen. Brug kun bogstaver fra a til z,
store eller små, tal, punktum, bindestreg og understregning i hvert led.
Der sendes kun en færdig .age-fil. Programmet bruger rclone copyto med
--immutable og læser hele filen tilbage til sammenligning. Beregn trafik
begge veje. Tidsgrænsen er samlet 30 minutter. Fejl markerer jobbet som
mislykket. Lokale kopier bevares, og du styrer selv oprydning på fjernlageret.
Afprøv gendannelse fra fjernlageret før du regner med det.

### Docker Compose med fjernkopi

Ved brug af projektets nye image kan du kombinere `compose.yaml` med
`compose.backup.yaml`. Sæt de fire miljøvariable ovenfor på værten.
Brug absolutte værtsstier til eksportmappen og rclone-filen. De skal allerede
findes og være tilgængelige for bruger 1000. Compose monterer rclone-filen
skrivebeskyttet. Kontrollér konfigurationen uden at vise værdierne.

```sh
docker compose -f compose.yaml -f compose.backup.yaml config --quiet
```

Brug samme to filer ved opdatering og opstart. Uden tillægsfilen er
fjernkopi slået fra i standardopsætningen. **Drift** viser ved næste
vellykkede planlagte job, om en fjernkopi blev læst tilbage og bekræftet.

## Lokal test

Byg med cargo build --locked. Kør derefter med et isoleret netværk og en
midlertidig installation. Tilføj --age når age og age-keygen er tilgængelige,
og --browser chromium hvis Playwright og browseren er installeret.
Med --rclone testes age og overførsel via midlertidige WebDAV- og S3-servere på loopback. Det kræver rclone med serve webdav og serve s3.

```sh
unshare -Urn sh -ec 'ip link set lo up; python3 tools/test-offline.py'
```

Testen starter sine egne processer, bruger en syntetisk video og kontrollerer
blandt andet, at en åben videoforbindelse leverer alle de rigtige bytes på
tværs af en genstart.

For at prøve en release med Playwright, age og rclone kan du bruge følgende
efter `cargo build --release --locked`. Node skal kunne finde Playwright.
Udskift chromium med firefox eller webkit for at teste de andre browsere.

```sh
unshare -Urn sh -ec 'ip link set lo up; python3 tools/test-offline.py --release --browser chromium --rclone'
unshare -Urn sh -ec 'ip link set lo up; node tools/test-cosmos.cjs chromium --release'
```
