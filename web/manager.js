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
    "Hermes",
    "OpenClaw",
    "Agents",
    "Machines",
    "Services",
    "Applications",
    "Activity",
    "Setup",
  ];
  const views = [
    "overview", "hermes", "openclaw", "agents", "machines", "services",
    "applications", "activity", "setup",
  ];
  const serviceStates = ["Running", "Stopped", "Failed", "Unavailable", "Other", "No unit"];
  const outcomes = ["pending", "unknown", "refused", "failed", "verified", "passed"];
  const findings = {
    "": "All results",
    attention: "Need attention",
    offline: "Inventory unavailable",
    unit: "Unit findings",
    path: "Path findings",
    tcp: "TCP findings",
  };
  const filters = ["query", "group", "machine", "product", "finding", "serviceState", "outcome"];
  const pageSize = 36;
  const runtimeViews = {
    "Hermes": {
      kind: "hermes",
      root: "profile",
      roots: "Profiles",
      setup: "Use hermes-plan on each machine to draft a local policy.",
    },
    "OpenClaw": {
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
    receipts = [],
    available = {},
    tab = "Overview",
    inspectedAgent = null,
    inspectedMachine = null,
    busy = false,
    readAt = 0,
    intent = null;
  let pageNumber = 1;
  const routeMemory = new Map();
  const absentBindings = new Set();
  const sources = { fleet: "agent inventory", apps: "application bindings", history: "activity receipts" };
  const loading = new Set();
  let discovery = null;
  let setupDefaults = null;
  let routeIndex = 0;
  let nextRoute = 0;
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
    const options = [["", label], ...items];
    if (e.options.length === options.length && options.every(([value, text], i) =>
      e.options[i].value === value && e.options[i].text === text,
    )) return;
    e.replaceChildren(
      ...options.map(([v, t]) => new Option(t, v)),
    );
    if ([...e.options].some((o) => o.value === prev)) e.value = prev;
  }
  function saveRoute() {
    routeMemory.set(routeIndex, {
      inspectedAgent,
      inspectedMachine,
      pageNumber,
      values: filters.map((id) => $(id).value),
    });
  }
  function updateRoute(push = false) {
    const url = new URL("/", location.origin);
    if (tab !== "Overview") url.searchParams.set("view", views[tabs.indexOf(tab)]);
    for (const [id, values, visible] of [
      ["product", names, !runtimeViews[tab] && !["Machines", "Activity", "Setup"].includes(tab)],
      ["finding", findings, tab === "Overview"],
    ]) {
      const value = $(id).value;
      if (visible && value && Object.hasOwn(values, value)) url.searchParams.set(id, value);
    }
    if (tab === "Services" && serviceStates.includes($("serviceState").value))
      url.searchParams.set("service", $("serviceState").value);
    if (tab === "Activity" && outcomes.includes($("outcome").value))
      url.searchParams.set("outcome", $("outcome").value);
    if (push) routeIndex = ++nextRoute;
    history[push ? "pushState" : "replaceState"]({ manager: routeIndex }, "", url);
    saveRoute();
  }
  function restoreRoute(state) {
    routeIndex = Number.isInteger(state?.manager) ? state.manager : ++nextRoute;
    nextRoute = Math.max(nextRoute, routeIndex);
    const params = new URLSearchParams(location.search);
    tab = tabs[views.indexOf(params.get("view"))] || "Overview";
    const remembered = routeMemory.get(routeIndex);
    filters.forEach((id, i) => { $(id).value = remembered?.values[i] || ""; });
    inspectedAgent = remembered?.inspectedAgent || null;
    inspectedMachine = remembered?.inspectedMachine || null;
    pageNumber = remembered?.pageNumber || 1;
    for (const [id, param] of [
      ["product", "product"], ["finding", "finding"],
      ["serviceState", "service"], ["outcome", "outcome"],
    ]) {
      if (remembered) continue;
      const value = params.get(param) || "";
      if ([...$(id).options].some((o) => o.value === value)) $(id).value = value;
    }
    updateRoute();
  }
  function navigate(name, apply = () => {}) {
    saveRoute();
    tab = name;
    inspectedAgent = null;
    inspectedMachine = null;
    pageNumber = 1;
    apply();
    updateRoute(true);
    render();
  }
  function focusContent(id = "title") {
    $(id)?.focus();
  }
  function logout(message = "") {
    session++;
    key = "";
    busy = false;
    intent = null;
    inspectedAgent = null;
    inspectedMachine = null;
    readAt = 0;
    fleet = [];
    apps = [];
    receipts = [];
    available = {};
    routeMemory.clear();
    absentBindings.clear();
    loading.clear();
    discovery = null;
    setupDefaults = null;
    $("discoveryResults").replaceChildren();
    $("hermesDiscovery").hidden = true;
    $("confirm").close();
    $("workspace").close();
    $("frame").replaceChildren();
    $("external").removeAttribute("href");
    for (const id of [...filters, "key"]) $(id).value = "";
    for (const id of [
      "content",
      "machine",
      "group",
      "notice",
      "scope",
      "appName",
      "impact",
      "impactApps",
      "question",
      "time",
    ])
      $(id).replaceChildren();
    $("shell").hidden = true;
    $("login").hidden = false;
    $("problem").textContent = message;
    $("key").focus();
    $("refresh").disabled = false;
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
    const started = Date.now();
    const endpoints = Object.keys(sources);
    for (const name of endpoints) loading.add(name);
    lock(true);
    if (tab === "Hermes" && discovery?.node) startDiscovery(discovery.node);
    else discovery = null;
    $("time").textContent = "Updating inventory…";
    if (!$("shell").hidden) render(tab === "Activity");
    const refreshSource = async (name) => {
      try {
        const data = await api(name);
        if (session !== current) return;
        absorbSource(name, data, started);
        $("login").hidden = true;
        $("shell").hidden = false;
        $("problem").textContent = "";
      } catch (error) {
        if (session !== current) return;
        if (error.message === "401") {
          logout("Access key not accepted.");
          return;
        }
        absorbSource(name, null, started);
      } finally {
        if (session === current) {
          loading.delete(name);
          publishRefresh(message);
        }
      }
    };
    await Promise.all(endpoints.map(refreshSource));
    if (session !== current) return;
    if ($("shell").hidden) {
      logout("Manager unavailable.");
      return;
    }
    lock(false);
  }
  function absorbSource(name, data, started) {
    available[name] = !!data;
    if (name === "fleet") {
      fleet = data || [];
      readAt = data ? started : 0;
    } else if (name === "apps") {
      apps = data || [];
    } else {
      receipts = data || [];
    }
    if (name !== "history") updateBindingObservations();
  }
  function publishRefresh(message) {
    if ($("shell").hidden) return;
    const active = document.activeElement;
    const receipt = active?.closest("#content details[data-ticket][open]");
    const readingOffset = receipt ? active.getBoundingClientRect().top : null;
    const machineIds = new Set([
      ...fleet.map((m) => m.id), ...apps.map((a) => a.node), ...receipts.map((r) => r.node),
    ]);
    select("machine", "All machines", sorted(machineIds).map((id) => [id, id]));
    const groups = new Set(fleet.map((m) => m.group).filter(Boolean));
    select("group", "All groups", sorted(groups).map((id) => [id, id]));
    $("time").textContent = loading.has("fleet") ? "Updating inventory…" : formatReadTime();
    const missing = Object.entries(sources)
      .filter(([name]) => !loading.has(name) && !available[name])
      .map(([, label]) => label);
    $("notice").textContent = [
      message, missing.length ? `Unavailable: ${missing.join(", ")}. Refresh to check again.` : "",
    ].filter(Boolean).join(" ");
    render(tab === "Activity");
    if (receipt) {
      const current = document.activeElement;
      if (current.closest("details[data-ticket]")?.dataset.ticket === receipt.dataset.ticket)
        window.scrollBy(0, current.getBoundingClientRect().top - readingOffset);
    }
  }
  function sorted(values) {
    return [...values].sort((a, b) => a.localeCompare(b));
  }
  function formatReadTime() {
    if (!readAt) return "Inventory unavailable";
    const time = new Date(readAt).toLocaleTimeString();
    return Date.now() - readAt > 60000
      ? `Inventory checked ${time} · Refresh before acting`
      : `Inventory checked ${time}`;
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
  function bindingKey(app) {
    return `${app.node}/${app.resource}`;
  }
  function updateBindingObservations() {
    if (!available.apps) return;
    const current = new Set(apps.map(bindingKey));
    for (const key of absentBindings)
      if (!current.has(key)) absentBindings.delete(key);
    for (const app of apps) {
      const machine = fleet.find((m) => m.id === app.node);
      if (!machine?.online) continue;
      const key = bindingKey(app);
      if (machine.resources.some((r) => r.id === app.resource)) absentBindings.delete(key);
      else absentBindings.add(key);
    }
  }
  function bindingState(app) {
    const machine = fleet.find((m) => m.id === app.node);
    const absent = absentBindings.has(bindingKey(app));
    if (absent) return machine?.online ? "Resource absent" : "Resource absent at last report";
    return machine?.online ? "Resource reported" : "Inventory unavailable";
  }
  function nativeLinks(node, id, r, heading) {
    const direct = apps.filter((a) => a.node === node && a.resource === id && !absentBindings.has(bindingKey(a)));
    const ids = r ? new Set(agentIds(r)) : new Set();
    const related = new Set();
    if (ids.size) {
      for (const m of fleet) {
        for (const candidate of m.resources) {
          if (candidate !== r && agentIds(candidate).some((id) => ids.has(id)))
            related.add(`${m.id}/${candidate.id}`);
        }
      }
    }
    const links = [
      ...direct,
      ...apps.filter((a) => !direct.includes(a) && related.has(`${a.node}/${a.resource}`)),
    ];
    const area = box("native-links", el("strong", heading));
    if (!available.apps)
      area.append(text("Application bindings unavailable."));
    else if (!links.length)
      area.append(text("No matching application bindings are registered."));
    else {
      const list = el("ul");
      for (const app of links.slice(0, 8)) {
        const a = el("a", `${app.name} · ${app.node} / ${app.resource} ↗`);
        a.href = app.url;
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        list.append(el("li"));
        list.lastChild.append(a);
      }
      area.append(list);
      if (links.length > 8) area.append(text("See Applications for additional bindings."));
      area.append(text("Use the application's sign-in to verify the original job or review."));
    }
    return area;
  }
  function confirm(m, r, action) {
    if (busy || intent) return;
    if (Date.now() - readAt > 60000) {
      $("notice").textContent =
        "Refresh the inventory before acting on this observation.";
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
        : `${r.unit} · ${r.service.state}. This affects the entire service, including child processes. Registered agent IDs: ${r.agents.join(", ") || "none listed"}. Check the owning applications for work in progress before continuing.`;
    $("impactApps").replaceChildren();
    if (action !== "check")
      $("impactApps").append(
        text("Inventory cannot establish active jobs or every affected user."),
        nativeLinks(m.id, r.id, r, "Current application bindings"),
      );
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
  function cancelConfirmation() {
    intent = null;
    $("confirm").close();
  }
  $("cancel").onclick = cancelConfirmation;
  $("confirm").oncancel = cancelConfirmation;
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
  function resourceFindings(r) {
    const result = [];
    if (r.unit && serviceState(r) !== "Running") result.push("unit");
    if (["missing", "unavailable"].includes(r.presence)) result.push("path");
    if (r.listening === false) result.push("tcp");
    return result;
  }
  function paginate(items, draw, empty) {
    const out = $("content");
    if (!items.length) {
      out.append(text(empty));
      return;
    }
    const pages = Math.ceil(items.length / pageSize);
    pageNumber = Math.min(pageNumber, pages);
    const start = (pageNumber - 1) * pageSize;
    const end = Math.min(start + pageSize, items.length);
    const status = el("span", `${start + 1}–${end} of ${items.length}`, "results-count");
    status.setAttribute("role", "status");
    const controls = box("row result-pages", status);
    if (pages > 1) {
      for (const [label, offset, direction] of [["Previous page", -1, "previous"], ["Next page", 1, "next"]]) {
        const b = btn(label, () => {
          pageNumber += offset;
          saveRoute();
          render();
          const next = out.querySelector(`[data-page="${direction}"]:not(:disabled)`);
          (next || out.querySelector(".result-pages button:not(:disabled)"))?.focus();
        });
        b.dataset.page = direction;
        b.disabled = pageNumber + offset < 1 || pageNumber + offset > pages;
        controls.append(b);
      }
    }
    out.append(controls);
    draw(items.slice(start, end));
  }
  function applyFinding(value, coverage = false) {
    if (coverage) {
      $("product").value = "";
      $("query").value = "";
    }
    $("finding").value = !coverage && $("finding").value === value ? "" : value;
    pageNumber = 1;
    updateRoute();
    render();
    $("finding").focus();
  }
  function resource({ m, r, agentId }) {
    const label = hermesLabel(m, r);
    const row = box(
      "card",
      box("row", el("h3", r.id), badge(names[r.kind])),
      el("small", [m.id, ...r.agents].join(" · ")),
      box("row", ...observations(r)),
    );
    if (label && label !== r.id) row.prepend(el("strong", label, "profile-label"));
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
    if (tab === "Overview")
      controls.append(inspectMachineButton(m.id, r.id));
    row.append(controls);
    return row;
  }
  function hermesLabel(m, r) {
    return r.kind === "hermes" && discovery?.node === m.id
      ? discovery.data?.labels[r.id] : undefined;
  }
  function manualHermes(node) {
    navigate("Setup", () => { setupDefaults = { node, kind: "hermes" }; });
    focusContent();
  }
  async function checkHermesHelper(node) {
    const current = session;
    try {
      const data = await api(`hermes/${encodeURIComponent(node)}`);
      return current === session && data.node === node && Array.isArray(data.roots);
    } catch (error) {
      if (current === session && error.message === "401") logout("Access key not accepted.");
      return false;
    }
  }
  function startDiscovery(node) {
    const request = { node };
    discovery = request;
    renderDiscovery(node);
    api(`hermes/${encodeURIComponent(node)}`).then((data) => {
      if (discovery === request) request.data = data;
    }).catch((error) => {
      if (discovery !== request) return;
      if (error.message === "401") logout("Access key not accepted.");
      else request.unavailable = true;
    }).finally(() => {
      if (discovery === request && tab === "Hermes" && $("machine").value === node) {
        renderDiscovery(node);
        render();
      }
    });
  }
  function renderDiscovery(node) {
    const panel = $("discoveryResults");
    panel.replaceChildren();
    if (!node) {
      panel.append(text("Select a machine to discover profiles in its approved Hermes roots."));
      return;
    }
    const machine = fleet.find((m) => m.id === node);
    if (machine) panel.append(text(`${machine.transport === "ssh" ? "SSH machine" : "Local machine"} · ${node}`));
    const { data, unavailable } = discovery || {};
    if (!data) {
      const message = unavailable
        ? "Discovery unavailable. Check the machine connection and helper version, or add a profile manually."
        : "Checking approved Hermes roots…";
      const status = text(message);
      status.setAttribute("role", "status");
      panel.append(status);
      return;
    }
    if (!data.roots.length) {
      panel.append(text("This machine has no approved discovery roots. You can still add a profile manually."));
      const remedy = el("details");
      remedy.append(el("summary", "Enable discovery on this machine"),
        text("Ask the owner of this machine to append an approved Hermes parent root to its existing helper policy. For SSH, make the change on the remote machine and use a helper version that supports Hermes discovery."),
        el("pre", '[[hermes_root]]\nid = "user"\npath = "/absolute/approved/hermes-parent"'),
        text(`Run soulsteads-agent-manager check-policy ${node} with that policy path, then refresh here.`));
      panel.append(remedy);
      return;
    }
    const root = el("select");
    root.id = "hermesRoot";
    root.setAttribute("aria-label", "Approved root");
    for (const entry of data.roots) root.add(new Option(entry.id, entry.id));
    const query = el("input");
    query.type = "search";
    query.placeholder = "Search profile name or ID";
    query.setAttribute("aria-label", "Search Hermes profiles");
    const results = el("div");
    const review = el("div");
    review.className = "hermes-review";
    const fill = () => {
      results.replaceChildren();
      review.replaceChildren();
      const profiles = data.roots.find((entry) => entry.id === root.value)?.profiles;
      if (!profiles) {
        results.append(text("This root could not be inspected safely. Previously registered profiles remain separate."));
        return;
      }
      const term = query.value.trim().toLowerCase();
      const options = profiles.filter((p) => [p.display_name, p.id, ...p.registered].some((value) =>
        value?.toLowerCase().includes(term)));
      if (!options.length) {
        results.append(text(term ? "No matching profiles." : "No eligible profiles found in this root."));
        return;
      }
      const profile = el("select");
      profile.setAttribute("aria-label", "Discovered profile");
      profile.add(new Option("Choose a profile", ""));
      for (const p of options) {
        const name = p.display_name && p.display_name !== p.id ? `${p.display_name} (${p.id})` : p.id;
        const status = p.registered.length ? "Registered" : "Discovered";
        profile.add(new Option(`${name} · ${status}`, p.id));
      }
      profile.onchange = () => {
        review.replaceChildren();
        const entry = options.find((p) => p.id === profile.value);
        if (!entry) return;
        review.append(el("h3", entry.display_name || entry.id), text(`${node} / ${root.value} / ${entry.id}`));
        if (entry.registered.length) {
          review.append(text(`Current policy resources: ${entry.registered.join(", ")}.`));
        } else if (entry.can_register) {
          const details = el("details");
          const preview = el("div");
          details.append(el("summary", "Review policy addition"),
            text("On the selected machine, make a private staging copy of the existing helper policy and append this resource to the copy. Keep its existing machine ID, resources and bindings."),
            preview,
            text(`Run soulsteads-agent-manager check-policy ${node} with the staged policy path. Once it passes, wait for pending actions, preserve a backup, and install the checked policy at the existing path. Then refresh and confirm the profile is registered.`));
          const selection = [node, root.value, entry.id].map(encodeURIComponent).join("/");
          let generation = 0;
          async function refreshPreview() {
            const opened = ++generation;
            preview.replaceChildren();
            if (!details.open) return;
            const isCurrent = () => opened === generation && details.open &&
              details.isConnected && tab === "Hermes" && $("machine").value === node;
            preview.append(text("Checking the current registration…"));
            try {
              const draft = (await api(`hermes/${selection}`)).draft;
              if (!isCurrent()) return;
              if (!draft) {
                preview.replaceChildren(text("This profile no longer has an available addition. Refresh the selected machine."));
                return;
              }
              const snippet = el("textarea");
              snippet.value = [
                "[[resource]]",
                `id = ${JSON.stringify(draft.resource)}`,
                'kind = "hermes"',
                `path = ${JSON.stringify(draft.path)}`,
                `agents = [${JSON.stringify(draft.agent)}]`,
              ].join("\n");
              snippet.readOnly = true;
              snippet.rows = 6;
              snippet.setAttribute("aria-label", "Policy addition");
              preview.replaceChildren(snippet);
            } catch (error) {
              if (!isCurrent()) return;
              if (error.message === "401") logout("Access key not accepted.");
              else preview.replaceChildren(text("The policy addition is unavailable. Refresh or use manual setup."));
            }
          }
          new MutationObserver(refreshPreview).observe(details, {
            attributes: true,
            attributeFilter: ["open"],
          });
          review.append(details);
        } else {
          review.append(text("Choose an unused resource ID in manual setup. An automatic policy addition is unavailable."));
        }
      };
      results.append(text(`${options.length} ${options.length === 1 ? "profile" : "profiles"}`), profile);
    };
    root.onchange = fill;
    query.oninput = fill;
    panel.append(box("row hermes-filters", root, query), results, review);
    fill();
  }
  function syncDiscovery(node) {
    const panel = $("hermesDiscovery");
    if (tab !== "Hermes") {
      panel.hidden = true;
      return;
    }
    const previous = panel.hidden;
    panel.hidden = false;
    if (!node) discovery = null;
    if (node && discovery?.node !== node) startDiscovery(node);
    else if (previous || panel.dataset.node !== node) renderDiscovery(node);
    panel.dataset.node = node;
  }
  function inspectAgent(id) {
    navigate("Agents", () => { inspectedAgent = id; });
    focusContent("agent-detail-title");
  }
  function backToAgents() {
    history.back();
  }
  function inspectMachine(id, target = "") {
    navigate("Machines", () => { inspectedMachine = { id, target }; });
    focusContent("machine-detail-title");
  }
  function inspectMachineButton(id, target = "") {
    const b = btn(target ? "Inspect resource" : "Inspect machine", () => inspectMachine(id, target));
    b.setAttribute("aria-label", target ? `Inspect resource ${id} / ${target}` : `Inspect machine ${id}`);
    return b;
  }
  function renderMachine(out, grid, { id, target }) {
    const m = fleet.find((entry) => entry.id === id);
    const title = el("h2", `Machine: ${id}`);
    title.id = "machine-detail-title";
    title.tabIndex = -1;
    out.append(btn("Back to results", () => history.back()), title);
    if (m?.online) {
      out.append(text([`Reporting • ${m.transport.toUpperCase()}`, m.group, `${m.resources.length} observed resources`].filter(Boolean).join(" · ")));
      const matches = target ? m.resources.filter((r) => r.id === target) : m.resources;
      paginate(matches.map((r) => ({ m, r })), (rows) => grid(rows.map(resource)),
        target ? "This resource is absent from the current inventory." : "No resources reported.");
      if (target)
        out.append(btn("View all machine resources", () => {
          inspectedMachine.target = "";
          pageNumber = 1;
          saveRoute();
          render();
          focusContent("machine-detail-title");
        }));
    } else {
      out.append(box("warning", text("Inventory unavailable. Resource and service states unknown.")));
    }
    const bindings = apps.filter((app) => app.node === id && (!target || app.resource === target)
      && !absentBindings.has(bindingKey(app)));
    if (!available.apps)
      out.append(text("Application bindings unavailable."));
    else if (bindings.length)
      out.append(el("h2", "Registered applications"), box("row", ...bindings.map(launch)));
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
    const offline = fleet.filter((m) => !m.online);
    if (offline.length)
      out.append(box("warning", el("strong", "Inventory unavailable"), text(
        `${offline.map((m) => m.id).join(", ")}. Matching resources unknown.`,
      )));
    const rows = fleet.flatMap((m) => m.resources.filter((r) => agentIds(r).includes(id)).map((r) => ({ m, r, agentId: id })));
    paginate(rows, (page) => {
      const byMachine = new Map();
      for (const row of page) {
        const key = row.m.id;
        if (!byMachine.has(key)) byMachine.set(key, []);
        byMachine.get(key).push(row);
      }
      for (const [machine, matches] of byMachine) {
        out.append(el("h2", machine));
        grid(matches.map(resource));
      }
    }, "No matching resources reported for this ID.");
  }
  function activityRecovery(details, receipt) {
    const m = loading.has("fleet") ? null : fleet.find((m) => m.id === receipt.node);
    const r = m?.resources.find((r) => r.id === receipt.id);
    const next = loading.has("apps")
      ? box("native-links", text("Checking application bindings…"))
      : nativeLinks(receipt.node, receipt.id, r, "Current application bindings");
    const previous = details.querySelector(".native-links");
    if (previous?.isEqualNode(next)) return;
    const active = document.activeElement;
    if (previous) previous.replaceWith(next);
    else details.append(next);
    if (previous?.contains(active)) {
      const equivalent = [...next.querySelectorAll("a")].find(
        (link) => link.href === active.href && link.textContent === active.textContent,
      );
      (equivalent || details.querySelector("[data-inspect-target]")).focus({ preventScroll: true });
    }
  }
  function receiptCard(receipt) {
    const { action, node, id, outcome, revision, ticket, time } = receipt;
    const inspect = btn("Inspect current target", () => inspectMachine(node, id));
    inspect.dataset.inspectTarget = "";
    const details = el("details");
    details.dataset.ticket = ticket;
    details.append(
      el("summary", "Receipt"),
      el("code", ticket),
      text("Observed revision"),
      el("code", revision),
      text("Recovery links use current registrations."),
      inspect,
    );
    details.addEventListener("toggle", () => {
      if (details.open) activityRecovery(details, receipt);
    });
    return box("card event",
      box("row",
        el("strong", `${cap(action)} · ${node} / ${id}`),
        badge(cap(outcome), ["verified", "passed"].includes(outcome) ? "good" : "warn"),
      ),
      el("small", new Date(time * 1000).toLocaleString()),
      outcome === "unknown"
        ? text("Inspect the current target and owning application before retrying.")
        : outcome === "verified" ? text("Unit state verified. Check the owning application for readiness.") : "",
      details,
    );
  }
  let activityRows = "";
  function renderActivity(matching, preserveReading) {
    const out = $("content");
    const signature = JSON.stringify(matching);
    const opened = new Map();
    if (preserveReading) {
      for (const details of out.querySelectorAll("details[data-ticket][open]"))
        opened.set(details.dataset.ticket, details);
      if (out.dataset.view === "activity" && activityRows === signature) {
        for (const receipt of matching) {
          const details = opened.get(receipt.ticket);
          if (details) activityRecovery(details, receipt);
        }
        return;
      }
    }
    const active = document.activeElement;
    const focused = active?.closest("details[data-ticket]");
    const activeLink = focused && active.matches("a") ? active : null;
    let restoreFocus;
    out.replaceChildren(text("Filters apply to the latest 200 receipts. Times use your local zone."));
    out.dataset.view = "activity";
    activityRows = signature;
    paginate(matching, (page) => {
      for (const receipt of page) {
        const card = receiptCard(receipt);
        const details = card.querySelector("details");
        if (opened.has(receipt.ticket)) {
          details.open = true;
          activityRecovery(details, receipt);
        }
        if (preserveReading && focused?.dataset.ticket === receipt.ticket) {
          restoreFocus = active.matches("summary")
            ? details.querySelector("summary")
            : [...details.querySelectorAll("a")].find(
              (link) => link.href === activeLink?.href && link.textContent === activeLink.textContent,
            ) || details.querySelector("[data-inspect-target]");
        }
        out.append(card);
      }
    }, "No matching operations.");
    if (restoreFocus) restoreFocus.focus({ preventScroll: true });
    else if (preserveReading && focused) out.focus({ preventScroll: true });
  }
  function render(preserveReading = false) {
    if ($("shell").hidden) return;
    const agentInspection = tab === "Agents" && inspectedAgent,
      machineInspection = tab === "Machines" && inspectedMachine,
      group = $("group").value,
      host = $("machine").value,
      kind = $("product").value,
      q = $("query").value.toLowerCase().trim();
    const out = $("content");
    if (tab !== "Activity" || !available.history) {
      delete out.dataset.view;
      out.replaceChildren();
    }
    $("title").textContent = tab;
    $("scope").textContent = agentInspection ? "All machines"
      : machineInspection ? inspectedMachine.id
        : [group, host].filter(Boolean).join(" / ") || "All machines";
    for (const b of document.querySelectorAll("nav button"))
      b.setAttribute("aria-current", b.textContent === tab ? "page" : "false");
    $("product").hidden =
      !!runtimeViews[tab] || ["Machines", "Activity"].includes(tab);
    $("serviceState").hidden = tab !== "Services";
    $("finding").hidden = tab !== "Overview";
    $("outcome").hidden = tab !== "Activity";
    $("group").disabled = !available.fleet;
    $("filters").hidden = tab === "Setup" || !!agentInspection || !!machineInspection;
    $("tools").hidden = tab === "Setup";
    syncDiscovery(host);
    if (tab === "Setup") {
      $("scope").textContent = "Operator guides";
      setupGuide(out, names, setupDefaults, checkHermesHelper);
      setupDefaults = null;
      return;
    }
    function grid(cards, empty) {
      out.append(cards.length ? box("grid", ...cards) : text(empty));
    }
    if (agentInspection) {
      renderAgent(out, grid, agentInspection);
      return;
    }
    if (machineInspection) {
      renderMachine(out, grid, machineInspection);
      return;
    }
    const source = { Applications: "apps", Activity: "history" }[tab] || "fleet";
    if (!available[source]) {
      out.append(text(loading.has(source) ? `Checking ${sources[source]}…` : {
        apps: "Application bindings unavailable.",
        history: "Activity receipts unavailable.",
        fleet: "No current observations.",
      }[source]));
      return;
    }
    const match = (...x) => x.join(" ").toLowerCase().includes(q);
    const groupMachines = new Set(fleet.filter((m) => m.group === group).map((m) => m.id));
    const inScope = (id) => (!host || host === id) && (!group || groupMachines.has(id));
    const machines = fleet.filter((m) => inScope(m.id));
    const all = machines.flatMap((m) => m.resources.map((r) => ({ m, r })));
    const rows = all.filter(
      ({ m, r }) =>
        (!kind || kind === r.kind) &&
        match(m.id, m.group, r.id, hermesLabel(m, r), names[r.kind], r.kind, r.unit, ...r.agents),
    );
    if (tab === "Overview") {
      const selectedFinding = $("finding").value;
      const offline = machines.filter((m) => !m.online);
      const matchingOffline = offline.filter((m) => match(m.id, m.group, m.transport));
      const inventory = rows.map((row) => ({ ...row, findings: resourceFindings(row.r) }));
      const issues = inventory.filter((row) => row.findings.length);
      const stats = box("stats");
      for (const [label, count, finding] of [
        ["Machines reporting", `${machines.length - offline.length} / ${machines.length}`],
        ["Inventory unavailable", offline.length, "offline"],
        ["Observed resources", inventory.length],
        ["Resources with findings", issues.length],
      ]) {
        const stat = box("stat", el("strong", count), el("small", label));
        if (finding)
          stat.append(btn("View unavailable machines", () => applyFinding(finding, true)));
        stats.append(stat);
      }
      out.append(stats);
      out.append(text(
        "Machine coverage follows the group and machine filters. Resource counts also follow search and product. An unavailable machine has unknown resources.",
      ));
      out.append(
        box(
          "row findings",
          ...[["attention", "Need attention", issues.length + matchingOffline.length],
            ["unit", "Unit findings", inventory.filter((row) => row.findings.includes("unit")).length],
            ["path", "Path findings", inventory.filter((row) => row.findings.includes("path")).length],
            ["tcp", "TCP findings", inventory.filter((row) => row.findings.includes("tcp")).length],
          ].map(([value, label, count]) => {
            const b = btn(`${label} · ${count}`, () => applyFinding(value));
            b.setAttribute("aria-pressed", String(selectedFinding === value));
            return b;
          }),
        ),
      );
      const visibleMachines = ["", "attention", "offline"].includes(selectedFinding)
        ? matchingOffline.map((m) => ({ m })) : [];
      let visibleRows = [];
      if (!selectedFinding)
        visibleRows = [...issues, ...inventory.filter((row) => !row.findings.length)];
      else if (selectedFinding === "attention")
        visibleRows = issues;
      else if (selectedFinding !== "offline")
        visibleRows = issues.filter((row) => row.findings.includes(selectedFinding));
      out.append(el("h2", selectedFinding ? findings[selectedFinding] : "Inventory results"));
      paginate([...visibleMachines, ...visibleRows], (page) => grid(page.map((row) => {
        if (row.r) return resource(row);
        return box("card offline-card", el("h3", row.m.id),
          badge("Inventory unavailable", "warn"),
          el("small", [row.m.group, row.m.transport.toUpperCase()].filter(Boolean).join(" · ")),
          inspectMachineButton(row.m.id),
        );
      })), selectedFinding ? "No matching findings." : "No matching resources reported.");
    } else if (runtimeViews[tab]) {
      const { kind: runtime, root, roots, setup, note, showEmptyMachines } =
        runtimeViews[tab];
      const product = names[runtime];
      out.append(
        text(
          `Only ${product} services (kind="${runtime}") can link to ${root}s. A ${root}'s own unit is linked directly. A separate ${product} unit on the same machine must explicitly list a ${root} agent ID (the ${root}'s own ID if none are set). Generic Gateway services (kind="gateway") are listed separately in Services. A running ${product} gateway does not establish that an agent is responding.`,
        ),
      );
      if (note) out.append(text(note));
      const entries = [];
      for (const m of machines) {
        if (!m.online) {
          if (match(m.id, m.group, m.transport))
            entries.push({ m, label: "offline" });
          continue;
        }
        const runtimeResources = m.resources.filter((r) => r.kind === runtime);
        const selected = runtimeResources.filter((r) =>
          match(m.id, m.group, r.id, hermesLabel(m, r), r.unit, ...r.agents),
        );
        if (!selected.length) {
          if (showEmptyMachines && !q) entries.push({ m, label: "empty" });
          continue;
        }
        const units = runtimeResources.filter((r) => r.unit);
        const stateRoots = selected.filter((r) => r.presence !== "unconfigured");
        const linked = new Set(selected.filter((r) => r.unit));
        for (const r of stateRoots) {
          const ids = agentIds(r);
          const links = units.filter(
            (u) => u === r || u.agents.some((id) => ids.includes(id)),
          );
          for (const link of links) linked.add(link);
          entries.push({ m, r, links, label: roots });
        }
        for (const r of linked)
          if (!stateRoots.includes(r)) entries.push({ m, r, label: "User services" });
        for (const r of selected)
          if (!r.unit && r.presence === "unconfigured")
            entries.push({ m, r, label: "Connection probes" });
      }
      paginate(entries, (page) => {
        let currentMachine;
        let currentLabel;
        let section;
        for (const entry of page) {
          const { m, r, links, label } = entry;
          if (label === "offline") {
            out.append(box("warning", el("strong",
              `${m.id} · Inventory unavailable. ${cap(root)} and service states unknown.`,
            )));
            continue;
          }
          if (m.id !== currentMachine) {
            currentMachine = m.id;
            currentLabel = null;
            out.append(el("h2", m.id));
          }
          if (label === "empty") {
            out.append(text(`No ${product} entries reported on this machine.`));
            continue;
          }
          if (label !== currentLabel) {
            currentLabel = label;
            section = box("grid");
            out.append(el("h3", label), section);
          }
          const card = resource(entry);
          if (links) {
            if (!links.length) card.append(badge(`No linked ${product} service`, "warn"));
            if (links.length > 1) card.append(badge("Multiple service links · review ownership", "warn"));
            for (const u of links)
              if (u !== r) card.append(text(`Linked ${product} service: ${u.id} · ${serviceState(u)}`));
          }
          section.append(card);
        }
      }, `No matching ${product} entries reported. ${setup}`);
    } else if (tab === "Machines") {
      const matches = machines.filter((m) => match(m.id, m.group, m.transport));
      paginate(matches, (page) => grid(
        page.map((m) =>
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
              inspectMachineButton(m.id),
            ),
          )),
        "No matching machines.");
    } else if (tab === "Agents") {
      const index = new Map();
      for (const row of rows) {
        for (const id of new Set(agentIds(row.r))) {
          if (!index.has(id)) index.set(id, []);
          index.get(id).push(row);
        }
      }
      const offline = machines.filter((m) => !m.online).length;
      if (offline)
        out.append(
          text(`${offline} machines in scope are unavailable. Their agent IDs are unknown.`),
        );
      paginate(sorted(index.keys()), (page) => grid(page.map((id) => {
        const items = index.get(id);
        const hostCount = new Set(items.map(({ m }) => m.id)).size;
        const inspect = btn("Inspect agent", () => inspectAgent(id));
        inspect.setAttribute("aria-label", `Inspect agent ${id}`);
        inspect.dataset.agentId = id;
        return box("card",
          el("h3", id),
          el("small", `${items.length} matching resources across ${hostCount} reporting ${hostCount === 1 ? "machine" : "machines"}`),
          box("row", ...sorted(new Set(items.map(({ r }) => names[r.kind]))).map((name) => badge(name))),
          inspect,
        );
      })), "No matching agents reported.");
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
      paginate(services.filter(({ r }) => !filter || serviceState(r) === filter),
        (page) => grid(page.map(resource)), "No matching services reported.");
    } else if (tab === "Applications") {
      out.append(
        text(
          "Native applications keep their own sign-in and sessions. Use a new tab if embedding is blocked.",
        ),
      );
      if (kind)
        out.append(text("Product filtering includes bindings whose resource was reported in inventory."));
      const matches = apps.filter((a) => inScope(a.node) &&
        (!kind || all.some(({ r, m }) => a.node === m.id && a.resource === r.id && kind === r.kind)) &&
        match(a.name, a.node, a.resource, a.url),
      );
      paginate(matches, (page) => grid(
        page.map((a) => {
            const state = bindingState(a);
            return box(
              "card",
              el("h3", a.name),
              el("small", a.node + " / " + a.resource),
              badge(state, state === "Resource reported" ? "good" : "warn"),
              absentBindings.has(bindingKey(a))
                ? text("Check the binding against the current node policy.")
                : box("row", launch(a)),
            );
          })),
        "No matching application bindings.");
    } else {
      const outcome = $("outcome").value;
      const matching = receipts.filter((i) =>
        inScope(i.node) && (!outcome || outcome === i.outcome) &&
        match(i.node, i.id, i.action, i.outcome, i.ticket),
      );
      renderActivity(matching, preserveReading);
    }
  }
  for (const name of tabs)
    $("shell")
      .querySelector("nav")
      .append(
        btn(name, () => {
          if (tab !== name || inspectedAgent || inspectedMachine) navigate(name);
          focusContent();
        }),
      );
  select("product", "All products", Object.entries(names));
  select("finding", findings[""], Object.entries(findings).filter(([id]) => id));
  select("serviceState", "All service states", serviceStates.map((s) => [s, s]));
  select("outcome", "All outcomes", outcomes.map((s) => [s, cap(s)]));
  for (const id of filters) {
    $(id).oninput = () => {
      if (id === "group" && $("group").value && $("machine").value &&
          !fleet.some((m) => m.id === $("machine").value && m.group === $("group").value)) {
        $("machine").value = "";
      }
      if (id === "machine" && $("group").value && $("machine").value &&
          !fleet.some((m) => m.id === $("machine").value && m.group === $("group").value)) {
        $("group").value = "";
      }
      pageNumber = 1;
      updateRoute();
      render();
    };
  }
  $("resetFilters").onclick = () => {
    for (const id of filters) $(id).value = "";
    pageNumber = 1;
    updateRoute();
    render();
    $("query").focus();
  };
  $("skip").onclick = (event) => {
    event.preventDefault();
    focusContent("content");
  };
  $("manualHermes").onclick = () => manualHermes($("machine").value);
  window.addEventListener("popstate", (event) => {
    if ($("confirm").open) cancelConfirmation();
    if ($("workspace").open) $("workspace").close();
    const formerAgent = inspectedAgent;
    restoreRoute(event.state);
    if ($("shell").hidden) return;
    render();
    if (formerAgent && !inspectedAgent && tab === "Agents") {
      const opener = [...$("content").querySelectorAll("[data-agent-id]")].find(
        (b) => b.dataset.agentId === formerAgent,
      );
      if (opener) {
        opener.focus();
        return;
      }
    }
    focusContent(inspectedAgent ? "agent-detail-title" : inspectedMachine ? "machine-detail-title" : "title");
  });
  restoreRoute(history.state);
  setInterval(() => {
    if ($("shell").hidden || busy) return;
    const updated = formatReadTime();
    if ($("time").textContent !== updated) $("time").textContent = updated;
  }, 5000);
  $("refresh").onclick = () => refresh();
  $("logout").onclick = () => logout();
  $("signin").onsubmit = (e) => {
    e.preventDefault();
    if (busy) return;
    key = $("key").value.trim();
    $("key").value = "";
    if (!key) return;
    session++;
    restoreRoute(history.state);
    $("problem").textContent = "Connecting…";
    refresh();
  };
})();
