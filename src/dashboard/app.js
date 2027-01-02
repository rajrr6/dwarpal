// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// Dwarpal admin dashboard. Plain JavaScript, no build step, no third-party
// code. All data is written with textContent, never as HTML.
"use strict";

const state = { token: sessionStorage.getItem("dwarpal-token") || "", config: null, last: null, timer: null, me: null };
const $ = (sel) => document.querySelector(sel);

// Signing in through the provider comes back with the session token, or the
// reason it failed, in the URL fragment, which never reaches a server.
(() => {
  const h = new URLSearchParams(location.hash.slice(1));
  if (h.has("session")) {
    state.token = h.get("session");
    sessionStorage.setItem("dwarpal-token", state.token);
  }
  if (h.has("session") || h.has("signin-error")) {
    state.signinError = h.get("signin-error") || "";
    history.replaceState(null, "", location.pathname);
  }
})();
// Form fields by name. (form.name would clash with the form's own name property.)
const el = (form, name) => form.elements.namedItem(name);

// ---- projects ----------------------------------------------------------------
//
// Every tab shows either all projects or the one picked in the header.
// state.project is "" for all projects, NO_PROJECT for routes that belong
// to none, or a project's name. A route belongs to one project; keys,
// upstreams, plugins and the rest belong to the projects of the routes
// they serve.

const NO_PROJECT = "\u0000none";
state.project = sessionStorage.getItem("dwarpal-project") || "";

// The picked project's route names, or null for all projects.
function projectRouteNames() {
  if (!state.project || !state.config) return null;
  const want = state.project === NO_PROJECT ? "" : state.project;
  return new Set(state.config.routes.filter((r) => (r.project || "") === want).map((r) => r.name));
}
const inProject = (route) => { const s = projectRouteNames(); return !s || s.has(route); };
// For something that serves a list of routes, where empty means all of them.
const servesProject = (routes) => { const s = projectRouteNames(); return !s || !routes || !routes.length || routes.some((r) => s.has(r)); };
// The upstreams the picked project's routes send to, or null for all.
function projectUpstreams() {
  const s = projectRouteNames();
  return s && new Set(state.config.routes.filter((r) => s.has(r.name)).map((r) => r.upstream));
}
window.dwarpalProject = { routeNames: projectRouteNames };

function projectLabel(p) { return p === NO_PROJECT ? "No project" : p || "All projects"; }

function fillProjectPicker() {
  const sel = $("#project-picker");
  const c = state.config;
  const names = c.projects.map((p) => p.name);
  if (state.project && state.project !== NO_PROJECT && !names.includes(state.project)) state.project = "";
  sel.replaceChildren();
  const opts = [["", "All projects"], ...names.map((n) => [n, n])];
  if (names.length && c.routes.some((r) => !r.project)) opts.push([NO_PROJECT, "No project"]);
  for (const [v, t] of opts) {
    const o = document.createElement("option");
    o.value = v;
    o.textContent = t;
    sel.appendChild(o);
  }
  sel.value = state.project;
  $("#project-pick").hidden = !names.length;
  document.body.classList.toggle("in-project", !!state.project);
}

async function pickProject(p) {
  state.project = p;
  sessionStorage.setItem("dwarpal-project", p);
  state.last = null;
  await loadConfig();
  window.dispatchEvent(new CustomEvent("dwarpal:project"));
  const active = document.querySelector("#tabs button.active");
  show(active ? active.dataset.tab : "overview");
  refresh();
}
$("#project-picker").addEventListener("change", (e) => { e.target.blur(); pickProject(e.target.value); });

async function api(method, path, body) {
  const headers = { authorization: "Bearer " + state.token };
  if (body !== undefined) headers["content-type"] = "application/json";
  // A change says which config it was made on, so it never overwrites one
  // someone else saved in the meantime.
  if (method !== "GET" && state.config && state.config.version) headers["if-match"] = state.config.version;
  const res = await fetch("/api/" + path, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  let data = {};
  try { data = await res.json(); } catch (_) { /* empty body */ }
  if (res.status === 401) { signOut("Your admin token was not accepted."); throw new Error("unauthorized"); }
  if (res.status === 412) {
    // Load what the others saved, so the next try starts from it.
    try { await loadConfig(); } catch (_) { /* keep the error below */ }
  }
  if (!res.ok) throw new Error(data.message || ("HTTP " + res.status));
  if (data && data.version && state.config) state.config.version = data.version;
  return data;
}

function toast(msg, bad) {
  const t = $("#toast");
  t.textContent = msg;
  t.className = "toast" + (bad ? " bad" : "");
  t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => { t.hidden = true; }, 4000);
}

