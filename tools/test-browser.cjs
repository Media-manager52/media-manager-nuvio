// Run through test-offline.py, inside its loopback-only network.
const assert = require("node:assert/strict");
const os = require("node:os");
const playwright = require("playwright");

const origin = "http://127.0.0.1:7000";
const paths = [
  "/admin/driftslog", "/admin/indexere", "/admin/indexere?dage=7", "/admin/klargoering/voksne", "/admin/klargoering/familie",
  "/admin/bibliotek", "/admin/bibliotek?vis=kalender", "/admin/bibliotek?vis=mangler",
  "/admin", "/admin/drift", "/admin/forside/voksne", "/admin/forside/boern", "/admin/forbindelser", "/admin/historik",
  "/admin/katalog/voksne", "/admin/katalog/familie", "/admin/personer", "/admin/personer/main", "/main-test-only/min-side",
  "/teen-test-only/uden-unge/min-side", "/kids-test-only/min-side",
];

async function check(engine) {
  assert.deepEqual(Object.keys(os.networkInterfaces()), ["lo"]);
  const browser = await playwright[engine].launch({ timeout: 15000 });
  try {
    const page = await browser.newPage();
    const errors = [];
    page.setDefaultTimeout(5000);
    page.on("pageerror", error => errors.push(error.message));
    await page.route("**/*", route => new URL(route.request().url()).origin === origin
      ? route.continue() : route.abort());

    await page.goto(origin + "/admin");
    assert.equal(page.url(), origin + "/admin/login");
    const password = page.getByLabel("Adgangskode");
    await password.fill("offline-test-only-no-real-password");
    await password.press("Enter");
    await page.waitForURL(origin + "/admin");

    for (const width of [320, 390, 1280]) {
      await page.setViewportSize({ width, height: 800 });
      for (const path of paths) {
        const response = await page.goto(origin + path);
        assert.equal(response.status(), 200, path);
        assert.equal(page.url(), origin + path);
        if (path.startsWith("/admin/indexere")) {
          const indexer = page.locator("section").filter({ hasText: "fixture · Slået fra" });
          assert.equal(await indexer.count(), 1);
          const text = await indexer.innerText();
          assert(text.includes("Aktivitet uden bekræftet udbytte"));
          assert(text.includes("0 af 1 afspilninger nåede 90 %"));
          assert(!text.includes("Tidligere afspilning"));
        }
        if (path.includes("min-side") || path.endsWith("personer/main")) {
          await page.getByText("Vis personlig QR-kode", { exact: true }).click();
          await page.locator("svg[aria-label*=QR] path").waitFor();
        }
        const overflow = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
        assert.ok(overflow <= 1, path + " overflows at " + width);
        if (path.includes("uden-unge")) {
          assert.ok((await page.content()).includes("uden-unge/manifest.json"));
        }
      }
    }

    const click = name => page.getByRole("button", { name, exact: true }).click();
    await click("Gem");
    await page.getByText("Gemt.").first().waitFor();
    await page.goto(origin + "/main-test-only/min-side");
    await page.getByText("Meld et problem", { exact: true }).first().click();
    await page.locator('textarea[name="message"]').first().fill("Offline test");
    await click("Send");
    await page.getByText("Dine fejlmeldinger", { exact: true }).waitFor();
    await page.goto(origin + "/admin/historik");
    await page.getByText("Åben · Svar på Min side", { exact: true }).click();
    await page.getByLabel("Svar til personen").fill("Prøv igen <test>");
    await click("Markér løst");
    await page.waitForURL(/ok=svar/);
    await page.goto(origin + "/main-test-only/min-side");
    await page.locator("summary").filter({hasText: "Løst ·"}).first().click();
    await page.getByText("Prøv igen <test>", { exact: true }).waitFor();
    const journal = await page.request.get(origin + "/admin/driftslog.txt?status=error");
    assert.ok(journal.ok());
    assert.match(journal.headers()["content-disposition"], /attachment; filename=driftslog.txt/);
    assert.ok(!(await journal.text()).includes("test-only"));
    await page.goto(origin + "/admin/bibliotek");
    await page.getByLabel("Titel eller id").fill("tt1234567");
    await click("Søg lokalt");
    await page.waitForURL(/q=tt1234567/);
    await page.getByRole("heading", { name: "Test Film", exact: true }).waitFor();
    assert.ok(!(await page.content()).includes("/mount/test.mkv"));
    await page.goto(origin + "/admin/drift");
    await page.getByText("Redigér forsiden i Nuvio").click();
    const first = page.locator("ol li strong").first();
    const name = await first.textContent();
    await page.getByRole("button", { name: "Ned", exact: true }).first().click();
    await page.waitForURL(/ok=gemt/);
    assert.notEqual(await first.textContent(), name);
    const tile = page.locator("#billeder details").first();
    await tile.locator("summary").click();
    const hero = "https://pictures.test/film.jpg";
    await tile.locator('input[name="hero"]').fill(hero);
    await tile.getByText("Gem billeder").click();
    await page.waitForURL(/ok=gemt#billeder/);
    const collection = async who => {
      const result = await page.request.get(origin + "/" + who + "-test-only/collections.json");
      assert.equal(result.status(), 200);
      return result.json();
    };
    assert.equal((await collection("main"))[0].folders[0].heroBackdropUrl, hero);
    assert.ok(!JSON.stringify(await collection("kids")).includes(hero));
    await tile.locator("summary").click();
    const logo = tile.locator('form[enctype]').filter({ hasText: "Upload logo" });
    // A file at the exact limit still needs room for multipart headers.
    const picture = Buffer.alloc(2 * 1024 * 1024);
    require("node:fs").readFileSync(require("node:path").join(__dirname, "../assets/logo.png")).copy(picture);
    await logo.locator("input[type=file]").setInputFiles({ name: "logo.png", mimeType: "image/png", buffer: picture });
    await Promise.all([page.waitForNavigation(), logo.getByRole("button", { name: "Upload logo", exact: true }).click()]);
    const link = (await collection("main"))[0].folders[0].titleLogoUrl;
    assert.ok(link.startsWith(origin + "/main-test-only/tile/"));
    assert.equal((await page.request.get(link)).headers()["content-type"], "image/png");
    assert.equal((await page.request.get(link.replace("main-test-only", "kids-test-only"))).status(), 404);
    await tile.locator("summary").click();
    await Promise.all([page.waitForNavigation(), tile.getByText("Fjern uploadet logo").click()]);
    assert.equal((await page.request.get(link)).status(), 404);
    // Leave a real image behind for the backup / restore round trip.
    await tile.locator("summary").click();
    await logo.locator("input[type=file]").setInputFiles(require("node:path").join(__dirname, "../assets/logo.png"));
    await Promise.all([page.waitForNavigation(), logo.getByRole("button", { name: "Upload logo", exact: true }).click()]);
    assert.equal((await page.request.get(link)).status(), 200);
    await page.goto(origin + "/admin/drift");
    await page.getByText("Katalogstudie", { exact: true }).click();
    await page.getByText(/Test Film .*tt1234567/).waitFor();
    await page.getByLabel("Rækkens navn").fill("Favoritter");
    await page.getByLabel("Fra år").fill("2010");
    await page.getByLabel("Mindste bedømmelse").fill("6.5");
    await click("Gem række");
    await page.waitForURL(/ok=gemt&row=test/);
    assert.equal(await page.getByLabel("Rækkens navn").inputValue(), "Favoritter");
    await page.getByText("Fortryd seneste", { exact: false }).click();
    await click("Gendan forrige katalog");
    await page.waitForURL(origin + "/admin/katalog/voksne?ok=gemt");
    assert.equal(await page.getByLabel("Rækkens navn").inputValue(), "Film");
    await page.getByLabel("Navn på udvalg").fill("Egen liste");
    await click("Opret udvalg");
    await page.waitForURL(/row=local-/);
    const localId = new URL(page.url()).searchParams.get("row");
    const localTitles = async () => (await (await page.request.get(origin + "/main-test-only/catalog/movie/" + localId + ".json")).json()).metas;
    assert.equal((await localTitles())[0].id, "tt1234567");
    await click("Tilføj titel");
    assert.equal(await page.getByRole("textbox", { name: "Valgte id’er" }).inputValue(), "tt1234567");
    await click("Fjern titel");
    assert.equal(await page.getByRole("textbox", { name: "Valgte id’er" }).inputValue(), "");
    await page.getByLabel("Originalsprog").fill("da");
    await Promise.all([page.waitForNavigation(), click("Gem række")]);
    assert.deepEqual(await localTitles(), []);
    await page.getByText("Fjern udvalg", { exact: true }).click();
    await click("Ja, fjern udvalg");
    await page.waitForURL(/ok=gemt&row=$/);
    assert.equal(await page.getByLabel("Rækkens navn").inputValue(), "Film");
    await page.goto(origin + "/admin/drift");
    await page.getByText("Natlig klargøring", { exact: true }).click();
    await page.locator("select[name=mode]").selectOption("selected");
    await page.getByLabel("Titler pr. række").fill("3");
    await page.getByText("Vælg faste rækker (1)", { exact: true }).click();
    await page.getByRole("checkbox").check();
    await click("Gem klargøring");
    await page.waitForURL(/klargoering.*ok=gemt/);
    assert.equal(await page.getByLabel("Titler pr. række").inputValue(), "3");
    assert.equal(await page.locator("input[type=checkbox]").isChecked(), true);
    await page.goto(origin + "/admin/klargoering/familie");
    assert.equal(await page.getByLabel("Titler pr. række").inputValue(), "20");
    await page.goto(origin + "/admin/drift");
    const backup = page.locator('form[action="/admin/tidsplan/backup"]');
    await backup.locator("input").fill("03:30");
    await backup.getByText("Gem", { exact: true }).click();
    await page.waitForURL(/ok=gemt/);
    assert.equal(await backup.locator("input").inputValue(), "03:30");
    await backup.getByText("Slå fra", { exact: true }).click();
    await backup.getByText("Slået fra", { exact: true }).waitFor();
    assert.equal(await backup.locator("input").inputValue(), "");
    await page.goto(origin + "/admin/personer");
    await page.fill("input[name=name]", "Test " + engine);
    await click("Tilføj person");
    await page.waitForURL(/ok=oprettet/);
    // Only loopback answers here, so the test of a key has to fail.
    await page.goto(origin + "/admin/forbindelser");
    await page.locator("#indexer").getByText("Tilføj indexer", { exact: true }).click();
    const indexer = page.locator("#indexer form").last();
    assert.equal(await indexer.locator("[name=pid]").isVisible(), false);
    await indexer.locator("[name=choice]").selectOption("OldBoys");
    assert.equal(await indexer.locator("[name=pid]").isVisible(), true);
    await page.fill("#tmdb [name=key]", "browser-test-key");
    // Allow the 20s provider timeout plus navigation when DNS is unreachable on musl.
    await page.locator("#tmdb button").first().click({ timeout: 25000 });
    await page.locator("#tmdb [role=alert]").getByText("Der er ikke ændret noget.").waitFor();
    assert.ok(!(await page.content()).includes("browser-test-key"));
    await page.goto(origin + "/admin");
    await click("Log ud");
    await page.waitForURL(origin + "/admin/login");
    await page.goto(origin + "/admin/personer");
    assert.equal(page.url(), origin + "/admin/login");
    assert.deepEqual(errors, []);
    console.log(engine, "passed");
  } finally {
    await browser.close();
  }
}

check(process.argv[2]).catch(error => {
  console.error(error);
  process.exitCode = 1;
});
