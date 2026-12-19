"use strict";
// Plans stay in the operator's browser. No SSH destination, path or command is sent to the API.
function setupGuide(out, products) {
  const tasks = {
    register: "Register a machine or component",
    create: "Create an Agent Home",
    import: "Migrate from Hermes",
    backup: "Back up an Agent Home",
    restore: "Restore a backup",
    move: "Move or relocate an Agent Home",
  };
  const fields = {
    node: ["Machine ID", "east"],
    access: ["Connection", ["local", "ssh"]],
    policy: ["Node policy file", "/srv/manager/node.toml"],
    kind: ["Component", Object.keys(products)],
    id: ["Resource ID", "atlas"],
    agent: ["Logical agent ID", "atlas"],
    name: ["Home name", "atlas"],
    unit: ["User service (optional)", ""],
    location: ["Profile, Home or file (optional)", ""],
    app: ["Native web URL (optional)", ""],
    runtime: [
      "Target runtime",
      ["codex", "pi", "claude", "opencode", "soulsteads"],
    ],
    source: ["Hermes parent home", "/srv/hermes"],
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
      "node",
      "access",
      "policy",
      "kind",
      "id",
      "agent",
      "unit",
      "location",
      "app",
    ],
    create: ["name", "runtime", "dest", "cli"],
    import: ["source", "profile", "name", "runtime", "dest", "cli"],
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
  form.append(heading, inputs, submit, plan);
  out.append(
    element(
      "p",
      "Generate an operator checklist. Nothing runs automatically. Use trusted, private directories. Never paste secrets here.",
    ),
    form,
  );
  function reset() {
    plan.replaceChildren();
    inputs.replaceChildren();
    for (const f of layout[task.value]) {
      const [title, initial] = fields[f],
        label = element("label", title),
        i = element(Array.isArray(initial) ? "select" : "input");
      i.name = f;
      if (Array.isArray(initial))
        for (const x of initial)
          i.add(new Option(f === "kind" ? products[x] : x, x));
      else i.value = initial;
      label.append(i);
      inputs.append(label);
    }
  }
  task.onchange = reset;
  reset();
  form.oninput = () => plan.replaceChildren();
  form.onsubmit = (e) => {
    e.preventDefault();
    plan.replaceChildren();
    const v = Object.fromEntries(new FormData(form)),
      mode = task.value;
    for (const [f, s] of Object.entries(v)) {
      if (!s && ["unit", "app", "location", "transfer", "sha"].includes(f))
        continue;
      let valid = /^[A-Za-z0-9][A-Za-z0-9_.-]{0,63}$/.test(s);
      let guidance =
        "Use simple names, absolute paths without spaces, and canonical HTTPS or loopback URLs.";
      // Match Agent Home's slug and Hermes import rules, not Manager IDs.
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
      if (
        [
          "policy",
          "home",
          "dest",
          "source",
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
      if (f === "sha") valid = /^[a-f0-9]{64}$/.test(s);
      if (f === "app") {
        valid = false;
        try {
          const u = new URL(s);
          valid =
            u.href === s &&
            !u.username &&
            !u.password &&
            !/[?#]/.test(s) &&
            (u.protocol === "https:" ||
              (u.protocol === "http:" &&
                ["127.0.0.1", "localhost"].includes(u.hostname)));
        } catch {}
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
    if (mode === "register") {
      if (!v.location && !v.unit) {
        plan.textContent = "Provide a local path or a user service.";
        return;
      }
      step(
        "1 · On the machine",
        "Install the product and helper first. Start with observation only. Use the ID line once at the top of " +
          v.policy +
          ". For shared services list all linked agent IDs.",
        `id = "${v.node}"\n\n[[resource]]\nid = "${v.id}"\nkind = "${v.kind}"\nagents = ["${v.agent}"]` +
          (v.location ? `\npath = "${v.location}"` : "") +
          (v.unit ? `\nunit = "${v.unit}"` : ""),
      );
      step(
        "2 · In fleet.toml",
        "Register the machine only once. For SSH set up a restricted key and a pinned host entry in ssh_config first. Keep each app on its own origin.",
        `[[machine]]\nid = "${v.node}"\n${v.access} = "${v.access === "ssh" ? v.node : v.policy}"` +
          (v.app
            ? `\n\n[[app]]\nnode = "${v.node}"\nresource = "${v.id}"\nname = "${products[v.kind]}"\nurl = ${JSON.stringify(v.app)}\nembed = ${v.kind === "messaging" && new URL(v.app).pathname === "/chat"}`
            : ""),
      );
      step(
        "3 · Confirm",
        "Restart Manager, sign in and check Machines. Confirm the exact machine, service and native application before granting control.",
      );
      return;
    }
    const verify = `${v.cli} verify --no-credential-check --format text ${v.dest}`;
    const privateShell = "umask 077\n";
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
