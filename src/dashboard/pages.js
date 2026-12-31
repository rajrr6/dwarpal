// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// Dashboard pages for the portal, LLM routes, plugins, observability and
// the extra settings. Loaded after app.js and uses its helpers (api, toast, cell,
// button, fill, $, el, state). Each entry of window.dwarpalPages loads its
// tab when the tab is shown. Plain JavaScript; all data goes in with
// textContent, never as HTML.
"use strict";

(() => {
  // ---- small builders ------------------------------------------------------

  function make(tag, text, cls) {
    const n = document.createElement(tag);
    if (text !== undefined && text !== null) n.textContent = String(text);
    if (cls) n.className = cls;
    return n;
  }

  // A table with these column headings, in a wrapper that scrolls
  // sideways on narrow screens; returns { table: wrapper, tbody }.
  function table(headings) {
    const t = make("table");
    const tr = make("tr");
    for (const h of headings) tr.appendChild(make("th", h));
    const thead = make("thead");
    thead.appendChild(tr);
    const tbody = make("tbody");
    t.append(thead, tbody);
    const wrap = make("div", null, "table-wrap");
    wrap.appendChild(t);
    return { table: wrap, tbody };
  }

  // A definition list from [label, value] pairs.
  function details(rows) {
    const dl = make("dl");
    for (const [k, v] of rows) dl.append(make("dt", k), make("dd", v));
    return dl;
  }

  // A labelled form field, in the same shape as the forms in index.html.
  function field(label, name, attrs) {
    const l = make("label", label);
    const i = make("input");
    i.name = name;
    for (const [k, v] of Object.entries(attrs || {})) {
      if (k === "required") i.required = Boolean(v);
      else i.setAttribute(k, v);
    }
    l.appendChild(i);
    return l;
  }

  const yesNo = (b) => (b ? "yes" : "no");
  const joinOr = (xs, empty) => (xs && xs.length ? xs.join(", ") : empty);
  const limitText = (l) => (l ? l.requests_per_second + "/s, burst " + l.burst : "");
  const splitList = (s) => s.split(",").map((x) => x.trim()).filter(Boolean);
  function date(secs) {
    const d = new Date(Number(secs) * 1000);
    return isNaN(d.getTime()) ? String(secs) : d.toISOString().slice(0, 16).replace("T", " ") + " UTC";
  }

  async function config() {
    if (!state.config) await loadConfig();
    return state.config;
  }

  // Draws into body, or shows the error there if loading fails.
  async function draw(body, build) {
    try {
      const nodes = await build();
      body.replaceChildren(...nodes);
    } catch (e) {
      if (e.message !== "unauthorized") body.replaceChildren(make("p", e.message, "error"));
    }
  }

  // ---- portal --------------------------------------------------------------

  async function portal() {
    const body = $("#portal-body");
    await draw(body, async () => {
      const c = await config();
      if (!c.portal) return [make("p", "Add a [portal] section to the config to use invites.", "muted")];

      const invites = await api("GET", "invites");
      const out = [];
      if (c.portal.public_url) out.push(make("p", "Invite links point to " + c.portal.public_url + ".", "muted"));
      const { table: t, tbody } = table(["Name", "Routes", "Rate limit", "Expires", "Status", ""]);
      fill(tbody, invites, (tr, i) => {
        cell(tr, i.name);
        cell(tr, joinOr(i.routes, "all key routes"));
        cell(tr, limitText(i.rate_limit) || "route's limit");
        cell(tr, isNaN(Date.parse(i.expires)) ? i.expires : date(Date.parse(i.expires) / 1000), "num");
        cell(tr, i.expired ? "expired" : "open", i.expired ? "bad" : "ok");
        const td = cell(tr, "");
        button(td, "Revoke", "danger", () => revoke(i.name));
      });
      if (!invites.length) out.push(make("p", "No invites yet.", "muted"));
      else out.push(t);

      out.push(make("h3", "Create an invite"));
      const f = make("form", null, "grid");
      f.append(
        field("Name (the key it creates gets this name)", "name", { required: true, pattern: "[A-Za-z0-9._\\-]{1,64}" }),
        field("Routes (comma separated, empty = all key routes)", "routes"),
        field("Requests per second (empty = route's limit)", "rps", { type: "number", step: "any", min: "0" }),
        field("Burst", "burst", { type: "number", min: "1" }),
        field("Expires in hours (empty = 72, at most 720)", "hours", { type: "number", min: "1", max: "720" }),
      );
      const actions = make("div", null, "actions");
      const submit = make("button", "Create invite");
      submit.type = "submit";
      actions.appendChild(submit);
      f.appendChild(actions);

      const notice = make("div", null, "notice");
      notice.hidden = true;

      f.addEventListener("submit", async (e) => {
        e.preventDefault();
        const req = { name: el(f, "name").value.trim(), routes: splitList(el(f, "routes").value) };
        const rps = el(f, "rps").value.trim();
        if (rps !== "") req.rate_limit = { requests_per_second: Number(rps), burst: Number(el(f, "burst").value || 1) };
        const hours = el(f, "hours").value.trim();
        if (hours !== "") req.expires_in_hours = Number(hours);
        try {
          const r = await api("POST", "invites", req);
          f.reset();
          await portal();
          // portal() redrew the page; show the link in the fresh notice.
          const n = $("#portal-body .notice");
          n.replaceChildren(
            make("strong", "Invite link for " + r.name + ":"),
            make("code", r.link),
            make("p", "Copy it now. It won't be shown again, and it works once."),
          );
          n.hidden = false;
        } catch (err) { toast(err.message, true); }
      });

      out.push(f, notice);
      return out;
    });
  }

  async function revoke(name) {
    if (!confirm("Revoke invite '" + name + "'? Its link stops working at once.")) return;
    try {
      await api("DELETE", "invites/" + encodeURIComponent(name));
      toast("Revoked " + name + ".");
      await loadConfig();
      await portal();
    } catch (e) { toast(e.message, true); }
  }

  // ---- LLM -----------------------------------------------------------------

  async function llm() {
    await draw($("#llm-body"), async () => {
      const c = await config();
      if (!c.llm) return [make("p", "No LLM routes are set up. Add an [llm] section to the config to use them.", "muted")];

      const out = [];
      if (!c.llm.routes.length) out.push(make("p", "The [llm] section has no routes.", "muted"));
      for (const r of c.llm.routes) {
        out.push(make("h3", r.route));
        out.push(details([
          ["Tokens per minute", r.tokens_per_minute || "no limit"],
          ["Max tokens per request", r.max_tokens_per_request || "no limit"],
          ["Redact", joinOr(r.redact, "nothing")],
          ["Custom redact patterns", r.redact_patterns],
        ]));
        const { table: t, tbody } = table(["Provider upstream", "Models", "Key from", "Key"]);
        fill(tbody, r.providers, (tr, p) => {
          cell(tr, p.upstream);
          cell(tr, joinOr(p.models, "any"));
          cell(tr, p.key_env || "none");
          cell(tr, p.key_set ? "set" : "missing", p.key_set ? "ok" : "bad");
        });
        out.push(t);
      }

      out.push(make("h3", "Usage"));
      const usage = await api("GET", "llm/usage");
      if (!usage.length) {
        out.push(make("p", "No LLM requests yet.", "muted"));
      } else {
        const { table: t, tbody } = table(["Route", "Consumer", "Requests", "Tokens", "Estimated", "Refused"]);
        fill(tbody, usage, (tr, u) => {
          cell(tr, u.route);
          cell(tr, u.consumer || "open route", u.consumer ? "" : "muted");
          cell(tr, u.requests, "num");
          cell(tr, u.tokens, "num");
          cell(tr, u.estimated, "num");
          cell(tr, u.refused, "num");
        });
        out.push(t);
      }
      return out;
    });
  }

  // ---- plugins ---------------------------------------------------------------

  async function plugins() {
    await draw($("#plugins-body"), async () => {
      const p = await api("GET", "plugins");
      const out = [make("p", "Calls that ran past their time limit: " + p.timeouts, p.timeouts ? "bad" : "muted")];
      if (!p.plugins.length) {
        out.push(make("p", "No plugins are loaded.", "muted"));
        return out;
      }
      const { table: t, tbody } = table(["Name", "Routes", "On request", "On response", "Fail open", "Fuel", "Timeout ms", "Calls", "Failures"]);
      fill(tbody, p.plugins, (tr, x) => {
        cell(tr, x.name);
        cell(tr, joinOr(x.routes, "all routes"));
        cell(tr, yesNo(x.on_request));
        cell(tr, yesNo(x.on_response));
        cell(tr, yesNo(x.fail_open));
        cell(tr, x.fuel, "num");
        cell(tr, x.timeout_ms, "num");
        cell(tr, x.calls, "num");
        cell(tr, x.failures, x.failures ? "num bad" : "num");
      });
      out.push(t);
      return out;
    });
  }

  // ---- settings --------------------------------------------------------------

  async function settings() {
    await draw($("#settings-more"), async () => {
      const c = await config();
      const out = [];
      if (c.metrics) {
        out.push(make("h3", "Metrics"));
        out.push(details([["Listens on", c.metrics.listen], ["HTTPS", yesNo(c.metrics.https)]]));
      }
      if (c.tracing) {
        out.push(make("h3", "Tracing"));
        out.push(details([
          ["Endpoint", c.tracing.endpoint],
          ["Service name", c.tracing.service_name],
          ["Sample ratio", c.tracing.sample_ratio],
        ]));
      }
      if (c.rate_limit_store) {
        const s = c.rate_limit_store;
        out.push(make("h3", "Rate-limit store"));
        out.push(details([
          ["Redis", s.redis],
          ["Sync every", s.sync_ms + " ms"],
          ["Key prefix", s.key_prefix],
          ["Password", yesNo(s.password)],
        ]));
      }
      const certs = await api("GET", "certificates");
      if (certs.length) {
        out.push(make("h3", "Certificates"));
        const { table: t, tbody } = table(["Listener", "Names", "Valid from", "Valid until", "Renewal"]);
        fill(tbody, certs, (tr, x) => {
          cell(tr, x.listener);
          cell(tr, joinOr(x.names, ""));
          cell(tr, date(x.not_before));
          cell(tr, date(x.not_after));
          cell(tr, x.renew_soon ? "renew soon" : "ok", x.renew_soon ? "bad" : "ok");
        });
        out.push(t);
      }
      return out;
    });
  }

  // ---- observability ---------------------------------------------------------
  //
  // Live charts of traffic, errors, rejections and latency. The admin API
  // keeps only running totals, so this page samples GET /api/stats every
  // few seconds while you are signed in and charts the change between
  // samples. History lives in this browser tab only.

  const SAMPLE_MS = 2000;
  const KEEP_MS = 15 * 60 * 1000;
  // Upper bounds of the gateway's latency buckets, in ms (src/stats.rs).
  const BOUNDS_MS = [0.5, 1, 2.5, 5, 10, 25, 50, 100, 250, 500, 1000, 2500, 5000, 10000];
  const SVG = "http://www.w3.org/2000/svg";
  // Categorical slots 1 to 3, checked for colour-blind separation on the
  // dashboard's light and dark card colours.
  const SERIES = {
    light: ["#257de0", "#f47230", "#00b894"],
    dark: ["#338ced", "#e76624", "#00a888"],
  };
  const obs = { samples: [], route: "", windowMs: 5 * 60 * 1000, busy: false, hover: null };

  function sampleNow() {
    if (obs.busy || !state.token || $("#tabs").hidden || document.hidden) return;
    obs.busy = true;
    api("GET", "stats").then((s) => {
      const routes = {};
      for (const r of s.routes) routes[r.route] = r;
      const now = Date.now();
      const last = obs.samples[obs.samples.length - 1];
      // Totals that went down mean the gateway restarted: start again.
      if (last && s.total_requests < last.total) obs.samples = [];
      obs.samples.push({ t: now, total: s.total_requests, routes });
      while (obs.samples.length && obs.samples[0].t < now - KEEP_MS) obs.samples.shift();
      if (!$("#observability").hidden) observability();
    }).catch(() => {}).finally(() => { obs.busy = false; });
  }

  // Counters of one sample, for one route or summed over all of them.
  function counters(sample, route) {
    const z = { requests: 0, ok: 0, c4: 0, c5: 0, rl: 0, auth: 0, up: 0, lat: new Array(BOUNDS_MS.length + 1).fill(0) };
    for (const [name, r] of Object.entries(sample.routes)) {
      if (route && name !== route) continue;
      z.requests += r.requests;
      z.ok += r.status_2xx + r.status_3xx;
      z.c4 += r.status_4xx;
      z.c5 += r.status_5xx;
      z.rl += r.rate_limited;
      z.auth += r.auth_failed;
      z.up += r.upstream_errors;
      (r.latency || []).forEach((n, i) => { if (i < z.lat.length) z.lat[i] += n; });
    }
    return z;
  }

  // The change between two samples, as rates and latency percentiles.
  function between(a, b, route) {
    const x = counters(a, route);
    const y = counters(b, route);
    const secs = (b.t - a.t) / 1000;
    const d = (k) => Math.max(0, y[k] - x[k]);
    const lat = y.lat.map((n, i) => Math.max(0, n - x.lat[i]));
    return {
      t: b.t, secs, requests: d("requests"),
      ok: d("ok") / secs, c4: d("c4") / secs, c5: d("c5") / secs,
      rl: d("rl") / secs, auth: d("auth") / secs, up: d("up") / secs,
      lat, p50: percentile(lat, 0.5), p95: percentile(lat, 0.95), p99: percentile(lat, 0.99),
    };
  }

  // Percentile from bucket counts, interpolated inside its bucket. Null
  // when there were no requests; the last bound when it is past it.
  function percentile(buckets, q) {
    const total = buckets.reduce((a, n) => a + n, 0);
    if (!total) return null;
    const want = q * total;
    let seen = 0;
    for (let i = 0; i < buckets.length; i++) {
      if (!buckets[i]) continue;
      if (seen + buckets[i] >= want) {
        if (i >= BOUNDS_MS.length) return BOUNDS_MS[BOUNDS_MS.length - 1];
        const lo = i ? BOUNDS_MS[i - 1] : 0;
        return lo + (BOUNDS_MS[i] - lo) * ((want - seen) / buckets[i]);
      }
      seen += buckets[i];
    }
    return BOUNDS_MS[BOUNDS_MS.length - 1];
  }

  const ms = (v) => (v === null || v === undefined ? "–" : v === 0 ? "0" : v >= 1000 ? (v / 1000).toFixed(2) + " s" : v >= 10 ? v.toFixed(0) + " ms" : v.toFixed(1) + " ms");
  const rate = (v) => (v === 0 ? "0" : v >= 10 ? v.toFixed(0) : v >= 1 ? v.toFixed(1) : v.toFixed(2)) + "/s";
  const pct = (n, d) => (d ? ((100 * n) / d).toFixed(1) + "%" : "–");
  const clock = (t) => new Date(t).toTimeString().slice(0, 8);

  function svg(tag, attrs, parent) {
    const n = document.createElementNS(SVG, tag);
    for (const [k, v] of Object.entries(attrs)) n.setAttribute(k, String(v));
    if (parent) parent.appendChild(n);
    return n;
  }

  // A rounded-up axis maximum that splits into 4 round gridline steps.
  function niceMax(v) {
    if (!(v > 0)) return 1;
    const p = Math.pow(10, Math.floor(Math.log10(v)));
    for (const m of [1, 2, 4, 8, 10]) if (m * p >= v) return m * p;
    return 10 * p;
  }

  // A line chart of points [{t, ...}] with series [{key, name}], one y axis.
  function lineChart(title, points, series, fmt, t0, t1) {
    const box = make("div", null, "chart");
    const head = make("div", null, "chart-head");
    head.appendChild(make("h3", title));
    const css = getComputedStyle(document.documentElement);
    const ink = (v) => css.getPropertyValue(v).trim();
    const colors = SERIES[matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light"];
    if (series.length > 1) {
      for (const [i, s] of series.entries()) {
        const item = make("span", null, "small");
        const sw = make("span", null, "swatch");
        // The one style set from script: the series colour (CSSOM, which
        // the page's CSP allows).
        sw.style.background = colors[i];
        item.append(sw, document.createTextNode(s.name));
        head.appendChild(item);
      }
    }
    box.appendChild(head);

    const W = Math.max(320, ($("#observability-body").clientWidth || 900));
    const H = 190;
    const m = { l: 56, r: 112, t: 12, b: 24 };
    const pw = W - m.l - m.r;
    const ph = H - m.t - m.b;
    let top = 0;
    for (const p of points) for (const s of series) if (p[s.key] !== null) top = Math.max(top, p[s.key]);
    const yMax = niceMax(top);
    const x = (t) => m.l + ((t - t0) / (t1 - t0)) * pw;
    const y = (v) => m.t + ph - (v / yMax) * ph;

    const root = svg("svg", { width: W, height: H, viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": title });
    const steps = 4;
    for (let i = 0; i <= steps; i++) {
      const v = (yMax * i) / steps;
      svg("line", { x1: m.l, x2: m.l + pw, y1: y(v), y2: y(v), stroke: ink("--line"), "stroke-width": 1 }, root);
      const lab = svg("text", { x: m.l - 8, y: y(v) + 4, "text-anchor": "end", "font-size": 11, fill: ink("--muted") }, root);
      lab.textContent = fmt(v);
    }
    for (let i = 0; i <= 4; i++) {
      const t = t0 + ((t1 - t0) * i) / 4;
      const lab = svg("text", { x: x(t), y: H - 6, "text-anchor": i === 0 ? "start" : i === 4 ? "end" : "middle", "font-size": 11, fill: ink("--muted") }, root);
      lab.textContent = clock(t);
    }
    const ends = [];
    for (const [i, s] of series.entries()) {
      let d = "";
      let pen = false;
      let last = null;
      for (const p of points) {
        const v = p[s.key];
        if (v === null) { pen = false; continue; }
        d += (pen ? "L" : "M") + x(p.t).toFixed(1) + " " + y(v).toFixed(1);
        pen = true;
        last = p;
      }
      if (d) svg("path", { d, fill: "none", stroke: colors[i], "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round" }, root);
      if (last) ends.push({ y: y(last[s.key]), name: s.name, color: colors[i], x: x(last.t), v: last[s.key] });
    }
    // Direct labels at the line ends, nudged apart so they never overlap.
    ends.sort((a, b) => a.y - b.y);
    for (let i = 1; i < ends.length; i++) if (ends[i].y - ends[i - 1].y < 13) ends[i].y = ends[i - 1].y + 13;
    // Keep them inside the plot: past the bottom, push the stack back up.
    for (let i = ends.length - 1; i >= 0; i--) {
      const floor = i === ends.length - 1 ? m.t + ph : ends[i + 1].y - 13;
      if (ends[i].y > floor) ends[i].y = floor;
    }
    for (const e of ends) {
      svg("circle", { cx: e.x, cy: y(e.v), r: 3.5, fill: e.color, stroke: ink("--card"), "stroke-width": 2 }, root);
      const lab = svg("text", { x: m.l + pw + 8, y: e.y + 4, "font-size": 11, fill: ink("--fg") }, root);
      lab.textContent = series.length > 1 ? e.name : fmt(e.v);
    }

    // Hover: a crosshair and the values at the nearest sample.
    const wrap = make("div", null, "chart-plot");
    const tip = make("div", null, "chart-tip small");
    tip.hidden = true;
    const cross = svg("line", { y1: m.t, y2: m.t + ph, stroke: ink("--muted"), "stroke-width": 1, visibility: "hidden" }, root);
    const hit = svg("rect", { x: m.l, y: m.t, width: pw, height: ph, fill: "transparent" }, root);
    // The page redraws with every sample, so the hover is remembered and
    // put back on the new chart.
    const hoverAt = (t) => {
      if (!points.length) return;
      let p = points[0];
      for (const q of points) if (Math.abs(q.t - t) < Math.abs(p.t - t)) p = q;
      cross.setAttribute("x1", x(p.t));
      cross.setAttribute("x2", x(p.t));
      cross.setAttribute("visibility", "visible");
      tip.replaceChildren(make("strong", clock(p.t)));
      for (const s of series) {
        const row = make("div", s.name + ": " + (p[s.key] === null ? "no requests" : fmt(p[s.key])));
        tip.appendChild(row);
      }
      tip.hidden = false;
      const left = x(p.t) + 12;
      tip.style.left = (left + 160 > W ? x(p.t) - 172 : left) + "px";
      tip.style.top = m.t + "px";
    };
    hit.addEventListener("mousemove", (ev) => {
      const bx = root.getBoundingClientRect();
      const t = t0 + ((ev.clientX - bx.left - m.l) / pw) * (t1 - t0);
      obs.hover = { title, t };
      hoverAt(t);
    });
    hit.addEventListener("mouseleave", () => {
      obs.hover = null;
      tip.hidden = true;
      cross.setAttribute("visibility", "hidden");
    });
    if (obs.hover && obs.hover.title === title) hoverAt(obs.hover.t);
    wrap.append(root, tip);
    box.appendChild(wrap);
    return box;
  }

  function observability() {
    const body = $("#observability-body");
    const samples = obs.samples;
    const out = [];

    const controls = make("div", null, "controls");
    const routeSel = make("select");
    routeSel.setAttribute("aria-label", "Route");
    const names = samples.length ? Object.keys(samples[samples.length - 1].routes).sort() : [];
    if (obs.route && !names.includes(obs.route)) obs.route = "";
    for (const [v, label] of [["", "All routes"], ...names.map((n) => [n, n])]) {
      const o = make("option", label);
      o.value = v;
      routeSel.appendChild(o);
    }
    routeSel.value = obs.route;
    routeSel.addEventListener("change", () => { routeSel.blur(); obs.route = routeSel.value; observability(); });
    const winSel = make("select");
    winSel.setAttribute("aria-label", "Time window");
    for (const [v, label] of [[60000, "Last minute"], [300000, "Last 5 minutes"], [900000, "Last 15 minutes"]]) {
      const o = make("option", label);
      o.value = String(v);
      winSel.appendChild(o);
    }
    winSel.value = String(obs.windowMs);
    winSel.addEventListener("change", () => { winSel.blur(); obs.windowMs = Number(winSel.value); observability(); });
    controls.append(routeSel, winSel, make("span", "Sampled every " + SAMPLE_MS / 1000 + " s while you are signed in. History stays in this tab.", "muted small"));
    out.push(controls);

    // Keep the open menu working: skip redraws while a control has focus.
    if (body.contains(document.activeElement) && document.activeElement.tagName === "SELECT") return;

    if (samples.length < 2) {
      out.push(make("p", "Collecting data. The charts appear after a few seconds.", "muted"));
      body.replaceChildren(...out);
      return;
    }
    // The window, or as much of it as this tab has seen so far.
    const t1 = samples[samples.length - 1].t;
    const t0 = Math.max(t1 - obs.windowMs, samples[0].t);
    const inWin = samples.filter((s) => s.t >= t0);
    const points = [];
    for (let i = 1; i < inWin.length; i++) points.push(between(inWin[i - 1], inWin[i], obs.route));

    out.push(lineChart("Requests per second", points,
      [{ key: "ok", name: "2xx and 3xx" }, { key: "c4", name: "4xx" }, { key: "c5", name: "5xx" }], rate, t0, t1));
    out.push(lineChart("Latency", points,
      [{ key: "p50", name: "p50" }, { key: "p95", name: "p95" }, { key: "p99", name: "p99" }], ms, t0, t1));
    out.push(lineChart("Refused and failed per second", points,
      [{ key: "rl", name: "Rate limited" }, { key: "auth", name: "Auth failed" }, { key: "up", name: "Upstream errors" }], rate, t0, t1));

    // The same window as a table, one row per route.
    const span = Math.round((t1 - t0) / 1000);
    const spanText = span >= 120 ? Math.round(span / 60) + " minutes" : span + " seconds";
    out.push(make("h3", "By route, last " + spanText));
    const first = inWin[0];
    const lastS = inWin[inWin.length - 1];
    const { table: t, tbody } = table(["Route", "Requests", "Per second", "4xx", "5xx", "p50", "p95", "p99", "Rate limited", "Auth failed", "Upstream errors"]);
    const rows = names.map((n) => ({ n, w: between(first, lastS, n) }));
    rows.push({ n: "All routes", w: between(first, lastS, "") });
    fill(tbody, rows, (tr, { n, w }) => {
      cell(tr, n, n === "All routes" ? "muted" : "");
      cell(tr, w.requests, "num");
      cell(tr, rate(w.requests / w.secs), "num");
      cell(tr, pct(w.c4 * w.secs, w.requests), "num");
      cell(tr, pct(w.c5 * w.secs, w.requests), w.c5 > 0 ? "num bad" : "num");
      cell(tr, ms(w.p50), "num");
      cell(tr, ms(w.p95), "num");
      cell(tr, ms(w.p99), "num");
      cell(tr, Math.round(w.rl * w.secs), "num");
      cell(tr, Math.round(w.auth * w.secs), "num");
      cell(tr, Math.round(w.up * w.secs), "num");
    });
    out.push(t);
    out.push(make("p", "Latency percentiles are estimated from the gateway's latency buckets. Times over 10 s show as 10 s.", "muted small"));
    body.replaceChildren(...out);
  }

  setInterval(sampleNow, SAMPLE_MS);
  sampleNow();
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => { if (!$("#observability").hidden) observability(); });
  let resizeTimer = null;
  window.addEventListener("resize", () => {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => { if (!$("#observability").hidden) observability(); }, 200);
  });

  window.dwarpalPages = { portal, llm, plugins, settings, observability };
})();