function cell(tr, text, cls) {
  const td = document.createElement("td");
  td.textContent = text === null || text === undefined ? "" : String(text);
  if (cls) td.className = cls;
  tr.appendChild(td);
  return td;
}

function button(td, label, cls, onClick) {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = label;
  b.className = cls;
  b.addEventListener("click", onClick);
  td.appendChild(b);
  td.appendChild(document.createTextNode(" "));
}

function fill(tbody, rows, render) {
  tbody.replaceChildren();
  for (const r of rows) {
    const tr = document.createElement("tr");
    render(tr, r);
    tbody.appendChild(tr);
  }
}

const limitText = (l) => (l ? l.requests_per_second + "/s, burst " + l.burst : "");
const list = (s) => s.split(",").map((x) => x.trim()).filter(Boolean);
function limitFrom(form) {
  const rps = el(form, "rps").value.trim();
  if (rps === "") return null;
  return { requests_per_second: Number(rps), burst: Number(el(form, "burst").value || 1) };
}

// ---- sign in -------------------------------------------------------------

function signOut(msg) {
  state.token = "";
  state.me = null;
  sessionStorage.removeItem("dwarpal-token");
  document.body.classList.remove("signed-in");
  clearInterval(state.timer);
  $("#tabs").hidden = true;
  $("#project-pick").hidden = true;
  document.querySelectorAll(".tab").forEach((s) => (s.hidden = true));
  $("#login").hidden = false;
  $("#login-error").textContent = msg || "";
}

async function signIn() {
  try {
    await api("GET", "status");
  } catch (e) {
    if (e.message !== "unauthorized") $("#login-error").textContent = e.message;
    return;
  }
  sessionStorage.setItem("dwarpal-token", state.token);
  try { state.me = await api("GET", "me"); } catch (_) { return; }
  $("#login").hidden = true;
  $("#tabs").hidden = false;
  document.body.classList.add("signed-in");
  if (window.dwarpalAccess) window.dwarpalAccess.signedIn();
  show("overview");
  await loadConfig();
  await refresh();
  state.timer = setInterval(refresh, 2000);
}

$("#login-form").addEventListener("submit", (e) => {
  e.preventDefault();
  state.token = $("#token").value;
  $("#token").value = "";
  signIn();
});
$("#logout").addEventListener("click", async () => {
  // Ends a provider sign-in on the gateway too; a token stays valid.
  if (state.token) { try { await api("POST", "logout"); } catch (_) { /* signed out anyway */ } }
  signOut();
});

// ---- tabs ------------------------------------------------------------------

function show(tab) {
  document.querySelectorAll(".tab").forEach((s) => (s.hidden = s.id !== tab));
  document.querySelectorAll("#tabs button[data-tab]").forEach((b) => b.classList.toggle("active", b.dataset.tab === tab));
  if (tab === "settings") loadStatus();
  if (window.dwarpalAccess) window.dwarpalAccess.apply();
  // Pages in pages.js load their own data when shown.
  if (window.dwarpalPages && window.dwarpalPages[tab]) window.dwarpalPages[tab]();
}
document.querySelectorAll("#tabs button[data-tab]").forEach((b) => b.addEventListener("click", () => show(b.dataset.tab)));

// ---- overview ----------------------------------------------------------------

