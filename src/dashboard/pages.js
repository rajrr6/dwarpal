// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// Dashboard pages for the portal, LLM routes, plugins and the extra
// settings. Loaded after app.js and uses its helpers (api, toast, cell,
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

  // A table with these column headings; returns { table, tbody }.
  function table(headings) {
    const t = make("table");
    const tr = make("tr");
    for (const h of headings) tr.appendChild(make("th", h));
    const thead = make("thead");
    thead.appendChild(tr);
    const tbody = make("tbody");
    t.append(thead, tbody);
    return { table: t, tbody };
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
        cell(tr, i.expires);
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

  window.dwarpalPages = { portal, llm, plugins, settings };
})();
