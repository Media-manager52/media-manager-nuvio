// Run inside a loopback-only Linux network namespace after cargo build.
const assert = require("node:assert/strict");
const { spawn, execFileSync } = require("node:child_process");
const { randomBytes } = require("node:crypto");
const { mkdtempSync, rmSync, existsSync } = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const playwright = require("playwright");

async function check(engine) {
  assert.deepEqual(Object.keys(os.networkInterfaces()), ["lo"]);
  const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug/mm");
  assert(existsSync(bin));
  const folder = mkdtempSync(path.join(os.tmpdir(), "mm-setup-"));
  const env = {
    ...process.env, MM_CONFIG: path.join(folder, "config.toml"),
    MM_COSMOS_TOKEN: randomBytes(32).toString("hex"),
    MM_PUBLIC_URL: "https://tv.example.org", MM_ALTMOUNT_URL: "http://altmount:8080",
  };
  const server = spawn(bin, ["serve"], { env, stdio: "inherit" });
  let browser;
  try {
    browser = await playwright[engine].launch();
    execFileSync(bin, ["healthcheck"], { env });
    const page = await browser.newPage();
    page.setDefaultTimeout(5000);
    const origin = "http://127.0.0.1:7000";
    assert.equal((await page.request.get(origin)).status(), 404);
    await page.setExtraHTTPHeaders({ authorization: "Bearer " + env.MM_COSMOS_TOKEN });
    assert.equal((await page.goto(origin)).status(), 200);
    for (const width of [320, 390, 1280]) {
      await page.setViewportSize({ width, height: 800 });
      assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    }
    const input = { host: "news.example.org", username: "demo", password: "only-a-test", tmdb: "mock-key" };
    for (const [k,v] of Object.entries(input)) await page.fill("[name=" + k + "]", v);
    await page.locator("button").click();
    await page.getByText("Tilføj mindst én indexer.").waitFor();
    assert.equal(await page.inputValue("[name=tmdb]"), input.tmdb);
    assert(!(await page.content()).includes(input.tmdb));
    assert(!existsSync(env.MM_CONFIG));
    console.log(engine, "setup access, layout and retry passed");
  } finally {
    server.kill();
    rmSync(folder, { recursive: true, force: true });
    await browser?.close();
  }
}
check(process.argv[2] || "chromium").catch(error => { console.error(error); process.exitCode = 1; });