async function refresh() {
  if ($("#pause").checked) return;
  let stats, health;
  try {
    [stats, health] = await Promise.all([api("GET", "stats"), api("GET", "health")]);
  } catch (e) { return; }
  const now = Date.now();
  const routes = stats.routes.filter((r) => inProject(r.route));
  const sum = (k) => routes.reduce((a, r) => a + r[k], 0);
  const total = state.project ? sum("requests") : stats.total_requests;
  $("#c-total").textContent = total;
  if (state.last) {
    const dt = (now - state.last.at) / 1000;
    $("#c-rps").textContent = Math.max(0, (total - state.last.total) / dt).toFixed(1);
  }
  state.last = { at: now, total };
  const errs = sum("status_5xx");
  $("#c-err").textContent = total ? ((100 * errs) / total).toFixed(1) + "%" : "0%";
  $("#c-rl").textContent = sum("rate_limited");
  $("#c-auth").textContent = sum("auth_failed");
  const up = stats.uptime_secs;
  $("#c-up").textContent = up >= 3600 ? Math.floor(up / 3600) + "h " + Math.floor((up % 3600) / 60) + "m" : up >= 60 ? Math.floor(up / 60) + "m" : up + "s";

  fill($("#t-routes tbody"), routes, (tr, r) => {
    cell(tr, r.route);
    for (const k of ["requests", "status_2xx", "status_4xx", "status_5xx", "rate_limited", "auth_failed", "upstream_errors"]) cell(tr, r[k], "num");
    cell(tr, r.avg_ms.toFixed(1), "num");
  });
  const targets = [];
  const ups = state.config ? projectUpstreams() : null;
  for (const u of health) if (!ups || ups.has(u.upstream)) for (const t of u.targets) targets.push({ u: u.upstream, t: t.address, ok: t.healthy, checks: u.checks_enabled, open: t.circuit_open });
  fill($("#t-health tbody"), targets, (tr, r) => {
    cell(tr, r.u);
    cell(tr, r.t);
    if (r.open) cell(tr, "circuit open", "bad");
    else cell(tr, r.checks ? (r.ok ? "healthy" : "down") : "not checked", r.checks ? (r.ok ? "ok" : "bad") : "muted");
  });
  fill($("#t-recent tbody"), stats.recent.filter((r) => !state.project || (r.route && inProject(r.route))).slice(0, 50), (tr, r) => {
    cell(tr, r.ts.slice(11, 23));
    cell(tr, r.method);
    cell(tr, r.path);
    cell(tr, r.route || "");
    cell(tr, r.consumer || "");
    cell(tr, r.status, r.status >= 500 ? "num bad" : r.status >= 400 ? "num" : "num ok");
    cell(tr, r.duration_ms.toFixed(1), "num");
    cell(tr, r.outcome);
  });
}

// ---- config tables -------------------------------------------------------------

