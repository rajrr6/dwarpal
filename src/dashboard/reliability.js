// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// The dashboard's Reliability tab: reliability targets (SLOs), how much of
// each error budget is left, how fast it burns, and recent warnings.
// Loaded after app.js and uses its helpers. All data goes in with
// textContent, never as HTML.
"use strict";

(() => {
  const REFRESH_MS = 10000;
  const SVG = "http://www.w3.org/2000/svg";

  const STATES = {
    ok: ["On track", "ok"],
    slow_burn: ["Burning slowly", "warn"],
    fast_burn: ["Burning fast", "bad"],
    budget_exhausted: ["Budget used up", "bad"],
    no_data: ["No traffic yet", "muted"],
    pending: ["Waiting for a check", "muted"],
  };
  const WARNINGS = { fast_burn: "Fast burn", slow_burn: "Slow burn", budget_exhausted: "Budget used up" };

  function make(tag, text, cls) {
    const n = document.createElement(tag);
    if (text !== undefined && text !== null) n.textContent = String(text);
    if (cls) n.className = cls;
    return n;
  }
  function svg(tag, attrs, parent) {
    const n = document.createElementNS(SVG, tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, v);
    if (parent) parent.appendChild(n);
    return n;
  }
  function field(label, control, name, attrs) {
    const l = make("label", label);
    control.name = name;
    for (const [k, v] of Object.entries(attrs || {})) control.setAttribute(k, v);
    l.appendChild(control);
    return l;
  }
  function select(options) {
    const s = make("select");
    for (const [value, text] of options) {
      const o = make("option", text);
      o.value = value;
      s.appendChild(o);
    }
    return s;
  }

  const pct = (v, digits) => (v === null || v === undefined ? "–" : Number(v.toFixed(digits === undefined ? 3 : digits)) + "%");
  const rate = (b) => (b === null || b === undefined ? "–" : (b < 10 ? b.toFixed(1) : Math.round(b)) + "×");
  const ms = (v) => (v >= 1000 ? v / 1000 + " s" : v + " ms");
  const hours = (h) => (h < 1 ? Math.max(1, Math.round(h * 60)) + " min" : h < 48 ? Math.round(h) + " h" : Math.round(h / 24) + " days");
  const when = (ts) => (ts ? ts.slice(0, 16).replace("T", " ") + " UTC" : "");
  const count = (n) => (n >= 1e6 ? Number((n / 1e6).toFixed(1)) + "M" : n >= 1e4 ? Math.round(n / 1000) + "k" : Math.floor(n).toLocaleString("en-US"));
  const WINDOWS = ["5m", "30m", "1h", "6h", "3d"];

  function promise(t) {
    return pct(t.objective) + " of requests without a 5xx" + (t.latency_ms ? " in under " + ms(t.latency_ms) : "") + ", over " + t.window_days + " days";
  }
  const scopeText = (t) => (t.route ? "route " + t.route : t.project ? "project " + t.project : "all routes");

  // ---- project picker -------------------------------------------------------

  // A target belongs to the picked project when it names the project or one
  // of its routes. With all projects picked, every target shows.
  function inProject(t) {
    const routes = window.dwarpalProject ? window.dwarpalProject.routeNames() : null;
    if (!routes) return true;
    if (t.route) return routes.has(t.route);
    if (t.project) return state.project === t.project;
    return false;
  }

  let ui = null;

  async function build(body) {
    if (!state.config) await loadConfig();
    const notes = make("div");
    const cards = make("div", null, "slo-grid");
    const history = make("div");
    const form = targetForm();
    const how = make("details", null, "roles-help");
    how.append(make("summary", "How the warnings work"));
    for (const text of [
      "The error budget is the share of requests a target may get wrong: 0.1% for 99.9%. A request is bad when it is answered 5xx or, with a latency limit, takes longer than that.",
      "The burn rate is how fast the budget goes. At 1× it lasts exactly the window; at 14.4× a 30-day budget is gone in about two days.",
      "Fast burn: the last hour and the last 5 minutes both burn above 14.4×, or the last 6 hours and 30 minutes above 6×. Slow burn: the last 3 days and 6 hours above 1×. Each pair needs both windows, so a warning starts quickly and stops soon after the problem does. Rates are scaled for windows other than 30 days.",
      "Warnings are emailed with the Alerts tab's email settings, and show in the Prometheus metrics as dwarpal_slo_warning.",
    ]) how.append(make("p", text, "muted"));
    body.replaceChildren(notes, cards, how, form.title, form.form, make("h3", "Recent warnings"), history);
    ui = { notes, cards, history, form };
  }

  function targetForm() {
    const title = make("h3", "Add or edit a target");
    const form = make("form", null, "grid");
    const scope = select([]);
    form.append(
      field("Name", make("input"), "name", { required: "", pattern: "[A-Za-z0-9._\\-]{1,64}", placeholder: "checkout" }),
      field("Covers", scope, "scope"),
      field("Objective, % of requests good", make("input"), "objective", { type: "number", step: "any", min: "50", max: "99.999", value: "99.9", required: "" }),
      field("Slower than this is bad, ms (empty = only 5xx)", make("input"), "latency_ms", { type: "number", min: "1", max: "60000", placeholder: "300" }),
      field("Window, days (7 to 90)", make("input"), "window_days", { type: "number", min: "7", max: "90", value: "30", required: "" }),
      field("Fewest requests to warn", make("input"), "min_requests", { type: "number", min: "0", value: "20", required: "" }),
    );
    const mail = make("label", null, "check");
    const box = make("input");
    box.type = "checkbox";
    box.name = "email";
    box.checked = true;
    mail.append(box, document.createTextNode("Email warnings"));
    form.appendChild(mail);
    const actions = make("div", null, "actions");
    const save = make("button", "Save target");
    save.type = "submit";
    const clear = make("button", "Clear", "secondary");
    clear.type = "reset";
    actions.append(save, clear);
    form.appendChild(actions);

    // Routes and projects the picked project lets a target cover.
    function names() {
      const c = state.config;
      const keep = scope.value;
      const routes = window.dwarpalProject ? window.dwarpalProject.routeNames() : null;
      const opts = [];
      if (!routes) opts.push(["", "All routes"]);
      for (const p of c.projects) if (!routes || state.project === p.name) opts.push(["project:" + p.name, "Project " + p.name]);
      for (const r of c.routes) if (!routes || routes.has(r.name)) opts.push(["route:" + r.name, "Route " + r.name]);
      scope.replaceChildren(...select(opts).children);
      if (opts.some((o) => o[0] === keep)) scope.value = keep;
    }
    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const v = (n) => el(form, n).value;
      const t = {
        name: v("name").trim(),
        objective: Number(v("objective")),
        window_days: Number(v("window_days")),
        min_requests: Number(v("min_requests")),
        email: box.checked,
      };
      if (v("latency_ms")) t.latency_ms = Number(v("latency_ms"));
      const [kind, name] = scope.value.split(/:(.*)/);
      if (kind === "route") t.route = name;
      if (kind === "project") t.project = name;
      try {
        await api("PUT", "slos/targets/" + encodeURIComponent(t.name), t);
        toast("Target saved");
        form.reset();
        await refresh();
      } catch (e) { toast(e.message, true); }
    });
    function edit(t) {
      names();
      const set = (n, x) => { el(form, n).value = x; };
      set("name", t.name);
      scope.value = t.route ? "route:" + t.route : t.project ? "project:" + t.project : "";
      set("objective", t.objective);
      set("latency_ms", t.latency_ms || "");
      set("window_days", t.window_days);
      set("min_requests", t.min_requests);
      box.checked = t.email !== false;
      title.scrollIntoView({ behavior: "smooth" });
    }
    names();
    return { title, form, edit, names };
  }

  // The budget left over the window, as a line from 100% down, with a
  // zero line and a hover readout.
  function burndown(t) {
    const pts = t.burndown || [];
    const wrap = make("div", null, "slo-chart chart-plot");
    if (pts.length < 2) {
      wrap.appendChild(make("p", "The budget line appears after two hours of counting.", "muted small"));
      return wrap;
    }
    const css = getComputedStyle(document.documentElement);
    const ink = (v) => css.getPropertyValue(v).trim();
    const W = 320, H = 96, m = { l: 34, r: 8, t: 8, b: 18 };
    const pw = W - m.l - m.r, ph = H - m.t - m.b;
    const t1 = Date.now(), t0 = t1 - t.window_days * 86400000;
    const lo = Math.min(0, ...pts.map((p) => p[1]));
    const x = (ts) => m.l + ((ts - t0) / (t1 - t0)) * pw;
    const y = (v) => m.t + ((100 - v) / (100 - lo)) * ph;
    const root = svg("svg", { viewBox: "0 0 " + W + " " + H, width: "100%", role: "img", "aria-label": "Error budget left over the last " + t.window_days + " days" });
    for (const v of lo < 0 ? [100, 0, lo] : [100, 50, 0]) {
      svg("line", { x1: m.l, x2: m.l + pw, y1: y(v), y2: y(v), stroke: ink("--line"), "stroke-width": 1 }, root);
      svg("text", { x: m.l - 6, y: y(v) + 4, "text-anchor": "end", "font-size": 10, fill: ink("--muted") }, root).textContent = Math.round(v) + "%";
    }
    for (const [i, label] of [[0, t.window_days + " days ago"], [1, "now"]]) {
      svg("text", { x: i ? m.l + pw : m.l, y: H - 4, "text-anchor": i ? "end" : "start", "font-size": 10, fill: ink("--muted") }, root).textContent = label;
    }
    const last = pts[pts.length - 1][1];
    const color = last <= 0 ? ink("--bad") : ink("--accent");
    const d = [[pts[0][0] - 3600000, 100], ...pts].map((p, i) => (i ? "L" : "M") + x(p[0]).toFixed(1) + " " + y(p[1]).toFixed(1)).join(" ");
    svg("path", { d, fill: "none", stroke: color, "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round" }, root);
    const end = pts[pts.length - 1];
    svg("circle", { cx: x(end[0]), cy: y(end[1]), r: 4, fill: color, stroke: ink("--card"), "stroke-width": 2 }, root);
    const cross = svg("line", { y1: m.t, y2: m.t + ph, stroke: ink("--muted"), "stroke-width": 1, visibility: "hidden" }, root);
    const hit = svg("rect", { x: m.l, y: 0, width: pw, height: H, fill: "transparent" }, root);
    const tip = make("div", null, "chart-tip small");
    tip.hidden = true;
    hit.addEventListener("pointermove", (ev) => {
      const box = root.getBoundingClientRect();
      const at = t0 + ((ev.clientX - box.left) * (W / box.width) - m.l) / pw * (t1 - t0);
      let best = pts[0];
      for (const p of pts) if (Math.abs(p[0] - at) < Math.abs(best[0] - at)) best = p;
      cross.setAttribute("x1", x(best[0]));
      cross.setAttribute("x2", x(best[0]));
      cross.setAttribute("visibility", "visible");
      tip.textContent = new Date(best[0]).toISOString().slice(0, 13).replace("T", " ") + ":00 UTC · " + pct(best[1], 1) + " left";
      tip.hidden = false;
      tip.style.left = Math.min(box.width - 180, Math.max(0, (x(best[0]) / W) * box.width - 90)) + "px";
      tip.style.top = "-34px";
    });
    hit.addEventListener("pointerleave", () => { tip.hidden = true; cross.setAttribute("visibility", "hidden"); });
    wrap.append(root, tip);
    return wrap;
  }

  function card(t) {
    const c = make("div", null, "project-card slo-card");
    const [stateText, cls] = STATES[t.state] || [t.state, ""];
    const head = make("div", null, "project-card-head");
    head.append(make("h3", t.name), make("span", stateText, "pill " + cls));
    c.append(head, make("p", promise(t) + " · " + scopeText(t), "muted small"));

    const left = t.budget_remaining;
    const big = make("div", null, "slo-budget");
    big.append(make("span", left === null || left === undefined ? "–" : pct(Math.max(left, -999), 1), "value" + (left !== null && left <= 0 ? " bad" : "")), make("span", " of the error budget left", "muted"));
    const meter = make("div", null, "meter");
    meter.setAttribute("role", "meter");
    meter.setAttribute("aria-valuemin", "0");
    meter.setAttribute("aria-valuemax", "100");
    meter.setAttribute("aria-valuenow", String(Math.max(0, Math.min(100, left || 0))));
    meter.setAttribute("aria-label", "Error budget left");
    const fillBar = make("span", null, cls === "bad" ? "bad" : cls === "warn" ? "warn" : "");
    fillBar.style.width = Math.max(0, Math.min(100, left === null || left === undefined ? 100 : left)) + "%";
    meter.appendChild(fillBar);
    c.append(big, meter);

    const nums = make("div", null, "project-nums");
    const num = (value, label, bad) => { const d = make("div"); d.append(make("div", value, "value" + (bad ? " bad" : "")), make("div", label, "label")); nums.appendChild(d); };
    num(pct(t.achieved), "good so far");
    num(count(t.bad) + " / " + count(t.allowed_bad), "bad requests / allowed");
    num(t.exhausts_in_hours ? hours(t.exhausts_in_hours) : "–", "until used up at last hour's rate", t.exhausts_in_hours && t.exhausts_in_hours < 72);
    c.appendChild(nums);

    const burns = make("p", null, "small");
    burns.appendChild(make("span", "Burn rate ", "muted"));
    burns.appendChild(document.createTextNode(WINDOWS.map((w) => w + " " + rate(t.burn[w])).join(" · ")));
    c.appendChild(burns);
    c.appendChild(burndown(t));
    const firing = Object.entries(t.firing || {});
    if (firing.length) c.appendChild(make("p", firing.map(([w, since]) => WARNINGS[w] + " since " + when(since)).join("; "), "bad small"));
    if (t.counting_since && Date.parse(t.counting_since) > Date.now() - (t.window_days - 1) * 86400000) {
      c.appendChild(make("p", "Counting since " + when(t.counting_since) + ": until a whole window is counted, the budget is the share of what has been seen.", "muted small"));
    }
    const actions = make("div", null, "detail-actions");
    button(actions, "Edit", "secondary", () => ui.form.edit(t));
    button(actions, "Delete", "danger", async () => {
      if (!confirm("Delete the reliability target " + t.name + "? Its counts go with it.")) return;
      try {
        await api("DELETE", "slos/targets/" + encodeURIComponent(t.name));
        toast("Target deleted");
        await refresh();
      } catch (e) { toast(e.message, true); }
    });
    c.appendChild(actions);
    return c;
  }

  function drawNotes(box, d) {
    const n = [];
    if (!d.email) n.push(make("p", "Email is off: warnings are only logged and listed here. Set up email on the Alerts tab's config ([alerts.email]) to get them in your inbox.", "muted"));
    if (!d.state_file && d.targets.length) n.push(make("p", "Counts are kept in memory, so a restart starts every budget over. Set state_file in the [slo] section of the config to keep them.", "muted"));
    if (d.store && d.store.error) n.push(make("p", d.store.error, "error"));
    if (d.shared && d.targets.length) n.push(d.shared.error ? make("p", d.shared.error, "error") : make("p", "Counts are shared with the site's other gateways, so each budget covers the whole site.", "muted"));
    box.replaceChildren(...n);
  }

  function drawCards(box, d) {
    const shown = d.targets.filter(inProject);
    const hidden = d.targets.length - shown.length;
    const nodes = shown.map(card);
    if (!shown.length) nodes.push(make("p", (hidden ? "No targets for this project yet." : "No reliability targets yet.") + " Add one below, such as 99.9% of requests in under 300 ms over 30 days.", "muted"));
    box.replaceChildren(...nodes);
    if (hidden) box.appendChild(make("p", hidden + (hidden === 1 ? " target" : " targets") + " outside this project not shown.", "muted"));
  }

  function drawHistory(box, d) {
    const shown = d.history.filter((h) => {
      const t = d.targets.find((x) => x.name === h.target);
      return !t || inProject(t);
    });
    if (!shown.length) { box.replaceChildren(make("p", "No warnings since the gateway started.", "muted")); return; }
    const wrap = make("div", null, "table-wrap");
    const table = make("table");
    const tr = make("tr");
    for (const h of ["Time", "Target", "Warning", "Budget left", "Burn rate", "Email"]) tr.appendChild(make("th", h));
    const thead = make("thead");
    thead.appendChild(tr);
    const tbody = make("tbody");
    table.append(thead, tbody);
    wrap.appendChild(table);
    fill(tbody, shown, (row, h) => {
      cell(row, when(h.ts));
      cell(row, h.target);
      cell(row, WARNINGS[h.warning] + (h.change === "resolved" ? " ended" : " started"), h.change === "resolved" ? "ok" : h.warning === "slow_burn" ? "warn" : "bad");
      cell(row, pct(h.budget_remaining, 1), "num");
      cell(row, h.warning === "budget_exhausted" ? "" : rate(h.burn_long) + " / " + rate(h.burn_short));
      cell(row, h.delivery, h.delivery.startsWith("failed") ? "bad" : "");
    });
    box.replaceChildren(wrap);
  }

  async function refresh() {
    if (!ui) return;
    const d = await api("GET", "slos");
    const picked = window.dwarpalProject ? window.dwarpalProject.routeNames() : null;
    for (const [part, data, draw] of [["notes", [d.email, d.state_file, d.store, d.shared, d.targets.length > 0], drawNotes], ["cards", d.targets, drawCards], ["history", d.history, drawHistory]]) {
      const key = JSON.stringify([state.project, picked && [...picked], data]);
      if (ui[part].dataset.key === key) continue;
      draw(ui[part], d);
      ui[part].dataset.key = key;
    }
  }

  async function reliability() {
    const body = $("#reliability-body");
    try {
      if (!ui) await build(body);
      ui.form.names();
      await refresh();
    } catch (e) {
      if (e.message !== "unauthorized") {
        ui = null;
        body.replaceChildren(make("p", e.message, "error"));
      }
    }
  }

  setInterval(() => {
    if (ui && state.token && !$("#reliability").hidden) refresh().catch(() => {});
  }, REFRESH_MS);

  window.dwarpalPages.reliability = reliability;
})();
