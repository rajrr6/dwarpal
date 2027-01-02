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

      const invites = (await api("GET", "invites")).filter((i) => servesProject(i.routes));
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

  const money = (usd) => (usd === null || usd === undefined ? "no limit" : "$" + Number(usd).toFixed(usd < 1 ? 4 : 2));

  function budgetText(b) {
    if (!b) return "none";
    const parts = [];
    if (b.key_per_day) parts.push(money(b.key_per_day) + " a day per key");
    if (b.key_per_month) parts.push(money(b.key_per_month) + " a month per key");
    if (b.route_per_day) parts.push(money(b.route_per_day) + " a day for the route");
    if (b.route_per_month) parts.push(money(b.route_per_month) + " a month for the route");
    return parts.join(", ");
  }

  function guardText(g) {
    if (!g) return "none";
    const parts = [];
    if (g.deny) parts.push(g.deny + " deny pattern" + (g.deny === 1 ? "" : "s"));
    if (g.allow) parts.push(g.allow + " allow pattern" + (g.allow === 1 ? "" : "s"));
    if (g.block && g.block.length) parts.push("blocks " + g.block.join(", "));
    if (g.injection) parts.push("prompt-injection phrases");
    return parts.join(", ") || "none";
  }

  // Bar of spend against its limit, as text so it reads on any screen.
  function spendCell(tr, spent, limit) {
    if (limit === null || limit === undefined) return cell(tr, money(spent), "num");
    const pct = limit ? Math.round((100 * spent) / limit) : 0;
    return cell(tr, money(spent) + " of " + money(limit) + " (" + pct + "%)", pct >= 100 ? "num bad" : pct >= 80 ? "num warn" : "num");
  }

  async function llm() {
    await draw($("#llm-body"), async () => {
      const c = await config();
      if (!c.llm && !c.mcp) return [make("p", "No LLM or MCP routes are set up. Add an [llm] or [mcp] section to the config to use them.", "muted")];

      const out = [];
      const llmRoutes = c.llm ? c.llm.routes.filter((r) => inProject(r.route)) : [];
      if (c.llm) {
        out.push(make("h3", "LLM routes"));
        if (!llmRoutes.length) out.push(make("p", state.project ? "This project has no LLM routes." : "The [llm] section has no routes.", "muted"));
      }
      for (const r of llmRoutes) {
        out.push(make("h4", r.route));
        out.push(details([
          ["Tokens per minute", r.tokens_per_minute || "no limit"],
          ["Max tokens per request", r.max_tokens_per_request || "no limit"],
          ["Spend budget", budgetText(r.budget)],
          ["Prompt cache", r.cache ? "answers kept " + r.cache.ttl_secs + " s, up to " + r.cache.max_entries + (r.cache.shared ? ", shared between keys" : ", per key") : "off"],
          ["Prompt checks", guardText(r.guard)],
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

      if (c.llm && c.llm.prices && c.llm.prices.length) {
        out.push(make("h3", "Prices"));
        out.push(make("p", "US dollars per million tokens. The first model pattern that matches is used.", "muted"));
        const { table: t, tbody } = table(["Model", "Input", "Cached input", "Output"]);
        fill(tbody, c.llm.prices, (tr, p) => {
          cell(tr, p.model);
          cell(tr, "$" + p.input, "num");
          cell(tr, "$" + (p.cached_input ?? p.input), "num");
          cell(tr, "$" + p.output, "num");
        });
        out.push(t);
      }

      if (c.llm) {
        const spend = await api("GET", "llm/spend");
        const budgets = spend.budgets.filter((b) => inProject(b.route));
        if (budgets.length) {
          out.push(make("h3", "Spend this UTC day and month"));
          const { table: t, tbody } = table(["Route", "Who", "Today", "This month"]);
          fill(tbody, budgets, (tr, b) => {
            cell(tr, b.route);
            cell(tr, b.who === "*" ? "whole route" : b.who.replace(/^key:/, "").replace(/^ip:/, "IP "));
            spendCell(tr, b.today_usd, b.day_limit_usd);
            spendCell(tr, b.month_usd, b.month_limit_usd);
          });
          out.push(t);
        }

        out.push(make("h3", "Usage"));
        const usage = (await api("GET", "llm/usage")).filter((u) => inProject(u.route));
        if (!usage.length) {
          out.push(make("p", "No LLM requests yet.", "muted"));
        } else {
          const { table: t, tbody } = table(["Route", "Consumer", "Requests", "Tokens", "Cost", "Cache hits", "Saved", "Estimated", "Blocked", "Refused"]);
          fill(tbody, usage, (tr, u) => {
            cell(tr, u.route);
            cell(tr, u.consumer || "open route", u.consumer ? "" : "muted");
            cell(tr, u.requests, "num");
            cell(tr, u.tokens, "num");
            cell(tr, money(u.cost_usd), "num");
            cell(tr, u.cache_hits, "num");
            cell(tr, money(u.saved_usd), "num");
            cell(tr, u.estimated, "num");
            cell(tr, u.blocked, u.blocked ? "num bad" : "num");
            cell(tr, u.refused, "num");
          });
          out.push(t);
        }
      }

      const mcpRoutes = c.mcp ? c.mcp.routes.filter((r) => inProject(r.route)) : [];
      if (c.mcp) {
        out.push(make("h3", "MCP routes"));
        if (!mcpRoutes.length) out.push(make("p", state.project ? "This project has no MCP routes." : "The [mcp] section has no routes.", "muted"));
      }
      for (const r of mcpRoutes) {
        out.push(make("h4", r.route));
        const keys = Object.entries(r.keys || {}).map(([k, v]) => k + ": " + v.join(", "));
        out.push(details([
          ["Allowed tools", joinOr(r.allow_tools, "all")],
          ["Denied tools", joinOr(r.deny_tools, "none")],
          ["Per key", joinOr(keys, "same for every key")],
          ["Tool calls per minute", r.calls_per_minute || "no limit"],
        ]));
      }
      if (mcpRoutes.length) {
        const tools = (await api("GET", "mcp/usage")).filter((u) => inProject(u.route));
        if (!tools.length) {
          out.push(make("p", "No tool calls yet.", "muted"));
        } else {
          const { table: t, tbody } = table(["Route", "Tool", "Calls", "Denied", "Over the limit"]);
          fill(tbody, tools, (tr, u) => {
            cell(tr, u.route);
            cell(tr, u.tool || "(no name)");
            cell(tr, u.calls, "num");
            cell(tr, u.denied, u.denied ? "num bad" : "num");
            cell(tr, u.limited, u.limited ? "num warn" : "num");
          });
          out.push(t);
        }
      }
      return out;
    });
  }

  // ---- plugins ---------------------------------------------------------------

  async function plugins() {
    await draw($("#plugins-body"), async () => {
      const p = await api("GET", "plugins");
      const out = [make("p", "Calls that ran past their time limit: " + p.timeouts, p.timeouts ? "bad" : "muted")];
      const list = p.plugins.filter((x) => servesProject(x.routes));
      if (!list.length) {
        out.push(make("p", state.project ? "No plugin runs on this project's routes." : "No plugins are loaded.", "muted"));
        return out;
      }
      if (state.project) out.push(make("p", "Plugins that run on every route are listed in every project. The timeout count is for all projects.", "muted small"));
      const { table: t, tbody } = table(["Name", "Routes", "On request", "On response", "Fail open", "Fuel", "Timeout ms", "Calls", "Failures"]);
      fill(tbody, list, (tr, x) => {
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
      if (state.project) out.push(make("p", "These settings apply to the whole gateway, all projects together.", "notice"));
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
      out.push(...(await maintenanceCard()));
      out.push(...(await secretsCard()));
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

  // Maintenance mode for the whole gateway (or the routes [maintenance]
  // lists): a switch for Owners and Admins, who hold Access on every
  // project. The bypass header's secret is set in the config file only.
  async function maintenanceCard() {
    const m = await api("GET", "maintenance");
    const out = [make("h3", "Maintenance mode")];
    out.push(make("p", "When on, the routes it covers answer every request themselves, without their upstreams, "
      + "except for the listed addresses and requests with the bypass header. Routes with their own terminate "
      + "settings keep them. The health check and this dashboard are never affected.", "muted"));
    const me = state.me;
    const may = !(window.dwarpalAccess && me) || me.permissions.all.includes("access");
    const l = make("label", null, "check");
    const cb = make("input");
    cb.type = "checkbox";
    cb.name = "maintenance";
    cb.checked = !!m.enabled;
    cb.disabled = !may;
    l.append(cb, document.createTextNode(m.enabled ? " On: requests are answered with " + m.status : " Off"));
    if (!may) l.title = "Turning maintenance mode on or off needs the Admin or Owner role on all projects.";
    cb.addEventListener("change", async () => {
      const on = cb.checked;
      const what = (m.routes || []).length ? "routes " + m.routes.join(", ") : "every route";
      if (!confirm((on ? "Turn maintenance mode on for " : "Turn maintenance mode off for ") + what + "? This takes effect at once.")) {
        cb.checked = !on;
        return;
      }
      try {
        await api("POST", "maintenance", { enabled: on });
        toast("Maintenance mode is " + (on ? "on." : "off."));
      } catch (e) {
        toast(e.message, true);
      }
      settings();
    });
    out.push(l);
    out.push(details([
      ["Routes", joinOr(m.routes, "all routes")],
      ["Status", m.status],
      ["Retry-After", m.retry_after_secs ? m.retry_after_secs + " s" : "not sent"],
      ["Body", m.body ? "custom (" + (m.content_type || "application/json; charset=utf-8") + ")" : "the gateway's JSON error"],
      ["Addresses that still pass", joinOr(m.allow_ips, "none")],
      ["Bypass header", m.allow_header ? m.allow_header.name + (m.allow_header.value_set ? " (secret set)" : "") : "none"],
    ]));
    return out;
  }

  // Where each secret in [secrets.env] comes from, its version and last
  // fetch. Values never reach the dashboard.
  async function secretsCard() {
    let s;
    // Only those who see every project may see where secrets come from.
    try { s = await api("GET", "secrets"); } catch (_) { return []; }
    if (!s.configured) return [];
    const out = [make("h3", "Secrets")];
    out.push(make("p", s.refresh_secs
      ? "Fetched from their stores every " + s.refresh_secs + " s; a change is applied at once. A failed fetch keeps the last good value."
      : "Fetched at start and on each reload that changes [secrets].", "muted"));
    const { table: t, tbody } = table(["Variable", "From", "Version", "Fetched", "Changed", "Status"]);
    const when = (iso) => (iso ? date(Date.parse(iso) / 1000) : "");
    fill(tbody, s.secrets, (tr, x) => {
      cell(tr, x.name);
      cell(tr, x.source);
      cell(tr, x.version || "");
      cell(tr, when(x.fetched_at));
      cell(tr, when(x.changed_at));
      cell(tr, x.error ? "last fetch failed: " + x.error : "ok", x.error ? "bad" : "ok");
    });
    out.push(t);
    const me = state.me;
    const mayFetch = !(window.dwarpalAccess && me) || window.dwarpalAccess.can("gateway");
    if (mayFetch) {
      const p = make("p");
      button(p, "Fetch secrets now", "", async () => {
        try {
          const r = await api("POST", "secrets/refresh");
          toast(r.changed && r.changed.length ? "Changed and applied: " + r.changed.join(", ") : "Fetched; nothing changed");
        } catch (e) {
          toast(e.message, true);
        }
        settings();
      });
      out.push(p);
    }
    return out;
  }

  // ---- projects --------------------------------------------------------------
  //
  // Projects group routes, such as the modules of a product. Each card
  // shows a project's last minutes of traffic and errors; "Open" makes the
  // whole dashboard follow it. The form adds or edits a project and moves
  // routes into or out of it.

  function projectStats(names) {
    const samples = obs.samples;
    const out = { rps: null, errRate: null, failed: 0 };
    if (samples.length >= 2) {
      const b = samples[samples.length - 1];
      const a = samples.find((x) => x.t >= b.t - 60000) || samples[0];
      const sum = (smp) => {
        const z = { n: 0, e: 0 };
        for (const [name, r] of Object.entries(smp.routes)) if (names.has(name)) { z.n += r.requests; z.e += r.status_4xx + r.status_5xx; }
        return z;
      };
      const x = sum(a);
      const y = sum(b);
      const secs = (b.t - a.t) / 1000;
      if (secs > 0) {
        out.rps = Math.max(0, y.n - x.n) / secs;
        out.errRate = y.n - x.n > 0 ? (100 * Math.max(0, y.e - x.e)) / (y.n - x.n) : null;
      }
    }
    const since = Date.now() - 5 * 60 * 1000;
    out.failed = obs.errors.filter((e) => e.ts_ms >= since && e.route && names.has(e.route)).length;
    return out;
  }

  async function projects() {
    const body = $("#projects-body");
    await draw(body, async () => {
      const c = await config();
      const out = [];
      const groups = c.projects.map((p) => ({ ...p, key: p.name, routes: c.routes.filter((r) => r.project === p.name) }));
      const loose = c.routes.filter((r) => !r.project);
      if (c.projects.length && loose.length) groups.push({ name: "No project", key: NO_PROJECT, description: "Routes that belong to no project yet.", routes: loose, loose: true });

      if (!c.projects.length) {
        out.push(make("p", "No projects yet. Add one below, choose the routes that make it up, and then follow it from the picker at the top.", "notice"));
      } else {
        const grid = make("div", null, "project-grid");
        for (const g of groups) {
          const names = new Set(g.routes.map((r) => r.name));
          const st = projectStats(names);
          const card = make("div", null, "project-card" + (state.project === g.key ? " current" : ""));
          const head = make("div", null, "project-card-head");
          head.append(make("h3", g.name), make("span", g.routes.length + (g.routes.length === 1 ? " route" : " routes"), "muted small"));
          card.appendChild(head);
          if (g.description) card.appendChild(make("p", g.description, "muted small"));
          const nums = make("div", null, "project-nums");
          const num = (label, value, cls) => {
            const d = make("div");
            d.append(make("div", value, "value" + (cls ? " " + cls : "")), make("div", label, "label"));
            nums.appendChild(d);
          };
          num("req/s, last min", st.rps === null ? "–" : rate(st.rps));
          num("error rate", st.errRate === null ? "–" : share(st.errRate), st.errRate > 5 ? "bad" : "");
          num("failed, 5 min", String(st.failed), st.failed ? "bad" : "");
          card.appendChild(nums);
          card.appendChild(make("p", g.routes.length ? g.routes.map((r) => r.name).join(", ") : "No routes yet.", "small project-routes"));
          const actions = make("div", null, "detail-actions");
          const open = make("button", state.project === g.key ? "Showing" : "Open", state.project === g.key ? "secondary" : "");
          open.type = "button";
          open.disabled = state.project === g.key;
          open.addEventListener("click", () => pickProject(g.key).then(() => show("overview")));
          actions.appendChild(open);
          if (!g.loose) {
            const edit = make("button", "Edit", "secondary");
            edit.type = "button";
            edit.addEventListener("click", () => editProject(g));
            const del = make("button", "Delete", "danger");
            del.type = "button";
            del.addEventListener("click", () => deleteProject(g));
            actions.append(edit, del);
          }
          card.appendChild(actions);
          grid.appendChild(card);
        }
        out.push(grid);
      }

      out.push(make("h3", "Add or edit a project"));
      out.push(projectForm(c));
      return out;
    });
  }

  function projectForm(c) {
    const f = make("form", null, "grid");
    f.id = "project-form";
    f.append(
      field("Name", "name", { required: true, pattern: "[A-Za-z0-9._\\-]{1,64}", placeholder: "billing" }),
      field("Description (optional)", "description", { maxlength: "300", placeholder: "Invoices, payments and refunds" }),
    );
    const box = make("fieldset", null, "route-picks");
    box.appendChild(make("legend", "Routes in this project"));
    if (!c.routes.length) box.appendChild(make("p", "There are no routes yet.", "muted small"));
    for (const r of c.routes) {
      const l = make("label", null, "check");
      const cb = make("input");
      cb.type = "checkbox";
      cb.name = "route";
      cb.value = r.name;
      l.append(cb, document.createTextNode(" " + r.name + " "), make("span", r.path_prefix + (r.project ? " · now in " + r.project : ""), "muted small"));
      box.appendChild(l);
    }
    f.appendChild(box);
    const actions = make("div", null, "actions");
    const save = make("button", "Save project");
    save.type = "submit";
    const clear = make("button", "Clear", "secondary");
    clear.type = "reset";
    clear.addEventListener("click", () => { f._orig = null; el(f, "name").readOnly = false; });
    actions.append(save, clear);
    f.appendChild(actions);
    f.addEventListener("submit", async (e) => {
      e.preventDefault();
      const name = el(f, "name").value.trim();
      const project = { name };
      const description = el(f, "description").value.trim();
      if (description) project.description = description;
      const want = new Set([...f.querySelectorAll('input[name="route"]:checked')].map((x) => x.value));
      try {
        await api("PUT", "projects/" + encodeURIComponent(name), project);
        // Move routes in and out, one change each. A route already in
        // another project moves to this one.
        let moved = 0;
        for (const r of state.config.routes) {
          const inIt = r.project === name;
          if (want.has(r.name) === inIt) continue;
          const next = { ...r };
          if (want.has(r.name)) next.project = name; else delete next.project;
          await api("PUT", "routes/" + encodeURIComponent(r.name), next);
          moved++;
        }
        toast("Saved project " + name + (moved ? ", and moved " + moved + (moved === 1 ? " route." : " routes.") : "."));
        await loadConfig();
        await projects();
      } catch (err) { toast(err.message, true); await loadConfig(); await projects(); }
    });
    return f;
  }

  function editProject(g) {
    const f = $("#project-form");
    el(f, "name").value = g.name;
    el(f, "name").readOnly = true;
    el(f, "description").value = g.description || "";
    const names = new Set(g.routes.map((r) => r.name));
    for (const cb of f.querySelectorAll('input[name="route"]')) cb.checked = names.has(cb.value);
    f._orig = g;
    f.scrollIntoView({ behavior: "smooth" });
  }

  async function deleteProject(g) {
    const n = g.routes.length;
    const ask = n
      ? "Delete project '" + g.name + "'? Its " + n + (n === 1 ? " route stays" : " routes stay") + " and will belong to no project."
      : "Delete project '" + g.name + "'?";
    if (!confirm(ask)) return;
    try {
      for (const r of g.routes) {
        const next = { ...r };
        delete next.project;
        await api("PUT", "routes/" + encodeURIComponent(r.name), next);
      }
      await api("DELETE", "projects/" + encodeURIComponent(g.name));
      toast("Deleted project " + g.name + ".");
      if (state.project === g.name) await pickProject("");
      else await loadConfig();
      await projects();
    } catch (err) { toast(err.message, true); }
  }

  // ---- observability ---------------------------------------------------------
  //
  // Live charts of traffic, error rate, errors by type and latency, and the
  // failed requests behind them. The admin API keeps running totals, so this
  // page samples GET /api/stats every few seconds while you are signed in
  // and charts the change between samples. Failed requests come from the
  // gateway's error log (GET /api/errors), which also covers the minutes
  // before the tab was opened. Click a bar, a legend entry or an endpoint to
  // narrow the list of failed requests to it.

  const SAMPLE_MS = 2000;
  const KEEP_MS = 15 * 60 * 1000;
  const SHOW_ROWS = 200;
  // Upper bounds of the gateway's latency buckets, in ms (src/stats.rs).
  const BOUNDS_MS = [0.5, 1, 2.5, 5, 10, 25, 50, 100, 250, 500, 1000, 2500, 5000, 10000];
  const SVG = "http://www.w3.org/2000/svg";
  // The eight categorical slots, in their fixed order, checked for
  // colour-blind separation on the dashboard's light and dark card colours:
  // all eight as neighbours (the stacked error bars), and the first three
  // as any pair (line charts, which use only those).
  const SERIES = {
    light: ["#257de0", "#f47230", "#00b894", "#f2a600", "#ee7fac", "#008a17", "#6a4ce2", "#ec4647"],
    dark: ["#338ced", "#e76624", "#00a888", "#d28e05", "#e24d8b", "#0aac23", "#9887ef", "#eb6263"],
  };
  // Error types, each with its fixed colour slot, so a type keeps its
  // colour whatever the filters show.
  const ERROR_TYPES = [
    { key: "up5xx", name: "Upstream 5xx", help: "The service answered with a server error." },
    { key: "unreachable", name: "Upstream unreachable", help: "No healthy target, or the connection to it failed." },
    { key: "gateway", name: "Gateway error", help: "The gateway itself failed: a plugin, an overload or an internal error." },
    { key: "rate", name: "Rate limited", help: "Refused for going over a rate limit." },
    { key: "auth", name: "Auth refused", help: "Missing or wrong key, token or certificate, or an address that is not allowed." },
    { key: "noroute", name: "No route", help: "No route matches the host, path or method." },
    { key: "bad", name: "Bad request", help: "The gateway could not accept the request, for example a body that is too large." },
    { key: "up4xx", name: "Upstream 4xx", help: "The service refused the request." },
  ];
  const TYPE_BY_KEY = Object.fromEntries(ERROR_TYPES.map((t, i) => [t.key, { ...t, slot: i }]));

  function errorType(e) {
    switch (e.outcome) {
      case "rate_limited": return "rate";
      case "unauthorized": case "forbidden": return "auth";
      case "upstream_error": case "no_healthy_upstream": return "unreachable";
      case "no_route": case "method_not_allowed": return "noroute";
      case "bad_request": case "body_too_large": return "bad";
      case "proxied": case "plugin": case "upgraded": return e.status >= 500 ? "up5xx" : "up4xx";
      default: return "gateway";
    }
  }

  // An endpoint for grouping: ids in the path (numbers, UUIDs, long hex or
  // long mixed tokens) become ":id", so /orders/42 and /orders/43 group.
  function endpointOf(e) {
    const path = (e.path || "").split("?")[0].split("/").map((seg) =>
      /^\d+$/.test(seg) || /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(seg) ||
      /^[0-9a-f]{16,}$/i.test(seg) || (seg.length >= 20 && /\d/.test(seg) && /[a-z]/i.test(seg)) ? ":id" : seg).join("/");
    return e.method + " " + path;
  }

  const obs = {
    samples: [], errors: [], seen: new Set(), errorsLoaded: false, lastErrorMs: 0,
    route: "", windowMs: 5 * 60 * 1000, busy: false, hover: null,
    // Narrowing of the failed-request list: a time range, a type, an
    // endpoint and free text. The open row shows its details.
    pick: { range: null, type: "", endpoint: "", text: "" }, open: "",
  };

  async function sampleNow() {
    if (obs.busy || !state.token || $("#tabs").hidden || document.hidden) return;
    obs.busy = true;
    try {
      const [s, errs] = await Promise.all([
        api("GET", "stats"),
        api("GET", obs.errorsLoaded ? "errors/" + Math.max(0, obs.lastErrorMs - 1) : "errors"),
      ]);
      const routes = {};
      for (const r of s.routes) routes[r.route] = r;
      const now = Date.now();
      const last = obs.samples[obs.samples.length - 1];
      // Totals that went down mean the gateway restarted: start again.
      if (last && s.total_requests < last.total) { obs.samples = []; obs.errors = []; obs.seen.clear(); }
      obs.samples.push({ t: now, total: s.total_requests, routes });
      while (obs.samples.length && obs.samples[0].t < now - KEEP_MS) obs.samples.shift();

      // The error log answers newest first; keep ours oldest first.
      for (const e of errs.slice().reverse()) {
        const id = e.ts_ms + " " + e.request_id;
        if (obs.seen.has(id)) continue;
        obs.seen.add(id);
        e.type = errorType(e);
        e.endpoint = endpointOf(e);
        obs.errors.push(e);
        obs.lastErrorMs = Math.max(obs.lastErrorMs, e.ts_ms);
      }
      obs.errorsLoaded = true;
      while (obs.errors.length && obs.errors[0].ts_ms < now - KEEP_MS) obs.seen.delete(obs.errors[0].ts_ms + " " + obs.errors.shift().request_id);
      if (!$("#observability").hidden) observability();
    } catch (_) {
      // Shown by api(); the next sample tries again.
    } finally {
      obs.busy = false;
    }
  }

  // Counters of one sample, for one route or summed over all of them.
  function counters(sample, route) {
    const z = { requests: 0, ok: 0, c4: 0, c5: 0, lat: new Array(BOUNDS_MS.length + 1).fill(0) };
    for (const [name, r] of Object.entries(sample.routes)) {
      if (route ? name !== route : !inProject(name)) continue;
      z.requests += r.requests;
      z.ok += r.status_2xx + r.status_3xx;
      z.c4 += r.status_4xx;
      z.c5 += r.status_5xx;
      (r.latency || []).forEach((n, i) => { if (i < z.lat.length) z.lat[i] += n; });
    }
    return z;
  }

  // The change between two samples, as rates, error shares and latency.
  function between(a, b, route) {
    const x = counters(a, route);
    const y = counters(b, route);
    const secs = (b.t - a.t) / 1000;
    const d = (k) => Math.max(0, y[k] - x[k]);
    const lat = y.lat.map((n, i) => Math.max(0, n - x.lat[i]));
    const n = d("requests");
    return {
      t: b.t, secs, requests: n, n4: d("c4"), n5: d("c5"),
      ok: d("ok") / secs, c4: d("c4") / secs, c5: d("c5") / secs,
      e4: n ? (100 * d("c4")) / n : null, e5: n ? (100 * d("c5")) / n : null,
      p50: percentile(lat, 0.5), p95: percentile(lat, 0.95), p99: percentile(lat, 0.99),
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
  const share = (v) => (v === null || v === undefined ? "–" : v === 0 ? "0%" : v >= 10 ? v.toFixed(0) + "%" : v.toFixed(1) + "%");
  const pct = (n, d) => (d ? ((100 * n) / d).toFixed(1) + "%" : "–");
  const clock = (t) => new Date(t).toTimeString().slice(0, 8);
  const count = (v) => String(Math.round(v));
  const palette = () => SERIES[matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light"];
  const inkOf = () => { const css = getComputedStyle(document.documentElement); return (v) => css.getPropertyValue(v).trim(); };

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

  // A legend item: a colour swatch and a name. The swatch colour is the
  // one style set from script (CSSOM, which the page's CSP allows).
  function legendItem(name, color, shape) {
    const item = make("span", null, "legend-item");
    const sw = make("span", null, "swatch" + (shape === "box" ? " box" : ""));
    sw.style.background = color;
    item.append(sw, document.createTextNode(name));
    return item;
  }

  // The frame every chart shares: title, legend, gridlines and time axis.
  // Returns the parts a chart draws into.
  function frame(title, note, legend, yMax, fmt, t0, t1) {
    const ink = inkOf();
    const box = make("div", null, "chart");
    const head = make("div", null, "chart-head");
    head.appendChild(make("h3", title));
    if (legend) head.appendChild(legend);
    box.appendChild(head);
    if (note) box.appendChild(make("p", note, "muted small chart-note"));
    const W = Math.max(300, ($("#observability-body").clientWidth || 900));
    const narrow = W < 560;
    const H = narrow ? 170 : 190;
    const m = { l: 52, r: narrow ? 16 : 112, t: 12, b: 24 };
    const pw = W - m.l - m.r;
    const ph = H - m.t - m.b;
    const x = (t) => m.l + ((t - t0) / (t1 - t0)) * pw;
    const y = (v) => m.t + ph - (v / yMax) * ph;
    const root = svg("svg", { width: W, height: H, viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": title });
    for (let i = 0; i <= 4; i++) {
      const v = (yMax * i) / 4;
      svg("line", { x1: m.l, x2: m.l + pw, y1: y(v), y2: y(v), stroke: ink("--line"), "stroke-width": 1 }, root);
      svg("text", { x: m.l - 8, y: y(v) + 4, "text-anchor": "end", "font-size": 11, fill: ink("--muted") }, root).textContent = fmt(v);
    }
    const ticks = narrow ? 2 : 4;
    for (let i = 0; i <= ticks; i++) {
      const t = t0 + ((t1 - t0) * i) / ticks;
      svg("text", { x: x(t), y: H - 6, "text-anchor": i === 0 ? "start" : i === ticks ? "end" : "middle", "font-size": 11, fill: ink("--muted") }, root).textContent = clock(t);
    }
    const plot = make("div", null, "chart-plot");
    const tip = make("div", null, "chart-tip small");
    tip.hidden = true;
    plot.append(root, tip);
    box.appendChild(plot);
    const place = (px) => {
      tip.hidden = false;
      tip.style.left = (px + 12 + 180 > W ? Math.max(0, px - 192) : px + 12) + "px";
      tip.style.top = m.t + "px";
    };
    return { box, root, tip, place, x, y, m, pw, ph, W, narrow, ink };
  }

  // A line chart of points [{t, ...}] with series [{key, name}], one y axis.
  function lineChart(title, note, points, series, fmt, t0, t1, opts) {
    const colors = palette();
    const slot = (i) => colors[(opts && opts.slots ? opts.slots[i] : i)];
    let legend = null;
    if (series.length > 1) {
      legend = make("div", null, "legend");
      series.forEach((s, i) => legend.appendChild(legendItem(s.name, slot(i))));
    }
    let top = 0;
    for (const p of points) for (const s of series) if (p[s.key] !== null) top = Math.max(top, p[s.key]);
    const yMax = (opts && opts.max) ? Math.min(opts.max, niceMax(top)) : niceMax(top);
    const f = frame(title, note, legend, yMax, fmt, t0, t1);
    const { root, x, y, m, pw, ph, ink } = f;
    const ends = [];
    series.forEach((s, i) => {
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
      if (d) svg("path", { d, fill: "none", stroke: slot(i), "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round" }, root);
      if (last) ends.push({ y: y(last[s.key]), name: s.name, color: slot(i), x: x(last.t), v: last[s.key] });
    });
    // Direct labels at the line ends, nudged apart and kept in the plot.
    if (!f.narrow) {
      ends.sort((a, b) => a.y - b.y);
      for (let i = 1; i < ends.length; i++) if (ends[i].y - ends[i - 1].y < 13) ends[i].y = ends[i - 1].y + 13;
      for (let i = ends.length - 1; i >= 0; i--) {
        const floor = i === ends.length - 1 ? m.t + ph : ends[i + 1].y - 13;
        if (ends[i].y > floor) ends[i].y = floor;
      }
    }
    for (const e of ends) {
      svg("circle", { cx: e.x, cy: y(e.v), r: 3.5, fill: e.color, stroke: ink("--card"), "stroke-width": 2 }, root);
      if (!f.narrow) svg("text", { x: m.l + pw + 8, y: e.y + 4, "font-size": 11, fill: ink("--fg") }, root).textContent = series.length > 1 ? e.name : fmt(e.v);
    }
    // Hover: a crosshair and the values at the nearest sample, kept across
    // the redraw each sample brings.
    const cross = svg("line", { y1: m.t, y2: m.t + ph, stroke: ink("--muted"), "stroke-width": 1, visibility: "hidden" }, root);
    const hit = svg("rect", { x: m.l, y: m.t, width: pw, height: ph, fill: "transparent" }, root);
    const hoverAt = (t) => {
      if (!points.length) return;
      let p = points[0];
      for (const q of points) if (Math.abs(q.t - t) < Math.abs(p.t - t)) p = q;
      cross.setAttribute("x1", x(p.t));
      cross.setAttribute("x2", x(p.t));
      cross.setAttribute("visibility", "visible");
      f.tip.replaceChildren(make("strong", clock(p.t)));
      for (const s of series) f.tip.appendChild(make("div", s.name + ": " + (p[s.key] === null ? "no requests" : fmt(p[s.key]))));
      f.place(x(p.t));
    };
    const at = (ev) => t0 + ((ev.clientX - root.getBoundingClientRect().left - m.l) / pw) * (t1 - t0);
    hit.addEventListener("mousemove", (ev) => { obs.hover = { title, t: at(ev) }; hoverAt(obs.hover.t); });
    hit.addEventListener("mouseleave", () => { obs.hover = null; f.tip.hidden = true; cross.setAttribute("visibility", "hidden"); });
    // A click on any line chart narrows the failed requests to that moment.
    hit.addEventListener("click", (ev) => {
      const t = at(ev);
      pickRange(t - SAMPLE_MS, t + SAMPLE_MS);
    });
    hit.style.cursor = "pointer";
    if (obs.hover && obs.hover.title === title) hoverAt(obs.hover.t);
    return f.box;
  }

  // Failed requests stacked by type in time buckets. A click on a bar
  // narrows the list below to its time; a click on a legend entry, to its
  // type.
  function errorBars(errors, t0, t1) {
    const colors = palette();
    const span = t1 - t0;
    const n = Math.max(1, Math.min(60, Math.floor(span / SAMPLE_MS)));
    const step = span / n;
    const buckets = Array.from({ length: n }, (_, i) => ({ from: t0 + i * step, to: t0 + (i + 1) * step, total: 0, by: {} }));
    for (const e of errors) {
      const i = Math.min(n - 1, Math.floor((e.ts_ms - t0) / step));
      if (i < 0) continue;
      buckets[i].total++;
      buckets[i].by[e.type] = (buckets[i].by[e.type] || 0) + 1;
    }
    const present = ERROR_TYPES.filter((t) => errors.some((e) => e.type === t.key));
    const legend = make("div", null, "legend");
    for (const t of present) {
      const item = legendItem(t.name, colors[TYPE_BY_KEY[t.key].slot], "box");
      const b = make("button", null, "legend-button" + (obs.pick.type === t.key ? " on" : ""));
      b.type = "button";
      b.title = t.help + " Click to list only these.";
      b.setAttribute("aria-pressed", obs.pick.type === t.key ? "true" : "false");
      b.appendChild(item);
      b.addEventListener("click", () => { obs.pick.type = obs.pick.type === t.key ? "" : t.key; observability(); });
      legend.appendChild(b);
    }
    const top = buckets.reduce((a, b) => Math.max(a, b.total), 0);
    const yMax = niceMax(Math.max(4, top));
    const f = frame("Failed requests by type", "Each bar is " + Math.round(step / 1000) + " s. Click a bar to list its requests below.", present.length ? legend : null, yMax, count, t0, t1);
    const { root, x, y, m, ph, ink } = f;
    const bw = Math.max(2, (x(t0 + step) - x(t0)) - 2);
    const sel = obs.pick.range;
    for (const bk of buckets) {
      if (!bk.total) continue;
      const g = svg("g", {}, root);
      const chosen = sel && bk.from < sel.to && bk.to > sel.from;
      if (sel && !chosen) g.setAttribute("opacity", "0.35");
      let base = m.t + ph;
      for (const t of ERROR_TYPES) {
        const c = bk.by[t.key];
        if (!c) continue;
        const h = (c / yMax) * ph;
        // A 1 px gap in the card colour between stacked segments.
        svg("rect", { x: x(bk.from) + 1, y: base - h, width: bw, height: Math.max(1, h - 1), fill: colors[TYPE_BY_KEY[t.key].slot], rx: 1.5 }, g);
        base -= h;
      }
    }
    // Hit targets: the whole column of each bucket, taller than its bar.
    const cross = svg("rect", { y: m.t, height: ph, fill: ink("--muted"), opacity: "0.08", visibility: "hidden" }, root);
    for (const bk of buckets) {
      const hit = svg("rect", { x: x(bk.from), y: m.t, width: Math.max(2, x(bk.to) - x(bk.from)), height: ph, fill: "transparent" }, root);
      hit.style.cursor = bk.total ? "pointer" : "default";
      const show = () => {
        cross.setAttribute("x", x(bk.from));
        cross.setAttribute("width", Math.max(2, x(bk.to) - x(bk.from)));
        cross.setAttribute("visibility", "visible");
        f.tip.replaceChildren(make("strong", clock(bk.from) + " to " + clock(bk.to)));
        if (!bk.total) f.tip.appendChild(make("div", "No failed requests"));
        for (const t of ERROR_TYPES) if (bk.by[t.key]) f.tip.appendChild(make("div", t.name + ": " + bk.by[t.key]));
        f.place(x(bk.to));
      };
      hit.addEventListener("mouseenter", () => { obs.hover = { title: "bars", t: (bk.from + bk.to) / 2 }; show(); });
      hit.addEventListener("mouseleave", () => { obs.hover = null; f.tip.hidden = true; cross.setAttribute("visibility", "hidden"); });
      hit.addEventListener("click", () => { if (bk.total) pickRange(bk.from, bk.to); });
      if (obs.hover && obs.hover.title === "bars" && obs.hover.t >= bk.from && obs.hover.t < bk.to) show();
    }
    if (!errors.length) {
      svg("text", { x: m.l + f.pw / 2, y: m.t + ph / 2, "text-anchor": "middle", "font-size": 13, fill: ink("--muted") }, root).textContent = "No failed requests in this window";
    }
    return f.box;
  }

  function pickRange(from, to) {
    const r = obs.pick.range;
    obs.pick.range = r && r.from === from && r.to === to ? null : { from, to };
    observability();
    const list = $("#failed-requests");
    if (list && obs.pick.range) list.scrollIntoView({ behavior: "smooth", block: "start" });
  }

  // One headline number.
  function tile(label, value, sub, cls) {
    const c = make("div", null, "card");
    c.append(make("div", label, "label"), make("div", value, "value" + (cls ? " " + cls : "")));
    if (sub) c.appendChild(make("div", sub, "sub"));
    return c;
  }

  // A select built from [value, label] pairs, that redraws on change.
  function picker(label, options, value, onPick) {
    const s = make("select");
    s.setAttribute("aria-label", label);
    for (const [v, text] of options) {
      const o = make("option", text);
      o.value = String(v);
      s.appendChild(o);
    }
    s.value = String(value);
    s.addEventListener("change", () => { s.blur(); onPick(s.value); observability(); });
    return s;
  }

  function observability() {
    const body = $("#observability-body");
    // Keep an open menu or a half-typed search working: skip redraws while
    // one of this page's controls has focus.
    const focused = document.activeElement;
    if (body.contains(focused) && (focused.tagName === "SELECT" || focused.tagName === "INPUT")) return;

    const samples = obs.samples;
    const out = [];
    const names = new Set(samples.length ? Object.keys(samples[samples.length - 1].routes).filter(inProject) : []);
    for (const e of obs.errors) if (inProject(e.route || "(no route)")) names.add(e.route || "(no route)");
    const routeList = [...names].sort();
    if (obs.route && !routeList.includes(obs.route)) obs.route = "";

    const controls = make("div", null, "controls");
    controls.append(
      picker("Route", [["", state.project ? "All routes in " + projectLabel(state.project) : "All routes"], ...routeList.map((n) => [n, n])], obs.route, (v) => { obs.route = v; }),
      picker("Time window", [[60000, "Last minute"], [300000, "Last 5 minutes"], [900000, "Last 15 minutes"]], obs.windowMs, (v) => { obs.windowMs = Number(v); obs.pick.range = null; }),
      make("span", "Updates every " + SAMPLE_MS / 1000 + " s.", "muted small"),
    );
    out.push(controls);

    if (samples.length < 2 && !obs.errors.length) {
      out.push(make("p", "Collecting data. The charts appear after a few seconds.", "muted"));
      body.replaceChildren(...out);
      return;
    }

    // The window, or as much of it as there is data for.
    const t1 = samples.length ? samples[samples.length - 1].t : Date.now();
    const oldest = Math.min(samples.length ? samples[0].t : t1, obs.errors.length ? obs.errors[0].ts_ms : t1);
    const t0 = Math.max(t1 - obs.windowMs, Math.min(oldest, t1 - 10000));
    const inWin = samples.filter((s) => s.t >= t0);
    const points = [];
    for (let i = 1; i < inWin.length; i++) points.push(between(inWin[i - 1], inWin[i], obs.route));
    const routeOf = (e) => e.route || "(no route)";
    const errors = obs.errors.filter((e) => e.ts_ms >= t0 && e.ts_ms <= t1 + SAMPLE_MS && (obs.route ? routeOf(e) === obs.route : inProject(routeOf(e))));

    // Headline numbers for the window.
    const whole = inWin.length >= 2 ? between(inWin[0], inWin[inWin.length - 1], obs.route) : null;
    const byType = {};
    for (const e of errors) byType[e.type] = (byType[e.type] || 0) + 1;
    const topType = ERROR_TYPES.filter((t) => byType[t.key]).sort((a, b) => byType[b.key] - byType[a.key])[0];
    const byEndpoint = new Map();
    for (const e of errors) {
      const k = routeOf(e) + "\u0000" + e.endpoint;
      let g = byEndpoint.get(k);
      if (!g) { g = { route: routeOf(e), endpoint: e.endpoint, n: 0, statuses: {}, types: {}, last: 0, consumers: new Set() }; byEndpoint.set(k, g); }
      g.n++;
      g.statuses[e.status] = (g.statuses[e.status] || 0) + 1;
      g.types[e.type] = (g.types[e.type] || 0) + 1;
      g.last = Math.max(g.last, e.ts_ms);
      if (e.consumer) g.consumers.add(e.consumer);
    }
    const endpoints = [...byEndpoint.values()].sort((a, b) => b.n - a.n);
    const cards = make("div", null, "cards");
    cards.append(
      tile("Requests", whole ? count(whole.requests) : "–", whole ? rate(whole.requests / whole.secs) : "since this tab opened"),
      tile("Error rate", whole ? pct(whole.n4 + whole.n5, whole.requests) : "–", whole ? pct(whole.n5, whole.requests) + " were 5xx" : "", whole && whole.n5 ? "bad" : ""),
      tile("Failed requests", count(errors.length), topType ? "most: " + topType.name : "none", errors.length ? "bad" : ""),
      tile("Worst endpoint", endpoints.length ? String(endpoints[0].n) : "–", endpoints.length ? endpoints[0].endpoint : "none"),
      tile("Latency p95", whole ? ms(whole.p95) : "–", whole ? "p50 " + ms(whole.p50) : ""),
    );
    out.push(cards);

    out.push(errorBars(errors, t0, t1));
    out.push(lineChart("Error rate", "Share of requests that failed, per sample. Click to list the failures at that moment.", points,
      [{ key: "e5", name: "5xx" }, { key: "e4", name: "4xx" }], share, t0, t1, { slots: [2, 1], max: 100 }));
    out.push(lineChart("Requests per second", null, points,
      [{ key: "ok", name: "2xx and 3xx" }, { key: "c4", name: "4xx" }, { key: "c5", name: "5xx" }], rate, t0, t1, { slots: [0, 1, 2] }));
    out.push(lineChart("Latency", "Estimated from the gateway's latency buckets; over 10 s shows as 10 s.", points,
      [{ key: "p50", name: "p50" }, { key: "p95", name: "p95" }, { key: "p99", name: "p99" }], ms, t0, t1, { slots: [0, 1, 2] }));

    // Where the errors come from.
    out.push(make("h3", "Failing endpoints"));
    if (!endpoints.length) {
      out.push(make("p", "No failed requests in this window.", "muted"));
    } else {
      out.push(make("p", "Paths are grouped with ids replaced by :id. Click a row to list its requests.", "muted small"));
      const { table: t, tbody } = table(["Endpoint", "Route", "Failures", "Status codes", "Main cause", "Consumers", "Last seen"]);
      fill(tbody, endpoints.slice(0, 15), (tr, g) => {
        tr.className = "clickable" + (obs.pick.endpoint === g.endpoint ? " picked" : "");
        tr.tabIndex = 0;
        cell(tr, g.endpoint, "mono");
        cell(tr, g.route);
        cell(tr, g.n, "num bad");
        cell(tr, Object.entries(g.statuses).sort((a, b) => b[1] - a[1]).map(([s, c]) => s + " ×" + c).join(", "), "num");
        const main = Object.entries(g.types).sort((a, b) => b[1] - a[1])[0][0];
        cell(tr, TYPE_BY_KEY[main].name);
        cell(tr, g.consumers.size ? [...g.consumers].slice(0, 3).join(", ") + (g.consumers.size > 3 ? " +" + (g.consumers.size - 3) : "") : "–");
        cell(tr, clock(g.last), "num");
        const go = () => {
          obs.pick.endpoint = obs.pick.endpoint === g.endpoint ? "" : g.endpoint;
          observability();
          if (obs.pick.endpoint) $("#failed-requests").scrollIntoView({ behavior: "smooth", block: "start" });
        };
        tr.addEventListener("click", go);
        tr.addEventListener("keydown", (ev) => { if (ev.key === "Enter" || ev.key === " ") { ev.preventDefault(); go(); } });
      });
      out.push(t);
    }

    // The failed requests themselves, narrowed by whatever was clicked.
    const head = make("h3", "Failed requests");
    head.id = "failed-requests";
    out.push(head);
    const pick = obs.pick;
    const text = pick.text.trim().toLowerCase();
    const shown = errors.filter((e) =>
      (!pick.range || (e.ts_ms >= pick.range.from && e.ts_ms < pick.range.to)) &&
      (!pick.type || e.type === pick.type) &&
      (!pick.endpoint || e.endpoint === pick.endpoint) &&
      (!text || [e.path, e.request_id, e.consumer, routeOf(e), String(e.status), e.outcome].some((v) => v && String(v).toLowerCase().includes(text))),
    ).reverse();

    const bar = make("div", null, "filters");
    const search = make("input");
    search.type = "search";
    search.placeholder = "Search path, request id, consumer or status";
    search.setAttribute("aria-label", "Search failed requests");
    search.value = pick.text;
    search.addEventListener("input", () => { pick.text = search.value; });
    search.addEventListener("change", () => { search.blur(); observability(); });
    search.addEventListener("keydown", (ev) => { if (ev.key === "Enter") { search.blur(); observability(); } });
    bar.appendChild(search);
    const chip = (label, clear) => {
      const b = make("button", label + " ×", "chip");
      b.type = "button";
      b.title = "Remove this filter";
      b.addEventListener("click", () => { clear(); observability(); });
      bar.appendChild(b);
    };
    if (pick.range) chip("Time " + clock(pick.range.from) + " to " + clock(pick.range.to), () => { pick.range = null; });
    if (pick.type) chip(TYPE_BY_KEY[pick.type].name, () => { pick.type = ""; });
    if (pick.endpoint) chip(pick.endpoint, () => { pick.endpoint = ""; });
    if (pick.text.trim()) chip("“" + pick.text.trim() + "”", () => { pick.text = ""; });
    bar.appendChild(make("span", shown.length > SHOW_ROWS ? "Newest " + SHOW_ROWS + " of " + shown.length : shown.length + " of " + errors.length, "muted small"));
    out.push(bar);

    if (!shown.length) {
      out.push(make("p", errors.length ? "No failed requests match these filters." : "No failed requests in this window.", "muted"));
    } else {
      const { table: t, tbody } = table(["Time", "Status", "Cause", "Method", "Path", "Route", "Consumer", "ms", "Request id"]);
      t.classList.add("scroll");
      const colors = palette();
      for (const e of shown.slice(0, SHOW_ROWS)) {
        const key = e.ts_ms + " " + e.request_id;
        const tr = make("tr", null, "clickable" + (obs.open === key ? " picked" : ""));
        tr.tabIndex = 0;
        cell(tr, clock(e.ts_ms) + "." + String(e.ts_ms % 1000).padStart(3, "0"), "num mono muted");
        cell(tr, e.status, "num bad");
        const cause = cell(tr, "");
        cause.appendChild(legendItem(TYPE_BY_KEY[e.type].name, colors[TYPE_BY_KEY[e.type].slot], "box"));
        cell(tr, e.method);
        cell(tr, e.path, "mono");
        cell(tr, routeOf(e));
        cell(tr, e.consumer || "–");
        cell(tr, e.duration_ms.toFixed(1), "num");
        cell(tr, e.request_id, "mono muted");
        const toggle = () => { obs.open = obs.open === key ? "" : key; observability(); };
        tr.addEventListener("click", toggle);
        tr.addEventListener("keydown", (ev) => { if (ev.key === "Enter" || ev.key === " ") { ev.preventDefault(); toggle(); } });
        tbody.appendChild(tr);
        if (obs.open === key) tbody.appendChild(detailRow(e));
      }
      out.push(t);
    }
    body.replaceChildren(...out);
  }

  // Everything known about one failed request, with its request id ready
  // to copy for a search in the access log or the traces.
  function detailRow(e) {
    const tr = make("tr", null, "detail");
    const td = make("td");
    td.colSpan = 9;
    const t = TYPE_BY_KEY[e.type];
    td.appendChild(details([
      ["When", new Date(e.ts_ms).toString()],
      ["Request", e.method + " " + e.path],
      ["Answer", e.status + " (" + e.outcome + ")"],
      ["Cause", t.name + ": " + t.help],
      ["Route", e.route || "none matched"],
      ["Consumer", e.consumer || "none"],
      ["Took", e.duration_ms.toFixed(1) + " ms"],
      ["Request id", e.request_id],
    ]));
    const actions = make("div", null, "detail-actions");
    const copy = make("button", "Copy request id", "secondary");
    copy.type = "button";
    copy.addEventListener("click", (ev) => {
      ev.stopPropagation();
      navigator.clipboard.writeText(e.request_id).then(() => toast("Copied " + e.request_id + "."), () => toast("Couldn't copy; select the id instead.", true));
    });
    const same = make("button", "Show this endpoint only", "secondary");
    same.type = "button";
    same.addEventListener("click", (ev) => { ev.stopPropagation(); obs.pick.endpoint = e.endpoint; observability(); });
    actions.append(copy, same, make("span", "The same id is in the access log, in the x-request-id header the client got, and on the trace as dwarpal.request_id when tracing is on.", "muted small"));
    td.appendChild(actions);
    tr.appendChild(td);
    return tr;
  }

  setInterval(sampleNow, SAMPLE_MS);
  sampleNow();
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => { if (!$("#observability").hidden) observability(); });
  let resizeTimer = null;
  window.addEventListener("resize", () => {
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(() => { if (!$("#observability").hidden) observability(); }, 200);
  });

  window.dwarpalPages = { projects, portal, llm, plugins, settings, observability };
})();
