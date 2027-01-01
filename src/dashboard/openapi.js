// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// The dashboard's APIs tab: OpenAPI specs, the routes made from them, what
// each spec let through and refused (requests, and upstream answers on
// routes that check them), and an import that turns a spec into routes.
// Also adds an "OpenAPI check" setting to the route form. Loaded
// after app.js and uses its helpers. All data goes in with textContent,
// never as HTML.
"use strict";

(() => {
  const REFRESH_MS = 10000;
  let specs = [];
  let open = null; // the spec whose detail shows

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
  function select(options) {
    const s = make("select");
    for (const [value, text] of options) {
      const o = make("option", text);
      o.value = value;
      s.appendChild(o);
    }
    return s;
  }
  function table(heads) {
    const wrap = make("div", null, "table-wrap");
    const t = make("table");
    const tr = make("tr");
    for (const h of heads) tr.appendChild(make("th", h));
    t.appendChild(make("thead")).appendChild(tr);
    t.appendChild(make("tbody"));
    wrap.appendChild(t);
    return wrap;
  }
  function row(tbody, cells) {
    const tr = make("tr");
    for (const c of cells) {
      const td = make("td");
      if (c instanceof Node) td.appendChild(c);
      else if (Array.isArray(c)) { td.textContent = c[0]; td.className = c[1]; }
      else td.textContent = c === null || c === undefined ? "" : String(c);
      tr.appendChild(td);
    }
    tbody.appendChild(tr);
    return tr;
  }
  const count = (n) => (n >= 1e6 ? Number((n / 1e6).toFixed(1)) + "M" : n >= 1e4 ? Math.round(n / 1000) + "k" : Number(n || 0).toLocaleString("en-US"));
  const time = (ms) => new Date(ms).toISOString().slice(11, 19);
  const modeText = (m) => (m === "enforce" ? "Enforce" : "Report only");
  const routeText = (r) => r.name + " (" + modeText(r.mode).toLowerCase() +
    (r.responses ? "; answers " + (r.responses === "enforce" ? "enforced" : "reported") : "") + ")";

  // Specs whose routes are in the picked project, or every spec.
  function visible() {
    const routes = window.dwarpalProject ? window.dwarpalProject.routeNames() : null;
    if (!routes) return specs;
    return specs.filter((s) => s.routes.some((r) => routes.has(r.name)));
  }

  // ---- the tab --------------------------------------------------------------

  let ui = null;

  function build(body) {
    ui = {};
    ui.list = make("div");
    ui.detail = make("div");
    body.replaceChildren(ui.list, ui.detail, make("h3", "Import an OpenAPI spec"), importForm());
  }

  function drawList() {
    const list = visible();
    ui.list.replaceChildren();
    if (!list.length) {
      ui.list.appendChild(make("p", specs.length ? "No spec has routes in this project." :
        "No specs yet. Import one below to make routes from it and check requests against it.", "muted"));
      return;
    }
    const t = table(["Spec", "API", "Operations", "Routes", "Passed", "Refused", "Reported", "Answers checked", ""]);
    const tb = t.querySelector("tbody");
    for (const s of list) {
      const routes = s.routes.length
        ? s.routes.map(routeText).join(", ")
        : ["none check against it", "muted"];
      const actions = make("div", null, "detail-actions");
      const view = make("button", open === s.name ? "Hide" : "Operations", "secondary");
      view.type = "button";
      view.addEventListener("click", () => { open = open === s.name ? null : s.name; drawList(); drawDetail(); });
      const again = make("button", "Edit or re-import", "secondary");
      again.type = "button";
      again.addEventListener("click", () => prefill(s));
      const del = make("button", "Delete", "secondary");
      del.type = "button";
      del.addEventListener("click", () => remove(s));
      actions.append(view, again, del);
      row(tb, [
        s.name,
        (s.title || "untitled") + (s.api_version ? " " + s.api_version : "") + " · OpenAPI " + s.openapi + (s.base_path ? " · " + s.base_path : ""),
        s.operation_count,
        routes,
        count(s.stats.passed),
        [count(s.stats.refused), s.stats.refused ? "bad" : ""],
        [count(s.stats.reported), s.stats.reported ? "warn" : ""],
        answers(s),
        actions,
      ]);
    }
    ui.list.appendChild(t);
  }

  // What the spec made of upstream answers: passed, refused, reported.
  function answers(s) {
    const a = s.stats.responses || {};
    const checks = s.routes.some((r) => r.responses);
    if (!checks && !a.passed && !a.refused && !a.reported) return ["not checked", "muted"];
    const box = make("span", null, "answers");
    box.style.whiteSpace = "nowrap";
    box.append(make("span", count(a.passed) + " fit"));
    if (a.refused) box.append(" · ", make("span", count(a.refused) + " refused", "bad"));
    if (a.reported) box.append(" · ", make("span", count(a.reported) + " reported", "warn"));
    return box;
  }

  async function drawDetail() {
    ui.detail.replaceChildren();
    if (!open) return;
    let s;
    try { s = await api("GET", "openapi/" + encodeURIComponent(open)); } catch (e) { ui.detail.appendChild(make("p", e.message, "error")); return; }
    ui.detail.appendChild(make("h3", "Operations of " + s.name));
    const ops = table(["Method", "Path", "Operation", "Body checked", "Answers listed"]);
    for (const o of s.operations) {
      row(ops.querySelector("tbody"), [o.method, [(s.base_path || "") + o.path, "mono"], o.summary || o.operation_id || "", o.body ? "yes" : "–",
        o.responses && o.responses.length ? [o.responses.join(", "), "mono"] : ["any", "muted"]]);
    }
    ui.detail.appendChild(ops);
    if (s.skipped_patterns.length) {
      ui.detail.appendChild(make("p", "Not checked (pattern syntax Rust's regex lacks): " + s.skipped_patterns.join(", "), "muted small"));
    }
    ui.detail.appendChild(make("h3", "Requests and answers that did not fit"));
    const recent = s.stats.recent.filter((r) => !window.dwarpalProject || !window.dwarpalProject.routeNames() || window.dwarpalProject.routeNames().has(r.route));
    if (!recent.length) {
      ui.detail.appendChild(make("p", "None since the gateway started.", "muted"));
      return;
    }
    const t = table(["Time (UTC)", "Route", "What", "Request", "Outcome", "What was wrong"]);
    for (const r of recent) {
      const answer = r.kind === "response";
      const outcome = answer
        ? (r.refused ? ["upstream " + r.status + ", sent 502", "bad"] : ["upstream " + r.status + ", let through", "warn"])
        : (r.refused ? [String(r.status) + " refused", "bad"] : ["let through", "warn"]);
      row(t.querySelector("tbody"), [time(r.at), r.route, answer ? "Answer" : "Request", [r.method + " " + r.path, "mono"], outcome, r.message]);
    }
    ui.detail.appendChild(t);
  }

  // ---- import ---------------------------------------------------------------

  function importForm() {
    const f = make("form", null, "grid");
    f.id = "openapi-form";
    const file = make("input");
    file.type = "file";
    file.accept = ".json,.yaml,.yml,application/json,application/yaml";
    const text = make("textarea");
    text.rows = 6;
    const layout = select([["single", "One route for the whole API"], ["per_path", "One route per path"]]);
    const validate = select([["report", "Check requests, report only"], ["enforce", "Check requests, refuse what does not fit"], ["", "Don't check, make routes only"]]);
    const responses = select([["", "Don't check answers"], ["report", "Check answers, report only"], ["enforce", "Check answers, send 502 for what does not fit"]]);
    f.append(
      field("Name", make("input"), "name", { required: "", pattern: "[A-Za-z0-9._\\-]{1,64}", placeholder: "petstore" }),
      field("Spec file (JSON or YAML, OpenAPI 3.0 or 3.1)", file, "file"),
      field("…or paste the spec", text, "spec", { placeholder: "openapi: 3.0.3\ninfo: …" }),
      field("Upstream", make("select"), "upstream"),
      field("Routes", layout, "layout"),
      field("Requests", validate, "validate"),
      field("Upstream answers", responses, "responses"),
      field("Project", make("select"), "project"),
      field("Base path (empty = from the spec's servers)", make("input"), "base_path", { placeholder: "/v1" }),
      field("Largest body checked, KB", make("input"), "max_kb", { type: "number", min: "1", placeholder: "1024" }),
    );
    const strict = make("label", null, "check");
    const cb = make("input");
    cb.type = "checkbox";
    cb.name = "reject_unknown_query";
    strict.append(cb, " Refuse query parameters the spec does not list");
    f.appendChild(strict);
    ui.preview = make("div");
    ui.preview.style.gridColumn = "1 / -1";
    f.appendChild(ui.preview);
    const actions = make("div", null, "actions");
    const pv = make("button", "Preview");
    pv.type = "button";
    const save = make("button", "Save spec and routes");
    save.type = "submit";
    const clear = make("button", "Clear", "secondary");
    clear.type = "reset";
    actions.append(pv, save, clear);
    f.appendChild(actions);

    file.addEventListener("change", async () => {
      const fl = file.files[0];
      if (!fl) return;
      text.value = await fl.text();
      const n = f.elements.namedItem("name");
      if (!n.value) n.value = fl.name.replace(/\.(json|ya?ml)$/i, "").replace(/[^A-Za-z0-9._-]/g, "-").slice(0, 64);
    });
    // Answers are checked only on routes that check requests.
    const sync = () => { responses.disabled = !validate.value; if (!validate.value) responses.value = ""; };
    validate.addEventListener("change", sync);
    f.addEventListener("reset", () => setTimeout(sync));
    pv.addEventListener("click", () => preview(f).catch((e) => toast(e.message, true)));
    f.addEventListener("submit", (e) => { e.preventDefault(); saveSpec(f).catch((er) => toast(er.message, true)); });
    f.addEventListener("reset", () => { ui.preview.replaceChildren(); ui.editing = null; });
    ui.form = f;
    return f;
  }

  function fillChoices() {
    const c = state.config;
    if (!c || !ui || !ui.form) return;
    const up = ui.form.elements.namedItem("upstream");
    const keep = up.value;
    up.replaceChildren(...c.upstreams.map((u) => { const o = make("option", u.name); o.value = u.name; return o; }));
    if (keep) up.value = keep;
    const pj = ui.form.elements.namedItem("project");
    const pk = pj.value;
    const opts = [["", "No project"], ...c.projects.map((p) => [p.name, p.name])];
    pj.replaceChildren(...opts.map(([v, t]) => { const o = make("option", t); o.value = v; return o; }));
    pj.value = pk || (state.project && state.project !== "\u0000none" ? state.project : "");
  }

  function body(f, withImport) {
    const v = (n) => f.elements.namedItem(n).value.trim();
    const b = { name: v("name"), base_path: v("base_path"), reject_unknown_query: f.elements.namedItem("reject_unknown_query").checked };
    if (v("spec")) b.spec = f.elements.namedItem("spec").value;
    if (v("max_kb")) b.max_body_bytes = Math.round(Number(v("max_kb")) * 1024);
    if (withImport) {
      b.import = { upstream: v("upstream"), layout: v("layout"), project: v("project") };
      if (v("validate")) b.import.validate = v("validate");
      if (v("validate") && v("responses")) b.import.responses = v("responses");
    }
    return b;
  }

  async function preview(f) {
    const p = await api("POST", "openapi/preview", body(f, true));
    ui.preview.replaceChildren();
    ui.preview.appendChild(make("p", (p.title || "untitled") + " " + (p.api_version || "") + " · OpenAPI " + p.openapi + " · " +
      p.operations.length + " operations" + (p.base_path ? " under " + p.base_path : "") +
      (p.exists ? " · replaces the saved spec" : "")));
    const t = table(["Route", "Path", "Methods", "Requests", "Answers"]);
    for (const r of p.routes) {
      const o = r.openapi;
      row(t.querySelector("tbody"), [r.name, [r.path_prefix + (r.path_exact ? " (exact)" : ""), "mono"],
        r.methods.length ? r.methods.join(", ") : "any", o ? modeText(o.mode) : "–", o && o.responses ? modeText(o.responses) : "–"]);
    }
    ui.preview.appendChild(t);
    const gone = p.replaces.filter((n) => !p.routes.some((r) => r.name === n));
    if (p.replaces.length) {
      ui.preview.appendChild(make("p", "Saving replaces routes from the last import: " + p.replaces.join(", ") +
        (gone.length ? ". These go away: " + gone.join(", ") : ""), gone.length ? "warn" : "muted"));
    }
  }

  async function saveSpec(f) {
    const b = body(f, true);
    if (!b.spec && !ui.editing) throw new Error("Choose a spec file or paste the spec.");
    const name = b.name;
    await api("PUT", "openapi/" + encodeURIComponent(name), b);
    toast("Saved " + name + " and its routes");
    f.reset();
    open = name;
    await loadConfig();
    await load();
  }

  function prefill(s) {
    const f = ui.form;
    f.reset();
    ui.editing = s.name;
    f.elements.namedItem("name").value = s.name;
    f.elements.namedItem("base_path").value = s.base_path || "";
    f.elements.namedItem("max_kb").value = s.max_body_bytes ? +(s.max_body_bytes / 1024).toFixed(3) : "";
    f.elements.namedItem("reject_unknown_query").checked = !!s.reject_unknown_query;
    const r = state.config.routes.find((x) => x.openapi && x.openapi.spec === s.name);
    if (r) {
      f.elements.namedItem("upstream").value = r.upstream;
      f.elements.namedItem("project").value = r.project || "";
      f.elements.namedItem("validate").value = r.openapi.mode;
      f.elements.namedItem("responses").value = r.openapi.responses || "";
      f.elements.namedItem("responses").disabled = false;
      f.elements.namedItem("layout").value = state.config.routes.some((x) => x.name.startsWith(s.name + ".")) ? "per_path" : "single";
    }
    ui.preview.replaceChildren(make("p", "Leave the spec empty to keep the saved one, or choose a new file to replace it.", "muted"));
    f.scrollIntoView({ behavior: "smooth", block: "start" });
  }

  async function remove(s) {
    if (s.routes.length) {
      toast("Routes " + s.routes.map((r) => r.name).join(", ") + " check against " + s.name + ". Turn that off or delete them first.", true);
      return;
    }
    await api("DELETE", "openapi/" + encodeURIComponent(s.name)).then(() => toast("Deleted " + s.name), (e) => toast(e.message, true));
    if (open === s.name) open = null;
    await loadConfig();
    await load();
  }

  async function load() {
    const r = await api("GET", "openapi");
    specs = r.specs || [];
    drawList();
    fillChoices();
    fillRouteChoices();
  }

  async function page() {
    const b = $("#apis-body");
    try {
      if (!state.config) await loadConfig();
      if (!ui) build(b);
      await load();
      await drawDetail();
    } catch (e) {
      if (e.message !== "unauthorized") {
        ui = null;
        b.replaceChildren(make("p", e.message, "error"));
      }
    }
  }

  setInterval(() => {
    if (ui && state.token && !$("#apis").hidden) {
      api("GET", "openapi").then((r) => { specs = r.specs || []; drawList(); }).catch(() => {});
    }
  }, REFRESH_MS);

  window.dwarpalPages.apis = page;

  // ---- the route form ---------------------------------------------------------

  const form = document.querySelector("#route-form");
  let box = null;
  if (form) {
    box = make("div", null, "openapi-route");
    box.style.display = "contents";
    const spec = select([["", "No OpenAPI check"]]);
    const mode = select([["report", "Report only"], ["enforce", "Refuse what does not fit"]]);
    const skip = make("label", null, "check");
    const cb = make("input");
    cb.type = "checkbox";
    cb.name = "openapi_skip_body";
    skip.append(cb, " Don't read bodies for the check (path, method and parameters only)");
    const answers = select([["", "Don't check them"], ["report", "Report only"], ["enforce", "Send a 502 in their place"]]);
    box.append(field("OpenAPI spec to check requests against", spec, "openapi_spec"), field("When a request does not fit", mode, "openapi_mode"),
      field("Upstream answers that do not fit", answers, "openapi_responses"), skip);
    const note = make("p", "Answers: a status, header or content type the spec lacks can be refused; a body that does not fit is always only reported, because it streams to the client as it arrives.", "muted small");
    note.style.gridColumn = "1 / -1";
    box.appendChild(note);
    form.insertBefore(box, form.querySelector(".actions"));
  }
  const rf = (n) => form.elements.namedItem(n);

  function fillRouteChoices() {
    if (!form) return;
    const s = rf("openapi_spec");
    const keep = s.value;
    const names = (state.config && state.config.openapi ? state.config.openapi.map((x) => x.name) : specs.map((x) => x.name));
    s.replaceChildren(...[["", "No OpenAPI check"], ...names.map((n) => [n, n])].map(([v, t]) => { const o = make("option", t); o.value = v; return o; }));
    if (keep && names.includes(keep)) s.value = keep;
  }

  function fill(r) {
    if (!form) return;
    fillRouteChoices();
    const o = r.openapi;
    if (o && ![...rf("openapi_spec").options].some((x) => x.value === o.spec)) {
      const opt = make("option", o.spec);
      opt.value = o.spec;
      rf("openapi_spec").appendChild(opt);
    }
    rf("openapi_spec").value = o ? o.spec : "";
    rf("openapi_mode").value = o ? o.mode || "enforce" : "report";
    rf("openapi_skip_body").checked = !!(o && o.skip_body);
    rf("openapi_responses").value = o && o.responses ? o.responses : "";
  }

  function read(route) {
    if (!form) return route;
    delete route.openapi;
    const s = rf("openapi_spec").value;
    if (s) {
      route.openapi = { spec: s, mode: rf("openapi_mode").value };
      if (rf("openapi_skip_body").checked) route.openapi.skip_body = true;
      if (rf("openapi_responses").value) route.openapi.responses = rf("openapi_responses").value;
    }
    return route;
  }

  function summary(r) {
    if (!r.openapi) return "";
    const o = r.openapi;
    return "OpenAPI " + o.spec + (o.mode === "report" ? " (report)" : "") + (o.responses ? " + answers" + (o.responses === "report" ? " (report)" : "") : "");
  }

  window.dwarpalOpenApi = { fill, read, summary, choices: fillRouteChoices };
})();
