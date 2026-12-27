// A new Cosmos install, from its first start to a connected Usenet server.
// Run inside a loopback-only Linux network namespace after cargo build.
const assert = require("node:assert/strict");
const { spawn, execFileSync } = require("node:child_process");
const { randomBytes } = require("node:crypto");
const { mkdtempSync, readFileSync, rmSync, existsSync, statSync } = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const playwright = require("playwright");

/// Just enough AltMount for the Usenet form.
function altmount() {
  const state = { providers: [], stremio: { enabled: false }, api_key: "altmount-test-key" };
  const server = http.createServer(async (request, response) => {
    let text = "";
    for await (const part of request) text += part;
    const body = text ? JSON.parse(text) : {};
    let data = {};
    if (request.url === "/api/config") data = state;
    else if (request.url === "/api/config/stremio") state.stremio = body.stremio;
    else if (request.url === "/api/providers/test") {
      data = body.password === "only-a-test" ? { success: true } : { success: false, error_message: "481 auth" };
    } else if (request.url === "/api/providers") {
      state.providers.push({ ...body, password: undefined, id: "one" });
    } else response.statusCode = 404;
    response.end(JSON.stringify({ success: true, data }));
  });
  return new Promise(ready => server.listen(0, "127.0.0.1", () => ready({ server, state })));
}

async function check(engine) {
  assert.deepEqual(Object.keys(os.networkInterfaces()), ["lo"]);
  const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", process.argv.includes("--release") ? "release/mm" : "debug/mm");
  assert(existsSync(bin));
  const folder = mkdtempSync(path.join(os.tmpdir(), "mm-setup-"));
  const alt = await altmount();
  const env = {
    ...process.env, MM_CONFIG: path.join(folder, "config.toml"),
    MM_COSMOS_TOKEN: randomBytes(32).toString("hex"),
    MM_PUBLIC_URL: "https://tv.example.org", MM_ALTMOUNT_URL: "http://127.0.0.1:" + alt.server.address().port,
  };
  const start = async () => {
    const server = spawn(bin, ["serve"], { env, stdio: "inherit" });
    for (let i = 0; ; i++) {
      try { execFileSync(bin, ["healthcheck"], { env, stdio: "ignore" }); return server; } catch (error) {
        if (i === 50 || server.exitCode !== null) { server.kill(); throw error; }
        await new Promise(done => setTimeout(done, 100));
      }
    }
  };
  const stop = async server => {
    const ended = new Promise(done => server.once("exit", done));
    server.kill();
    assert.equal(await ended, 0);
  };
  let server = await start();
  let browser;
  try {
    // Made by the program itself, for its own user only.
    const config = () => readFileSync(env.MM_CONFIG, "utf8");
    assert.equal(statSync(env.MM_CONFIG).mode & 0o777, 0o600);
    assert(config().includes(env.MM_PUBLIC_URL) && !config().includes(env.MM_COSMOS_TOKEN));

    browser = await playwright[engine].launch();
    const page = await browser.newPage();
    page.setDefaultTimeout(5000);
    const origin = "http://127.0.0.1:7000", connections = origin + "/admin/forbindelser";
    // The address for the TVs shares the port, without Cosmos' credential.
    for (const wrong of [{}, { authorization: "Bearer " + "x".repeat(64) }]) {
      for (const place of [origin, connections]) assert.equal((await page.request.get(place, { headers: wrong })).status(), 404);
      assert.equal((await page.request.post(connections + "/tmdb", { headers: wrong, form: { key: "x" } })).status(), 404);
    }
    await page.setExtraHTTPHeaders({ authorization: "Bearer " + env.MM_COSMOS_TOKEN });
    assert.equal((await page.goto(origin)).status(), 200);
    await page.getByRole("heading", { name: "Kom i gang" }).waitFor();
    await page.goto(connections);
    for (const width of [320, 390, 1280]) {
      await page.setViewportSize({ width, height: 800 });
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    }

    const usenet = async password => {
      for (const [name, value] of Object.entries({ host: "news.example.org", username: "demo", password })) {
        await page.fill(`#usenet [name=${name}]`, value);
      }
      await page.locator("#usenet button", { hasText: "Gem og test" }).click();
    };
    await usenet("wrong-password");
    await page.locator("#usenet [role=alert]").getByText("Serveren afviste brugernavnet eller adgangskoden.").waitFor();
    assert.equal(await page.inputValue("#usenet [name=host]"), "news.example.org");
    assert(!(await page.content()).includes("wrong-password"));
    assert.equal(alt.state.providers.length, 0);
    await usenet("only-a-test");
    await page.locator("#usenet .tag", { hasText: "Klar" }).waitFor();
    assert(alt.state.providers[0].tls && alt.state.stremio.enabled);
    assert(config().includes(alt.state.api_key) && !config().includes("only-a-test"));
    // Only loopback answers here, so the key cannot be tested or saved.
    await page.fill("#tmdb [name=key]", "mock-key");
    // Allow the 20s provider timeout plus navigation when DNS is unreachable on musl.
    await page.locator("#tmdb button", { hasText: "Gem og test" }).click({ timeout: 25000 });
    await page.locator("#tmdb [role=alert]").getByText("Der er ikke ændret noget.").waitFor();
    assert(!config().includes("mock-key") && !(await page.content()).includes("mock-key"));

    const saved = config();
    await stop(server);
    server = await start();
    assert.equal(config(), saved);
    await page.goto(connections);
    await page.locator("#usenet .tag", { hasText: "Klar" }).waitFor();
    await page.goto(origin + "/admin/personer");
    await page.getByText("Hjem").first().waitFor();
    console.log(engine, "first start, access, layout, connections and restart passed");
  } finally {
    server.kill();
    alt.server.close();
    rmSync(folder, { recursive: true, force: true });
    await browser?.close();
  }
}
check(process.argv.slice(2).find(arg => arg !== "--release") || "chromium").catch(error => { console.error(error); process.exitCode = 1; });
