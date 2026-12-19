// Local, synthetic policies only. No service manager or installed agent is needed.
// Run with absolute MANAGER_BIN, CHROMIUM and NODE_PATH (Playwright).
const assert = require("node:assert/strict");
const { spawn } = require("node:child_process");
const { randomBytes } = require("node:crypto");
const { once } = require("node:events");
const fs = require("node:fs");
const { createServer } = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { createInterface } = require("node:readline");
const { test } = require("node:test");
const { chromium } = require("playwright");

async function consoleUrl(manager) {
  const lines = createInterface({ input: manager.stdout });
  try {
    const [url] = await once(lines, "line", {
      signal: AbortSignal.timeout(5000),
    });
    assert.match(url, /^http:\/\/127\.0\.0\.1:\d+$/);
    return url;
  } finally {
    lines.close();
  }
}

async function stop(manager) {
  if (manager.exitCode !== null || manager.signalCode !== null || !manager.pid)
    return;
  manager.kill();
  try {
    await once(manager, "exit", { signal: AbortSignal.timeout(3000) });
  } catch (error) {
    if (error.name !== "AbortError") throw error;
    manager.kill("SIGKILL");
    await once(manager, "exit", { signal: AbortSignal.timeout(3000) });
  }
}

async function withFleet(run) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "sam-agents-"));
  const cwd = process.cwd();
  const key = randomBytes(32).toString("hex");
  const write = (file, body) =>
    fs.writeFileSync(path.join(root, file), body, { mode: 0o600 });
  const policy = (id, resources) =>
    write(
      `${id}.toml`,
      [
        `id = ${JSON.stringify(id)}`,
        ...resources.map((resource) =>
          [
            "[[resource]]",
            ...Object.entries(resource).map(
              ([name, value]) => `${name} = ${JSON.stringify(value)}`,
            ),
          ].join("\n"),
        ),
      ].join("\n"),
    );
  const app = createServer((_req, res) =>
    res.end("Synthetic native application"),
  );
  let manager, browser;
  try {
    app.listen(0, "127.0.0.1");
    await once(app, "listening");
    const port = app.address().port;
    const appUrl = `http://127.0.0.1:${port}/`;
    const closed = createServer().listen(0, "127.0.0.1");
    await once(closed, "listening");
    const closedPort = closed.address().port;
    await new Promise((resolve) => closed.close(resolve));
    const present = path.join(root, "present");
    const missing = path.join(root, "missing");
    const unreadable = path.join(root, "unsupported-marker");
    for (const dir of [present, missing, unreadable]) fs.mkdirSync(dir);
    fs.mkdirSync(path.join(unreadable, "openclaw.json"));
    for (const file of ["openclaw.json", "config.yaml", "soulsteads.json"])
      write(`present/${file}`, "synthetic marker");
    write("key", key);
    const unit = () => `sam-fixture-${randomBytes(8).toString("hex")}.service`;
    const oc = (id, fields) => ({ id, kind: "openclaw", ...fields });
    const support = (id, kind, agents) => ({ id, kind, port, agents });
    policy("east", [
      oc("atlas", {
        path: present,
        unit: `atlas-${unit()}`,
        cli: "/usr/bin/true",
      }),
      oc("shared-openclaw", { unit: unit(), agents: ["atlas", "other"] }),
      oc("direct-root", { path: present, unit: unit() }),
      oc("missing-root", {
        path: missing,
        agents: ["ghost"],
        cli: "/usr/bin/true",
      }),
      oc("ghost", { unit: unit() }),
      oc("unavailable-root", { path: unreadable }),
      oc("open-probe", { port }),
      oc("closed-probe", { port: closedPort }),
      { id: "hermes-unit", kind: "hermes", unit: unit(), agents: ["ghost"] },
      {
        id: "generic-gateway",
        kind: "gateway",
        unit: unit(),
        agents: ["ghost"],
      },
      { id: "hermes-root", kind: "hermes", path: present, agents: ["ghost"] },
      {
        id: "hermes-explicit",
        kind: "hermes",
        unit: unit(),
        agents: ["ghost"],
      },
      { id: "home-atlas", kind: "home", path: present, agents: ["atlas"] },
      support("chat", "messaging", ["atlas"]),
      support("model-router", "router", ["atlas"]),
      support("atlas-similar", "messaging", ["atlas-test"]),
    ]);
    policy("west", [
      oc("west-root", { path: present, agents: ["atlas"] }),
      oc("west-ghost", { unit: unit(), agents: ["ghost"] }),
      support("work", "workboard", ["atlas"]),
      support("skills", "skillstore", ["atlas", "atlas"]),
      support("west-gateway", "gateway", ["atlas"]),
      support("atlas", "router", []),
      support("case-decoy", "router", ["Atlas"]),
    ]);
    policy("idle", [support("unassigned", "skillstore", [])]);
    write(
      "fleet.toml",
      ["east", "west", "offline", "idle"]
        .map(
          (id) =>
            `[[machine]]\nid = "${id}"\nlocal = ${JSON.stringify(path.join(root, id + ".toml"))}`,
        )
        .concat(
          `[[app]]\nnode = "east"\nresource = "chat"\nname = "Atlas Chat"\nurl = "${appUrl}"\nembed = true`,
        )
        .join("\n"),
    );
    const bin = process.env.MANAGER_BIN;
    assert(
      path.isAbsolute(bin ?? ""),
      "set MANAGER_BIN to the absolute Manager binary path",
    );
    assert(
      path.isAbsolute(process.env.CHROMIUM ?? ""),
      "set CHROMIUM to the absolute Chromium path",
    );
    process.chdir(root);
    manager = spawn(bin, ["serve", root, "--port", "0"], {
      stdio: ["ignore", "pipe", "inherit"],
      env: {
        HOME: root,
        PATH: "/usr/bin:/bin",
        XDG_RUNTIME_DIR: root,
        DBUS_SESSION_BUS_ADDRESS: `unix:path=${root}/no-session-bus`,
        DBUS_SYSTEM_BUS_ADDRESS: `unix:path=${root}/no-system-bus`,
      },
    });
    const url = await consoleUrl(manager);
    browser = await chromium.launch({
      executablePath: process.env.CHROMIUM,
      chromiumSandbox: true,
      env: { HOME: root, PATH: "/usr/bin:/bin", TMPDIR: "/proc/self/cwd" },
    });
    const page = await browser.newPage({
      viewport: { width: 360, height: 760 },
    });
    page.setDefaultTimeout(4000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error));
    await page.route("**/*", (route) =>
      [url, new URL(appUrl).origin].includes(
        new URL(route.request().url()).origin,
      )
        ? route.continue()
        : route.abort(),
    );
    await page.goto(url);
    const click = (name) =>
      page.getByRole("button", { name, exact: true }).click();
    await page.getByLabel("Access key").fill(key);
    await click("Sign in");
    await page
      .getByRole("heading", { name: "Overview", exact: true })
      .waitFor();
    const content = page.locator("#content");
    const heading = (name) => page.getByRole("heading", { name, exact: true });
    const card = (id, scope) => {
      const cards = content.locator(".card").filter({ has: heading(id) });
      return scope
        ? cards.filter({ has: page.getByText(scope, { exact: true }) })
        : cards;
    };
    const noOverflow = async () =>
      assert(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth,
        ),
        "page must fit the narrow viewport",
      );
    const read = async (endpoint) => {
      const response = await page.request.get(`${url}/api/${endpoint}`, {
        headers: { Authorization: `Bearer ${key}` },
      });
      assert.equal(response.status(), 200);
      return response.json();
    };
    const loseWestPolicy = () =>
      fs.renameSync(
        path.join(root, "west.toml"),
        path.join(root, "west-offline.toml"),
      );
    await run({
      page,
      click,
      content,
      heading,
      card,
      noOverflow,
      read,
      loseWestPolicy,
    });
    assert.deepEqual(errors, [], "uncaught page errors");
  } finally {
    try {
      if (browser) await browser.close();
    } finally {
      try {
        if (manager) await stop(manager);
      } finally {
        await new Promise((resolve) => app.close(resolve));
        process.chdir(cwd);
        fs.rmSync(root, { recursive: true, force: true });
      }
    }
  }
}

