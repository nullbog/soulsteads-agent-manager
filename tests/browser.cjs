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
    await page.getByText("Passed", { exact: true }).first().waitFor();
    for (const width of [320, 390, 1280]) {
      await page.setViewportSize({ width, height: 800 });
      for (const tab of [
        "Overview",
        "Agents",
        "Services",
        "Machines",
        "Applications",
        "Activity",
      ]) {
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
