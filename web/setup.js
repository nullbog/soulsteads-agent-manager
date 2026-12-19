"use strict";
// Plans stay in the operator's browser. No SSH destination, path or command is sent to the API.
function setupGuide(out, products, defaults = null, checkHermesHelper) {
  const tasks = {
    register: "Register a machine or component",
    hermes: "Add a Hermes profile to an existing machine",
    create: "Create an Agent Home",
    import: "Migrate from Hermes",
    openclaw: "Migrate from OpenClaw",
    backup: "Back up an Agent Home",
    restore: "Restore a backup",
    move: "Move or relocate an Agent Home",
  };
  const registration = { new: "New machine", existing: "Existing machine" };
  const fields = {
    scope: ["Machine registration", Object.keys(registration)],
    node: ["Machine ID", "east"],
    access: ["Connection", ["local", "ssh"]],
    policy: ["Node policy file", "/srv/manager/node.toml"],
    kind: ["Component", Object.keys(products)],
    id: ["Resource ID", "atlas"],
    agent: ["Logical agent ID (optional)", ""],
    display: ["Display name (optional)", ""],
    name: ["Home name", "atlas"],
    unit: ["User service (optional)", ""],
    port: ["Loopback TCP port", ""],
    location: ["Profile, Home or file (optional)", ""],
    app: ["Native web URL (optional)", ""],
    runtime: [
      "Target runtime",
      ["codex", "pi", "claude", "opencode", "soulsteads"],
    ],
    source: ["Hermes parent home", "/srv/hermes"],
    workspace: ["OpenClaw workspace directory", "/srv/openclaw/workspace"],
    profile: ["Profile name", "default"],
    home: ["Current Home directory", "/srv/agents/atlas"],
    dest: ["New Home directory", "/srv/agents/recovered"],
    cli: ["Agent Home executable", "/opt/bin/soulsteads"],
    archive: ["Backup file", "/srv/backups/atlas.bundle"],
    transfer: ["Destination SSH alias (blank for local)", ""],
    received: [
      "Bundle path on destination",
      "/srv/backups/received/atlas.bundle",
    ],
    sha: ["Trusted SHA-256 (optional for planning)", ""],
  };
  const layout = {
    register: [
      "scope",
      "node",
      "access",
      "policy",
      "kind",
      "id",
      "agent",
      "unit",
      "location",
      "port",
      "app",
    ],
    hermes: ["node", "policy", "id", "agent", "display", "location"],
    create: ["name", "runtime", "dest", "cli"],
    import: ["source", "profile", "name", "runtime", "dest", "cli"],
    openclaw: ["workspace", "name", "runtime", "dest", "cli"],
    backup: ["home", "archive", "cli"],
    restore: ["archive", "sha", "dest", "cli"],
    move: ["home", "archive", "dest", "cli", "transfer", "received", "sha"],
  };
  const element = (tag, t) => {
    const e = document.createElement(tag);
    if (t) e.textContent = t;
    return e;
  };
  const form = element("form");
  form.className = "card setup";
  form.autocomplete = "off";
  const task = element("select");
  for (const [id, label] of Object.entries(tasks))
    task.add(new Option(label, id));
  const heading = element("label", "Task");
  heading.append(task);
  const inputs = element("div");
  inputs.className = "grid";
  const submit = element("button", "Build instructions");
  submit.className = "primary";
  const plan = element("div");
  plan.id = "plan";
  plan.setAttribute("aria-live", "polite");
  const capability = element("div");
  const status = element("p");
  status.setAttribute("role", "status");
  const retry = element("button", "Check helper again");
  retry.type = "button";
  capability.append(status, retry);
  form.append(heading, inputs, capability, submit, plan);
  out.append(
    element(
      "p",
      "Generate an operator checklist. Nothing runs automatically. Use trusted, private directories. Never paste secrets here.",
    ),
    form,
  );
  let helperCheck = 0;
  let namedFor = "";
  async function checkHelper() {
    const check = ++helperCheck;
    const { node, display } = form.elements;
    const selected = node.value;
    namedFor = "";
    display.disabled = true;
    plan.replaceChildren();
    retry.disabled = true;
    status.textContent = "Checking helper support. A compatible addition without a display name is available.";
    const canCheck = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(selected) && checkHermesHelper;
    const supported = canCheck && await checkHermesHelper(selected);
    if (check !== helperCheck || !form.isConnected || task.value !== "hermes" || node.value !== selected) return;
    retry.disabled = false;
    if (plan.childElementCount && supported)
      status.textContent = "This helper supports display names. Build instructions again to use a name.";
    else if (supported)
      status.textContent = "This helper supports display names and check-policy.";
    else
      status.textContent = "This helper could not be confirmed. The compatible addition uses the resource ID as its name. An updated helper is needed for display names.";
    if (supported) namedFor = selected;
    display.disabled = !supported;
  }
  retry.onclick = checkHelper;
  function registerFields() {
    const { kind, scope } = form.elements;
    for (const name of ["agent", "unit", "location", "app", "access"]) {
      const field = form.elements[name];
      const hide =
        name === "access" ? scope.value === "existing" : kind.value === "manager";
      field.disabled = hide;
      field.parentElement.hidden = hide;
    }
  }
  function reset() {
    ++helperCheck;
    namedFor = "";
    capability.hidden = task.value !== "hermes";
    plan.replaceChildren();
    inputs.replaceChildren();
    for (const f of layout[task.value]) {
      const [title, initial] = fields[f],
        label = element("label", title),
        i = element(Array.isArray(initial) ? "select" : "input");
      i.name = f;
      if (Array.isArray(initial)) {
        const labels = f === "kind" ? products : f === "scope" ? registration : {};
        for (const x of initial) i.add(new Option(labels[x] ?? x, x));
        if (f === "kind") i.value = "home";
      } else i.value = f === "node" && defaults?.node ? defaults.node : initial;
      if (f === "port") {
        i.inputMode = "numeric";
        i.placeholder = "1–65535";
      }
      label.append(i);
      inputs.append(label);
    }
    if (task.value === "register") {
      registerFields();
      form.elements.kind.onchange = registerFields;
      form.elements.scope.onchange = registerFields;
    }
    if (task.value === "hermes") checkHelper();
  }
  task.onchange = reset;
  if (defaults?.kind === "hermes") task.value = "hermes";
  reset();
  form.oninput = (event) => {
    plan.replaceChildren();
    if (task.value === "hermes" && event.target.name === "node") checkHelper();
  };
  form.onsubmit = (e) => {
    e.preventDefault();
    plan.replaceChildren();
    const v = Object.fromEntries(new FormData(form)),
      mode = task.value;
    for (const [f, s] of Object.entries(v)) {
      if (
        !s &&
        ["agent", "display", "unit", "port", "app", "location", "transfer", "sha"].includes(f)
      )
        continue;
      let valid = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(s);
      let guidance =
        "Use simple names, absolute paths without spaces, and canonical HTTPS or loopback URLs.";
      // Match the Agent Home CLI's names, not Manager IDs.
      if (f === "name") {
        valid =
          /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(s) &&
          (v.runtime !== "soulsteads" || s.length <= 64);
        guidance =
          "Use lowercase letters and digits, with single hyphens between groups.";
        if (v.runtime === "soulsteads")
          guidance += " The Soulsteads runtime allows at most 64 characters.";
      }
      if (f === "profile") {
        valid = /^[a-z0-9][a-z0-9_-]{0,63}$/.test(s);
        guidance =
          "Use 1–64 lowercase letters, digits, underscores or hyphens, starting with a letter or digit.";
      }
      if (f === "display") {
        valid = s === s.trim() && [...s].length <= 64
          && !/[\p{Cc}\u202a-\u202e\u2066-\u2069]/u.test(s);
        guidance = "Use up to 64 characters without surrounding whitespace or control characters.";
      }
      if (
        [
          "policy",
          "home",
          "dest",
          "source",
          "workspace",
          "archive",
          "cli",
          "location",
          "received",
        ].includes(f)
      )
        valid =
          /^(\/[A-Za-z0-9_.-]+)+$/.test(s) &&
          !s.split("/").some((part) => [".", ".."].includes(part));
      if (f === "unit")
        valid = /^[A-Za-z0-9][A-Za-z0-9@_.-]{0,198}\.service$/.test(s);
      if (f === "port") {
        valid = /^[1-9][0-9]{0,4}$/.test(s) && Number(s) <= 65535;
        guidance =
          "Enter a whole port number from 1 to 65535 without leading zeros.";
      }
      if (f === "sha") valid = /^[a-f0-9]{64}$/.test(s);
      if (f === "app") {
        valid = false;
        try {
          const u = new URL(s);
          valid =
            s.length <= 1024 &&
            u.href === s &&
            !u.username &&
            !u.password &&
            !/[?#]/.test(s) &&
            (u.protocol === "https:" ||
              (u.protocol === "http:" &&
                ["127.0.0.1", "localhost"].includes(u.hostname)));
        } catch {}
      }
      if (mode === "hermes" && ["location", "policy"].includes(f)) {
        valid = s.length <= 512 && s.startsWith("/") && !/[\p{Cc}]/u.test(s)
          && s.slice(1).split("/").every((part) => part && part !== "." && part !== "..");
        guidance = "Use a physical absolute path on the selected machine.";
      }
      if (!valid) {
        plan.textContent = `Check ${fields[f][0]}. ${guidance}`;
        return;
      }
    }
    const step = (title, note, code) => {
      plan.append(element("h2", title), element("p", note));
      if (code) plan.append(element("pre", code));
    };
    if (mode === "hermes") {
      if (!v.location) {
        plan.textContent = "Enter the exact profile home, including the profile directory for a named profile.";
        return;
      }
      const quoteShell = (value) => "'" + value.replaceAll("'", "'\"'\"'") + "'";
      const current = namedFor === v.node;
      const resource = [
        "[[resource]]",
        `id = "${v.id}"`,
        'kind = "hermes"',
        `path = ${JSON.stringify(v.location)}`,
        v.agent && `agents = ["${v.agent}"]`,
        current && v.display && `display_name = ${JSON.stringify(v.display)}`,
      ].filter(Boolean).join("\n");
      const staging = quoteShell(v.policy + ".staged");
      const command = current
        ? `soulsteads-agent-manager check-policy ${v.node} ${staging}`
        : `printf '%s\\n' ${quoteShell(JSON.stringify({ op: "inventory", node: v.node }))} | soulsteads-agent-manager node ${staging}`;
      step("Stage one profile", `On ${v.node}, confirm that ${v.policy} is the existing helper policy. Make a private staging copy with the .staged suffix, use an unused resource ID, and append this observation to the copy. Keep the original machine ID, resources and bindings.`, resource);
      step("Validate the staged policy", current
        ? "Run the check on the owner machine with its active helper version."
        : "Use the active helper on the owner machine. This read-only inventory checks the staged policy. Verify that its output includes your resource ID. This addition uses the resource ID as its name.", command);
      step("Activate and refresh", "Only after validation succeeds, wait for pending actions, preserve a backup, and install the checked policy at the existing path with the original ownership and permissions. Refresh Manager and choose the same machine in Hermes.");
      return;
    }
    if (mode === "register") {
      if (!v.location && !v.unit && !v.port) {
        plan.textContent =
          v.kind === "manager"
            ? "Provide a loopback TCP port from 1 to 65535. Agent Manager only supports a port probe."
            : "Provide a local path, user service or loopback TCP port.";
        return;
      }
      const existing = v.scope === "existing";
      const resource =
        `[[resource]]\nid = "${v.id}"\nkind = "${v.kind}"` +
        (v.agent ? `\nagents = ["${v.agent}"]` : "") +
        (v.location ? `\npath = "${v.location}"` : "") +
        (v.unit ? `\nunit = "${v.unit}"` : "") +
        (v.port ? `\nport = ${v.port}` : "");
      const app = v.app
        ? `[[app]]\nnode = "${v.node}"\nresource = "${v.id}"\nname = "${products[v.kind]}"\nurl = ${JSON.stringify(v.app)}\nembed = ${v.kind === "messaging" && new URL(v.app).pathname === "/chat"}`
        : "";
      step(
        "1 · Review the node policy",
        "Wait for pending actions to finish before editing policy or restarting Manager. " +
          (existing
            ? `On ${v.node}, confirm ${v.policy} is the policy already used by the machine entry or SSH helper. Keep its existing top-level id and resources. Confirm the machine ID matches, then append only this resource. Choose an unused resource ID and do not add a second entry for the same service.`
            : `Install the product and helper first. For a new machine, create the private policy at ${v.policy} with this top-level id and resource. Do not overwrite an existing policy.`) +
          (v.unit ? " For a shared service, list all linked agent IDs in one entry." : "") +
          (v.kind === "openclaw" && v.location
            ? " For OpenClaw observation, use the state directory containing openclaw.json, not the workspace used for migration."
            : ""),
        existing ? resource : `id = "${v.node}"\n\n${resource}`,
      );
      if (existing) {
        step(
          "2 · Keep the existing machine entry",
          app
            ? "Review and add only this app binding to the active fleet.toml. Keep the existing machine entry, avoid duplicate app bindings, and use a separate app origin."
            : "Leave fleet.toml unchanged. Do not add another machine entry.",
          app,
        );
      } else {
        step(
          "2 · In fleet.toml",
          "Append this machine to the active fleet.toml only if its ID is not already registered." +
            (v.access === "ssh" ? " Set up a restricted key and a pinned host entry in ssh_config first." : "") +
            (app ? " Keep each app on its own origin." : ""),
          `[[machine]]\nid = "${v.node}"\n${v.access} = "${v.access === "ssh" ? v.node : v.policy}"` +
            (app ? `\n\n${app}` : ""),
        );
      }
      step(
        "3 · Confirm",
        (existing && !app
          ? "Refresh inventory in Manager; no restart is needed for a node policy edit alone."
          : "After pending actions finish, restart only Manager to load fleet.toml, then sign in.") +
          " Check the exact machine and resource in Machines." +
          (app ? " Check the separate application in Applications." : "") +
          (v.port ? " A TCP connection checks only IPv4 loopback reachability, not readiness." : "") +
          " This plan grants no native check or service control.",
      );
      return;
    }
    const verify = `${v.cli} verify --no-credential-check --format text ${v.dest}`;
    const privateShell = "umask 077\n";
    if (mode === "openclaw") {
      if (
        v.dest === v.workspace ||
        v.dest.startsWith(v.workspace + "/") ||
        v.workspace.startsWith(v.dest + "/")
      ) {
        plan.textContent = "Choose a new Home directory separate from the OpenClaw workspace.";
        return;
      }
      const inspect = `${privateShell}${v.cli} import-openclaw ${v.name} --runtime ${v.runtime} --workspace ${v.workspace} --path ${v.dest}`;
      step(
        "1 · Inspect locally on the source machine",
        "Use the workspace containing documents such as AGENTS.md and SOUL.md, not the OpenClaw state directory containing openclaw.json. Review the import report and check the selected documents for embedded secrets before proceeding.",
        inspect,
      );
      step(
        "2 · Apply locally to a new private Home",
        "Proceed only after review. Keep the source intact and use an unused destination. This imports selected workspace documents, not memory, skills, credential stores, gateway settings, sessions or schedules. It does not launch a runtime or switch routing.",
        inspect + " --apply",
      );
      step(
        "3 · Verify offline before cutover",
        "Read the native verification report and resolve warnings. An offline pass does not test runtime execution, model access or permissions. Review those separately before any launch or cutover.",
        verify,
      );
      return;
    }
    if (mode === "create" || mode === "import") {
      const cmd = `${privateShell}${v.cli} ${mode === "import" ? "import-hermes" : "create"} ${v.name} --runtime ${v.runtime} --path ${v.dest}`;
      if (mode === "import") {
        const inspect = `${cmd} --source ${v.source} --profile ${v.profile}`;
        step(
          "1 · Inspect on the source machine",
          "Use Agent Home with its Hermes extra. Check selected documents, skills, omissions and manual work. Leave the original profile intact.",
          inspect,
        );
        step(
          "2 · Import into a new directory",
          "Proceed only after review. Stop on partial migration warnings. Do not transfer credentials, duplicate schedules or launch a second gateway.",
          inspect + " --apply",
        );
      } else
        step(
          "Create a new Home",
          "Install the selected harness separately. Choose an unused private destination.",
          cmd,
        );
    } else {
      if (v.home === v.dest && !v.transfer) {
        plan.textContent = "Choose a different destination.";
        return;
      }
      if (mode !== "restore")
        step(
          "Back up on the source machine",
          "Stop writers first. Review all committed history for sensitive data. Only HEAD history travels; ignored workspace files, private receipts and runtime data need separate protection. Save the printed commit and digest independently.",
          `${privateShell}soulsteads-agent-manager backup ${v.home} ${v.archive} --cli ${v.cli}`,
        );
      if (mode === "backup") {
        step(
          "Rehearse recovery",
          "Keep the private bundle on encrypted storage. Select Restore and test in a fresh location before relying on it.",
        );
        return;
      }
      if (v.transfer)
        step(
          "Transfer with a separate operator account",
          "Verify the SSH host key first. Create a fresh private receiving directory. Do not use the restricted Manager key. This transfer skips existing files; the digest must still match.",
          `rsync --ignore-existing --perms -e 'ssh -oStrictHostKeyChecking=yes' -- ${v.archive} ${v.transfer}:${v.received}`,
        );
      step(
        "Recover at destination",
        "Use a new directory. Supply the original trusted digest and the destination CLI path. Keep the source and archive.",
        `${privateShell}soulsteads-agent-manager restore ${v.transfer ? v.received : v.archive} ${v.dest} --sha256 ${v.sha || "REPLACE_WITH_TRUSTED_SHA256"} --cli ${v.cli}`,
      );
    }
    step(
      "Verify before cutover",
      "Read the native verification report, including warnings. Check absolute paths, model sign-in, memory, permissions, MCP, skills and a private test turn. Stop old owners before switching routing or schedules. Register the new location and retain the old one for rollback.",
      verify,
    );
  };
}
