// Optional integration test: pass the actual Messaging and ACP fixture binaries.
const { chromium } = require("playwright");
const { spawn } = require("node:child_process");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const { once } = require("node:events");
const net = require("node:net");
const path = require("node:path");
const { randomBytes } = require("node:crypto");
const root = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "manager-"));
const write = (f, s) =>
  fs.writeFileSync(path.join(root, f), s, { mode: 0o600 });
const children = [];
function start(program, args) {
  const p = spawn(program, args, {
    cwd: root,
    env: { HOME: root, PATH: "/usr/bin:/bin", TMPDIR: root },
    stdio: ["ignore", "pipe", "inherit"],
  });
  children.push(p);
  return p;
}
async function test() {
  const socket = net.createServer().listen(0, "127.0.0.1");
  await once(socket, "listening");
  const port = socket.address().port;
  socket.close();
  await once(socket, "close");
  const origin = `http://127.0.0.1:${port}`;
  write(
    "chat.json",
    JSON.stringify({
      rateLimitSeconds: 0,
      sessionStorePath: path.join(root, "sessions.json"),
      acp: { command: process.env.ACP_BIN, args: [] },
      web: { enabled: true, host: "127.0.0.1", port, allowedOrigins: [origin] },
    }),
  );
  const msg = start(process.env.MESSAGING_BIN, [
    "--config",
    path.join(root, "chat.json"),
    "--serve",
  ]);
  msg.stdout.resume();
  for (let i = 0; i < 40; i++) {
    if ((await fetch(origin + "/health").catch(() => null))?.ok) break;
    assert.equal(msg.exitCode, null);
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.equal((await fetch(origin + "/chat")).status, 200);
  const key = randomBytes(32).toString("hex");
  write("key", key);
  write(
    "node.toml",
    `id='studio'
[[resource]]
id='chat'
kind='messaging'
agents=['atlas']
port=${port}
path='${root}/chat.json'
cli='${process.env.MESSAGING_BIN}'
`,
  );
  write(
    "fleet.toml",
    `[[machine]]
id='studio'
local='${root}/node.toml'
[[app]]
node='studio'
resource='chat'
name='Agent Chat'
url='${origin}/chat'
embed=true
`,
  );
  const manager = start(process.env.MANAGER_BIN, [
    "serve",
    root,
    "--port",
    "0",
  ]);
  const url = (await once(manager.stdout, "data"))[0].toString().trim();
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM,
    chromiumSandbox: true,
    env: { HOME: root, PATH: "/usr/bin:/bin", TMPDIR: "/proc/self/cwd" },
  });
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(7000);
    const problems = [],
      frames = [];
    page.on("pageerror", (e) => problems.push(e.message));
    page.on("request", (req) => {
      if (
        req.url().includes(key) ||
        (!req.url().startsWith(url + "/api/") && req.headers().authorization)
      )
        problems.push("unexpected credential");
    });
    page.on("websocket", (ws) =>
      ws.on("framereceived", (f) => frames.push(JSON.parse(f.payload))),
    );
    const button = (name) => page.getByRole("button", { name, exact: true });
    assert.equal((await page.goto(url)).status(), 200);
    assert.equal(
      await page.locator("#signin .mark").evaluate((image) => image.naturalWidth),
      32,
      "Manager inventory mark",
    );
    assert.equal(
      await page
        .locator("aside")
        .evaluate((e) => getComputedStyle(e).backgroundColor),
      "rgb(19, 33, 49)",
    );
    await page.getByLabel("Access key").fill(key);
    await button("Sign in").click();
    await page
      .locator("#content")
      .getByText("studio · atlas", { exact: true })
      .waitFor();
    await button("Agents").click();
    await page.getByText("atlas", { exact: true }).first().waitFor();
    await button("Applications").click();
    await button("Open Agent Chat").click();
    const chat = page.frameLocator("iframe");
    await chat.getByText("Online", { exact: true }).first().waitFor();
    await chat.getByLabel("Message", { exact: true }).fill("hello");
    await chat.getByLabel("Send message", { exact: true }).click();
    for (let i = 0; i < 60 && !frames.some((f) => f.type === "done"); i++)
      await page.waitForTimeout(100);
    assert(frames.some((f) => f.type === "chunk" && f.text));
    assert(frames.some((f) => f.type === "done"));
    await button("Close app").click();
    await button("Services").click();
    await button("Check").click();
    await button("Confirm check").click();
    await page.getByText(/Native command exited zero/).waitFor();
    await button("Activity").click();
    await page.locator("#content").getByText("Passed", { exact: true }).first().waitFor();
    await button("Setup").click();
    const task = page.getByRole("combobox", { name: "Task", exact: true });
    const plan = page.locator("#plan");
    const build = button("Build instructions");
    const commands = () => plan.locator("pre").allTextContents();
    const expectInvalid = async (message) => {
      await build.click();
      assert.equal(await plan.locator("pre").count(), 0, String(message));
      assert.match(await plan.innerText(), message);
    };
    for (const mode of ["create", "import"]) {
      await task.selectOption(mode);
      for (const name of ["Atlas_1", "atlas--1"]) {
        await page.getByLabel("Home name").fill(name);
        await expectInvalid(/Check Home name/);
      }
    }
    await task.selectOption("create");
    const longName = "a".repeat(65);
    await page.getByLabel("Home name").fill(longName);
    await build.click();
    assert.match(
      (await commands())[0],
      new RegExp(`^umask 077\n/opt/bin/soulsteads create ${longName} `),
    );
    await page.getByLabel("Target runtime").selectOption("soulsteads");
    await expectInvalid(/Check Home name.*64/);
    const maxRuntimeName = longName.slice(0, 64);
    await page.getByLabel("Home name").fill(maxRuntimeName);
    await build.click();
    assert.match(
      await plan.innerText(),
      new RegExp(`create ${maxRuntimeName} --runtime soulsteads `),
    );
    await task.selectOption("register");
    await page.getByLabel("Logical agent ID").fill("Atlas_1");
    await page.getByLabel("Resource ID").fill("Resource.v2");
    await page
      .getByLabel("Profile, Home or file (optional)")
      .fill("/srv/atlas");
    await build.click();
    assert.match(await plan.innerText(), /id = "Resource\.v2"/);
    assert.match(await plan.innerText(), /agents = \["Atlas_1"\]/);
    await task.selectOption("import");
    const profile = page.getByLabel("Profile name");
    for (const name of ["design.v2", "Design", "a".repeat(65)]) {
      await profile.fill(name);
      await expectInvalid(/Check Profile name/);
    }
    await profile.fill("design_v2-1");
    await build.click();
    const [inspect, apply] = await commands();
    assert.match(
      inspect,
      /^umask 077\n\/opt\/bin\/soulsteads import-hermes .*--profile design_v2-1$/,
    );
    assert.equal(apply, `${inspect} --apply`);
    assert(!(await plan.innerText()).includes("--allow-partial"));
    for (const [mode, expected] of [
      ["backup", ["backup"]],
      ["restore", ["restore"]],
      ["move", ["backup", "restore"]],
    ]) {
      await task.selectOption(mode);
      await build.click();
      const blocks = await commands();
      for (const [i, command] of expected.entries())
        assert.match(
          blocks[i],
          new RegExp(`^umask 077\nsoulsteads-agent-manager ${command} `),
          `${mode}: ${command}`,
        );
    }
    assert.match(await plan.innerText(), /restore .*--sha256/);
    await page.getByLabel("New Home directory").fill("../wrong");
    assert.equal(await plan.innerText(), "");
    await build.click();
    assert(!(await plan.innerText()).includes("restore "));
    for (const width of [320, 390, 1280]) {
      await page.setViewportSize({ width, height: 800 });
      for (const tab of [
        "Overview",
        "Agents",
        "Services",
        "Machines",
        "Applications",
        "Activity",
        "Setup",
      ]) {
        const menu = button("Menu");
        if (await menu.isVisible()) await menu.click();
        await button(tab).click();
        assert(
          await page.evaluate(
            () => document.documentElement.scrollWidth <= innerWidth,
          ),
          `${tab} overflow at ${width}`,
        );
      }
    }
    await button("Sign out").click();
    await button("Sign in").waitFor();
    assert(!(await page.locator("body").innerText()).includes("studio"));
    assert.equal(
      await page.evaluate(() => localStorage.length + sessionStorage.length),
      0,
    );
    assert.deepEqual(problems, []);
    console.log(
      "PASS: Manager → Messaging /chat → WebSocket → ACP fixture, native check, activity, layouts, logout",
    );
  } finally {
    await browser.close();
  }
}
test()
  .catch((e) => {
    console.error(e);
    process.exitCode = 1;
  })
  .finally(async () => {
    for (const child of children.reverse())
      if (child.exitCode === null && !child.signalCode) {
        const end = once(child, "exit");
        child.kill();
        await end;
      }
    fs.rmSync(root, { recursive: true, force: true });
  });