async function loadConfig() {
  state.config = await api("GET", "config");
  const c = state.config;
  c.projects = c.projects || [];
  fillProjectPicker();
  if (window.dwarpalAccess) window.dwarpalAccess.apply();
  const showProjects = c.projects.length > 0;
  document.querySelectorAll(".project-col").forEach((n) => (n.hidden = !showProjects));

  fill($("#t-route-list tbody"), c.routes.filter((r) => inProject(r.name)), (tr, r) => {
    cell(tr, r.name);
    if (showProjects) cell(tr, r.project || "–", r.project ? "" : "muted");
    cell(tr, r.host || "any");
    cell(tr, r.path_prefix + (r.path_exact ? " (exact)" : "") + (r.strip_prefix ? " (stripped)" : ""));
    cell(tr, r.methods.length ? r.methods.join(", ") : "any");
    cell(tr, r.upstream + (r.canary ? " · " + r.canary.percent + "% to " + r.canary.upstream : "") + (r.mirror ? " · copies to " + r.mirror.upstream : "") + (r.idempotency ? " · idempotency keys" + (r.idempotency.required ? " (required)" : "") : "") + (r.grpc_web ? " · gRPC-Web" : "") + (r.grpc_json ? " · JSON to gRPC" : ""));
    cell(tr, r.auth + (r.jwt_issuers && r.jwt_issuers.length ? " (" + r.jwt_issuers.join(", ") + ")" : "") + (r.ext_auth ? " (" + r.ext_auth + ")" : "") + (r.oauth_introspection ? " (" + r.oauth_introspection + ")" : "")
      + (r.auth === "basic" && r.forward_credentials ? " · passes password on" : "")
      + (r.auth === "hmac" && r.hmac_validate_body ? " · body digest" : "")
      + (r.auth === "hmac" && r.forward_credentials ? " · passes signature on" : "")
      + (r.allow_groups && r.allow_groups.length ? " · groups " + r.allow_groups.join(", ") : "")
      + (r.deny_groups && r.deny_groups.length ? " · not " + r.deny_groups.join(", ") : ""));
    cell(tr, limitText(r.rate_limit));
    const shaped = [guardSummary(r), window.dwarpalShaping ? window.dwarpalShaping.summary(r) : "",
      window.dwarpalOpenApi ? window.dwarpalOpenApi.summary(r) : ""].filter(Boolean).join(", ");
    cell(tr, shaped || "–", shaped ? "" : "muted");
    if (r.kubernetes) {
      // Made from the cluster again on every sync: change it there.
      cell(tr, "From Kubernetes: " + r.kubernetes, "muted small");
      return;
    }
    const td = cell(tr, "");
    button(td, "Edit", "secondary", () => editRoute(r));
    button(td, "Delete", "danger", () => remove("routes", r.name));
  });
  const psel = el($("#route-form"), "project");
  psel.replaceChildren();
  for (const [v, t] of [["", "No project"], ...c.projects.map((p) => [p.name, p.name])]) {
    const o = document.createElement("option");
    o.value = v;
    o.textContent = t;
    psel.appendChild(o);
  }
  // New routes land in the project you are looking at.
  if (!$("#route-form")._orig) psel.value = state.project && state.project !== NO_PROJECT ? state.project : "";
  const sel = el($("#route-form"), "upstream");
  sel.replaceChildren();
  for (const u of c.upstreams.filter((u) => !u.kubernetes)) {
    const o = document.createElement("option");
    o.value = u.name;
    o.textContent = u.name;
    sel.appendChild(o);
  }
  for (const [k, list] of [["ext_auth", c.ext_auth], ["oauth_introspection", c.oauth_introspection]]) {
    const s = el($("#route-form"), k);
    const keep = s.value;
    s.replaceChildren();
    for (const name of ["", ...(list || []).map((e) => e.name)]) {
      const o = document.createElement("option");
      o.value = name;
      o.textContent = name || "none";
      s.appendChild(o);
    }
    s.value = keep;
  }
  for (const k of ["canary_upstream", "mirror_upstream"]) {
    const s = el($("#route-form"), k);
    const keep = s.value;
    s.replaceChildren();
    for (const name of ["", ...c.upstreams.map((u) => u.name)]) {
      const o = document.createElement("option");
      o.value = name;
      o.textContent = name || "none";
      s.appendChild(o);
    }
    s.value = keep;
  }

  const ups = projectUpstreams();
  fill($("#t-up-list tbody"), c.upstreams.filter((u) => !ups || ups.has(u.name)), (tr, u) => {
    cell(tr, u.name);
    const how = { least_connections: "least connections", hash: "sticky on " + (u.hash_on || "client_ip") }[u.balance] || "round robin";
    const cb = u.circuit_breaker ? " · breaker after " + u.circuit_breaker.failures + " failures" : "";
    const listed = u.targets.map((t, i) => u.weights && u.weights.length ? t + " ×" + u.weights[i] : t).join(", ");
    cell(tr, [listed, discoveryText(u.discovery), how + cb].filter(Boolean).join(" · "));
    cell(tr, (u.http2 ? "HTTP/2" : "HTTP/1.1") + (u.tls ? " over TLS (" + u.sni + ")" : ""));
    const grpcCheck = u.health_check_grpc_service == null ? null
      : "gRPC " + (u.health_check_grpc_service || "whole server");
    cell(tr, u.health_check_interval_secs
      ? (grpcCheck || (u.health_check_path ? "HTTP " + u.health_check_path : "TCP")) + " every " + u.health_check_interval_secs + "s"
      : "off");
    cell(tr, "connect " + u.connect_timeout_ms + " ms, read " + u.read_timeout_secs + " s, " + u.retries + " retries");
    cell(tr, u.sign_secret_file ? (u.sign_body ? "headers and body" : "headers") : "off");
    if (u.kubernetes) {
      cell(tr, "From Kubernetes: " + u.kubernetes, "muted small");
      return;
    }
    const td = cell(tr, "");
    button(td, "Edit", "secondary", () => editUpstream(u));
    button(td, "Delete", "danger", () => remove("upstreams", u.name));
  });

  fill($("#t-key-list tbody"), c.api_keys.filter((k) => servesProject(k.routes)), (tr, k) => {
    cell(tr, k.name);
    cell(tr, k.routes.length ? k.routes.join(", ") : "all key routes");
    cell(tr, (k.groups || []).length ? k.groups.join(", ") : "–", (k.groups || []).length ? "" : "muted");
    cell(tr, limitText(k.rate_limit) || "route's limit");
    const td = cell(tr, "");
    button(td, "Delete", "danger", () => remove("keys", k.name));
  });
  fill($("#t-basic-list tbody"), (c.basic_auth_users || []).filter((u) => servesProject(u.routes)), (tr, u) => {
    cell(tr, u.name);
    cell(tr, u.routes.length ? u.routes.join(", ") : "all basic routes");
    cell(tr, u.groups.length ? u.groups.join(", ") : "–", u.groups.length ? "" : "muted");
    cell(tr, limitText(u.rate_limit) || "route's limit");
  });
  fill($("#t-hmac-list tbody"), (c.hmac_credentials || []).filter((k) => servesProject(k.routes)), (tr, k) => {
    cell(tr, k.name);
    cell(tr, k.key_id);
    cell(tr, k.routes.length ? k.routes.join(", ") : "all hmac routes");
    cell(tr, k.groups.length ? k.groups.join(", ") : "–", k.groups.length ? "" : "muted");
    cell(tr, limitText(k.rate_limit) || "route's limit");
  });
}

