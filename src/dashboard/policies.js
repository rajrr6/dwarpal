// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// The dashboard's Policies tab: the global policy, each project's policy,
// and the templates either can start from. Loaded after app.js and uses its
// helpers. All data goes in with textContent, never as HTML.
"use strict";

(() => {
  function make(tag, text, cls) {
    const n = document.createElement(tag);
    if (text !== undefined && text !== null) n.textContent = String(text);
    if (cls) n.className = cls;
    return n;
  }

  function field(label, control, name, attrs) {
    const l = make("label", label);
    control.name = name;
    for (const [k, v] of Object.entries(attrs || {})) control.setAttribute(k, v);
    l.appendChild(control);
    return l;
  }

  function select(options, value) {
    const s = make("select");
    for (const [v, t] of options) {
      const o = make("option", t);
      o.value = v;
      s.appendChild(o);
    }
    s.value = value;
    return s;
  }

  const BLOCKS = [["off", "Block nothing"], ["high", "High severity"], ["medium", "Medium and high"], ["all", "Every attack"], ["kinds", "Chosen kinds"]];
  const blockText = (b) => (Array.isArray(b) ? b.length + (b.length === 1 ? " kind" : " kinds") : (BLOCKS.find((x) => x[0] === b) || [b, b])[1]);

  function sourceText(s) {
    if (!s) return "built-in default";
    switch (s.from) {
      case "global": return "global policy";
      case "global_template": return "global template " + s.name;
      case "project": return "this project";
      case "project_template": return "template " + s.name;
      default: return "built-in default";
    }
  }

  // What a policy ends up with, one line per setting, with where it came from.
  function effectiveList(e) {
    const a = e.attacks;
    const src = (k) => sourceText(e.sources[k]);
    const rows = [
      ["Rate limit per client", e.rate_limit ? limitText(e.rate_limit) : "none", src("rate_limit")],
      ["Allowed clients", e.allow_ips.length ? e.allow_ips.join(", ") : "any", src("allow_ips")],
      ["Denied clients", e.deny_ips.length ? e.deny_ips.join(", ") : "none", "adds up"],
      ["Attack detection", a.enabled ? "on" : "off", src("attacks.enabled")],
      ["Blocks", a.enabled ? blockText(a.block) + (a.block !== "off" ? ", for " + a.block_minutes + " min" : "") : "nothing (detection off)", src("attacks.block")],
      ["Thresholds per " + a.window_secs + " s", a.brute_force + " auth failures, " + a.scan + " 404s, " + a.flood + " requests", src("attacks.brute_force")],
    ];
    const dl = make("dl", null, "policy-effective");
    for (const [k, v, s] of rows) {
      dl.append(make("dt", k));
      const dd = make("dd", v);
      dd.appendChild(make("span", " · " + s, "muted small"));
      dl.append(dd);
    }
    return dl;
  }

  // A form for one policy. Empty fields inherit; the placeholders show the
  // value in effect now. opts: { global, template (editing a template),
  // inherited (the policy's Effective, or null), templates, kinds }.
  function policyForm(p, opts, onSave) {
    const form = make("form", null, "grid");
    const a = p.attacks || {};
    const inh = opts.inherited;
    const ia = inh && inh.attacks;
    const ph = (v) => (v === undefined || v === null ? "" : String(v));

    if (!opts.template) {
      const tpl = select([["", "None"], ...opts.templates.map((t) => [t.name, t.name + (t.builtin ? "" : " (yours)")])], p.template || "");
      form.append(field("Start from template", tpl, "template"));
    }
    form.append(
      field("Requests a second per client", make("input"), "rps", { type: "number", min: "0", step: "any", placeholder: ph(inh && inh.rate_limit ? inh.rate_limit.requests_per_second : "inherit") }),
      field("Burst", make("input"), "burst", { type: "number", min: "1", placeholder: ph(inh && inh.rate_limit ? inh.rate_limit.burst : "inherit") }),
      field("Allow only these clients (comma separated; \"any\" for all)", make("input"), "allow_ips", { placeholder: inh && inh.allow_ips.length ? inh.allow_ips.join(", ") : "inherit" }),
      field("Also deny these clients", make("input"), "deny_ips", { placeholder: "203.0.113.0/24" }),
    );
    const onOff = select([["", "Inherit" + (ia && a.enabled === undefined ? " (" + (ia.enabled ? "on" : "off") + ")" : "")], ["on", "On"], ["off", "Off"]], a.enabled === undefined ? "" : a.enabled ? "on" : "off");
    const block = select([["", "Inherit" + (ia && a.block === undefined ? " (" + blockText(ia.block) + ")" : "")], ...BLOCKS], Array.isArray(a.block) ? "kinds" : a.block || "");
    form.append(field("Attack detection", onOff, "enabled"), field("Block the client's address on", block, "block"));
    const kinds = make("fieldset", null, "kinds");
    kinds.appendChild(make("legend", "Attacks that block"));
    const picked = new Set(Array.isArray(a.block) ? a.block : []);
    for (const k of opts.kinds) {
      const l = make("label", null, "check");
      const c = make("input");
      c.type = "checkbox";
      c.value = k.attack;
      c.checked = picked.has(k.attack);
      l.append(c, document.createTextNode(k.name + " (" + k.severity + ")"));
      kinds.appendChild(l);
    }
    const showKinds = () => (kinds.hidden = block.value !== "kinds");
    block.addEventListener("change", showKinds);
    showKinds();
    form.append(kinds);
    const num = (label, name, own, inherited, min, max) => {
      const f = field(label, make("input"), name, { type: "number", min, max, placeholder: ph(inherited === undefined ? "inherit" : inherited) });
      f.querySelector("input").value = own === undefined ? "" : own;
      return f;
    };
    form.append(
      num("Block for, minutes", "block_minutes", a.block_minutes, ia && ia.block_minutes, "1", "10080"),
      num("Auth failures per window (0 off)", "brute_force", a.brute_force, ia && ia.brute_force, "0", "10000000"),
      num("404s per window (0 off)", "scan", a.scan, ia && ia.scan, "0", "10000000"),
      num("Requests per window (0 off)", "flood", a.flood, ia && ia.flood, "0", "10000000"),
      num("Window, seconds", "window_secs", a.window_secs, ia && ia.window_secs, "10", "3600"),
    );
    if (opts.global) form.append(field("Never report or block these addresses", make("input"), "ignore_ips", { placeholder: "10.0.0.5, 192.0.2.0/24" }));
    if (opts.global) form.append(field("Hold these settings on every project and route (comma separated)", make("input"), "enforce", { placeholder: "allow_ips, attacks.block" }));

    // Own values into the fields.
    if (p.rate_limit) { el(form, "rps").value = p.rate_limit.requests_per_second; el(form, "burst").value = p.rate_limit.burst; }
    if (p.allow_ips) el(form, "allow_ips").value = p.allow_ips.length ? p.allow_ips.join(", ") : "any";
    el(form, "deny_ips").value = (p.deny_ips || []).join(", ");
    if (opts.global) el(form, "ignore_ips").value = (a.ignore_ips || []).join(", ");
    if (opts.global) el(form, "enforce").value = (p.enforce || []).join(", ");

    const actions = make("div", null, "actions");
    const save = make("button", opts.saveLabel || "Save");
    save.type = "submit";
    actions.appendChild(save);
    if (opts.extra) for (const b of opts.extra) actions.appendChild(b);
    form.appendChild(actions);

    form.addEventListener("submit", async (ev) => {
      ev.preventDefault();
      const out = {};
      const t = el(form, "template");
      if (t && t.value) out.template = t.value;
      const rps = el(form, "rps").value, burst = el(form, "burst").value;
      if (rps !== "" || burst !== "") {
        if (rps === "" || burst === "") return toast("Give both requests a second and burst, or neither", true);
        out.rate_limit = { requests_per_second: Number(rps), burst: Number(burst) };
      }
      const allow = el(form, "allow_ips").value.trim();
      if (allow) out.allow_ips = allow.toLowerCase() === "any" ? [] : list(allow);
      const deny = list(el(form, "deny_ips").value);
      if (deny.length) out.deny_ips = deny;
      const at = {};
      if (onOff.value) at.enabled = onOff.value === "on";
      if (block.value === "kinds") {
        at.block = [...kinds.querySelectorAll("input:checked")].map((c) => c.value);
        if (!at.block.length) return toast("Pick at least one attack, or choose Block nothing", true);
      } else if (block.value) at.block = block.value;
      for (const k of ["block_minutes", "brute_force", "scan", "flood", "window_secs"]) {
        const v = el(form, k).value;
        if (v !== "") at[k] = Number(v);
      }
      if (opts.global) {
        const ig = list(el(form, "ignore_ips").value);
        if (ig.length) at.ignore_ips = ig;
      }
      if (Object.keys(at).length) out.attacks = at;
      if (opts.global) {
        const en = list(el(form, "enforce").value);
        if (en.length) out.enforce = en;
      }
      try {
        await onSave(out);
      } catch (e) { toast(e.message, true); }
    });
    return form;
  }

  function policyCard(title, subtitle, effective, form) {
    const box = make("div", null, "card policy-card");
    const head = make("div", null, "policy-head");
    head.append(make("h3", title));
    if (subtitle) head.append(make("p", subtitle, "muted small"));
    const details = make("details");
    details.append(make("summary", "Change"), form);
    box.append(head, make("div", "In effect", "label"), effectiveList(effective), details);
    return box;
  }

  function templatesTable(d, onApply) {
    const wrap = make("div", null, "table-wrap");
    const t = make("table");
    const tr = make("tr");
    for (const h of ["Template", "What it does", "Apply to", ""]) tr.appendChild(make("th", h));
    const thead = make("thead");
    thead.appendChild(tr);
    const tbody = make("tbody");
    t.append(thead, tbody);
    wrap.appendChild(t);
    const targets = [["", "Global policy"], ...d.projects.map((p) => [p.name, "Project " + p.name])];
    for (const tp of d.templates) {
      const row = make("tr");
      const name = make("td");
      name.append(make("strong", tp.name));
      if (tp.builtin) name.append(make("span", " built in", "muted small"));
      row.appendChild(name);
      cell(row, tp.description || summarize(tp.policy), "muted");
      const td = make("td");
      const pick = select(targets, "");
      td.appendChild(pick);
      row.appendChild(td);
      const act = make("td");
      button(act, "Apply", "secondary", () => onApply(tp.name, pick.value));
      if (!tp.builtin) {
        button(act, "Edit", "secondary", () => editTemplate(tp));
        button(act, "Delete", "danger", async () => {
          if (!confirm("Delete template " + tp.name + "?")) return;
          try {
            await api("DELETE", "policies/templates/" + encodeURIComponent(tp.name));
            toast("Template deleted");
            await load();
          } catch (e) { toast(e.message, true); }
        });
      }
      row.appendChild(act);
      tbody.appendChild(row);
    }
    return wrap;
  }

  function summarize(p) {
    const bits = [];
    if (p.template) bits.push("starts from " + p.template);
    if (p.rate_limit) bits.push(limitText(p.rate_limit));
    if (p.allow_ips) bits.push(p.allow_ips.length ? "allows " + p.allow_ips.join(", ") : "allows any client");
    if (p.deny_ips && p.deny_ips.length) bits.push("denies " + p.deny_ips.join(", "));
    const a = p.attacks || {};
    if (a.enabled !== undefined) bits.push("detection " + (a.enabled ? "on" : "off"));
    if (a.block) bits.push("blocks " + blockText(a.block).toLowerCase());
    return bits.join("; ") || "Changes nothing";
  }

  let data = null;
  let templateBox = null;

  function editTemplate(tp) {
    const isNew = !tp;
    tp = tp || { name: "", description: "", policy: {} };
    const wrap = make("div", null, "card");
    const meta = make("form", null, "grid");
    meta.append(
      field("Name", make("input"), "name", { required: "", pattern: "[A-Za-z0-9_.\\-]{1,64}", value: tp.name }),
      field("Description", make("input"), "description", { maxlength: "300", value: tp.description }),
    );
    if (!isNew) el(meta, "name").readOnly = true;
    const cancel = make("button", "Cancel", "secondary");
    cancel.type = "button";
    cancel.addEventListener("click", () => templateBox.replaceChildren());
    const form = policyForm(tp.policy, { template: true, inherited: null, templates: data.templates, kinds: data.kinds, saveLabel: isNew ? "Add template" : "Save template", extra: [cancel] }, async (policy) => {
      if (!meta.reportValidity()) return;
      const name = el(meta, "name").value.trim();
      await api("PUT", "policies/templates/" + encodeURIComponent(name), { name, description: el(meta, "description").value.trim(), policy });
      toast("Template saved");
      templateBox.replaceChildren();
      await load();
    });
    wrap.append(make("h3", isNew ? "New template" : "Template " + tp.name), meta, form);
    templateBox.replaceChildren(wrap);
    wrap.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }

  async function apply(template, project) {
    const target = project ? data.projects.find((p) => p.name === project).policy : data.global.policy;
    const policy = Object.assign({}, target, { template });
    const path = project ? "policies/projects/" + encodeURIComponent(project) : "policies/global";
    try {
      await api("PUT", path, policy);
      toast("Template " + template + " applied to " + (project ? "project " + project : "the global policy") + ". Its own changes stay on top.");
      await load();
    } catch (e) { toast(e.message, true); }
  }

  function draw(body) {
    const d = data;
    const picked = state.project && state.project !== NO_PROJECT ? state.project : null;
    const nodes = [];
    nodes.push(make("p", "Each setting comes from the most specific place that sets it: the route itself, then its project's policy and that policy's template, then the global policy and its template. Denied clients add up, so a project can refuse more clients but never fewer. Leave a field empty to inherit it.", "muted"));

    const grid = make("div", null, "policy-grid");
    const globalNote = d.projects.length ? "Applies to every route. Projects inherit it and can change any setting." : "Applies to every route.";
    grid.appendChild(policyCard("Global policy", globalNote, d.global.effective,
      policyForm(d.global.policy, { global: true, inherited: d.global.effective, templates: d.templates, kinds: d.kinds }, async (p) => {
        await api("PUT", "policies/global", p);
        toast("Global policy saved");
        await load();
      })));
    for (const p of d.projects) {
      if (picked && p.name !== picked) continue;
      const routes = p.routes.length ? p.routes.length + (p.routes.length === 1 ? " route" : " routes") + ": " + p.routes.join(", ") : "No routes yet";
      const own = Object.keys(p.policy).length ? "Own policy: " + summarize(p.policy) + "." : "Uses the global policy as is.";
      grid.appendChild(policyCard("Project " + p.name, routes + ". " + own, p.effective,
        policyForm(p.policy, { inherited: p.effective, templates: d.templates, kinds: d.kinds }, async (pol) => {
          await api("PUT", "policies/projects/" + encodeURIComponent(p.name), pol);
          toast("Policy of " + p.name + " saved");
          await load();
        })));
    }
    if (!d.projects.length) grid.appendChild(make("p", "Add projects on the Projects tab to give groups of routes their own policy.", "muted"));
    nodes.push(grid);

    const head = make("h3", "Templates", "with-control");
    const add = make("button", "New template", "secondary");
    add.type = "button";
    add.addEventListener("click", () => editTemplate(null));
    head.appendChild(add);
    templateBox = make("div");
    nodes.push(head, make("p", "Applying a template sets it as the policy's starting point; the policy's own changes stay on top.", "muted"), templatesTable(d, apply), templateBox);
    body.replaceChildren(...nodes);
  }

  async function load() {
    const body = $("#policies-body");
    try {
      data = await api("GET", "policies");
      draw(body);
    } catch (e) {
      if (e.message !== "unauthorized") body.replaceChildren(make("p", e.message, "error"));
    }
  }

  window.addEventListener("dwarpal:project", () => {
    if (!$("#policies").hidden) load();
  });
  window.dwarpalPages.policies = load;
})();
