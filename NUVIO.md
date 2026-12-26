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
  for at bruge de oprindelige billeder. Importér samlingerne igen i Nuvio.
* **Drift → Daglig tidsplan** styrer backup, katalog og klargøring hver for sig.
  Tidspunkterne er danske. Et job kan starte kort efter, at man gemmer et
  passeret tidspunkt. Hvis jobbet er i gang, vil Slå fra kun påvirke fremtidige
  kørsler. Klargøring kan bruge opslag og hente udgivelser.
* **Drift** viser faste katalogrækker og starttider frem til første byte.
  Ventetiden på selve tv'et kan være længere. Tallene dækker op til 1.000
  målinger over syv dage. Oplysninger fra indexere sammenholdes med målte
  lydspor fra samme upload og afsnit. Ved mindst fem forskellige udgivelser
  kan træfsikkerheden afgøre et ellers lige valg om natten. Ukendt lyd tæller
  ikke som en afvisning. Listen over klargjorte filer, kvoter og afspillerens
  krav gælder fortsat.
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
PATH. Standardimaget indeholder det ikke. Brug en kompatibel age-binær i
containeren eller installer værktøjet i et afledt image.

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
```

Følg derefter afsnittet Gendan i README med den dekrypterede fil. Brug kun
Rust-formatet til denne gendannelse. Gamle Go-backupper har et andet format.

## Lokal test

Byg med cargo build --locked. Kør derefter med et isoleret netværk og en
midlertidig installation. Tilføj --age når age og age-keygen er tilgængelige,
og --browser chromium hvis Playwright og browseren er installeret.

```sh
unshare -Urn sh -ec 'ip link set lo up; python3 tools/test-offline.py'
```

Testen starter sine egne processer, bruger en syntetisk video og kontrollerer
blandt andet, at en åben videoforbindelse leverer alle de rigtige bytes på
tværs af en genstart.