// What a route's [route.terminate] and [route.bots] do, in a few words.
function guardSummary(r) {
  const s = [];
  if (r.terminate) s.push("terminated (" + (r.terminate.status || 503) + ")");
  if (r.bots) {
    const b = r.bots;
    const parts = [(b.deny || []).length ? (b.deny.length + " denied") : "", b.block_known ? "known bots" : "", b.deny_empty ? "no empty agent" : ""].filter(Boolean);
    s.push("bots: " + (parts.join(", ") || "allow list only"));
  }
  return s.join(", ");
}

const lines = (s) => s.split("\n").map((x) => x.trim()).filter(Boolean);

$("#route-form").addEventListener("reset", () => {
  $("#route-guard [data-guard-summary]").textContent = "";
  $("#route-guard").open = false;
});

function fillGuard(f, r) {
  const t = r.terminate || null;
  el(f, "term").checked = !!t;
  el(f, "term_status").value = t && t.status ? t.status : "";
  el(f, "term_retry").value = t && t.retry_after_secs ? t.retry_after_secs : "";
  el(f, "term_allow_ips").value = t ? (t.allow_ips || []).join(", ") : "";
  el(f, "term_body").value = t && t.body ? t.body : "";
  el(f, "term_content_type").value = t && t.content_type ? t.content_type : "";
  el(f, "term_header").value = t && t.allow_header ? t.allow_header.name : "";
  const b = r.bots || {};
  el(f, "bots_deny").value = (b.deny || []).join("\n");
  el(f, "bots_allow").value = (b.allow || []).join("\n");
  el(f, "bots_known").checked = !!b.block_known;
  el(f, "bots_empty").checked = !!b.deny_empty;
  const s = guardSummary(r);
  $("#route-guard [data-guard-summary]").textContent = s ? "· " + s : "";
  $("#route-guard").open = !!s;
}

// Puts the form's terminate and bot settings on `route`. A bypass header
// keeps its value_file on the gateway (the API never shows it).
function readGuard(f, route) {
  delete route.terminate;
  delete route.bots;
  if (el(f, "term").checked) {
    const t = {};
    if (el(f, "term_status").value !== "") t.status = Number(el(f, "term_status").value);
    if (el(f, "term_retry").value !== "") t.retry_after_secs = Number(el(f, "term_retry").value);
    const ips = list(el(f, "term_allow_ips").value);
    if (ips.length) t.allow_ips = ips;
    if (el(f, "term_body").value !== "") t.body = el(f, "term_body").value;
    if (el(f, "term_content_type").value.trim()) t.content_type = el(f, "term_content_type").value.trim();
    if (el(f, "term_header").value.trim()) t.allow_header = { name: el(f, "term_header").value.trim() };
    route.terminate = t;
  }
  const b = { deny: lines(el(f, "bots_deny").value), allow: lines(el(f, "bots_allow").value), block_known: el(f, "bots_known").checked, deny_empty: el(f, "bots_empty").checked };
  if (b.deny.length || b.allow.length || b.block_known || b.deny_empty) {
    for (const k of ["deny", "allow"]) if (!b[k].length) delete b[k];
    for (const k of ["block_known", "deny_empty"]) if (!b[k]) delete b[k];
    route.bots = b;
  }
}

