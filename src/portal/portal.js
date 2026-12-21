// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

// The developer portal. Everything shown comes from /api/me with the user's
// API key, which is kept in this tab's sessionStorage only. Text from the
// config (docs, names) is always set with textContent, never as HTML.
"use strict";

const $ = (id) => document.getElementById(id);
const KEY = "dwarpal-portal-key";

function show(section) {
  for (const s of ["welcome", "login", "home"]) $(s).hidden = s !== section;
  const signedIn = section === "home";
  $("logout").hidden = !signedIn;
  $("who").hidden = !signedIn;
}

function el(tag, text, cls) {
  const e = document.createElement(tag);
  if (text !== undefined && text !== null) e.textContent = String(text);
  if (cls) e.className = cls;
  return e;
}

function limitText(l) {
  if (!l) return "no rate limit";
  return `${l.requests_per_second} requests per second, bursts up to ${l.burst}`;
}

async function call(path, options) {
  const r = await fetch(path, options);
  let body = {};
  try { body = await r.json(); } catch (_) { /* empty */ }
  return { status: r.status, body };
}

async function redeem(token) {
  const r = await call("/api/redeem", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ invite: token }),
  });
  if (r.status !== 200) {
    show("login");
    $("login-error").textContent = r.body.message || "The invite could not be used.";
    return;
  }
  if (r.body.title) { document.title = r.body.title; $("title").textContent = r.body.title; }
  sessionStorage.setItem(KEY, r.body.key);
  $("new-key").textContent = r.body.key;
  show("welcome");
}

async function load() {
  const key = sessionStorage.getItem(KEY);
  if (!key) { show("login"); return; }
  const r = await call("/api/me", { headers: { authorization: `Bearer ${key}` } });
  if (r.status !== 200) {
    sessionStorage.removeItem(KEY);
    show("login");
    $("login-error").textContent = r.body.message || "Sign-in failed.";
    return;
  }
  render(r.body);
  show("home");
}

function render(me) {
  document.title = me.title;
  $("title").textContent = me.title;
  $("who").textContent = `Signed in as ${me.name}`;

  const u = me.usage;
  $("u-requests").textContent = u.requests;
  $("u-2xx").textContent = u.status_2xx;
  $("u-4xx").textContent = u.status_4xx;
  $("u-5xx").textContent = u.status_5xx;
  $("u-limited").textContent = u.rate_limited;
  $("u-last").textContent = u.last_request || "none";

  $("key-header").textContent = me.api_key_header;
  const keyRoute = me.routes.find((r) => r.needs_key);
  const base = me.gateway_url || "https://<gateway>";
  const path = keyRoute ? keyRoute.path_prefix : "/";
  $("example").textContent = `curl -H "${me.api_key_header}: <your key>" ${base.replace(/\/$/, "")}${path}`;

  const routes = $("routes");
  routes.replaceChildren();
  if (me.routes.length === 0) routes.append(el("p", "No routes are open to this key yet.", "muted"));
  for (const r of me.routes) {
    const box = el("div", null, "route");
    const h = el("h3", r.path_prefix);
    h.append(el("span", r.needs_key ? "needs your key" : "open", "tag"));
    box.append(h);
    const meta = [
      r.methods.length ? r.methods.join(", ") : "any method",
      r.host ? `host ${r.host}` : null,
      limitText(r.rate_limit),
    ].filter(Boolean).join(" · ");
    box.append(el("div", meta, "meta"));
    box.append(el("p", r.docs || "No docs yet.", r.docs ? "docs" : "docs muted"));
    routes.append(box);
  }

  const recent = $("recent");
  recent.replaceChildren();
  if (me.recent.length === 0) {
    const tr = el("tr");
    const td = el("td", "No requests yet.", "muted");
    td.colSpan = 5;
    tr.append(td);
    recent.append(tr);
  }
  for (const q of me.recent) {
    const tr = el("tr");
    tr.append(el("td", q.ts), el("td", q.method), el("td", q.path),
      el("td", q.status, q.status >= 400 ? "bad" : "ok"), el("td", q.duration_ms.toFixed(1)));
    recent.append(tr);
  }
}

document.addEventListener("DOMContentLoaded", () => {
  $("login-form").addEventListener("submit", (e) => {
    e.preventDefault();
    $("login-error").textContent = "";
    sessionStorage.setItem(KEY, $("key").value.trim());
    $("key").value = "";
    load();
  });
  $("logout").addEventListener("click", () => {
    sessionStorage.removeItem(KEY);
    show("login");
  });
  $("copy-key").addEventListener("click", () => {
    navigator.clipboard.writeText($("new-key").textContent).then(
      () => { $("copy-key").textContent = "Copied"; },
      () => { $("copy-key").textContent = "Select the key and copy it"; },
    );
  });
  $("saved-key").addEventListener("click", () => {
    $("new-key").textContent = "";
    load();
  });

  // An invite link carries its token after "#", which never reaches a
  // server. Take it out of the address bar and history before using it.
  const m = location.hash.match(/^#invite=([A-Za-z0-9_]+)$/);
  if (m) {
    history.replaceState(null, "", location.pathname);
    redeem(m[1]);
  } else {
    load();
  }
});
