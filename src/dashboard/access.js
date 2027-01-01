// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// Who is signed in and what they may do: the provider sign-in button, the
// header's name and role, read-only tabs for what the role can't change,
// and the Users and History tabs. Loaded after app.js and uses its helpers.
// The gateway checks every change itself; hiding controls here only spares
// people buttons that would be refused. All data goes in with textContent.
"use strict";

(() => {
  const ROLES = [
    ["owner", "Owner", "Everything, including users, sign-in and gateway-wide settings. Only on all projects."],
    ["admin", "Admin", "Everything in their projects: routes, upstreams, alerts, policies, API keys, invites and who has access."],
    ["security", "Security", "Policies, attack detection and blocked addresses, and the history. Not routes or upstreams."],
    ["editor", "Editor", "Routes, upstreams and alerts. Not policies, keys or users."],
    ["auditor", "Auditor", "Sees everything a Viewer sees plus the history of who changed what. Changes nothing."],
    ["viewer", "Viewer", "Sees dashboards, errors and alerts. Changes nothing."],
  ];
  const roleName = (r) => (ROLES.find((x) => x[0] === r) || [r, r])[1];

  // The permission each tab's changes need, and the least role that has it.
  const TAB_NEEDS = {
    projects: "access", routes: "routes", upstreams: "routes", apis: "routes", keys: "access", portal: "access",
    alerts: "routes", reliability: "routes", security: "security", policies: "security", settings: "gateway", gateways: "gateway",
  };
  const NEED_ROLE = { routes: "Editor", security: "Security", access: "Admin", gateway: "Owner" };
  // Controls that change something, by their label.
  const WRITE_LABEL = /^(Edit|Delete|Revoke|Remove|Turn off|Unblock|Block|Save|Create|Add|Send a test email|Clear|Reload|Promote|Fetch)/;

  function make(tag, text, cls) {
    const n = document.createElement(tag);
    if (text !== undefined && text !== null) n.textContent = String(text);
    if (cls) n.className = cls;
    return n;
  }

  // What the signed-in user may do where they are looking: on the picked
  // project, or anywhere when looking at all projects.
  function perms() {
    const me = state.me;
    const s = new Set();
    if (!me) return s;
    me.permissions.all.forEach((p) => s.add(p));
    const per = me.permissions.projects || {};
    if (!state.project) Object.values(per).forEach((l) => l.forEach((p) => s.add(p)));
    else if (per[state.project]) per[state.project].forEach((p) => s.add(p));
    return s;
  }
  const can = (perm) => perms().has(perm);
  const canAnywhere = (perm) => {
    const me = state.me;
    return !!me && (me.permissions.all.includes(perm) || Object.values(me.permissions.projects || {}).some((l) => l.includes(perm)));
  };

  function hideWrites(section) {
    for (const n of section.querySelectorAll("form, button")) {
      const write = n.tagName === "FORM" ? !n.closest(".filters") : WRITE_LABEL.test(n.textContent.trim()) && !n.closest("nav");
      if (write && !n.hidden) {
        n.hidden = true;
        n.dataset.roHidden = "1";
        // The form's heading goes with it.
        const h = n.tagName === "FORM" && n.previousElementSibling;
        if (h && /^H[34]$/.test(h.tagName) && !h.hidden) { h.hidden = true; h.dataset.roHidden = "1"; }
      }
    }
  }
  function showWrites(section) {
    for (const n of section.querySelectorAll("[data-ro-hidden]")) { n.hidden = false; delete n.dataset.roHidden; }
  }

  function apply() {
    if (!state.me) return;
    for (const [tab, need] of Object.entries(TAB_NEEDS)) {
      const sec = document.getElementById(tab);
      if (!sec) continue;
      const ro = !can(need);
      sec.classList.toggle("readonly", ro);
      let note = sec.querySelector(":scope > .readonly-note");
      if (ro) {
        if (!note) {
          note = make("p", null, "readonly-note");
          const lede = sec.querySelector(":scope > .lede");
          (lede || sec.firstElementChild).after(note);
        }
        note.textContent = "You can look at this tab. Changing it needs the " + NEED_ROLE[need] + " role" +
          (need === "gateway" ? "." : state.project ? " on this project." : " on a project.");
        hideWrites(sec);
      } else {
        if (note) note.remove();
        showWrites(sec);
      }
    }
    document.querySelector('#tabs [data-tab="users"]').hidden = !canAnywhere("access");
    document.querySelector('#tabs [data-tab="history"]').hidden = !canAnywhere("audit");
    const me = state.me;
    const role = me.role ? roleName(me.role) + (Object.keys(me.projects).length ? " +" : "")
      : Object.entries(me.projects).map(([p, r]) => roleName(r) + " on " + p).join(", ");
    $("#me").textContent = (me.name || me.who) + " · " + role;
    $("#me").title = me.who + (me.via === "sso" ? " (signed in with single sign-on)" : "");
  }

  // Pages re-draw their tables as data comes in; keep write controls hidden.
  let queued = false;
  new MutationObserver(() => {
    if (queued || !state.me) return;
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      for (const sec of document.querySelectorAll(".tab.readonly")) hideWrites(sec);
    });
  }).observe(document.querySelector("main"), { childList: true, subtree: true });

  // ---- sign-in screen --------------------------------------------------------

  let info = { sso: null };
  fetch("/auth/info").then((r) => r.json()).then((v) => {
    info = v || { sso: null };
    if (info.sso) {
      $("#sso-label").textContent = info.sso.label;
      $("#sso-login").hidden = false;
      $("#sso-or").hidden = false;
      $("#token-hint").hidden = true;
    }
  }).catch(() => { /* token sign-in still works */ });

  // ---- Users -------------------------------------------------------------------

  function roleSelect(withOwner, value, noneLabel) {
    const s = make("select");
    const opts = [["", noneLabel], ...ROLES.filter((r) => withOwner || r[0] !== "owner").map((r) => [r[0], r[1]])];
    for (const [v, t] of opts) {
      const o = make("option", t);
      o.value = v;
      s.appendChild(o);
    }
    s.value = value || "";
    return s;
  }

  function rolesTable() {
    const wrap = make("details", null, "roles-help");
    wrap.appendChild(make("summary", "What each role can do"));
    const t = make("table");
    for (const [, name, what] of ROLES) {
      const tr = make("tr");
      tr.append(make("th", name), make("td", what));
      t.appendChild(tr);
    }
    const tw = make("div", null, "table-wrap");
    tw.appendChild(t);
    wrap.appendChild(tw);
    wrap.appendChild(make("p", "A role on all projects also covers routes in no project. Roles on single projects add to it, so someone can be a Viewer everywhere and an Editor on one project.", "muted small"));
    return wrap;
  }

  function signInNote() {
    const p = make("div", null, "notice");
    if (info.sso) {
      p.append(make("strong", "Sign-in: "), document.createTextNode("people sign in with " + info.sso.label + ". Only the people listed here get in, with the role they have here."));
    } else {
      p.append(make("strong", "Sign-in: "), document.createTextNode("single sign-on is not set up, so people use the admin token or a personal token. Add an [admin.sso] section to the config to sign in with Google, Microsoft, Okta or another OpenID Connect provider."));
    }
    return p;
  }

  async function users() {
    const body = $("#users-body");
    let list;
    try { list = await api("GET", "users"); } catch (e) { body.replaceChildren(make("p", e.message, "error")); return; }
    const me = state.me;
    const owner = me.permissions.all.includes("gateway");
    const projects = (state.config ? state.config.projects : []).map((p) => p.name)
      .filter((p) => me.permissions.all.includes("access") || (me.permissions.projects[p] || []).includes("access"));

    const tw = make("div", null, "table-wrap");
    const t = make("table");
    const head = make("tr");
    for (const h of ["Email", "Name", "On all projects", "On single projects", "Token", ""]) head.appendChild(make("th", h));
    const thead = make("thead");
    thead.appendChild(head);
    const tbody = make("tbody");
    t.append(thead, tbody);
    tw.appendChild(t);
    const shown = list.filter((u) => !state.project || u.role || u.projects[state.project]);
    fill(tbody, shown, (tr, u) => {
      cell(tr, u.email);
      cell(tr, u.name || "");
      cell(tr, u.role ? roleName(u.role) : "–", u.role ? "" : "muted");
      const ps = Object.entries(u.projects);
      cell(tr, ps.length ? ps.map(([p, r]) => p + ": " + roleName(r)).join(", ") : "–", ps.length ? "" : "muted");
      cell(tr, u.has_token ? "yes" : "", "muted");
      const td = cell(tr, "");
      // Mirrors the gateway's own check, so people only see what will work.
      const globalAccess = me.permissions.all.includes("access");
      const roleOk = owner || !u.role || (globalAccess && u.role !== "owner");
      const mine = (p) => projects.includes(p);
      if (u.email.toLowerCase() === me.who.toLowerCase()) {
        td.appendChild(make("span", "you", "muted small"));
        td.className = "right";
      } else if (roleOk) {
        button(td, "Edit", "secondary", () => form.edit(u));
        if (owner || ps.every(([p]) => mine(p))) button(td, "Remove", "danger", () => removeUser(u));
      }
    });

    const form = userForm(owner, projects);
    body.replaceChildren(signInNote(), tw, make("h3", "Add or change a user"), form.node, rolesTable());
  }

  function userForm(owner, projects) {
    const f = make("form", null, "grid");
    const email = make("input");
    email.type = "email";
    email.required = true;
    email.placeholder = "name@example.com";
    const name = make("input");
    const global = roleSelect(owner, "", "None");
    // Only an Owner sets roles on all projects.
    global.disabled = !owner;
    const label = (text, control) => { const l = make("label", text); l.appendChild(control); return l; };
    f.append(label("Email (as the sign-in provider gives it)", email), label("Name", name), label("Role on all projects", global));
    const per = {};
    for (const p of projects) {
      per[p] = roleSelect(false, "", "No role");
      f.appendChild(label("Role on " + p, per[p]));
    }
    const actions = make("div", null, "actions");
    const save = make("button", "Save user");
    save.type = "submit";
    const clear = make("button", "Clear", "secondary");
    clear.type = "reset";
    actions.append(save, clear);
    f.appendChild(actions);
    let editing = null;
    f.addEventListener("reset", () => { editing = null; email.disabled = false; });
    f.addEventListener("submit", async (e) => {
      e.preventDefault();
      // Keep roles on projects this user can't manage, so saving doesn't drop them.
      const projectsOut = Object.assign({}, editing ? editing.projects : {});
      for (const [p, s] of Object.entries(per)) {
        if (s.value) projectsOut[p] = s.value; else delete projectsOut[p];
      }
      const out = { name: name.value.trim(), projects: projectsOut };
      const role = owner ? global.value : editing && editing.role;
      if (role) out.role = role;
      try {
        await api("PUT", "users/" + encodeURIComponent(email.value.trim()), out);
        toast("Saved " + email.value.trim() + ".");
        f.reset();
        users();
      } catch (err) { toast(err.message, true); }
    });
    return {
      node: f,
      edit(u) {
        editing = u;
        email.value = u.email;
        email.disabled = true;
        name.value = u.name || "";
        global.value = u.role || "";
        for (const [p, s] of Object.entries(per)) s.value = u.projects[p] || "";
        f.scrollIntoView({ behavior: "smooth", block: "start" });
      },
    };
  }

  async function removeUser(u) {
    if (!confirm("Remove " + u.email + "? They lose access at once.")) return;
    try {
      await api("DELETE", "users/" + encodeURIComponent(u.email));
      toast("Removed " + u.email + ".");
      users();
    } catch (e) { toast(e.message, true); }
  }

  // ---- History -----------------------------------------------------------------

  const ACTIONS = {
    login: "Signed in", denied: "Refused", put_route: "Saved route", delete_route: "Deleted route",
    put_upstream: "Saved upstream", delete_upstream: "Deleted upstream", put_project: "Saved project",
    delete_project: "Deleted project", create_key: "Created key", update_key: "Changed key", delete_key: "Deleted key",
    create_invite: "Created invite", delete_invite: "Revoked invite", put_alert_rule: "Saved alert rule",
    delete_alert_rule: "Deleted alert rule", test_alert: "Sent test alert", put_attack_detection: "Changed attack detection",
    delete_attack_detection: "Turned off attack detection", block_ip: "Blocked address", unblock_ip: "Unblocked address",
    put_user: "Saved user", delete_user: "Removed user", reload: "Reloaded config",
    start: "Gateway started", redeem: "Redeemed portal invite", rotate: "Rotated portal key",
  };
  let who = "";

  async function history() {
    const body = $("#history-body");
    let log;
    try { log = await api("GET", "audit"); } catch (e) { body.replaceChildren(make("p", e.message, "error")); return; }
    const people = [...new Set(log.map((e) => e.user).filter(Boolean))].sort();
    const pick = make("select");
    for (const [v, t] of [["", "Everyone"], ...people.map((p) => [p, p])]) {
      const o = make("option", t);
      o.value = v;
      pick.appendChild(o);
    }
    pick.value = people.includes(who) ? who : "";
    pick.addEventListener("change", () => { who = pick.value; history(); });
    const filters = make("div", null, "filters");
    const l = make("label", "Show ", "muted small");
    l.appendChild(pick);
    filters.appendChild(l);

    const tw = make("div", null, "table-wrap scroll");
    const t = make("table");
    const head = make("tr");
    for (const h of ["#", "Time (UTC)", "Who", "What", "On", "Result", "Detail"]) head.appendChild(make("th", h));
    const thead = make("thead");
    thead.appendChild(head);
    const tbody = make("tbody");
    t.append(thead, tbody);
    tw.appendChild(t);
    const rows = log.filter((e) => (!who || e.user === who) &&
      (!state.project || (e.projects || []).includes(state.project)));
    fill(tbody, rows, (tr, e) => {
      const n = cell(tr, e.seq || "", "muted small");
      if (e.hash) n.title = "hash " + e.hash + "\nprev " + e.prev;
      cell(tr, e.ts.slice(0, 19).replace("T", " "));
      cell(tr, e.user || (e.action === "start" ? "gateway" : "unknown"), e.user ? "" : "muted");
      cell(tr, ACTIONS[e.action] || e.action);
      cell(tr, e.target);
      cell(tr, e.ok ? "done" : "failed", e.ok ? "ok" : "bad");
      cell(tr, e.detail, "muted small");
    });
    const empty = rows.length ? null : make("p", "Nothing yet.", "muted");
    const check = make("div", null, "notice chain");
    body.replaceChildren(check, filters, tw, ...(empty ? [empty] : []));
    integrity(check);
  }

  // The hash chain behind the history: whether every entry still links to
  // the one before it, and where the chain ends. Only for people who see
  // every project, since the chain holds all of them.
  async function integrity(box) {
    if (!(state.me && state.me.permissions.all.includes("audit"))) {
      box.className = "notice chain";
      box.replaceChildren(make("strong", "Tamper-evident history"),
        make("p", "Each entry is chained to the one before it. Checking the whole chain needs the Auditor role or higher on all projects."));
      return;
    }
    box.replaceChildren(make("p", "Checking the history…", "muted"));
    let v;
    try { v = await api("GET", "audit/verify"); } catch (e) { box.replaceChildren(make("p", e.message, "error")); return; }
    const r = v.report;
    const cap = (t) => (t ? t[0].toUpperCase() + t.slice(1) : "");
    const title = make("strong");
    const lines = [];
    if (r.status === "intact") {
      box.className = "notice chain good";
      title.textContent = "History intact: " + r.entries.toLocaleString() + " entries check out";
      lines.push(r.from_start ? "Every entry since the first one links to the one before it, and the file ends where the gateway last wrote."
        : "Every entry from number " + r.first_seq + " links to the one before it. Older entries are in a rotated file or were dropped from memory.");
    } else if (r.status === "unverified") {
      box.className = "notice chain warnbox";
      title.textContent = "History can't be checked";
      lines.push(cap(r.problem) + ".");
    } else {
      box.className = "notice chain badbox";
      title.textContent = "History was tampered with";
      lines.push(cap(r.problem) + (r.broken_line ? " (line " + r.broken_line + ")" : "") + ".");
      lines.push("Compare with the copy in the gateway's standard output logs, which are kept elsewhere.");
    }
    if (v.at_start && v.at_start.status !== "intact" && v.at_start.problem !== r.problem) lines.push("At start the file was " + v.at_start.status + ": " + v.at_start.problem);
    if (r.unchained) lines.push(r.unchained + " older lines are from before the chain was turned on and aren't protected.");
    const how = [v.file ? "kept in a file" : "kept in memory only (set admin.audit_file to keep it across restarts)",
      v.keyed ? "hashes keyed with secret " + v.key_id : "plain SHA-256 (set admin.audit_key_env so a rewritten file can't pass)"];
    lines.push("Storage: " + how.join("; ") + ".");
    const head = make("p", null, "small");
    head.append("Latest entry " + v.seq + ", hash ");
    const code = make("span", v.head.slice(0, 16) + "…", "hash");
    code.title = v.head;
    head.append(code, ". Write it down somewhere else to prove later that nothing after it was cut off.");
    const actions = make("div", null, "actions");
    const again = make("button", "Check again", "secondary");
    again.addEventListener("click", () => integrity(box));
    const copy = make("button", "Copy hash", "secondary");
    copy.addEventListener("click", async () => {
      try { await navigator.clipboard.writeText(v.head); toast("Copied the latest hash."); } catch (_) { toast("Could not copy.", true); }
    });
    const dl = make("button", "Download history", "secondary");
    dl.addEventListener("click", download);
    actions.append(again, copy, dl);
    box.replaceChildren(title, ...lines.map((t) => make("p", t)), head, actions);
  }

  async function download() {
    try {
      const res = await fetch("/api/audit/export", { headers: { authorization: "Bearer " + state.token } });
      if (!res.ok) throw new Error("HTTP " + res.status);
      const url = URL.createObjectURL(await res.blob());
      const a = make("a");
      a.href = url;
      a.download = "dwarpal-history-" + new Date().toISOString().slice(0, 10) + ".jsonl";
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      toast("Downloaded. Check it with: dwarpal audit verify --file " + a.download);
    } catch (e) { toast(e.message, true); }
  }

  window.dwarpalPages = window.dwarpalPages || {};
  window.dwarpalPages.users = users;
  window.dwarpalPages.history = history;
  window.dwarpalAccess = { apply, can, signedIn: apply };
})();
