// Opt-in, observation only: use two known running systemd user units. Never submit actions.
const { chromium } = require("playwright");
const { spawn, execFileSync } = require("node:child_process");
const { once } = require("node:events");
const { randomBytes } = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const assert = require("node:assert/strict");
const units = [process.env.HERMES_UNIT, process.env.SOULSTEADS_UNIT];
for (const unit of units)
  assert.match(unit, /^[a-zA-Z0-9][a-zA-Z0-9._@-]*\.service$/);
const root = fs.mkdtempSync(path.join(os.tmpdir(), "services-"));
const write = (f, s) =>
  fs.writeFileSync(path.join(root, f), s, { mode: 0o600 });
const key = randomBytes(32).toString("hex");
function managerUrl(manager) {
  return new Promise((resolve, reject) => {
    let line = "";
    const timeout = setTimeout(
      () => onError(new Error("Timed out waiting for manager URL")),
      5000,
    );
    function cleanup() {
      clearTimeout(timeout);
      manager.off("error", onError);
      manager.off("exit", onExit);
      manager.stdout.off("data", onData);
      manager.stdout.off("error", onError);
    }
    function onError(error) {
      cleanup();
      reject(error);
    }
    function onExit(code, signal) {
      onError(
        new Error(`Manager exited before printing its URL (${signal ?? code})`),
      );
    }
    function onData(chunk) {
      const newline = chunk.indexOf(10);
      line += (newline < 0 ? chunk : chunk.subarray(0, newline)).toString();
      if (line.length > 4096)
        return onError(new Error("Manager URL line is too long"));
      if (newline < 0) return;
      const url = line.trim();
      if (!url) return onError(new Error("Manager printed an empty URL line"));
      cleanup();
      resolve(url);
    }
    manager.once("error", onError);
    manager.once("exit", onExit);
    manager.stdout.once("error", onError);
    manager.stdout.on("data", onData);
  });
}
async function test() {
  const probe = require("node:net")
    .createServer((s) => s.end())
    .listen(0, "127.0.0.1");
  await once(probe, "listening");
  probe.unref();
  write("key", key);
  write("config.yaml", "# test profile marker");
  const genericGatewayUnit = `manager-test-${randomBytes(8).toString("hex")}.service`;
  write(
    "west.toml",
    `id='west'
[[resource]]
id='north'
kind='hermes'
path='${root}'
agents=['north']
[[resource]]
id='local-probe'
kind='hermes'
port=${probe.address().port}
[[resource]]
id='designer'
kind='hermes'
path='${root}'
agents=['gateway']
[[resource]]
id='gateway'
kind='hermes'
unit='manager-test-${randomBytes(8).toString("hex")}.service'
[[resource]]
id='solo'
kind='hermes'
path='${root}'
unit='manager-test-${randomBytes(8).toString("hex")}.service'
[[resource]]
id='gateway-only'
kind='hermes'
path='${root}'
agents=['gateway-only']
[[resource]]
id='generic-gateway'
kind='gateway'
unit='${genericGatewayUnit}'
agents=['gateway-only']
`,
  );
  write(
    "fleet.toml",
    `[[machine]]\nid='lab'\nlocal='${root}/node.toml'\n[[machine]]\nid='offline'\nlocal='${root}/missing.toml'\n[[machine]]\nid='west'\nlocal='${root}/west.toml'\n`,
  );
  write(
    "node.toml",
    `id='lab'
[[resource]]
id='shared'
kind='hermes'
unit='${units[0]}'
agents=['north','south']
[[resource]]
id='north'
kind='hermes'
path='${root}'
agents=['north']
[[resource]]
id='south'
kind='hermes'
path='${root}'
[[resource]]
id='board'
kind='workboard'
unit='${units[1]}'
[[resource]]
id='absent'
kind='router'
unit='manager-test-${randomBytes(8).toString("hex")}.service'
`,
  );
  const manager = spawn(
    process.env.MANAGER_BIN,
    ["serve", root, "--port", "0"],
    { stdio: ["ignore", "pipe", "inherit"] },
  );
  let browser;
  try {
    const url = await managerUrl(manager);
    async function inventory() {
      const res = await fetch(url + "/api/fleet", {
        headers: { Authorization: `Bearer ${key}` },
      });
      assert.equal(res.status, 200);
      const fleet = await res.json();
      assert.equal(fleet.find((m) => m.id === "offline").online, false);
      const rows = fleet
        .find((m) => m.id === "lab")
        .resources.filter((r) => r.unit);
      assert.equal(rows.length, 3);
      assert.equal(rows[2].service, null);
      for (const [i, unit] of units.entries()) {
        const s = rows[i].service;
        assert.equal(rows[i].unit, unit);
        assert.deepEqual(rows[i].actions, []);
        assert.equal(s.state, "active");
        assert.equal(s.sub, "running");
        assert.ok(
          Number.isSafeInteger(s.uptime_seconds),
          "missing unit uptime",
        );
        const fields = execFileSync(
          "/usr/bin/systemctl",
          [
            "--user",
            "show",
            "-p",
            "MainPID,ActiveEnterTimestampMonotonic,UnitFileState,NRestarts",
            "--",
            unit,
          ],
          { encoding: "utf8" },
        );
        const expected = Object.fromEntries(
          fields
            .trim()
            .split("\n")
            .map((line) => line.split("=")),
        );
        assert.equal(s.pid, Number(expected.MainPID));
        assert.equal(s.restarts, Number(expected.NRestarts));
        assert.equal(s.unit_file_state, expected.UnitFileState);
        const age =
          Number(process.hrtime.bigint() / 1000n) -
          Number(expected.ActiveEnterTimestampMonotonic);
        assert(Math.abs(s.uptime_seconds - age / 1e6) < 3);
      }
      return rows;
    }
    const first = await inventory();
    await new Promise((r) => setTimeout(r, 1100));
    const second = await inventory();
    for (let i = 0; i < 2; i++) {
      assert(
        first[i].service.uptime_seconds < second[i].service.uptime_seconds,
      );
      assert.equal(
        first[i].revision,
        second[i].revision,
        "uptime changed action revision",
      );
    }
    console.log(
      "PASS: both user services agree with systemd; rising uptime, stable revisions",
    );
    browser = await chromium.launch({
      executablePath: process.env.CHROMIUM,
      chromiumSandbox: true,
      env: { HOME: root, PATH: "/usr/bin:/bin", TMPDIR: "/proc/self/cwd" },
    });
    const page = await browser.newPage();
    page.setDefaultTimeout(5000);
    await page.goto(url);
    await page.getByLabel("Access key").fill(key);
    const click = (name) =>
      page.getByRole("button", { name, exact: true }).click();
    await click("Sign in");
    const content = page.locator("#content");
    await content.getByRole("heading", { name: "generic-gateway", exact: true }).waitFor();
    await click("Services");
    const genericGateway = content.locator(".card").filter({
      has: page.getByRole("heading", { name: "generic-gateway", exact: true }),
    });
    for (const label of ["Gateway", "west · gateway-only", genericGatewayUnit])
      assert(await genericGateway.getByText(label, { exact: true }).isVisible());
    await click("Hermes");
    const hermes = content;
    const hermesCard = (id, scope) =>
      hermes
        .locator(".card")
        .filter({ has: page.getByRole("heading", { name: id, exact: true }) })
        .filter({ has: page.getByText(scope, { exact: true }) });
    assert.match(await hermes.innerText(), /offline.*unavailable/i);
    const gatewayOnly = await hermesCard(
      "gateway-only",
      "west · gateway-only",
    ).innerText();
    assert.doesNotMatch(gatewayOnly, /Linked (?:Hermes )?service:|generic-gateway/);
    assert.equal(
      await hermes
        .getByRole("heading", { name: "generic-gateway", exact: true })
        .count(),
      0,
    );
    assert.match(gatewayOnly, /No linked Hermes service/);
    await hermes.getByText("How Manager links services", { exact: true }).press("Enter");
    const explanation = await hermes.getByText(/^Only Hermes services/).innerText();
    assert.match(
      explanation,
      /Only Hermes services \(kind="hermes"\) can link to profiles/,
    );
    assert.match(
      explanation,
      /Generic Gateway services \(kind="gateway"\) are listed separately in Services/,
    );
    assert.match(
      await hermesCard("north", "lab · north").innerText(),
      /Linked Hermes service: shared · Running/,
    );
    assert.match(
      await hermesCard("south", "lab").innerText(),
      /Linked Hermes service: shared · Running/,
    );
    assert.match(
      await hermesCard("north", "west · north").innerText(),
      /No linked Hermes service/,
    );
    const solo = await hermesCard("solo", "west").innerText();
    assert.match(solo, /Unit unavailable/);
    assert.doesNotMatch(solo, /No linked (?:Hermes )?service/);
    assert.match(await hermes.innerText(), /local-probe/);
    assert.match(
      await hermesCard("gateway", "west").innerText(),
      /Unit unavailable/,
    );
    const designer = await hermesCard("designer", "west · gateway").innerText();
    assert.doesNotMatch(
      designer,
      /Linked (?:Hermes )?service:/,
      "designer must not link to an unassigned unit by service ID",
    );
    assert.match(designer, /No linked Hermes service/);
    await page.getByRole("button", { name: "Inspect resource lab / north", exact: true }).press("Enter");
    const linked = content.getByRole("region", { name: "Linked Hermes services", exact: true });
    await linked.getByRole("heading", { name: "shared", exact: true }).waitFor();
    assert(await linked.getByText(units[0], { exact: true }).isVisible());
    assert(await linked.getByText("Running · active/running", { exact: true }).isVisible());
    assert.equal(await linked.getByRole("heading", { name: "generic-gateway", exact: true }).count(), 0);
    await page.getByRole("button", { name: "Back to results", exact: true }).press("Enter");
    await hermesCard("north", "lab · north").waitFor();
    assert.equal(await hermes.getByText(units[0], { exact: true }).count(), 1);
    await page.getByLabel("Machine", { exact: true }).selectOption("west");
    assert.doesNotMatch(
      await hermes.innerText(),
      /Linked (?:Hermes )?service: shared/,
    );
    console.log(
      "PASS: Hermes-only links preserve the same-machine and own-unit rules; generic Gateway remains separate in Services",
    );
    await page.getByLabel("Machine", { exact: true }).selectOption("");
    await click("Services");
    assert.match(await content.innerText(), /Uptime · \d/);
    assert.match(await content.innerText(), /offline.*unavailable/i);
    await page.getByLabel("Machine", { exact: true }).selectOption("lab");
    for (const unit of units) {
      const card = content.locator(".card").filter({ hasText: unit });
      assert.match(await card.innerText(), /Running/);
      assert.match(await card.innerText(), /Observation only/);
      assert.equal(await card.locator("button").count(), 0);
    }
    await page
      .getByLabel("Service state", { exact: true })
      .selectOption("Running");
    assert.equal(await content.locator(".card").count(), 2);
    assert(
      await content
        .locator(".stats")
        .getByText("Other", { exact: true })
        .isVisible(),
      "Other summary counter must stay visible while filtering by Running",
    );
    await page.getByLabel("Product", { exact: true }).selectOption("hermes");
    assert.equal(await content.locator(".card").count(), 1);
    assert.match(await content.innerText(), /north · south/);
    await page.getByLabel("Product", { exact: true }).selectOption("");
    await page
      .getByLabel("Service state", { exact: true })
      .selectOption("Unavailable");
    assert.equal(await content.locator(".card").count(), 1);
    assert.doesNotMatch(await content.innerText(), /Uptime · \d/);
    await page.setViewportSize({ width: 360, height: 760 });
    assert(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    );
    console.log(
      "PASS: Services labels, state and product filters, unknown unit, offline machine, narrow layout",
    );
  } finally {
    manager.kill();
    probe.close();
    if (browser) await browser.close();
  }
}
test()
  .catch((e) => {
    console.error(e);
    process.exitCode = 1;
  })
  .finally(() => fs.rmSync(root, { recursive: true, force: true }));
