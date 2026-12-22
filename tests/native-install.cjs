// Optional actual-release native adapter QA. Ordinary Linux user only.
// Supply WORKBOARD_ARCHIVE, ROUTER_ARCHIVE, HARNESS_ARCHIVE (and optionally
// GATEWAY_ARCHIVE, FORGE_ARCHIVE, COMPUTER_ARCHIVE, ACP_ARCHIVE), plus MANAGER_BIN.
// No credentials, services or runtime configuration are provisioned.
const { spawn, spawnSync } = require("node:child_process");
const { once } = require("node:events");
const { createInterface } = require("node:readline");
const { randomBytes } = require("node:crypto");
const { mkdtempSync, writeFileSync, mkdirSync, copyFileSync, rmSync, readdirSync, readFileSync } = require("node:fs");
const { tmpdir } = require("node:os");
const { join, resolve, basename } = require("node:path");
const assert = require("node:assert/strict");

const candidates = [
  ["workboard", "Workboard", "v0.5.0", "soulsteads-agent-workboard-v0.5.0", "soulsteads-workboard"],
  ["router", "Model Router", "v0.4.0", "soulsteads-model-router-v0.4.0", "soulsteads-router"],
  ["harness", "Harness", "v0.2.0", "soulsteads-agent-harness-v0.2.0", "soulsteads-harness"],
  ["gateway", "Gateway", "v0.2.0", "soulsteads-agent-gateway-v0.2.0", "soulsteads-agent-gateway"],
  ["forge", "Forge", "v0.4.0", "soulsteads-agent-forge-v0.4.0", "soulsteads-forge"],
  ["computer", "Agent Computer", "v0.2.0", "soulsteads-agent-computer-v0.2.0", "agent-computer"],
  ["acp", "ACP", "v0.2.0", "soulsteads-acp-v0.2.0", "soulsteads-acp"],
];

async function main() {
  const products = candidates.filter(([kind]) => process.env[kind.toUpperCase() + "_ARCHIVE"]);
  assert(products.length >= 3 && candidates.slice(0, 3).every(product => products.includes(product)),
    "supply actual reviewed Workboard, Router and Harness release archives");
  const root = mkdtempSync(join(tmpdir(), "manager-native-install-"));
  const dest = join(root, "installed");
  const downloads = join(root, "downloads");
  const key = randomBytes(32).toString("hex");
  const write = (name, value) => writeFileSync(join(root, name), value, { mode: 0o600 });
  let manager, browser;
  try {
    mkdirSync(dest, { mode: 0o700 });
    mkdirSync(downloads, { mode: 0o700 });
    const policy = ["id='local'"];
    for (const [kind] of products) {
      const source = process.env[kind.toUpperCase() + "_ARCHIVE"];
      const archive = join(downloads, basename(source));
      copyFileSync(source, archive);
      policy.push(`[native_install.${kind}]\ninspect=true\ninstall=true\narchive='${archive}'\nroot='${dest}'`);
    }
    policy.push(`[[resource]]\nid='marker'\nkind='harness'\npath='${join(root, "marker")}'`);
    write("marker", "fixture");
    write("key", key);
    write("local.toml", policy.join("\n"));
    write("fleet.toml", `[[machine]]\nid='local'\nlocal='${join(root, "local.toml")}'`);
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
    const login = await request("owner/legacy-login", key, {});
    assert.equal(login.status, 200);
    const token = (await login.json()).session;
    const base = kind => "native-install/local/" + kind;
    const review = async kind => {
      const reply = await request(base(kind) + "/preview", token, {});
      assert.equal(reply.status, 200, kind);
      return reply.json();
    };
    const confirmation = (kind, ticket, release) =>
      request(base(kind) + "/confirm", token, { ticket, release });
    assert.equal((await request(base("workboard") + "/preview", key, {})).status, 401);
    assert.equal((await request(base("workboard") + "/preview", token, { command: "invalid" })).status, 422);
    assert.equal((await request(base("not-a-product"), token)).ok, false);
    const wrong = await review("workboard");
    // A Workboard ticket cannot confirm Router, even on the same owner/host.
    assert.equal((await confirmation("router", wrong.ticket, "v0.4.0")).status, 409);
    assert.equal((await request(base("workboard") + "/cancel", token, { ticket: wrong.ticket })).status, 200);
    assert.deepEqual(readdirSync(dest), []);

    for (const [kind, label, version, directory, binary] of products) {
      const status = await request(base(kind), token);
      assert.equal(status.status, 200);
      const observed = await status.json();
      assert.equal(observed.outcome, "archive_verified", kind);
      assert.equal(observed.install_granted, true);
      assert.equal(observed.release, version);
      if (kind === "workboard" && process.env.NATIVE_BROWSER === "1") {
        const { chromium } = require("playwright");
        browser = await chromium.launch({ executablePath: process.env.CHROMIUM_BIN || undefined });
        const page = await browser.newPage({ viewport: { width: 390, height: 850 } });
        await page.goto(url + "/?view=software");
        await page.getByLabel("Access key").fill(key);
        await page.getByRole("button", { name: "Sign in", exact: true }).click();
        const filters = page.getByRole("button", { name: /^Filters(?: \(\d+\))?$/ });
        await filters.waitFor({ state: "visible" });
        if (await filters.getAttribute("aria-expanded") === "false") await filters.click();
        assert.equal(await filters.getAttribute("aria-expanded"), "true");
        await page.locator('#machine option[value="local"]').waitFor({ state: "attached" });
        await page.getByLabel("Machine", { exact: true }).selectOption("local");
        await page.getByRole("button", { name: `Check local ${label} install` }).click();
        await page.getByRole("button", { name: `Review ${label} installation` }).click();
        const confirm = page.getByRole("button", { name: `Confirm ${label} installation` });
        await confirm.waitFor();
        assert.deepEqual(readdirSync(dest), []);
        await confirm.click();
        await page.getByText("Workboard binary and receipt verified.", { exact: false }).waitFor({ timeout: 60000 });
      } else {
        const approved = await review(kind);
        assert.equal(approved.release, version);
        assert.equal(approved.archive_sha256, observed.archive_sha256);
        const reply = await confirmation(kind, approved.ticket, version);
        assert.equal(reply.status, 200, kind);
        assert.equal((await reply.json()).outcome, "installed", kind);
        assert.equal((await confirmation(kind, approved.ticket, version)).status, 409);
      }
      const installed = join(dest, directory);
      const receipt = JSON.parse(readFileSync(join(installed, "install-receipt.json"), "utf8"));
      assert.equal(receipt.release, version);
      assert.equal(receipt.archive_sha256, observed.archive_sha256);
      assert.equal(receipt.installed, true);
      assert.equal(receipt.service_started, false);
      assert.deepEqual(readdirSync(installed).sort(), ["install-receipt.json", binary].sort());
      const verify = await request(base(kind), token);
      assert.equal((await verify.json()).outcome, "receipt_matches", kind);
      assert.equal((await request(base(kind) + "/preview", token, {})).status, 409);
      // A disposable owner-run version check is separate from the installer.
      const command = spawnSync(join(installed, binary), ["--version"], { encoding: "utf8", timeout: 10000 });
      assert.equal(command.status, 0, kind + ": " + command.stderr);
      assert(command.stdout.includes(version.slice(1)), kind + ": " + command.stdout);
      console.log(kind + ": pinned archive, owner confirmation, receipt and binary version verified");
    }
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