test(
  "OpenClaw fleet keeps roots, units and probes scoped to the reporting machine",
  { timeout: 30000 },
  async () => {
    await withFleet(
      async ({ page, click, content, heading, card, noOverflow }) => {
        assert.equal(
          await page
            .getByRole("button", { name: "OpenClaw fleet", exact: true })
            .count(),
          1,
          "missing OpenClaw fleet navigation",
        );
        await click("OpenClaw fleet");
        assert.equal(
          await content
            .getByRole("heading", { name: "State roots", exact: true })
            .count(),
          2,
        );
        assert.match(
          await content.innerText(),
          /offline.*Inventory unavailable.*states unknown/i,
        );
        const east = await card("atlas", "east").innerText();
        assert.match(east, /Path present/);
        assert.match(east, /Unit unavailable/);
        assert.match(
          east,
          /Linked OpenClaw service: shared-openclaw · Unavailable/,
        );
        assert.match(east, /Multiple service links/);
        const direct = await card("direct-root").innerText();
        assert.match(direct, /Path present/);
        assert.match(direct, /Unit unavailable/);
        assert.doesNotMatch(
          direct,
          /No linked OpenClaw service|Multiple service links/,
        );
        assert(await heading("idle").isVisible());
        assert.match(
          await content.innerText(),
          /No OpenClaw entries reported on this machine/,
        );
        assert.match(
          await card("west-root").innerText(),
          /No linked OpenClaw service/,
        );
        const missing = await card("missing-root").innerText();
        assert.match(missing, /Path missing/);
        assert.match(missing, /No linked OpenClaw service/);
        assert.doesNotMatch(missing, /Linked OpenClaw service:/);
        assert.equal(
          await card("missing-root")
            .getByRole("button", { name: "Check" })
            .count(),
          0,
        );
        assert.match(
          await card("unavailable-root").innerText(),
          /Path unavailable/,
        );
        assert.match(
          await card("ghost", "east").innerText(),
          /Unit unavailable/,
        );
        assert.match(await card("open-probe").innerText(), /TCP open/);
        assert.match(await card("closed-probe").innerText(), /TCP unavailable/);
        assert.equal(await heading("generic-gateway").count(), 0);
        assert.equal(await heading("hermes-unit").count(), 0);
        await page.getByLabel("Search fleet").fill("atlas-sam-fixture-");
        assert.equal(await heading("atlas").count(), 1);
        assert.equal(await heading("shared-openclaw").count(), 1);
        await page.getByLabel("Search fleet").fill("");
        await page.getByLabel("Machine", { exact: true }).selectOption("west");
        assert.equal(await heading("atlas").count(), 0);
        assert.equal(await heading("west-root").count(), 1);
        assert.doesNotMatch(await content.innerText(), /offline.*unavailable/i);
        await noOverflow();
        await page.getByLabel("Machine", { exact: true }).selectOption("");
        await click("Hermes fleet");
        assert.match(
          await content.innerText(),
          /Only Hermes services \(kind="hermes"\) can link to profiles/,
        );
        assert.match(
          await card("hermes-root").innerText(),
          /Linked Hermes service: hermes-explicit · Unavailable/,
        );
        assert.equal(await heading("shared-openclaw").count(), 0);
        await click("Services");
        assert(
          await card("generic-gateway")
            .getByText("Gateway", { exact: true })
            .isVisible(),
        );
      },
    );
  },
);

