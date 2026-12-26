// Run through test-offline.py, inside its loopback-only network.
const assert = require("node:assert/strict");
const os = require("node:os");
const playwright = require("playwright");

const origin = "http://127.0.0.1:7000";
const paths = [
  "/admin", "/admin/drift", "/admin/forside/voksne", "/admin/forside/boern", "/admin/forbindelser", "/admin/historik",
  "/admin/personer", "/admin/personer/main", "/main-test-only/min-side",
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
    const indexer = page.locator("#indexer form").last();
    assert.equal(await indexer.locator("[name=pid]").isVisible(), false);
    await indexer.locator("[name=choice]").selectOption("OldBoys");
    assert.equal(await indexer.locator("[name=pid]").isVisible(), true);
    await page.fill("#tmdb [name=key]", "browser-test-key");
    await page.locator("#tmdb button").first().click();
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
