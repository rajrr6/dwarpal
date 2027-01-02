"use strict";
// Request shaping settings in the route form: CORS, header rules, path
// rewrite, redirects, body size limit, compression, and the query and JSON
// body transforms (as JSON text). app.js calls
// window.dwarpalShaping when a route is edited, saved or listed; the
// settings go in the same PUT /api/routes/<name> as the rest of the route,
// so whoever may edit routes may edit these.

(() => {
  const KEYS = ["cors", "request_headers", "response_headers", "rewrite", "redirect",
    "https_only", "max_body_bytes", "compress", "request_transform", "response_transform"];

  const html = `
<details class="shaping">
  <summary>Request shaping <span class="muted small" data-shape-summary></span></summary>
  <div class="shaping-grid">
    <h4>CORS</h4>
    <label>Allowed origins (empty = no CORS)<input name="cors_origins" placeholder="https://app.example.com, https://*.example.com"></label>
    <label>Exposed response headers<input name="cors_expose" placeholder="x-total-count"></label>
    <label>Allowed request headers (empty = what the browser asks)<input name="cors_headers" placeholder="content-type, x-api-key"></label>
    <label>Preflight cache, seconds<input name="cors_max_age" type="number" min="0" placeholder="600"></label>
    <label class="check"><input name="cors_credentials" type="checkbox"> Allow cookies and credentials</label>

    <h4>Headers to the upstream</h4>
    <label>Set, one per line<textarea name="req_set" rows="2" placeholder="x-env: prod&#10;x-caller: $consumer"></textarea></label>
    <label>Remove<input name="req_remove" placeholder="cookie, x-debug"></label>
    <label>Rename, one per line<textarea name="req_rename" rows="2" placeholder="x-old-trace > x-trace"></textarea></label>

    <h4>Headers to the client</h4>
    <label>Set, one per line<textarea name="resp_set" rows="2" placeholder="x-frame-options: DENY"></textarea></label>
    <label>Remove<input name="resp_remove" placeholder="server, x-powered-by"></label>
    <label>Rename, one per line<textarea name="resp_rename" rows="2" placeholder="x-internal-id > x-id"></textarea></label>

    <h4>Path and redirects</h4>
    <label>Rewrite path matching (regex)<input name="rewrite_from" placeholder="^/orders/(\\d+)$"></label>
    <label>…to<input name="rewrite_to" placeholder="/v2/orders/$1"></label>
    <label>Redirect every request to<input name="redirect_to" placeholder="https://new.example.com$rest"></label>
    <label>Redirect status<select name="redirect_status">
      <option value="308">308 permanent, keeps method</option><option value="301">301 permanent</option>
      <option value="307">307 temporary, keeps method</option><option value="302">302 temporary</option>
      <option value="303">303 see other</option></select></label>
    <label class="check"><input name="https_only" type="checkbox"> Send plain HTTP to HTTPS</label>

    <h4>Bodies</h4>
    <label>Largest request body, KB (empty = no limit)<input name="max_body_kb" type="number" min="1" step="any"></label>
    <label class="check"><input name="compress" type="checkbox"> Compress answers (brotli or gzip)</label>
    <label>Compress answers from, bytes<input name="compress_min" type="number" min="1" placeholder="1024"></label>

    <h4>Query and JSON body transforms</h4>
    <label>Request transform, JSON (empty = none)<textarea name="request_transform" rows="4" spellcheck="false" placeholder='{"query": {"remove": ["debug"]}, "json": {"set": {"meta.caller": "$consumer"}, "remove": ["card.cvv"]}}'></textarea></label>
    <label>Response transform, JSON (empty = none)<textarea name="response_transform" rows="4" spellcheck="false" placeholder='{"json": {"remove": ["internal"], "rename": {"id": "order_id"}}}'></textarea></label>
  </div>
</details>`;

  const form = document.querySelector("#route-form");
  if (!form) return;
  const tpl = document.createElement("template");
  tpl.innerHTML = html.trim();
  const box = tpl.content.firstElementChild;
  form.insertBefore(box, form.querySelector(".actions"));
  const f = (n) => form.elements.namedItem(n);
  const list = (s) => s.split(",").map((x) => x.trim()).filter(Boolean);

  // "name: value" lines, and "old > new" lines.
  const pairs = (text, sep) => {
    const out = {};
    for (const line of text.split("\n")) {
      const i = line.indexOf(sep);
      if (i < 1) continue;
      const k = line.slice(0, i).trim();
      const v = line.slice(i + sep.length).trim();
      if (k) out[k] = v;
    }
    return out;
  };
  const lines = (obj, sep) => Object.entries(obj || {}).map(([k, v]) => k + sep + v).join("\n");

  function rules(prefix) {
    const r = {
      set: pairs(f(prefix + "_set").value, ":"),
      remove: list(f(prefix + "_remove").value),
      rename: pairs(f(prefix + "_rename").value, ">"),
    };
    for (const k of Object.keys(r)) {
      if (Array.isArray(r[k]) ? !r[k].length : !Object.keys(r[k]).length) delete r[k];
    }
    return Object.keys(r).length ? r : null;
  }

  function fillRules(prefix, r) {
    f(prefix + "_set").value = lines(r && r.set, ": ");
    f(prefix + "_remove").value = ((r && r.remove) || []).join(", ");
    f(prefix + "_rename").value = lines(r && r.rename, " > ");
  }

  function summary(r) {
    const s = [];
    if (r.cors) s.push("CORS");
    if (r.request_headers || r.response_headers) s.push("headers");
    if (r.rewrite) s.push("rewrite");
    if (r.redirect) s.push("redirect " + r.redirect.status);
    if (r.https_only) s.push("HTTPS only");
    if (r.max_body_bytes) s.push("body ≤ " + kb(r.max_body_bytes));
    if (r.compress) s.push("compressed");
    if (r.request_transform || r.response_transform) s.push("transforms");
    return s.join(", ");
  }
  const kb = (n) => (n >= 1048576 ? +(n / 1048576).toFixed(1) + " MB" : +(n / 1024).toFixed(1) + " KB");

  function fill(r) {
    const c = r.cors || {};
    f("cors_origins").value = (c.allow_origins || []).join(", ");
    f("cors_expose").value = (c.expose_headers || []).join(", ");
    f("cors_headers").value = (c.allow_headers || []).join(", ");
    f("cors_max_age").value = r.cors ? c.max_age_secs : "";
    f("cors_credentials").checked = !!c.allow_credentials;
    fillRules("req", r.request_headers);
    fillRules("resp", r.response_headers);
    f("rewrite_from").value = r.rewrite ? r.rewrite.from : "";
    f("rewrite_to").value = r.rewrite ? r.rewrite.to : "";
    f("redirect_to").value = r.redirect ? r.redirect.to : "";
    f("redirect_status").value = String(r.redirect ? r.redirect.status : 308);
    f("https_only").checked = !!r.https_only;
    f("max_body_kb").value = r.max_body_bytes ? +(r.max_body_bytes / 1024).toFixed(3) : "";
    f("compress").checked = !!r.compress;
    f("compress_min").value = r.compress ? r.compress.min_bytes : "";
    for (const k of ["request_transform", "response_transform"]) {
      f(k).value = r[k] ? JSON.stringify(r[k], null, 2) : "";
    }
    const s = summary(r);
    box.querySelector("[data-shape-summary]").textContent = s ? "· " + s : "";
    box.open = !!s;
  }

  // Puts the form's shaping settings on `route`, replacing any it had.
  function read(route) {
    for (const k of KEYS) delete route[k];
    const origins = list(f("cors_origins").value);
    if (origins.length) {
      const prev = (form._orig && form._orig.cors) || {};
      route.cors = { ...prev, allow_origins: origins };
      for (const [k, n] of [["expose_headers", "cors_expose"], ["allow_headers", "cors_headers"]]) {
        const v = list(f(n).value);
        if (v.length) route.cors[k] = v; else delete route.cors[k];
      }
      route.cors.allow_credentials = f("cors_credentials").checked;
      const age = f("cors_max_age").value.trim();
      if (age !== "") route.cors.max_age_secs = Number(age); else delete route.cors.max_age_secs;
    }
    const req = rules("req");
    if (req) route.request_headers = req;
    const resp = rules("resp");
    if (resp) route.response_headers = resp;
    const from = f("rewrite_from").value.trim();
    if (from) route.rewrite = { from, to: f("rewrite_to").value.trim() || "/" };
    const to = f("redirect_to").value.trim();
    if (to) route.redirect = { to, status: Number(f("redirect_status").value) };
    if (f("https_only").checked) route.https_only = true;
    const kbv = f("max_body_kb").value.trim();
    if (kbv !== "") route.max_body_bytes = Math.round(Number(kbv) * 1024);
    if (f("compress").checked) {
      const prev = (form._orig && form._orig.compress) || {};
      route.compress = { ...prev };
      const min = f("compress_min").value.trim();
      if (min !== "") route.compress.min_bytes = Number(min); else delete route.compress.min_bytes;
    }
    // The gateway checks the rules themselves when the route is saved.
    for (const k of ["request_transform", "response_transform"]) {
      const text = f(k).value.trim();
      if (!text) continue;
      let v;
      try { v = JSON.parse(text); } catch (e) { v = undefined; }
      if (!v || typeof v !== "object" || Array.isArray(v)) {
        const msg = k.replace("_", " ") + " must be a JSON object, such as {\"json\": {\"remove\": [\"secret\"]}}";
        if (typeof toast === "function") toast(msg, true);
        throw new Error(msg);
      }
      route[k] = v;
    }
    return route;
  }

  form.addEventListener("reset", () => {
    box.querySelector("[data-shape-summary]").textContent = "";
    box.open = false;
  });

  window.dwarpalShaping = { fill, read, summary };
})();
