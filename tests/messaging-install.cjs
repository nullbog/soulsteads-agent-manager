// Optional real-release local Messaging install QA. Run as an ordinary owner
// on qualified Linux with MESSAGING_ARCHIVE and MANAGER_BIN set.
const { spawn } = require("node:child_process");
const { once } = require("node:events");
const { createInterface } = require("node:readline");
const { randomBytes } = require("node:crypto");
const { mkdtempSync, writeFileSync, mkdirSync, copyFileSync, rmSync, readdirSync, readFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join, resolve, basename } = require("node:path");
const assert = require("node:assert/strict");

async function main() {
  assert(process.env.MESSAGING_ARCHIVE, "set MESSAGING_ARCHIVE to the reviewed published archive");
  const root = mkdtempSync(join(tmpdir(), "manager-messaging-install-"));
  const dest = join(root, "installed");
  const downloads = join(root, "downloads");
  const archive = join(downloads, basename(process.env.MESSAGING_ARCHIVE));
  const key = randomBytes(32).toString("hex");
  const write = (name, value) => writeFileSync(join(root, name), value, { mode: 0o600 });
  const policy = (allow = true) => `id='local'
[messaging_install_observation]
inspect=true
install=${allow}
archive='${archive}'
root='${dest}'
[[resource]]
id='marker'
kind='harness'
path='${join(root, "marker")}'
`;
  let manager, browser;
  try {
    mkdirSync(dest, { mode: 0o700 });
    mkdirSync(downloads, { mode: 0o700 });
    copyFileSync(process.env.MESSAGING_ARCHIVE, archive);
    write("marker", "fixture");
    write("key", key);
    write("local.toml", policy());
    write("fleet.toml", `[[machine]]
id='local'
local='${join(root, "local.toml")}'
[[machine]]
id='remote'
ssh='unavailable'
`);
    write("ssh_config", "Host unavailable\n  HostName 127.0.0.1\n  Port 1\n");
    manager = spawn(resolve(process.env.MANAGER_BIN || "target/debug/soulsteads-agent-manager"),
      ["serve", root, "--port", "0"], { stdio: ["ignore", "pipe", "inherit"] });
    const [url] = await Promise.race([
      once(createInterface({ input: manager.stdout }), "line"),
      once(manager, "exit").then(([code]) => { throw Error(`Manager exited: ${code}`); }),
    ]);
    const request = (path, token, body) => fetch(url + "/api/" + path, {
      method: body === undefined ? "GET" : "POST",
      headers: { Origin: url, "Content-Type": "application/json", ...(token ? { Authorization: "Bearer " + token } : {}) },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const owner = async () => {
      const response = await request("owner/legacy-login", key, {});
      assert.equal(response.status, 200);
      return (await response.json()).session;
    };
    const first = await owner(), second = await owner();
    const base = "messaging-install/local";
    const review = async () => {
      const response = await request(base + "/preview", first, {});
      assert.equal(response.status, 200);
      return response.json();
    };
    const confirm = (token, ticket) => request(base + "/confirm", token, { ticket, release: "v0.7.0" });

    assert.equal((await request(base + "/preview", undefined, {})).status, 401);
    assert.equal((await request(base + "/preview", key, {})).status, 401);
    assert.equal((await request("messaging-install/remote/preview", first, {})).status, 403);
    assert.equal((await request(base + "/preview", first, { path: "/tmp" })).status, 422);
    write("local.toml", policy(false));
    assert.equal((await request(base + "/preview", first, {})).status, 409);
    write("local.toml", policy());
    let approved = await review();
    assert.equal((await confirm(second, approved.ticket)).status, 409);
    assert.equal((await request(base + "/cancel", first, { ticket: approved.ticket })).status, 200);
    assert.equal((await confirm(first, approved.ticket)).status, 409);
    approved = await review();
    write("local.toml", policy() + "# changed after review\n");
    let reply = await confirm(first, approved.ticket);
    assert.equal(reply.status, 200);
    assert.equal((await reply.json()).outcome, "unconfirmed");
    assert.equal((await confirm(first, approved.ticket)).status, 409);
    assert.deepEqual(readdirSync(dest), []);
    write("local.toml", policy());

    if (process.env.MESSAGING_API_ONLY === "1") {
      approved = await review();
      reply = await confirm(first, approved.ticket);
      assert.equal(reply.status, 200);
      assert.equal((await reply.json()).outcome, "installed");
      assert.equal((await confirm(first, approved.ticket)).status, 409);
      const status = await request(base, first);
      assert.equal(status.status, 200);
      assert.equal((await status.json()).outcome, "receipt_matches");
      assert.equal((await request(base + "/preview", first, {})).status, 409);
      const installed = join(dest, "soulsteads-agent-messaging-v0.7.0");
      const receipt = JSON.parse(readFileSync(join(installed, "install-receipt.json"), "utf8"));
      assert.equal(receipt.installed, true);
      assert.equal(receipt.service_started, false);
      assert.deepEqual(readdirSync(installed).sort(), ["install-receipt.json", "soulsteads-messaging"]);
      console.log("Real Messaging archive installed through authenticated local Manager API; receipt, no-replay, and no-overwrite checks passed.");
      return;
    }
    const { chromium } = require("playwright");
    browser = await chromium.launch({ executablePath: process.env.CHROMIUM_BIN || undefined });
    const page = await browser.newPage({ viewport: { width: 390, height: 850 } });
    const external = [], errors = [];
    page.on("pageerror", err => errors.push(err.message));
    page.on("request", request => {
      if (!request.url().startsWith(url)) external.push(request.url());
    });
    await page.goto(url + "/?view=software");
    await page.getByLabel("Access key").fill(key);
    await page.getByRole("button", { name: "Sign in", exact: true }).click();
    const filters = page.getByRole("button", { name: /^Filters(?: \(\d+\))?$/ });
    await filters.waitFor({ state: "visible" });
    if (await filters.getAttribute("aria-expanded") === "false") await filters.click();
    assert.equal(await filters.getAttribute("aria-expanded"), "true");
    await page.locator('#machine option[value="local"]').waitFor({ state: "attached" });
    await page.getByLabel("Machine", { exact: true }).selectOption("local");
    await page.getByRole("button", { name: "Check local Messaging install" }).click();
    await page.getByRole("button", { name: "Review Messaging installation" }).click();
    const confirmButton = page.getByRole("button", { name: "Confirm Messaging installation" });
    await confirmButton.waitFor();
    assert.deepEqual(readdirSync(dest), []);
    await confirmButton.click();
    await page.getByText("Messaging binary and receipt verified.", { exact: false }).waitFor({ timeout: 60000 });
    const installed = join(dest, "soulsteads-agent-messaging-v0.7.0");
    const receipt = JSON.parse(readFileSync(join(installed, "install-receipt.json"), "utf8"));
    assert.equal(receipt.installed, true);
    assert.equal(receipt.service_started, false);
    assert.deepEqual(readdirSync(installed).sort(), ["install-receipt.json", "soulsteads-messaging"]);
    await page.getByRole("button", { name: "Check local Messaging install" }).click();
    await page.getByText("Installed binary matches its recorded receipt.", { exact: false }).waitFor();
    assert.equal((await request(base + "/preview", first, {})).status, 409);
    assert.deepEqual(external, []);
    assert.deepEqual(errors, []);
  } finally {
    await browser?.close();
    if (manager?.exitCode === null && manager.pid) {
      const done = once(manager, "exit");
      manager.kill();
      await done;
    }
    rmSync(root, { recursive: true, force: true });
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });
