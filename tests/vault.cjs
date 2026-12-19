"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const {randomUUID} = require("node:crypto");
const playwright = require("playwright");

const [origin, accessPath, sshPath, rotationPath, machineId] = process.argv.slice(2);
const engine = process.env.VAULT_BROWSER || "chromium";
const output = process.env.VAULT_OUTPUT;
const viewport = {
  width: Number(process.env.VAULT_WIDTH || 320),
  height: Number(process.env.VAULT_HEIGHT || 740),
};
const access = fs.readFileSync(accessPath, "utf8").trim();
const privateKey = fs.readFileSync(sshPath, "utf8");
const replacement = fs.readFileSync(rotationPath, "utf8");
const passphrase = "synthetic passphrase " + randomUUID();
const secret = "synthetic-credential-" + randomUUID();
const rotatedSecret = "synthetic-credential-" + randomUUID();
const sensitive = [passphrase, secret, rotatedSecret, privateKey, replacement];

function gate() {
  let release;
  const ready = new Promise(resolve => { release = resolve; });
  return {ready, release};
}

async function main() {
  const browser = await playwright[engine].launch(engine === "chromium"
    ? {executablePath: process.env.CHROMIUM || undefined, chromiumSandbox: true}
    : {});
  const context = await browser.newContext({viewport});
  const page = await context.newPage();
  page.setDefaultTimeout(14_000);
  const failures = [];
  const posts = [];
  page.on("pageerror", () => failures.push("Page exception"));
  page.on("request", request => {
    if (request.method() !== "POST" || new URL(request.url()).pathname !== "/api/vault") return;
    const result = request.postDataJSON();
    if (result.op === "initialize" || result.op === "unlock") {
      assert.equal(typeof result.passphrase, "string");
    }
    if (result.kind === "ssh_private_key") {
      assert(result.secret === privateKey, "multiline SSH paste should preserve its contents");
    }
    if (result.op === "rotate" && result.secret?.includes("BEGIN OPENSSH")) {
      assert(result.secret === replacement, "rotation should preserve multiline SSH contents");
    }
    posts.push(result.op);
  });

  const button = (name, container = page) => container.getByRole("button", {name, exact: true});
  const heading = name => page.getByRole("heading", {name, exact: true});
  const vault = page.locator("#view-vault");
  const dialog = page.getByRole("dialog");
  const status = vault.locator(".vault-status-main strong");
  const notice = vault.locator(".vault-notice");
  const recheck = button("Recheck status", vault);
  const card = name => vault.getByRole("article").filter({has: heading(name)});
  const fleetRequest = () => page.waitForRequest(request => new URL(request.url()).pathname === "/api/fleet");
  const hasVaultHeader = request => Boolean(request.headers()["x-manager-vault-session"]);
  const shortenNextStatus = seconds => page.route("**/api/vault", async route => {
    const response = await route.fetch();
    const state = await response.json();
    await route.fulfill({response, json: {...state, expires_in_seconds: seconds}});
  }, {times: 1});

  async function signIn(target = page) {
    await target.goto(origin);
    await target.getByLabel("Access key").fill(access);
    await button("Sign in", target).press("Enter");
    await target.getByRole("heading", {name: "Overview", exact: true}).waitFor();
  }

  async function go(name, target = page) {
    const menu = button("Menu", target);
    if (await menu.isVisible()) await menu.press("Enter");
    await button(name, target).press("Enter");
    await target.getByRole("heading", {name, exact: true}).first().waitFor();
  }

  async function submit(name, message, container = dialog) {
    await button(name, container).click();
    await notice.filter({hasText: message}).waitFor();
    await vault.locator('.vault-content[aria-busy="false"]').waitFor({state: "attached"});
  }

  async function assertClean(target = page) {
    const contents = await target.locator("body").innerText();
    assert(!sensitive.some(value => contents.includes(value)), "visible content must omit credential values");
    assert(!contents.includes("BEGIN OPENSSH PRIVATE KEY"), "visible content must omit key material");
    const browserState = await target.evaluate(() => {
      const visiblePasswords = [...document.querySelectorAll('#view-vault input[type="password"]')].map(input => input.value);
      return JSON.stringify([visiblePasswords, {...localStorage}, {...sessionStorage}, location.href, document.title]);
    });
    assert(!sensitive.some(value => browserState.includes(value)), "Vault values must be absent from retained browser state");
  }

  async function capture(name) {
    await assertClean();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), viewport.width);
    if (output) await page.screenshot({
      path: path.join(output, `${engine}-${viewport.width}-${name}.png`),
      fullPage: name === "inventory",
    });
  }

  async function paste(control, value) {
    await control.focus();
    return control.evaluate((node, text) => {
      const clipboardData = new DataTransfer();
      clipboardData.setData("text/plain", text);
      // Firefox's constructed ClipboardEvent restricts access to fake clipboard contents.
      const event = new Event("paste", {bubbles: true, cancelable: true});
      Object.defineProperty(event, "clipboardData", {value: clipboardData});
      node.dispatchEvent(event);
      return node.type === "password" && Boolean(node.value) && node.value !== text && !node.value.includes("OPENSSH");
    }, value);
  }

  try {
    await signIn();
    await go("Vault");
    if (process.env.VAULT_DISABLED === "1") {
      await heading("Vault unavailable").waitFor();
      assert.equal(await status.textContent(), "Unavailable in this build");
      await capture("disabled");
      assert.deepEqual(posts, []);
      return;
    }
    await heading("Set up the local vault").waitFor();
    await capture("setup");
    const pass = vault.getByLabel("Vault passphrase");
    assert.equal(await pass.getAttribute("type"), "password");

    // Private draft values are discarded when the operator returns from another view.
    await pass.fill(passphrase);
    await go("Overview");
    assert.equal(await pass.count(), 0);
    await go("Vault");
    await heading("Set up the local vault").waitFor();
    assert(await pass.inputValue() === "", "returning to Vault must discard the passphrase draft");
    await pass.fill(passphrase);
    await submit("Create vault", "Vault created and unlocked.", vault);
    assert.equal(await status.textContent(), "Unlocked");
    assert.match(await vault.locator(".vault-expiry").innerText(), /^Locks in \d+:\d\d$/);

    const secondTab = await context.newPage();
    try {
      await signIn(secondTab);
      await go("Vault", secondTab);
      await secondTab.getByRole("heading", {name: "Unlock the local vault", exact: true}).waitFor();
      assert.equal(await secondTab.getByRole("heading", {name: "Credentials", exact: true}).count(), 0);
      await assertClean(secondTab);
    } finally {
      await secondTab.close();
    }

    const add = button("Add credential", vault);
    await add.press("Enter");
    assert.equal(await dialog.getByRole("heading", {name: "Add credential"}).count(), 1);
    const label = dialog.getByLabel("Credential name");
    const type = dialog.getByLabel("Credential type");
    const value = dialog.getByLabel("Secret value");
    await label.fill("Build service");
    assert.equal(await value.getAttribute("type"), "password");
    await value.fill(secret);
    await submit("Save credential", "Credential added.");
    await card("Build service").waitFor();
    await button("Rotate", card("Build service")).press("Enter");
    await dialog.getByLabel("Secret value").fill(rotatedSecret);
    await submit("Rotate credential", "Credential rotated.");

    await add.press("Enter");
    await label.fill("Lab access");
    await type.selectOption("ssh_private_key");
    const keyInput = dialog.getByLabel("SSH private key", {exact: true});
    assert(await paste(keyInput, privateKey), "SSH paste must be masked");
    await page.keyboard.press("Escape");
    assert.equal(await dialog.count(), 0);
    assert(await add.evaluate(node => node === document.activeElement), "cancel should return visible focus");
    await add.press("Enter");
    await label.fill("Lab access");
    await type.selectOption("ssh_private_key");
    assert(await keyInput.inputValue() === "", "cancel must discard the SSH draft");
    assert(await paste(keyInput, privateKey), "SSH paste must remain masked");
    await submit("Save credential", "Credential added.");

    const target = card(machineId);
    await button("Review binding", target).press("Enter");
    assert((await dialog.innerText()).includes(machineId), "approval must name the target");
    const select = dialog.getByLabel("SSH credential");
    assert.match(await select.locator("option").last().textContent(), /^Lab access · SHA256:/);
    await select.selectOption({index: 1});
    await capture("review-binding");
    const reviewed = dialog.getByLabel("I reviewed this machine and its SSH identity.");
    assert(await reviewed.evaluate(element => element.validity.valueMissing));
    await button("Approve SSH binding", dialog).click();
    assert.equal(posts.filter(op => op === "bind_ssh").length, 0);
    await reviewed.check();
    await submit("Approve SSH binding", "SSH binding approved.");
    assert.equal(await target.getByText("Approved", {exact: true}).count(), 1);
    assert.equal(await button("Delete", card("Lab access")).count(), 0);
    await page.evaluate(() => window.scrollTo(0, 0));
    await capture("inventory-top");
    await capture("inventory");

    const fingerprintBefore = await card("Lab access").locator(".vault-facts").innerText();
    await button("Rotate", card("Lab access")).press("Enter");
    assert.match(await dialog.innerText(), /ends active SSH connections/);
    assert(await paste(keyInput, "synthetic malformed key"), "invalid paste must remain masked before validation");
    await button("Rotate credential").click();
    await dialog.getByRole("alert").filter({hasText: "Manager could not read this key."}).waitFor();
    assert(await keyInput.inputValue() === "", "a rejected key must be cleared");
    assert.equal(await card("Lab access").locator(".vault-facts").innerText(), fingerprintBefore);
    assert.equal(await target.getByText("Approved", {exact: true}).count(), 1);
    assert(await paste(keyInput, replacement), "SSH rotation key must remain masked");
    await submit("Rotate credential", "Credential rotated.");
    assert.equal(await target.getByText("Approved", {exact: true}).count(), 1);

    await recheck.press("Enter");
    await notice.filter({hasText: "Vault status updated."}).waitFor();
    assert(await recheck.evaluate(node => node === document.activeElement), "recheck retains keyboard focus");

    await button("Revoke binding", target).press("Enter");
    await submit("Revoke SSH binding", "SSH binding revoked.");
    assert.equal(await target.getByText("Unbound", {exact: true}).count(), 1);
    await button("Delete", card("Lab access")).press("Enter");
    await submit("Delete credential", "Credential deleted.");
    assert.equal(await card("Lab access").count(), 0);
    await button("Delete", card("Build service")).press("Enter");
    await submit("Delete credential", "Credential deleted.");
    await vault.getByText("No credentials yet.", {exact: true}).waitFor();

    await button("Lock vault", vault).press("Enter");
    await submit("Lock vault", "Vault locked. Vault-backed SSH access ended.");
    await heading("Unlock the local vault").waitFor();
    await capture("locked");
    assert.equal(await card(machineId).count(), 0);
    await pass.fill("incorrect synthetic passphrase");
    await button("Unlock vault", vault).click();
    await notice.filter({hasText: "The passphrase was rejected. Enter it again."}).waitFor();
    assert(await pass.inputValue() === "", "rejected passphrase must clear");
    await pass.fill(passphrase);
    await submit("Unlock vault", "Vault unlocked.", vault);
    await assertClean();

    const failStatusRead = route => route.fulfill({status: 500});
    await page.route("**/api/vault", failStatusRead, {times: 1});
    await recheck.press("Enter");
    await vault.getByText("Status unknown", {exact: true}).waitFor();
    assert.equal(await heading("Credentials").count(), 0);
    assert(await recheck.evaluate(node => node === document.activeElement), "failure retains retry focus");
    await recheck.press("Enter");
    await heading("Credentials").waitFor();
    assert(await recheck.evaluate(node => node === document.activeElement), "successful retry retains focus");
    const started = gate();
    const response = gate();
    await page.route("**/api/vault", async route => {
      started.release();
      await response.ready;
      await route.continue();
    }, {times: 1});
    await recheck.press("Enter");
    await started.ready;
    assert.equal(await recheck.getAttribute("aria-disabled"), "true");
    assert(await recheck.evaluate(node => node === document.activeElement), "pending check retains focus");
    try {
      await go("Overview");
      assert.equal(await vault.isVisible(), false);
      await go("Vault");
      assert.equal(await heading("Credentials").count(), 0);
    } finally {
      response.release();
    }
    await heading("Credentials").waitFor();
    await assertClean();

    // Shorten only a safe projection, while the installed server remains live.
    await shortenNextStatus(2);
    const expiredWhileVisible = fleetRequest();
    await recheck.press("Enter");
    await heading("Unlock the local vault").waitFor();
    assert(!hasVaultHeader(await expiredWhileVisible), "a visible expiry must strip the vault header");
    assert.equal(await heading("Credentials").count(), 0);
    await notice.filter({hasText: "The unlock period ended."}).waitFor();
    assert(await recheck.evaluate(node => node === document.activeElement), "local expiry retains recheck focus");

    await pass.fill(passphrase);
    await submit("Unlock vault", "Vault unlocked.", vault);
    await shortenNextStatus(5);
    await recheck.press("Enter");
    await vault.locator(".vault-expiry").filter({hasText: /Locks in 0:0[345]/}).waitFor();
    await go("Overview");
    const awayWhileActive = fleetRequest();
    await button("Refresh").click();
    assert(hasVaultHeader(await awayWhileActive), "leaving Vault must preserve an active owner session");
    const awayAfterExpiry = page.waitForRequest(request => new URL(request.url()).pathname === "/api/fleet" && !hasVaultHeader(request));
    await awayAfterExpiry;
    const nextManual = fleetRequest();
    await button("Refresh").click();
    assert(!hasVaultHeader(await nextManual), "offscreen expiry must strip the vault header on future requests");
    await go("Vault");
    await heading("Unlock the local vault").waitFor();
    await pass.fill(passphrase);
    await submit("Unlock vault", "Vault unlocked.", vault);

    assert.deepEqual(posts, ["initialize", "add", "rotate", "add", "bind_ssh", "rotate", "rotate",
      "unbind_ssh", "delete", "delete", "lock", "unlock", "unlock", "unlock", "unlock"]);
    const menu = button("Menu");
    if (await menu.isVisible()) await menu.press("Enter");
    const clearOnSignOut = page.waitForResponse(response => {
      const request = response.request();
      return new URL(request.url()).pathname === "/api/vault" && request.method() === "POST"
        && request.postDataJSON().op === "lock";
    });
    await button("Sign out").press("Enter");
    await page.getByLabel("Access key").waitFor();
    assert.equal((await clearOnSignOut).status(), 200);
    assert.equal(await heading("Credentials").count(), 0);
    assert.equal(await vault.locator('input[type="password"]').count(), 0);
    assert.deepEqual(failures, []);
    process.stdout.write(`PASS Vault ${engine} ${browser.version()} ${viewport.width}×${viewport.height} lifecycle, tab isolation, masking, keyboard and SSH approvals\n`);
  } finally {
    await browser.close();
  }
}

main().catch(error => {
  const message = String(error.stack || error);
  const cleaned = sensitive.reduce((value, candidate) => value.replaceAll(candidate, "[private fixture]"), message);
  console.error(cleaned);
  process.exitCode = 1;
});