async function remove(kind, name) {
  if (!confirm("Delete " + kind.replace(/s$/, "") + " '" + name + "'? This takes effect at once.")) return;
  try {
    await api("DELETE", kind + "/" + encodeURIComponent(name));
    toast("Deleted " + name + ".");
    await loadConfig();
  } catch (e) { toast(e.message, true); }
}

function editRoute(r) {
  const f = $("#route-form");
  el(f, "name").value = r.name;
  el(f, "path_prefix").value = r.path_prefix;
  el(f, "host").value = r.host || "";
  el(f, "methods").value = r.methods.join(", ");
  el(f, "upstream").value = r.upstream;
  el(f, "auth").value = r.auth;
  el(f, "rps").value = r.rate_limit ? r.rate_limit.requests_per_second : "";
  el(f, "burst").value = r.rate_limit ? r.rate_limit.burst : "";
  el(f, "strip_prefix").checked = r.strip_prefix;
  el(f, "project").value = r.project || "";
  el(f, "jwt_issuers").value = (r.jwt_issuers || []).join(", ");
  el(f, "ext_auth").value = r.ext_auth || "";
  el(f, "oauth_introspection").value = r.oauth_introspection || "";
  el(f, "allow_ips").value = (r.allow_ips || []).join(", ");
  el(f, "deny_ips").value = (r.deny_ips || []).join(", ");
  el(f, "allow_groups").value = (r.allow_groups || []).join(", ");
  el(f, "deny_groups").value = (r.deny_groups || []).join(", ");
  el(f, "realm").value = r.realm || "";
  el(f, "forward_credentials").checked = !!r.forward_credentials;
  el(f, "hmac_validate_body").checked = !!r.hmac_validate_body;
  el(f, "clock_skew_secs").value = r.clock_skew_secs || "";
  fillGuard(f, r);
  if (window.dwarpalShaping) window.dwarpalShaping.fill(r);
  if (window.dwarpalOpenApi) window.dwarpalOpenApi.fill(r);
  const cn = r.canary || {};
  el(f, "canary_upstream").value = cn.upstream || "";
  el(f, "canary_percent").value = cn.upstream ? cn.percent : "";
  el(f, "canary_header").value = cn.header || "";
  el(f, "canary_sticky_on").value = cn.sticky_on || "";
  el(f, "idem").checked = !!r.idempotency;
  el(f, "idem_required").checked = !!(r.idempotency && r.idempotency.required);
  el(f, "mirror_upstream").value = r.mirror ? r.mirror.upstream : "";
  el(f, "mirror_percent").value = r.mirror ? r.mirror.percent : "";
  // Settings the form has no field for are kept when the same route is
  // saved again.
  f._orig = r;
  f.scrollIntoView({ behavior: "smooth" });
}

