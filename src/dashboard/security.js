// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// The dashboard's Security tab: attacks seen in the traffic, by client and
// kind, and the attack detection settings. Loaded after app.js and uses its
// helpers. All data goes in with textContent, never as HTML.
"use strict";

(() => {
  const REFRESH_MS = 5000;

  function make(tag, text, cls) {
    const n = document.createElement(tag);
    if (text !== undefined && text !== null) n.textContent = String(text);
    if (cls) n.className = cls;
    return n;
  }

  function table(headings) {
    const wrap = make("div", null, "table-wrap");
    const t = make("table");
    const tr = make("tr");
    for (const h of headings) tr.appendChild(make("th", h));
    const thead = make("thead");
    thead.appendChild(tr);
    const tbody = make("tbody");
    t.append(thead, tbody);
    wrap.appendChild(t);
    return { wrap, tbody };
  }

  function field(label, control, name, attrs) {
    const l = make("label", label);
    control.name = name;
    for (const [k, v] of Object.entries(attrs || {})) control.setAttribute(k, v);
    l.appendChild(control);
    return l;
  }

  const when = (ts) => (ts ? ts.slice(0, 19).replace("T", " ") + " UTC" : "");
  const projectRoutes = () => (window.dwarpalProject ? window.dwarpalProject.routeNames() : null);
  const inProject = (i) => {
    const routes = projectRoutes();
    return !routes || i.routes.some((r) => routes.has(r));
  };

  let ui = null;
  let kindFilter = "";

  function build(body) {
    const summary = make("div", null, "cards");
    const status = make("div");
    const filter = make("select");
    filter.addEventListener("change", () => { kindFilter = filter.value; ui.incidents.dataset.key = ""; refresh(); });
    const heading = make("h3", "Attacks seen", "with-control");
    heading.appendChild(field("Show", filter, "kind"));
    const incidents = make("div");
    const kinds = make("div");
    const blocked = make("div");
    const blockForm = blockFormBuild();
    const settings = settingsForm();
    body.replaceChildren(
      status, summary,
      heading, incidents,
      make("h3", "Blocked addresses"), blocked, blockForm,
      make("h3", "What is checked"), kinds,
      make("h3", "Settings"), settings.form,
    );
    ui = { status, summary, filter, incidents, kinds, blocked, settings };
  }

  // Blocks an address by hand.
  function blockFormBuild() {
    const form = make("form", null, "grid");
    form.append(
      field("Address", make("input"), "ip", { required: "", placeholder: "203.0.113.7" }),
      field("Minutes", make("input"), "minutes", { type: "number", min: "1", max: "43200", value: "60", required: "" }),
      field("Reason", make("input"), "reason", { maxlength: "200", placeholder: "optional" }),
    );
    const actions = make("div", null, "actions");
    const go = make("button", "Block");
    go.type = "submit";
    actions.appendChild(go);
    form.appendChild(actions);
    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      try {
        const r = await api("POST", "attacks/blocks", { ip: el(form, "ip").value.trim(), minutes: Number(el(form, "minutes").value), reason: el(form, "reason").value });
        toast(r.ip + " blocked until " + when(r.until));
        form.reset();
        await refresh();
      } catch (e) { toast(e.message, true); }
    });
    return form;
  }

  function drawBlocked(box, d) {
    const list = d.blocked || [];
    if (!list.length) { box.replaceChildren(make("p", "No address is blocked.", "muted")); return; }
    const { wrap, tbody } = table(["Address", "Why", "Since", "Until", "Refused", ""]);
    fill(tbody, list, (tr, b) => {
      cell(tr, b.client_ip, "mono");
      cell(tr, b.attack ? nameOf(d, b.attack) : b.reason);
      cell(tr, when(b.since));
      cell(tr, when(b.until));
      cell(tr, b.refused, "num");
      const td = cell(tr, "");
      button(td, "Unblock", "secondary", async () => {
        try {
          await api("DELETE", "attacks/blocks/" + b.client_ip);
          toast(b.client_ip + " unblocked");
          await refresh();
        } catch (e) { toast(e.message, true); }
      });
    });
    box.replaceChildren(wrap);
  }

  function settingsForm() {
    const form = make("form", null, "grid");
    const check = make("input");
    check.type = "checkbox";
    const sig = make("label", null, "check");
    check.name = "signatures";
    sig.append(check, document.createTextNode("Look inside requests for attack patterns"));
    const num = (label, name, min, max) => field(label, make("input"), name, { type: "number", min, max, required: "" });
    form.append(
      sig,
      num("Auth failures from one client per window (0 off)", "brute_force", "0", "10000000"),
      num("404s from one client per window (0 off)", "scan", "0", "10000000"),
      num("Requests from one client per window (0 off)", "flood", "0", "10000000"),
      num("Window, seconds (10 to 3600)", "window_secs", "10", "3600"),
      num("Seconds between attack emails (10 to 86400)", "email_every_secs", "10", "86400"),
      num("Report an ongoing attack again after, minutes (0 never)", "repeat_minutes", "0", "10080"),
      field("Never report these addresses (comma separated, CIDR allowed)", make("input"), "ignore_ips", { placeholder: "10.0.0.0/8, 192.0.2.10" }),
    );
    const actions = make("div", null, "actions");
    const save = make("button", "Save");
    save.type = "submit";
    actions.appendChild(save);
    const off = make("button", "Turn off", "danger");
    off.type = "button";
    off.addEventListener("click", async () => {
      if (!confirm("Turn off attack detection? Attacks will no longer be reported.")) return;
      try {
        await api("DELETE", "attacks");
        toast("Attack detection turned off");
        await refresh(true);
      } catch (e) { toast(e.message, true); }
    });
    actions.appendChild(off);
    form.appendChild(actions);

    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const n = (k) => Number(el(form, k).value);
      const body = {
        signatures: check.checked,
        brute_force: n("brute_force"),
        scan: n("scan"),
        flood: n("flood"),
        window_secs: n("window_secs"),
        email_every_secs: n("email_every_secs"),
        repeat_minutes: n("repeat_minutes"),
        ignore_ips: list(el(form, "ignore_ips").value),
      };
      try {
        await api("PUT", "attacks", body);
        toast("Attack detection saved");
        await refresh(true);
      } catch (e) { toast(e.message, true); }
    });

    function load(s, enabled) {
      off.hidden = !enabled;
      save.textContent = enabled ? "Save" : "Turn on";
      check.checked = s.signatures;
      for (const k of ["brute_force", "scan", "flood", "window_secs", "email_every_secs", "repeat_minutes"]) el(form, k).value = s[k];
      el(form, "ignore_ips").value = (s.ignore_ips || []).join(", ");
    }
    return { form, load };
  }

  const DEFAULTS = { signatures: true, brute_force: 20, scan: 50, flood: 3000, window_secs: 60, email_every_secs: 300, repeat_minutes: 60, ignore_ips: [] };

  function drawStatus(box, d) {
    if (!d.enabled) {
      box.replaceChildren(make("p", "Attack detection is off. Press Turn on below to start watching the traffic for attacks.", "muted"));
      return;
    }
    const nodes = [];
    if (!d.email) nodes.push(make("p", "Email is off: attacks are only logged and listed here. Add an [alerts.email] section to the config file and reload it to get them by mail.", "error"));
    const e = d.last_email;
    if (e && e.at) {
      const failed = e.delivery.startsWith("failed");
      nodes.push(make("p", "Last attack email: " + when(e.at) + ", " + e.incidents + (e.incidents === 1 ? " attack, " : " attacks, ") + e.delivery + ".", failed ? "error" : "muted"));
    }
    nodes.push(make("p", "The settings below are the global policy's. Projects can watch their routes with their own settings, and block attackers, on the Policies tab.", "muted"));
    nodes.push(make("p", "Requests are handled as usual unless a policy blocks the client. Detection catches the common attacks that show in a request's path, query and headers, not every attack.", "muted"));
    box.replaceChildren(...nodes);
  }

  function card(label, value, cls) {
    const c = make("div", null, "card");
    c.append(make("div", label, "label"), make("div", value, "value" + (cls ? " " + cls : "")));
    return c;
  }

  function drawSummary(box, d) {
    const shown = d.incidents.filter(inProject);
    const clients = new Set(shown.map((i) => i.client_ip)).size;
    const high = shown.filter((i) => severityOf(d, i.attack) === "high").length;
    const passed = shown.filter((i) => i.passed).length;
    box.replaceChildren(
      card("Attacks", shown.length),
      card("Attacking clients", clients),
      card("High severity", high, high ? "bad" : ""),
      card("Answered 2xx", passed, passed ? "bad" : ""),
    );
  }

  const severityOf = (d, attack) => (d.kinds.find((k) => k.attack === attack) || {}).severity || "low";
  const nameOf = (d, attack) => (d.kinds.find((k) => k.attack === attack) || {}).name || attack;

  function drawFilter(sel, d) {
    const keep = kindFilter;
    const opts = [["", "All attacks"], ...d.kinds.map((k) => [k.attack, k.name])];
    sel.replaceChildren(...opts.map(([v, t]) => { const o = make("option", t); o.value = v; return o; }));
    sel.value = keep;
  }

  function drawIncidents(box, d) {
    const all = d.incidents.filter(inProject);
    const shown = all.filter((i) => !kindFilter || i.attack === kindFilter);
    const nodes = [];
    if (!shown.length) {
      nodes.push(make("p", d.enabled ? "No attacks seen" + (projectRoutes() ? " on this project's routes" : "") + " in the last day." : "Nothing yet: attack detection is off.", "muted"));
    } else {
      const { wrap, tbody } = table(["Last seen", "Attack", "Client", "Requests", "Routes", "Example", "Answered"]);
      fill(tbody, shown, (tr, i) => {
        cell(tr, when(i.last_seen));
        const sev = severityOf(d, i.attack);
        const td = cell(tr, nameOf(d, i.attack), sev === "high" ? "bad" : "");
        td.title = (d.kinds.find((k) => k.attack === i.attack) || {}).advice || "";
        cell(tr, i.client_ip);
        cell(tr, i.hits, "num");
        cell(tr, i.routes.join(", "));
        const ex = cell(tr, i.example.method + " " + i.example.target, "mono");
        ex.title = [i.example.matched, i.example.user_agent && "user-agent: " + i.example.user_agent].filter(Boolean).join("\n");
        cell(tr, i.example.status + (i.passed ? " (got through)" : "") + (i.blocked_until ? ", blocked" : ""), i.passed ? "bad" : "");
      });
      nodes.push(wrap);
    }
    if (d.incident_count > d.incidents.length) nodes.push(make("p", "Showing the " + d.incidents.length + " most recent of " + d.incident_count + ".", "muted"));
    const outside = projectRoutes() ? d.incidents.length - all.length : 0;
    if (outside) nodes.push(make("p", outside + (outside === 1 ? " attack" : " attacks") + " outside this project, or on no route, not shown. Pick all projects to see them.", "muted"));
    box.replaceChildren(...nodes);
  }

  function drawKinds(box, d) {
    const { wrap, tbody } = table(["Attack", "Severity", "Requests since start", "What it means"]);
    fill(tbody, d.kinds, (tr, k) => {
      cell(tr, k.name);
      cell(tr, k.severity, k.severity === "high" ? "bad" : "");
      cell(tr, k.requests, "num");
      cell(tr, k.advice, "muted");
    });
    box.replaceChildren(wrap);
  }

  async function refresh(settingsToo) {
    if (!ui) return;
    const d = await api("GET", "attacks");
    if (settingsToo || !ui.settings.loaded) {
      ui.settings.load(d.settings || DEFAULTS, d.enabled);
      ui.settings.loaded = true;
    }
    const picked = projectRoutes();
    for (const [part, data, draw] of [
      ["status", [d.enabled, d.email, d.last_email], drawStatus],
      ["summary", d.incidents, drawSummary],
      ["filter", d.kinds.length, drawFilter],
      ["incidents", [kindFilter, d.incidents, d.incident_count], drawIncidents],
      ["kinds", d.kinds, drawKinds],
      ["blocked", d.blocked, drawBlocked],
    ]) {
      const key = JSON.stringify([picked && [...picked], data]);
      if (ui[part].dataset.key === key) continue;
      draw(ui[part], d);
      ui[part].dataset.key = key;
    }
  }

  async function security() {
    const body = $("#security-body");
    try {
      if (!ui) build(body);
      await refresh();
    } catch (e) {
      if (e.message !== "unauthorized") {
        ui = null;
        body.replaceChildren(make("p", e.message, "error"));
      }
    }
  }

  setInterval(() => {
    if (ui && state.token && !$("#security").hidden) refresh().catch(() => {});
  }, REFRESH_MS);

  window.dwarpalPages.security = security;
})();
