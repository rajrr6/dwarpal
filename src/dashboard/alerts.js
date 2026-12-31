// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// The dashboard's Alerts tab: email settings, rules and recent alerts.
// Loaded after app.js and pages.js and uses app.js's helpers. All data goes
// in with textContent, never as HTML.
"use strict";

(() => {
  const REFRESH_MS = 5000;

  // How each metric is named, its unit, and whether it is about upstreams
  // or needs a minimum number of requests.
  const METRICS = {
    error_rate: { name: "Error rate (5xx)", unit: "%", min: true },
    client_error_rate: { name: "Client error rate (4xx)", unit: "%", min: true },
    latency_p95_ms: { name: "p95 latency", unit: "ms", min: true },
    latency_p99_ms: { name: "p99 latency", unit: "ms", min: true },
    requests_per_second: { name: "Requests per second", unit: "per second" },
    rate_limited: { name: "Rate-limited requests", unit: "requests" },
    auth_failed: { name: "Auth failures", unit: "requests" },
    upstream_errors: { name: "Upstream errors", unit: "requests" },
    unhealthy_targets: { name: "Unhealthy upstream targets", unit: "targets", upstream: true },
  };
  const STATES = { ok: ["ok", "ok"], firing: ["firing", "bad"], no_data: ["not enough data", "muted"], pending: ["waiting for a check", "muted"] };
  const KINDS = { firing: ["fired", "bad"], reminder: ["still firing", "bad"], resolved: ["resolved", "ok"], test: ["test", "muted"] };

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

  function select(options) {
    const s = make("select");
    for (const [value, text] of options) {
      const o = make("option", text);
      o.value = value;
      s.appendChild(o);
    }
    return s;
  }

  const trim = (v) => String(Math.round(v * 100) / 100);
  function value(metric, v) {
    if (v === null || v === undefined) return "–";
    if (metric.endsWith("_rate")) return trim(v) + "%";
    if (metric.startsWith("latency")) return trim(v) + " ms";
    if (metric === "requests_per_second") return trim(v) + "/s";
    return trim(v);
  }
  const span = (s) => (s % 3600 === 0 ? s / 3600 + " h" : s % 60 === 0 ? s / 60 + " min" : s + " s");
  const when = (ts) => (ts ? ts.slice(0, 19).replace("T", " ") + " UTC" : "");
  const metricName = (m) => (METRICS[m] ? METRICS[m].name : m);

  // ---- project picker -------------------------------------------------------

  // The picked project's route names, or null for all projects (also when
  // the dashboard has no project picker).
  const projectRoutes = () => (window.dwarpalProject ? window.dwarpalProject.routeNames() : null);

  // Whether a route or an upstream is part of the picked project. An
  // upstream is when one of the project's routes uses it. An empty name
  // means all of them, which belongs to no single project.
  function inProject(route, upstream) {
    const routes = projectRoutes();
    if (!routes) return true;
    if (upstream) return state.config.routes.some((r) => r.upstream === upstream && routes.has(r.name));
    return Boolean(route) && routes.has(route);
  }

  function eventInProject(h) {
    const [kind, name] = h.scope.split(" ");
    return inProject(kind === "route" ? name : "", kind === "upstream" ? name : "");
  }

  // Says what the picked project leaves out, so a firing rule that covers
  // everything is not missed.
  function hiddenNote(rules) {
    const hidden = rules.filter((r) => !inProject(r.route, r.upstream));
    if (!hidden.length) return [];
    const firing = hidden.filter((r) => r.state === "firing").length;
    const text = hidden.length + (hidden.length === 1 ? " rule" : " rules") + " outside this project not shown" + (firing ? ", " + firing + " firing" : "") + ". Pick all projects to see " + (hidden.length === 1 ? "it." : "them.");
    return [make("p", text, firing ? "error" : "muted")];
  }

  // The parts of the tab that refresh on their own. The form is built once,
  // so a refresh never clears what someone is typing.
  let ui = null;

  async function build(body) {
    if (!state.config) await loadConfig();
    const email = make("div");
    const rules = make("div");
    const history = make("div");
    const form = ruleForm();
    body.replaceChildren(
      make("h3", "Email"), email,
      make("h3", "Rules"), rules,
      form.title, form.form,
      make("h3", "Recent alerts"), history,
    );
    ui = { email, rules, history, form };
  }

  function ruleForm() {
    const title = make("h3", "Add or edit a rule");
    const form = make("form", null, "grid");
    const metric = select(Object.entries(METRICS).map(([k, m]) => [k, m.name]));
    const route = select([]);
    const upstream = select([]);
    const limitLabel = field("Threshold", make("input"), "limit", { type: "number", step: "any", min: "0", required: "" });
    const routeLabel = field("Route", route, "route");
    const upLabel = field("Upstream", upstream, "upstream");
    const minLabel = field("Fewest requests to judge", make("input"), "min_requests", { type: "number", min: "0", value: "20", required: "" });
    const winLabel = field("Window, seconds (30 to 3600)", make("input"), "window_secs", { type: "number", min: "30", max: "3600", value: "300", required: "" });
    form.append(
      field("Name", make("input"), "name", { required: "", pattern: "[A-Za-z0-9._\\-]{1,64}", placeholder: "high-errors" }),
      field("Metric", metric, "metric"),
      field("Fire when it is", select([["above", "above"], ["below", "below"]]), "cmp"),
      limitLabel, routeLabel, upLabel, winLabel, minLabel,
      field("Remind every, minutes (0 = never)", make("input"), "repeat_minutes", { type: "number", min: "0", max: "10080", value: "0", required: "" }),
    );
    const actions = make("div", null, "actions");
    const save = make("button", "Save rule");
    save.type = "submit";
    const clear = make("button", "Clear", "secondary");
    clear.type = "reset";
    actions.append(save, clear);
    form.appendChild(actions);

    // Shows only the fields the metric uses.
    function sync() {
      const m = METRICS[metric.value];
      limitLabel.firstChild.textContent = "Threshold (" + m.unit + ")";
      routeLabel.hidden = Boolean(m.upstream);
      upLabel.hidden = !m.upstream;
      winLabel.hidden = Boolean(m.upstream);
      minLabel.hidden = !m.min;
      // In a project, a rule must name one of its routes or upstreams.
      const one = Boolean(projectRoutes());
      route.required = one && !m.upstream;
      upstream.required = one && Boolean(m.upstream);
    }
    function names() {
      const c = state.config;
      const keep = [route.value, upstream.value];
      const options = (sel, all, list, kept) => {
        const every = projectRoutes() ? [] : [["", all]];
        sel.replaceChildren(...select([...every, ...list.map((x) => [x.name, x.name])]).children);
        if (list.some((x) => x.name === kept)) sel.value = kept;
      };
      options(route, "all routes", c.routes.filter((r) => inProject(r.name, "")), keep[0]);
      options(upstream, "all upstreams", c.upstreams.filter((u) => inProject("", u.name)), keep[1]);
      sync();
    }
    metric.addEventListener("change", sync);
    form.addEventListener("reset", () => setTimeout(sync));
    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const v = (n) => el(form, n).value;
      const m = METRICS[metric.value];
      const rule = {
        name: v("name").trim(),
        metric: metric.value,
        [v("cmp")]: Number(v("limit")),
        window_secs: Number(v("window_secs")),
        min_requests: Number(v("min_requests")),
        repeat_minutes: Number(v("repeat_minutes")),
      };
      if (m.upstream) rule.upstream = upstream.value;
      else rule.route = route.value;
      try {
        await api("PUT", "alerts/rules/" + encodeURIComponent(rule.name), rule);
        toast("Rule saved");
        form.reset();
        await refresh();
      } catch (e) { toast(e.message, true); }
    });
    function edit(r) {
      names();
      const set = (n, x) => { el(form, n).value = x; };
      set("name", r.name);
      metric.value = r.metric;
      const below = r.below !== undefined && r.below !== null;
      set("cmp", below ? "below" : "above");
      set("limit", below ? r.below : r.above);
      route.value = r.route || "";
      upstream.value = r.upstream || "";
      for (const k of ["window_secs", "min_requests", "repeat_minutes"]) set(k, r[k] || 0);
      sync();
      title.scrollIntoView({ behavior: "smooth" });
    }
    names();
    sync();
    return { title, form, edit, names };
  }

  function drawEmail(box, d) {
    const e = d.email;
    if (!e) {
      box.replaceChildren(make("p", "Email is off: alerts are only logged and listed here. Add an [alerts.email] section to the config file and reload it to turn email on.", "muted"));
      return;
    }
    const dl = make("dl");
    const security = { starttls: "STARTTLS", tls: "TLS", none: "no encryption" }[e.security] || e.security;
    const rows = [["To", e.to.join(", ")], ["From", e.from], ["SMTP server", e.smtp_host + ":" + e.smtp_port + ", " + security]];
    if (e.username) rows.push(["Signs in as", e.username]);
    for (const [k, v] of rows) dl.append(make("dt", k), make("dd", v));
    const nodes = [dl];
    if (e.password_set === false) nodes.push(make("p", "The environment variable named by password_env is not set, so email cannot be sent.", "error"));
    const p = make("p");
    button(p, "Send a test email", "secondary", async (ev) => {
      const b = ev.currentTarget;
      b.disabled = true;
      try {
        const r = await api("POST", "alerts/test");
        toast("Test email " + r.delivery);
      } catch (err) { toast("Test email failed: " + err.message, true); }
      b.disabled = false;
      refresh();
    });
    nodes.push(p);
    box.replaceChildren(...nodes);
  }

  function drawRules(box, d) {
    const shown = d.rules.filter((r) => inProject(r.route, r.upstream));
    const note = hiddenNote(d.rules);
    if (!shown.length) { box.replaceChildren(make("p", (note.length ? "No rules for this project yet." : "No rules yet.") + " Add one below.", "muted"), ...note); return; }
    const { wrap, tbody } = table(["Name", "Watches", "Fires when", "Now", "State", ""]);
    fill(tbody, shown, (tr, r) => {
      const m = METRICS[r.metric] || {};
      cell(tr, r.name);
      cell(tr, metricName(r.metric) + ", " + (m.upstream ? r.upstream || "all upstreams" : r.route || "all routes"));
      const below = r.below !== undefined && r.below !== null;
      cell(tr, (below ? "below " + value(r.metric, r.below) : "above " + value(r.metric, r.above)) + (m.upstream ? "" : " over " + span(r.window_secs)));
      cell(tr, value(r.metric, r.value), "num");
      const [text, cls] = STATES[r.state] || [r.state, ""];
      cell(tr, r.since ? text + " since " + r.since.slice(11, 16) + " UTC" : text, cls);
      const td = cell(tr, "");
      button(td, "Edit", "secondary", () => ui.form.edit(r));
      button(td, "Delete", "danger", async () => {
        if (!confirm("Delete the alert rule " + r.name + "?")) return;
        try {
          await api("DELETE", "alerts/rules/" + encodeURIComponent(r.name));
          toast("Rule deleted");
          await refresh();
        } catch (e) { toast(e.message, true); }
      });
    });
    box.replaceChildren(wrap, ...note);
  }

  function drawHistory(box, d) {
    const shown = d.history.filter(eventInProject);
    if (!shown.length) { box.replaceChildren(make("p", "Nothing has fired" + (projectRoutes() ? " for this project" : "") + " since the gateway started.", "muted")); return; }
    const { wrap, tbody } = table(["Time", "Rule", "What", "Value", "Email"]);
    fill(tbody, shown, (tr, h) => {
      cell(tr, when(h.ts));
      cell(tr, h.kind === "test" ? "" : h.rule);
      const [text, cls] = KINDS[h.kind] || [h.kind, ""];
      cell(tr, text, cls);
      cell(tr, h.kind === "test" ? "" : metricName(h.metric) + " " + value(h.metric, h.value) + " on " + h.scope);
      cell(tr, h.delivery, h.delivery.startsWith("failed") ? "bad" : "");
    });
    box.replaceChildren(wrap);
  }

  async function refresh() {
    if (!ui) return;
    const d = await api("GET", "alerts");
    // Redraw a part only when its data or the picked project changed, so
    // buttons keep focus.
    const picked = projectRoutes();
    for (const [part, data, draw] of [["email", d.email, drawEmail], ["rules", d.rules, drawRules], ["history", d.history, drawHistory]]) {
      const key = JSON.stringify([picked && [...picked], data]);
      if (ui[part].dataset.key === key) continue;
      draw(ui[part], d);
      ui[part].dataset.key = key;
    }
  }

  async function alerts() {
    const body = $("#alerts-body");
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
    if (ui && state.token && !$("#alerts").hidden) refresh().catch(() => {});
  }, REFRESH_MS);

  window.dwarpalPages.alerts = alerts;
})();
