// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// The response cache in the dashboard: a "Response cache" section in the
// route form (saved with the route, in the same PUT /api/routes/<name>),
// and a panel on the Routes tab with each cached route's hit rate and size
// and buttons to clear it. Loaded after app.js and uses its helpers. All
// data goes in with textContent, never as HTML.
"use strict";

(() => {
  const REFRESH_MS = 10000;
  const form = document.querySelector("#route-form");
  const shaping = window.dwarpalShaping;
  if (!form || !shaping) return;

  function make(tag, text, cls) {
    const n = document.createElement(tag);
    if (text !== undefined && text !== null) n.textContent = String(text);
    if (cls) n.className = cls;
    return n;
  }
  const list = (s) => s.split(",").map((x) => x.trim()).filter(Boolean);
  const size = (n) => (n >= 1073741824 ? +(n / 1073741824).toFixed(1) + " GB" : n >= 1048576 ? +(n / 1048576).toFixed(1) + " MB" : n >= 1024 ? +(n / 1024).toFixed(1) + " KB" : n + " B");
  const secs = (s) => (s % 86400 === 0 ? s / 86400 + " d" : s % 3600 === 0 ? s / 3600 + " h" : s % 60 === 0 ? s / 60 + " min" : s + " s");
  const DEFAULT_STATUSES = "200, 203, 204, 300, 301, 308, 404, 410";

  // ---- the route form ----------------------------------------------------------

  const box = make("details", null, "shaping cache-settings");
  const summaryLine = make("summary", "Response cache ");
  const summaryNote = make("span", "", "muted small");
  summaryLine.appendChild(summaryNote);
  box.appendChild(summaryLine);
  const grid = make("div", null, "shaping-grid");
  box.appendChild(grid);
  const input = (label, name, attrs, type) => {
    const l = make("label", label);
    const i = make("input");
    i.name = name;
    if (type) i.type = type;
    for (const [k, v] of Object.entries(attrs || {})) i.setAttribute(k, v);
    if (type === "checkbox") { l.className = "check"; l.prepend(i, " "); } else l.appendChild(i);
    grid.appendChild(l);
    return i;
  };
  grid.appendChild(make("p", "Repeated GET requests are answered from the gateway's memory. The upstream's Cache-Control is followed; a cookie or an Authorization header the gateway didn't check itself skips the cache.", "muted small wide"));
  input("Keep answers from GET requests", "cache_on", {}, "checkbox");
  input("Keep for, seconds (when the upstream doesn't say)", "cache_ttl", { min: 1, placeholder: "60" }, "number");
  input("Statuses to keep", "cache_statuses", { placeholder: DEFAULT_STATUSES });
  input("Also vary by request headers", "cache_key_headers", { placeholder: "accept-language, x-tenant" });
  input("Largest answer kept, KB", "cache_max_kb", { min: 1, step: "any", placeholder: "1024" }, "number");
  input("Send an expired answer when the upstream fails, for seconds", "cache_stale", { min: 0, placeholder: "0" }, "number");
  input("Ignore the query string (?utm_source=… gets the same answer)", "cache_ignore_query", {}, "checkbox");
  input("Signed-in consumers share answers (off: each has their own)", "cache_shared", {}, "checkbox");
  input("Ignore the upstream's Cache-Control", "cache_ignore_cc", {}, "checkbox");
  form.insertBefore(box, form.querySelector(".actions"));
  const f = (n) => form.elements.namedItem(n);

  function summary(r) {
    const c = r.cache;
    if (!c) return "";
    return "cached " + secs(c.ttl_secs || 60) + (c.stale_if_error_secs ? ", stale " + secs(c.stale_if_error_secs) : "");
  }

  function fill(r) {
    const c = r.cache;
    f("cache_on").checked = !!c;
    f("cache_ttl").value = c ? c.ttl_secs : "";
    f("cache_statuses").value = c && c.statuses ? c.statuses.join(", ") : "";
    f("cache_key_headers").value = c && c.key_headers ? c.key_headers.join(", ") : "";
    f("cache_max_kb").value = c && c.max_body_bytes ? +(c.max_body_bytes / 1024).toFixed(3) : "";
    f("cache_stale").value = c && c.stale_if_error_secs ? c.stale_if_error_secs : "";
    f("cache_ignore_query").checked = !!(c && c.ignore_query);
    f("cache_shared").checked = !!(c && c.shared);
    f("cache_ignore_cc").checked = !!(c && c.respect_cache_control === false);
    summaryNote.textContent = c ? "· " + summary(r) : "";
    box.open = !!c;
  }

  function read(route) {
    delete route.cache;
    if (!f("cache_on").checked) return route;
    const c = {};
    const num = (n) => { const v = f(n).value.trim(); return v === "" ? null : Number(v); };
    if (num("cache_ttl") !== null) c.ttl_secs = num("cache_ttl");
    const st = list(f("cache_statuses").value).map(Number);
    if (st.length && st.join(", ") !== DEFAULT_STATUSES) c.statuses = st;
    const kh = list(f("cache_key_headers").value);
    if (kh.length) c.key_headers = kh;
    if (num("cache_max_kb") !== null) c.max_body_bytes = Math.round(num("cache_max_kb") * 1024);
    if (num("cache_stale")) c.stale_if_error_secs = num("cache_stale");
    if (f("cache_ignore_query").checked) c.ignore_query = true;
    if (f("cache_shared").checked) c.shared = true;
    if (f("cache_ignore_cc").checked) c.respect_cache_control = false;
    route.cache = c;
    return route;
  }

  form.addEventListener("reset", () => { summaryNote.textContent = ""; box.open = false; });

  // The route form and table go through dwarpalShaping; add the cache to it.
  window.dwarpalShaping = {
    fill: (r) => { shaping.fill(r); fill(r); },
    read: (route) => read(shaping.read(route)),
    summary: (r) => [shaping.summary(r), summary(r)].filter(Boolean).join(", "),
  };

  // ---- the Routes tab panel ------------------------------------------------------

  const panel = make("div", null, "cache-panel");
  const head = make("div", null, "cache-head");
  const title = make("h3", "Response cache");
  const totals = make("span", "", "muted small");
  const clearAll = make("button", "Clear all cached answers", "secondary");
  head.append(title, totals, clearAll);
  const body = make("div");
  const note = make("p", "", "muted small");
  panel.append(head, note, body);
  const table = document.querySelector("#t-route-list");
  (table.closest(".table-wrap") || table).after(panel);

  async function clear(route) {
    const what = route ? "the cached answers of " + route : "every route's cached answers";
    try {
      const r = await api("POST", "cache/purge", route ? { route } : {});
      note.textContent = "Cleared " + r.purged + " answers (" + what + ").";
    } catch (e) {
      note.textContent = e.message;
    }
    refresh().catch(() => {});
  }
  clearAll.addEventListener("click", () => clear(null));

  function bar(rate) {
    const outer = make("span", null, "hit-bar");
    const inner = make("span");
    inner.style.width = Math.round(rate * 100) + "%";
    outer.appendChild(inner);
    return outer;
  }

  function draw(d) {
    const picked = window.dwarpalProject ? window.dwarpalProject.routeNames() : null;
    const cfg = (state.config && state.config.routes) || [];
    const cached = new Set(cfg.filter((r) => r.cache).map((r) => r.name));
    const rows = (d.routes || []).filter((r) => (!picked || picked.has(r.route)) && (cached.has(r.route) || r.entries));
    for (const name of cached) {
      if ((!picked || picked.has(name)) && !rows.some((r) => r.route === name)) {
        rows.push({ route: name, entries: 0, expired: 0, bytes: 0, hits: 0, misses: 0, bypassed: 0, stale: 0, stored: 0, from_fleet: 0 });
      }
    }
    rows.sort((a, b) => a.route.localeCompare(b.route));
    const kept = rows.reduce((n, r) => n + r.entries, 0);
    const bytes = rows.reduce((n, r) => n + r.bytes, 0);
    totals.textContent = kept + " answers, " + size(bytes) + " of " + size(d.max_bytes) + (d.shared ? " · in this gateway's memory, shared with the site's other gateways" : " · kept in this gateway's memory");
    clearAll.hidden = !kept || !!picked;
    if (!rows.length) {
      body.replaceChildren(make("p", "No route caches its answers. Turn it on under Response cache when you edit a route.", "muted"));
      return;
    }
    const wrap = make("div", null, "table-wrap");
    const t = make("table");
    const tr = make("tr");
    for (const h of ["Route", "Settings", "Hit rate", "Hits", "Misses", "Skipped", "Stale sent", "Answers kept", "Size", ""]) tr.appendChild(make("th", h));
    const thead = make("thead");
    thead.appendChild(tr);
    const tbody = make("tbody");
    t.append(thead, tbody);
    wrap.appendChild(t);
    fill_(tbody, rows, (row, r) => {
      const route = cfg.find((x) => x.name === r.route);
      cell(row, r.route);
      cell(row, route && route.cache ? summary(route) : "off (kept answers age out)", route && route.cache ? "" : "muted");
      const looked = r.hits + r.misses;
      const rate = looked ? r.hits / looked : 0;
      const td = cell(row, "");
      td.append(bar(rate), make("span", looked ? Math.round(rate * 100) + "%" : "–", "num"));
      cell(row, r.hits.toLocaleString("en-US"), "num");
      cell(row, r.misses.toLocaleString("en-US"), "num");
      cell(row, r.bypassed.toLocaleString("en-US"), "num");
      cell(row, r.stale.toLocaleString("en-US"), r.stale ? "num warn" : "num");
      const copied = d.shared && r.from_fleet ? ", " + r.from_fleet.toLocaleString("en-US") + " from other gateways" : "";
      cell(row, r.entries + (r.expired ? " (" + r.expired + " expired)" : "") + copied, "num");
      cell(row, size(r.bytes), "num");
      const act = cell(row, "");
      if (r.entries) button(act, "Clear", "secondary", () => clear(r.route));
    });
    body.replaceChildren(wrap);
  }
  // app.js's table filler, under a name that doesn't clash with fill above.
  const fill_ = (...a) => window.fill(...a);

  async function refresh() {
    const d = await api("GET", "cache");
    const key = JSON.stringify([state.project, d, (state.config && state.config.routes || []).map((r) => [r.name, r.cache])]);
    if (panel.dataset.key === key) return;
    panel.dataset.key = key;
    draw(d);
  }

  window.dwarpalPages = window.dwarpalPages || {};
  const prev = window.dwarpalPages.routes;
  window.dwarpalPages.routes = () => {
    if (prev) prev();
    refresh().catch((e) => { if (e.message !== "unauthorized") body.replaceChildren(make("p", e.message, "error")); });
  };
  setInterval(() => {
    if (state.token && !$("#routes").hidden) refresh().catch(() => {});
  }, REFRESH_MS);
})();