$("#route-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const f = e.target;
  const name = el(f, "name").value.trim();
  const orig = f._orig && f._orig.name === name ? { ...f._orig } : {};
  for (const k of ["host", "rate_limit", "jwt_issuers", "ext_auth", "oauth_introspection", "allow_ips", "deny_ips", "allow_groups", "deny_groups", "realm", "forward_credentials", "hmac_validate_body", "clock_skew_secs", "project", "canary", "mirror", "idempotency"]) delete orig[k];
  const origIdem = f._orig && f._orig.name === name ? f._orig.idempotency : null;
  const route = {
    ...orig,
    name,
    path_prefix: el(f, "path_prefix").value.trim(),
    methods: list(el(f, "methods").value).map((m) => m.toUpperCase()),
    upstream: el(f, "upstream").value,
    strip_prefix: el(f, "strip_prefix").checked,
    auth: el(f, "auth").value,
  };
  if (el(f, "host").value.trim()) route.host = el(f, "host").value.trim();
  if (el(f, "project").value) route.project = el(f, "project").value;
  if (route.auth === "ext" && el(f, "ext_auth").value) route.ext_auth = el(f, "ext_auth").value;
  if (route.auth === "oauth" && el(f, "oauth_introspection").value) route.oauth_introspection = el(f, "oauth_introspection").value;
  for (const k of ["jwt_issuers", "allow_ips", "deny_ips", "allow_groups", "deny_groups"]) {
    const v = list(el(f, k).value);
    if (v.length) route[k] = v;
  }
  // Basic and HMAC settings only go with those, which the gateway checks.
  if (route.auth === "basic" || route.auth === "hmac") {
    if (el(f, "realm").value.trim()) route.realm = el(f, "realm").value.trim();
    if (el(f, "forward_credentials").checked) route.forward_credentials = true;
  }
  if (route.auth === "hmac") {
    if (el(f, "hmac_validate_body").checked) route.hmac_validate_body = true;
    if (el(f, "clock_skew_secs").value !== "") route.clock_skew_secs = Number(el(f, "clock_skew_secs").value);
  }
  readGuard(f, route);
  const l = limitFrom(f);
  if (l) route.rate_limit = l;
  if (window.dwarpalShaping) window.dwarpalShaping.read(route);
  if (window.dwarpalOpenApi) window.dwarpalOpenApi.read(route);
  if (el(f, "canary_upstream").value) {
    route.canary = { upstream: el(f, "canary_upstream").value, percent: Number(el(f, "canary_percent").value || 0) };
    if (el(f, "canary_header").value.trim()) route.canary.header = el(f, "canary_header").value.trim();
    if (el(f, "canary_sticky_on").value.trim()) route.canary.sticky_on = el(f, "canary_sticky_on").value.trim();
  }
  if (el(f, "idem").checked || el(f, "idem_required").checked) {
    // Settings the form has no field for, such as the TTL, stay.
    route.idempotency = { ...(origIdem || {}), required: el(f, "idem_required").checked };
  }
  if (el(f, "mirror_upstream").value) {
    route.mirror = { upstream: el(f, "mirror_upstream").value };
    if (el(f, "mirror_percent").value !== "") route.mirror.percent = Number(el(f, "mirror_percent").value);
  }
  try {
    await api("PUT", "routes/" + encodeURIComponent(route.name), route);
    toast("Saved route " + route.name + ". It is live now.");
    f.reset();
    f._orig = null;
    await loadConfig();
  } catch (err) { toast(err.message, true); }
});

const UP_NUMBERS = ["connect_timeout_ms", "read_timeout_secs", "retries", "health_check_timeout_ms",
  "health_check_failures", "health_check_successes", "sign_body_max_bytes"];

// Where an upstream finds more targets, in words.
function discoveryText(d) {
  if (!d) return "";
  const every = " every " + (d.refresh_secs || 10) + "s";
  if (d.kind === "kubernetes") return "pods of Service " + (d.namespace ? d.namespace + "/" : "") + d.service + (d.port ? ":" + d.port : "") + every;
  if (d.kind === "consul") return "Consul service " + d.service + (d.tag ? " (tag " + d.tag + ")" : "") + every;
  return "DNS SRV " + d.service + every;
}

function editUpstream(u) {
  const f = $("#up-form");
  el(f, "name").value = u.name;
  el(f, "targets").value = u.targets.join(", ");
  el(f, "interval").value = u.health_check_interval_secs;
  el(f, "weights").value = (u.weights || []).join(", ");
  el(f, "balance").value = u.balance || "round_robin";
  el(f, "hash_on").value = u.hash_on || "";
  el(f, "cb_failures").value = u.circuit_breaker ? u.circuit_breaker.failures : "";
  el(f, "cb_open_secs").value = u.circuit_breaker ? u.circuit_breaker.open_secs : "";
  el(f, "sni").value = u.sni;
  el(f, "tls").checked = u.tls;
  el(f, "http2").checked = !!u.http2;
  el(f, "health_check_grpc_service").value = u.health_check_grpc_service == null ? ""
    : (u.health_check_grpc_service || "*");
  for (const k of UP_NUMBERS) el(f, k).value = u[k];
  el(f, "health_check_path").value = u.health_check_path || "";
  el(f, "health_check_host").value = u.health_check_host || "";
  el(f, "sign_secret_file").value = u.sign_secret_file || "";
  el(f, "sign_body").checked = !!u.sign_body;
  // Settings the form has no field for are kept when the same upstream is
  // saved again.
  f._orig = u;
  f.scrollIntoView({ behavior: "smooth" });
}

