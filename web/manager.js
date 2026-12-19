"use strict";
(() => {
  const $ = (id) => document.getElementById(id);
  const names = {
    manager: "Agent Manager",
    home: "Agent Home",
    messaging: "Messaging",
    router: "Model Router",
    gateway: "Gateway",
    workboard: "Workboard",
    skillstore: "Skillstore",
    hermes: "Hermes",
    openclaw: "OpenClaw",
  };
  const tabs = [
    "Overview",
    "Hermes fleet",
    "OpenClaw fleet",
    "Agents",
    "Machines",
    "Services",
    "Applications",
    "Activity",
    "Setup",
  ];
  const runtimeFleets = {
    "Hermes fleet": {
      kind: "hermes",
      root: "profile",
      roots: "Profiles",
      setup: "Use hermes-plan on each machine to draft a local policy.",
    },
    "OpenClaw fleet": {
      kind: "openclaw",
      root: "state root",
      roots: "State roots",
      setup: 'Register kind="openclaw" entries in each node policy.',
      note: "Path status checks for the openclaw.json marker, not configuration validity. TCP probes report connectivity, not application health.",
      showEmptyMachines: true,
    },
  };
  let session = 0,
    key = "",
    fleet = [],
    apps = [],
    history = [],
    tab = "Overview",
    inspectedAgent = null,
    busy = false,
    readAt = 0,
    intent = null;
  const cap = (x) => x.charAt(0).toUpperCase() + x.slice(1);
  function el(tag, text, cls) {
    const e = document.createElement(tag);
    if (text != null) e.textContent = text;
    if (cls) e.className = cls;
    return e;
  }
  function box(cls, ...nodes) {
    const e = el("div", null, cls);
    e.append(...nodes);
    return e;
  }
  function btn(label, fn, cls) {
    const b = el("button", label, cls);
    b.onclick = fn;
    return b;
  }
  const badge = (label, tone = "") => el("span", label, "badge " + tone);
  const text = (x) => el("p", x);
  function select(id, label, items) {
    const e = $(id),
      prev = e.value;
    e.replaceChildren(
      new Option(label, ""),
      ...items.map(([v, t]) => new Option(t, v)),
    );
    if ([...e.options].some((o) => o.value === prev)) e.value = prev;
  }
  function logout(message = "") {
    session++;
    key = "";
    busy = false;
    intent = null;
    inspectedAgent = null;
    readAt = 0;
    fleet = [];
    apps = [];
    history = [];
    $("confirm").close();
    $("workspace").close();
    $("frame").replaceChildren();
    $("external").removeAttribute("href");
    for (const id of ["query", "key"]) $(id).value = "";
    for (const id of [
      "content",
      "machine",
      "notice",
      "scope",
      "appName",
      "impact",
      "question",
      "time",
    ])
      $(id).replaceChildren();
    $("shell").hidden = true;
    $("login").hidden = false;
    $("problem").textContent = message;
    $("key").focus();
    $("signin").querySelector("button").disabled = false;
  }
  async function api(path, body) {
    const res = await fetch("/api/" + path, {
      method: body ? "POST" : "GET",
      cache: "no-store",
      redirect: "error",
      credentials: "omit",
      headers: {
        Authorization: `Bearer ${key}`,
        "Content-Type": "application/json",
      },
      body: body ? JSON.stringify(body) : undefined,
    });
    if (!res.ok) throw new Error(String(res.status));
    return res.json();
  }
  function lock(value) {
    busy = value;
    $("refresh").disabled = value;
    $("signin").querySelector("button").disabled = value;
    for (const e of document.querySelectorAll(".action")) e.disabled = value;
  }
  async function refresh(message = "") {
    if (busy || !key) return;
    const current = session;
    lock(true);
    $("time").textContent = "Updating…";
    const started = Date.now();
    try {
      const data = await Promise.all([
        api("fleet"),
        api("apps"),
        api("history"),
      ]);
      if (session !== current) return;
      [fleet, apps, history] = data;
      readAt = started;
      select(
        "machine",
        "All machines",
        fleet.map((m) => [m.id, m.id]),
      );
      $("login").hidden = true;
      $("shell").hidden = false;
      $("problem").textContent = "";
      $("time").textContent =
        "Checked " + new Date(started).toLocaleTimeString();
      $("notice").textContent = message;
    } catch (error) {
      if (session !== current) return;
      if (error.message === "401" || $("shell").hidden) {
        logout(
          error.message === "401"
            ? "Access key not accepted."
            : "Manager unavailable.",
        );
        return;
      }
      readAt = 0;
      fleet = [];
      apps = [];
      history = [];
      $("time").textContent = "Unavailable";
      $("notice").textContent =
        message + " Fleet refresh failed. Check Manager and refresh.";
    } finally {
      if (current === session) {
        lock(false);
        render();
      }
    }
  }
  function openApp(app) {
    $("appName").textContent =
      app.name + " · " + app.node + " / " + app.resource;
    $("external").href = app.url;
    const frame = el("iframe");
    frame.title = app.name;
    frame.referrerPolicy = "no-referrer";
    frame.sandbox =
      "allow-scripts allow-same-origin allow-forms allow-downloads";
    frame.src = app.url;
    $("frame").replaceChildren(frame);
    $("workspace").showModal();
  }
  function launch(app) {
    if (app.embed)
      return btn("Open " + app.name, () => openApp(app), "primary");
    const a = el("a", "Open " + app.name + " ↗");
    a.href = app.url;
    a.target = "_blank";
    a.rel = "noopener noreferrer";
    return a;
  }
  function confirm(m, r, action) {
    if (busy || intent) return;
    if (Date.now() - readAt > 60000) {
      $("notice").textContent =
        "Refresh the fleet before acting on this observation.";
      return;
    }
    intent = {
      ticket: crypto.randomUUID(),
      node: m.id,
      id: r.id,
      revision: r.revision,
      action,
    };
    $("question").textContent = cap(action) + " " + m.id + " / " + r.id + "?";
    $("impact").textContent =
      action === "check"
        ? "Run the registered native check. Only its exit result is reported."
        : `${r.unit} · ${r.service.state}. This affects the entire service, including child processes. Linked agents: ${r.agents.join(", ") || "not listed"}. Verify that no work will be interrupted.`;
    $("go").textContent = "Confirm " + action;
    $("confirm").showModal();
    $("cancel").focus();
  }
  $("go").onclick = async () => {
    if (!intent || busy) return;
    const i = intent;
    intent = null;
    $("confirm").close();
    if (Date.now() - readAt > 60000) {
      $("notice").textContent = "Observation expired. Refresh first.";
      return;
    }
    const current = session;
    lock(true);
    let message;
    const target = `${i.node} / ${i.id} · ${i.action}`;
    $("notice").textContent = target + " in progress…";
    try {
      const result = await api("act", i);
      message =
        target +
        ": " +
        result.outcome +
        ". " +
        ({
          unknown: "Inspect the target before another attempt.",
          refused: "State or grants changed.",
          passed: "Native command exited zero; warnings may remain.",
          failed: "Command failed. Check the target for partial changes.",
          verified: "Systemd state verified, not application readiness.",
        }[result.outcome] || "");
    } catch (e) {
      message =
        e.message === "409"
          ? "Duplicate request or machine busy. Check Activity."
          : `Outcome unknown for ${target}. Check Activity for ${i.ticket} and inspect the target before retrying.`;
    }
    if (session !== current) return;
    lock(false);
    await refresh(message);
  };
  $("cancel").onclick = () => $("confirm").close();
  $("confirm").onclose = () => (intent = null);
  $("close").onclick = () => $("workspace").close();
  $("workspace").onclose = () => $("frame").replaceChildren();
  function agentIds(r) {
    if (r.agents.length) return r.agents;
    return ["home", "hermes", "openclaw"].includes(r.kind) ? [r.id] : [];
  }
  function serviceState(r) {
    if (!r.unit) return "No unit";
    const s = r.service;
    if (!s) return "Unavailable";
    if (s.state === "failed") return "Failed";
    if (s.state === "inactive" && s.pid === 0) return "Stopped";
    if (
      s.state === "active" &&
      s.sub === "running" &&
      s.pid > 0 &&
      /^[a-fA-F0-9]{32}$/.test(s.invocation)
    )
      return "Running";
    return "Other";
  }
  function uptime(seconds) {
    if (!Number.isSafeInteger(seconds) || seconds < 0) return "unknown";
    const days = Math.floor(seconds / 86400),
      hours = Math.floor(seconds / 3600) % 24,
      minutes = Math.floor(seconds / 60) % 60;
    return [
      days && `${days}d`,
      (days || hours) && `${hours}h`,
      (days || hours || minutes) && `${minutes}m`,
      `${seconds % 60}s`,
    ]
      .filter(Boolean)
      .join(" ");
  }
  function observations(r) {
    const chips = [];
    const s = r.service;
    if (r.unit) {
      const status = serviceState(r);
      chips.push(
        badge(
          s ? `${status} · ${s.state}/${s.sub}` : "Unit unavailable",
          status === "Running" ? "good" : "warn",
        ),
      );
    }
    if (r.presence !== "unconfigured")
      chips.push(
        badge("Path " + r.presence, r.presence === "present" ? "" : "warn"),
      );
    if (r.listening !== null)
      chips.push(
        badge(
          r.listening ? "TCP open" : "TCP unavailable",
          r.listening ? "good" : "warn",
        ),
      );
    return chips;
  }
  function resource({ m, r, agentId }) {
    const row = box(
      "card",
      box("row", el("h3", r.id), badge(names[r.kind])),
      el("small", [m.id, ...r.agents].join(" · ")),
      box("row", ...observations(r)),
    );
    if (agentId && !r.agents.length)
      row.append(el("small", "Grouped by its own resource ID"));
    if (r.unit) row.append(el("code", r.unit));
    if (r.service) {
      if (serviceState(r) === "Running")
        row.append(
          el("strong", `Uptime · ${uptime(r.service.uptime_seconds)}`),
        );
      row.append(
        el(
          "small",
          `${r.service.pid ? "PID " + r.service.pid : "No main PID"} · ${r.service.restarts} automatic restarts · Unit file: ${r.service.unit_file_state || "unknown"}`,
        ),
      );
    }
    const controls = box("row controls");
    for (const app of apps.filter(
      (a) => a.node === m.id && a.resource === r.id,
    ))
      controls.append(launch(app));
    for (const a of r.actions) {
      const b = btn(
        cap(a),
        () => confirm(m, r, a),
        "action " + (a === "stop" ? "danger" : ""),
      );
      b.disabled = busy;
      controls.append(b);
    }
    if (!controls.childElementCount)
      controls.append(el("small", "Observation only"));
    row.append(controls);
    return row;
  }
  function inspectAgent(id) {
    inspectedAgent = id;
    for (const filter of ["machine", "product", "query", "serviceState"])
      $(filter).value = "";
    render();
    $("agent-detail-title").focus();
  }
  function backToAgents() {
    const id = inspectedAgent;
    inspectedAgent = null;
    render();
    const opener = [...$("content").querySelectorAll("[data-agent-id]")].find(
      (b) => b.dataset.agentId === id,
    );
    (opener || $("shell").querySelector('nav [aria-current="page"]')).focus();
  }
  function renderAgent(out, grid, id) {
    const title = el("h2", `Agent: ${id}`);
    title.id = "agent-detail-title";
    title.tabIndex = -1;
    out.append(
      btn("Back to agents", backToAgents),
      title,
      text(
        "Exact logical ID across all machines. Home, Hermes and OpenClaw entries without declared agent IDs use their own resource ID. Grouping does not establish live routing or application health.",
      ),
    );
    if (!readAt) {
      out.append(text("No current observations."));
      return;
    }
    let found = false;
    for (const m of fleet) {
      if (!m.online) {
        out.append(
          box(
            "warning",
            el(
              "strong",
              `${m.id} · Inventory unavailable. Matching resources unknown.`,
            ),
          ),
        );
        continue;
      }
      const matches = m.resources.filter((r) => agentIds(r).includes(id));
      if (!matches.length) continue;
      found = true;
      out.append(el("h2", m.id));
      grid(matches.map((r) => resource({ m, r, agentId: id })));
    }
    if (!found) out.append(text("No matching resources reported for this ID."));
  }
  function render() {
    if ($("shell").hidden) return;
    const inspection = tab === "Agents" && inspectedAgent;
    const host = $("machine").value,
      kind = $("product").value,
      q = $("query").value.toLowerCase().trim();
    const out = $("content");
    out.replaceChildren();
    $("title").textContent = tab;
    $("scope").textContent = inspection
      ? "All machines"
      : host || "All machines";
    for (const b of document.querySelectorAll("nav button"))
      b.setAttribute("aria-current", b.textContent === tab ? "page" : "false");
    $("product").hidden =
      !!runtimeFleets[tab] || ["Machines", "Activity"].includes(tab);
    $("serviceState").hidden = tab !== "Services";
    $("filters").hidden = tab === "Setup" || !!inspection;
    $("tools").hidden = tab === "Setup";
    if (tab === "Setup") {
      $("scope").textContent = "Operator guides";
      setupGuide(out, names);
      return;
    }
    function grid(cards, empty) {
      out.append(cards.length ? box("grid", ...cards) : text(empty));
    }
    if (inspection) {
      renderAgent(out, grid, inspection);
      return;
    }
    if (!readAt) {
      out.append(text("No current observations."));
      return;
    }
    const match = (...x) => x.join(" ").toLowerCase().includes(q);
    const machines = fleet.filter((m) => !host || host === m.id);
    const all = machines.flatMap((m) => m.resources.map((r) => ({ m, r })));
    const rows = all.filter(
      ({ m, r }) =>
        (!kind || kind === r.kind) &&
        match(m.id, m.group, r.id, names[r.kind], r.kind, r.unit, ...r.agents),
    );
    if (tab === "Overview") {
      const groups = new Set(all.flatMap(({ r }) => agentIds(r)));
      const stats = [
        [
          "Machines reporting",
          `${machines.filter((m) => m.online).length} / ${machines.length}`,
        ],
        ["Agent IDs", groups.size],
        ["Resources", all.length],
        [
          "Need attention",
          all.filter(({ r }) =>
            observations(r).some((e) => e.classList.contains("warn")),
          ).length + machines.filter((m) => !m.online).length,
        ],
      ];
      out.append(
        box(
          "stats",
          ...stats.map(([s, n]) =>
            box("stat", el("strong", n), el("small", s)),
          ),
        ),
      );
      for (const m of machines.filter((m) => !m.online))
        out.append(
          box(
            "warning",
            el("strong", m.id),
            text(
              "Inventory unavailable. Check connectivity, policy and the node helper.",
            ),
          ),
        );
      out.append(el("h2", "Fleet inventory"));
      grid(rows.map(resource), "No matching resources reported.");
    } else if (runtimeFleets[tab]) {
      const { kind: runtime, root, roots, setup, note, showEmptyMachines } =
        runtimeFleets[tab];
      const product = names[runtime];
      out.append(
        text(
          `Only ${product} services (kind="${runtime}") can link to ${root}s. A ${root}'s own unit is linked directly. A separate ${product} unit on the same machine must explicitly list a ${root} agent ID (the ${root}'s own ID if none are set). Generic Gateway services (kind="gateway") are listed separately in Services. A running ${product} gateway does not establish that an agent is responding.`,
        ),
      );
      if (note) out.append(text(note));
      let displayed = 0;
      for (const m of machines) {
        if (!m.online) {
          out.append(
            box(
              "warning",
              el(
                "strong",
                `${m.id} · Inventory unavailable. ${cap(root)} and service states unknown.`,
              ),
            ),
          );
          continue;
        }
        const entries = m.resources.filter((r) => r.kind === runtime);
        const units = entries.filter((r) => r.unit);
        const selected = entries.filter((r) =>
          match(m.id, m.group, r.id, r.unit, ...r.agents),
        );
        if (!selected.length) {
          if (showEmptyMachines && !q) {
            out.append(
              el("h2", m.id),
              text(`No ${product} entries reported on this machine.`),
            );
            displayed++;
          }
          continue;
        }
        displayed++;
        out.append(el("h2", m.id));
        const stateRoots = selected.filter(
          (r) => r.presence !== "unconfigured",
        );
        const linked = new Set(selected.filter((r) => r.unit));
        if (stateRoots.length) {
          out.append(el("h3", roots));
          grid(
            stateRoots.map((r) => {
              const ids = agentIds(r);
              const matches = units.filter(
                (u) => u === r || u.agents.some((id) => ids.includes(id)),
              );
              const card = resource({ m, r });
              if (!matches.length)
                card.append(badge(`No linked ${product} service`, "warn"));
              if (matches.length > 1)
                card.append(
                  badge("Multiple service links · review ownership", "warn"),
                );
              for (const u of matches) {
                linked.add(u);
                if (u !== r)
                  card.append(
                    text(
                      `Linked ${product} service: ${u.id} · ${serviceState(u)}`,
                    ),
                  );
              }
              return card;
            }),
          );
        }
        const separate = [...linked].filter((r) => !stateRoots.includes(r));
        if (separate.length) {
          out.append(el("h3", "User services"));
          grid(separate.map((r) => resource({ m, r })));
        }
        const probes = selected.filter(
          (r) => !r.unit && r.presence === "unconfigured",
        );
        if (probes.length) {
          out.append(el("h3", "Connection probes"));
          grid(probes.map((r) => resource({ m, r })));
        }
      }
      if (!displayed)
        out.append(text(`No matching ${product} entries reported. ${setup}`));
    } else if (tab === "Machines") {
      grid(
        machines
          .filter((m) => match(m.id, m.group, m.transport))
          .map((m) =>
            box(
              "card",
              box(
                "row",
                el("h3", m.id),
                badge(
                  m.online ? "Reporting" : "Unavailable",
                  m.online ? "good" : "warn",
                ),
              ),
              text(
                [
                  m.group,
                  m.transport.toUpperCase(),
                  m.online ? `${m.resources.length} resources` : "No inventory",
                ]
                  .filter(Boolean)
                  .join(" · "),
              ),
              btn("Inspect machine", () => {
                $("machine").value = m.id;
                $("query").value = "";
                $("product").value = "";
                tab = "Overview";
                render();
              }),
            ),
          ),
        "No matching machines.",
      );
    } else if (tab === "Agents") {
      const index = new Map();
      for (const row of rows) {
        for (const id of new Set(agentIds(row.r))) {
          if (!index.has(id)) index.set(id, []);
          index.get(id).push(row);
        }
      }
      for (const [id, items] of index) {
        const inspect = btn("Inspect agent", () => inspectAgent(id));
        inspect.setAttribute("aria-label", `Inspect agent ${id}`);
        inspect.dataset.agentId = id;
        out.append(box("row", el("h2", id), inspect));
        grid(items.map(resource));
      }
      if (!index.size)
        out.append(
          text(
            "No matching agents. Assign agent IDs in the node policy to group shared services.",
          ),
        );
    } else if (tab === "Services") {
      const services = rows.filter(
        ({ r }) => r.unit || !["home", "hermes", "openclaw"].includes(r.kind),
      );
      const filter = $("serviceState").value;
      const counts = ["Running", "Stopped", "Failed", "Unavailable", "Other"].map(
        (label) =>
          box(
            "stat",
            el(
              "strong",
              services.filter(({ r }) => serviceState(r) === label).length,
            ),
            el("small", label),
          ),
      );
      out.append(
        box("stats", ...counts),
        text(
          "Last check · Counts reflect matching units before state filtering. Refresh for current uptime. Running does not confirm application health.",
        ),
      );
      for (const m of machines.filter((m) => !m.online))
        out.append(
          box(
            "warning",
            el(
              "strong",
              `${m.id} · Inventory unavailable. Service states unknown and excluded from counts.`,
            ),
          ),
        );
      grid(
        services
          .filter(({ r }) => !filter || serviceState(r) === filter)
          .map(resource),
        "No matching services reported.",
      );
    } else if (tab === "Applications") {
      out.append(
        text(
          "Native applications keep their own sign-in and sessions. Use a new tab if embedding is blocked.",
        ),
      );
      grid(
        apps
          .filter(
            (a) =>
              (!host || host === a.node) &&
              (!kind ||
                all.some(
                  ({ r, m }) =>
                    a.node === m.id && a.resource === r.id && kind === r.kind,
                )) &&
              match(a.name, a.node, a.resource, a.url),
          )
          .map((a) =>
            box(
              "card",
              el("h3", a.name),
              el("small", a.node + " / " + a.resource),
              el("code", a.url),
              box("row", launch(a)),
            ),
          ),
        "No matching application bindings.",
      );
    } else {
      out.append(
        text("Latest 200 operations · times shown in your local zone"),
      );
      for (const i of history.filter(
        (i) =>
          (!host || host === i.node) &&
          match(i.node, i.id, i.action, i.outcome, i.ticket),
      )) {
        const d = el("details");
        d.append(
          el("summary", "Receipt"),
          el("code", i.ticket),
          text("Observed revision"),
          el("code", i.revision),
        );
        out.append(
          box(
            "card event",
            box(
              "row",
              el("strong", `${cap(i.action)} · ${i.node} / ${i.id}`),
              badge(
                cap(i.outcome),
                ["verified", "passed"].includes(i.outcome) ? "good" : "warn",
              ),
            ),
            el("small", new Date(i.time * 1000).toLocaleString()),
            d,
          ),
        );
      }
      if (out.children.length === 1)
        out.append(text("No matching operations."));
    }
  }
  for (const name of tabs)
    $("shell")
      .querySelector("nav")
      .append(
        btn(name, () => {
          tab = name;
          inspectedAgent = null;
          render();
        }),
      );
  select("product", "All products", Object.entries(names));
  select(
    "serviceState",
    "All service states",
    ["Running", "Stopped", "Failed", "Unavailable", "Other", "No unit"].map(
      (s) => [s, s],
    ),
  );
  for (const id of ["machine", "product", "query", "serviceState"])
    $(id).oninput = render;
  $("refresh").onclick = () => refresh();
  $("logout").onclick = () => logout();
  $("signin").onsubmit = (e) => {
    e.preventDefault();
    if (busy) return;
    key = $("key").value.trim();
    $("key").value = "";
    if (!key) return;
    session++;
    tab = "Overview";
    $("product").value = "";
    $("serviceState").value = "";
    $("problem").textContent = "Connecting…";
    refresh();
  };
})();