test(
  "Inspect agent shows exact logical IDs across machines, independent of list filters",
  { timeout: 30000 },
  async () => {
    await withFleet(
      async ({
        page,
        click,
        content,
        heading,
        card,
        noOverflow,
        read,
        loseWestPolicy,
      }) => {
        const machine = page.getByLabel("Machine", { exact: true });
        const product = page.getByLabel("Product", { exact: true });
        const query = page.getByLabel("Search fleet");
        await click("Agents");
        await machine.selectOption("east");
        await product.selectOption("openclaw");
        await query.fill("atlas");
        assert.equal(await heading("west-root").count(), 0);
        const inspect = page.getByRole("button", {
          name: "Inspect agent atlas",
          exact: true,
        });
        assert.equal(
          await inspect.count(),
          1,
          "missing exact-ID agent drilldown",
        );
        await inspect.click();
        assert.match(
          await page.locator("#scope").innerText(),
          /^All machines$/i,
        );
        assert(
          await heading("Agent: atlas").evaluate(
            (e) => e === document.activeElement,
          ),
        );
        assert.match(await content.innerText(), /exact logical ID/i);
        assert.match(
          await content.innerText(),
          /offline.*Inventory unavailable.*unknown/i,
        );
        assert.equal(await machine.isVisible(), false);
        assert.equal(await product.isVisible(), false);
        assert.equal(await query.isVisible(), false);
        assert.deepEqual(
          (await content.locator(".card h3").allTextContents()).sort(),
          [
            "atlas",
            "chat",
            "home-atlas",
            "model-router",
            "shared-openclaw",
            "skills",
            "west-gateway",
            "west-root",
            "work",
          ],
        );
        assert.match(await card("atlas", "east").innerText(), /OpenClaw/);
        assert.match(await card("home-atlas").innerText(), /Agent Home/);
        assert.match(await card("west-root").innerText(), /west · atlas/);
        await noOverflow();

        await card("chat")
          .getByRole("button", { name: "Open Atlas Chat" })
          .click();
        await page
          .getByRole("dialog", { name: "Atlas Chat · east / chat" })
          .waitFor();
        await page
          .frameLocator('iframe[title="Atlas Chat"]')
          .getByText("Synthetic native application")
          .waitFor();
        await click("Close app");
        await card("atlas", "east")
          .getByRole("button", { name: "Check", exact: true })
          .click();
        await page
          .getByRole("dialog", { name: "Check east / atlas?" })
          .waitFor();
        await click("Cancel");
        assert.deepEqual(await read("history"), []);
        await card("atlas", "east")
          .getByRole("button", { name: "Check", exact: true })
          .click();
        await click("Confirm check");
        await page.getByText(/^east \/ atlas · check: passed/).waitFor();
        assert.deepEqual(
          (await read("history")).map(({ node, id, action, outcome }) => ({
            node,
            id,
            action,
            outcome,
          })),
          [{ node: "east", id: "atlas", action: "check", outcome: "passed" }],
        );
        assert.equal(
          await heading("west-root").count(),
          1,
          "refresh after action preserves inspection",
        );
        await click("Back to agents");
        assert.equal(await machine.inputValue(), "");
        assert.equal(await product.inputValue(), "");
        assert.equal(await query.inputValue(), "");
        assert(
          await page
            .getByRole("button", { name: "Inspect agent Atlas", exact: true })
            .isVisible(),
        );
        assert(
          await inspect.evaluate((button) => button === document.activeElement),
        );
        await page
          .getByRole("button", { name: "Inspect agent Atlas", exact: true })
          .click();
        assert.deepEqual(await content.locator(".card h3").allTextContents(), [
          "case-decoy",
        ]);
        loseWestPolicy();
        await click("Refresh");
        await content
          .getByText("No matching resources reported for this ID.")
          .waitFor();
        assert(await heading("Agent: Atlas").isVisible());
        assert.match(
          await content.innerText(),
          /west.*Inventory unavailable.*unknown/i,
        );
        assert.equal(await heading("case-decoy").count(), 0);
        await click("Back to agents");
        assert(
          await page
            .getByRole("button", { name: "Agents", exact: true })
            .evaluate((b) => b === document.activeElement),
        );
        await inspect.click();
        await click("Services");
        assert(await machine.isVisible());
        await click("Agents");
        assert.equal(
          await page
            .getByRole("button", { name: "Back to agents", exact: true })
            .count(),
          0,
        );
      },
    );
  },
);