$("#up-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const f = e.target;
  const name = el(f, "name").value.trim();
  const orig = f._orig && f._orig.name === name ? { ...f._orig } : {};
  for (const k of ["health_check_path", "health_check_host", "health_check_grpc_service", "http2", "sign_secret_file", "sign_body", "weights", "balance", "hash_on"]) delete orig[k];
  const origBreaker = orig.circuit_breaker;
  delete orig.circuit_breaker;
  const up = {
    ...orig,
    name,
    targets: list(el(f, "targets").value),
    tls: el(f, "tls").checked,
    sni: el(f, "sni").value.trim(),
    health_check_interval_secs: Number(el(f, "interval").value || 0),
  };
  for (const k of UP_NUMBERS) if (el(f, k).value !== "") up[k] = Number(el(f, k).value);
  for (const k of ["health_check_path", "health_check_host", "sign_secret_file"]) {
    const v = el(f, k).value.trim();
    if (v) up[k] = v;
  }
  if (el(f, "sign_body").checked) up.sign_body = true;
  if (el(f, "http2").checked) up.http2 = true;
  const grpcService = el(f, "health_check_grpc_service").value.trim();
  if (grpcService) up.health_check_grpc_service = grpcService === "*" ? "" : grpcService;
  const weights = list(el(f, "weights").value).map(Number);
  if (weights.length) up.weights = weights;
  if (el(f, "balance").value !== "round_robin") up.balance = el(f, "balance").value;
  if (up.balance === "hash" && el(f, "hash_on").value.trim()) up.hash_on = el(f, "hash_on").value.trim();
  if (el(f, "cb_failures").value !== "") {
    // Settings the form has no field for, such as failure_statuses, stay.
    up.circuit_breaker = { ...(origBreaker || {}), failures: Number(el(f, "cb_failures").value) };
    if (el(f, "cb_open_secs").value !== "") up.circuit_breaker.open_secs = Number(el(f, "cb_open_secs").value);
  }
  try {
    await api("PUT", "upstreams/" + encodeURIComponent(up.name), up);
    toast("Saved upstream " + up.name + ".");
    f.reset();
    f._orig = null;
    await loadConfig();
  } catch (err) { toast(err.message, true); }
});

$("#key-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  const f = e.target;
  const body = { name: el(f, "name").value.trim(), routes: list(el(f, "routes").value), groups: list(el(f, "groups").value) };
  const l = limitFrom(f);
  if (l) body.rate_limit = l;
  try {
    const r = await api("POST", "keys", body);
    $("#new-key-name").textContent = r.name;
    $("#new-key-value").textContent = r.key;
    $("#new-key").hidden = false;
    f.reset();
    await loadConfig();
  } catch (err) { toast(err.message, true); }
});

// ---- settings -------------------------------------------------------------------

async function loadStatus() {
  try {
    const s = await api("GET", "status");
    const dl = $("#status");
    dl.replaceChildren();
    const rows = [["Version", s.version], ["Proxy listens on", s.listen], ["Config file", s.config_file || "none (changes kept in memory)"],
      ["Routes", s.counts.routes], ["Upstreams", s.counts.upstreams], ["API keys", s.counts.api_keys]];
    for (const [k, v] of rows) {
      const dt = document.createElement("dt"); dt.textContent = k;
      const dd = document.createElement("dd"); dd.textContent = v;
      dl.append(dt, dd);
    }
  } catch (_) { /* shown by api() */ }
}

$("#reload").addEventListener("click", async () => {
  try {
    await api("POST", "reload");
    toast("Reloaded the config file.");
    await loadConfig();
    await loadStatus();
  } catch (err) { toast(err.message, true); }
});

if (state.signinError) $("#login-error").textContent = state.signinError;
if (state.token) signIn();
