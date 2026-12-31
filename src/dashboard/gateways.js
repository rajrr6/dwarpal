// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0
//
// The dashboard's Gateways tab: every gateway of the fleet, in both sites,
// with the config each runs and its traffic, and the switch-over to the
// standby site. Loaded after app.js and uses its helpers. All data goes in
// with textContent, never as HTML.
"use strict";

(() => {
  const REFRESH_MS = 3000;

  function make(tag, text, cls) {
    const n = document.createElement(tag);
    if (text !== undefined && text !== null) n.textContent = String(text);
    if (cls) n.className = cls;
    return n;
  }

  function card(label, value, sub, bad) {
    const c = make("div", null, "card");
    c.append(make("div", label, "label"), make("div", value, "value" + (bad ? " bad" : "")));
    if (sub) c.appendChild(make("div", sub, "sub"));
    return c;
  }

  const ago = (secs) => {
    const s = Math.max(0, Math.round(Date.now() / 1000 - secs));
    if (s < 60) return s + "s ago";
    if (s < 3600) return Math.round(s / 60) + " min ago";
    return Math.round(s / 3600) + " h ago";
  };
  const up = (secs) => {
    const s = Math.max(0, Math.round(Date.now() / 1000 - secs));
    if (s < 3600) return Math.round(s / 60) + " min";
    if (s < 86400) return Math.round(s / 3600) + " h";
    return Math.round(s / 86400) + " d";
  };

  // Requests per second from the change between two reads.
  const last = new Map();
  function rates(n) {
    const k = n.site + "/" + n.node;
    const prev = last.get(k);
    last.set(k, { at: n.seen, requests: n.requests, errors: n.errors_5xx });
    if (!prev || n.seen <= prev.at || n.requests < prev.requests) return null;
    const dt = n.seen - prev.at;
    return { rps: (n.requests - prev.requests) / dt, eps: (n.errors_5xx - prev.errors) / dt };
  }
  const shown = new Map();

  let body = null;

  function drawOff(d) {
    body.replaceChildren(
      make("p", "This gateway runs on its own. Add a [cluster] section to its config to run several gateways from one config, see them all here, and keep a standby site ready for disaster recovery.", "lede"),
      make("p", "Listening on " + (d.listen || "?") + ".", "muted"),
    );
  }

  function siteBlock(d, site, nodes) {
    const isMine = site === d.site;
    const role = isMine ? d.role : d.peer && d.peer.role;
    const wrap = make("div", null, "site");
    const h = make("h3", "Site " + site + " ");
    h.appendChild(make("span", role ? role : "unknown", "pill " + (role === "primary" ? "ok" : "muted")));
    if (isMine) h.appendChild(make("span", " this gateway's site", "muted"));
    wrap.appendChild(h);
    if (!isMine && d.peer && !d.peer.reachable) {
      wrap.appendChild(make("p", "Its store can't be reached: " + (d.peer.error || "no answer") + ". Its gateways are shown as last reported.", "error"));
    }
    const tw = make("div", null, "table-wrap");
    const t = make("table");
    const hr = make("tr");
    for (const x of ["Gateway", "Status", "Config", "Requests/s", "5xx/s", "Up", "Address", ""]) hr.appendChild(make("th", x));
    const thead = make("thead");
    thead.appendChild(hr);
    const tb = make("tbody");
    t.append(thead, tb);
    tw.appendChild(t);
    for (const n of nodes) {
      const tr = make("tr");
      const name = make("td", n.node);
      if (n.node === d.node && isMine) name.appendChild(make("span", " (this one)", "muted"));
      tr.appendChild(name);
      const status = n.offline ? ["offline, seen " + ago(n.seen), "bad"]
        : !n.in_sync ? ["out of sync" + (n.error ? ": " + n.error : ""), "bad"]
        : ["online", "ok"];
      tr.appendChild(make("td", status[0], status[1]));
      tr.appendChild(make("td", "v" + n.version + " (epoch " + n.epoch + ")"));
      const k = n.site + "/" + n.node;
      const r = rates(n) || shown.get(k);
      if (r) shown.set(k, r);
      tr.appendChild(make("td", n.offline || !r ? "" : r.rps.toFixed(1), "num"));
      tr.appendChild(make("td", n.offline || !r ? "" : r.eps.toFixed(1), "num" + (r && r.eps > 0 ? " bad" : "")));
      tr.appendChild(make("td", up(n.started)));
      tr.appendChild(make("td", n.listen));
      const link = make("td");
      if (n.admin_url) {
        const a = make("a", "Open dashboard");
        a.href = n.admin_url;
        a.target = "_blank";
        a.rel = "noopener";
        link.appendChild(a);
      }
      tr.appendChild(link);
      tb.appendChild(tr);
    }
    wrap.appendChild(tw);
    return wrap;
  }

  function promoteBox(d) {
    const box = make("div", null, "panel");
    box.appendChild(make("h3", "Disaster recovery"));
    if (d.role === "primary") {
      box.appendChild(make("p", d.peer
        ? "This site takes the changes and the standby site copies each one within " + d.sync_secs + (d.sync_secs === 1 ? " second" : " seconds") + ". To switch over, promote the standby from its own dashboard, or run dwarpal cluster promote there."
        : "No standby site is set (cluster.peer_store). Add one to keep a copy of this config in another site.", "muted"));
      return box;
    }
    box.appendChild(make("p", "This site is the standby: it runs the primary's config and takes no changes. Promote it when the primary site is lost, or for a planned switch-over. If the primary can be reached it steps down at once; if not, its gateways step down when they come back.", "muted"));
    const form = make("form", null, "inline");
    const input = make("input");
    input.name = "site";
    input.placeholder = "type " + d.site + " to confirm";
    input.autocomplete = "off";
    const go = make("button", "Promote " + d.site + " to primary", "danger");
    go.type = "submit";
    form.append(input, go);
    form.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (input.value.trim() !== d.site) { toast("Type " + d.site + " to confirm", true); return; }
      try {
        const r = await api("POST", "cluster/promote", { site: d.site });
        toast("Site " + d.site + " is now the primary (epoch " + r.epoch + "). " + r.note);
        await refresh();
      } catch (_) { /* shown by api() */ }
    });
    box.appendChild(form);
    return box;
  }

  async function refresh() {
    const d = await api("GET", "cluster");
    if (!d.enabled) return drawOff(d);
    const nodes = d.nodes || [];
    const online = nodes.filter((n) => !n.offline);
    const out = nodes.filter((n) => !n.offline && !n.in_sync);
    let rps = 0;
    let eps = 0;
    for (const n of online) {
      const r = shown.get(n.site + "/" + n.node);
      if (r) { rps += r.rps; eps += r.eps; }
    }
    const cards = make("div", null, "cards");
    cards.append(
      card("Gateways online", online.length + " of " + nodes.length, nodes.length - online.length ? (nodes.length - online.length) + " offline" : "all reporting", online.length < nodes.length),
      card("Config version", "v" + d.version, "epoch " + d.epoch + ", " + (out.length ? out.length + " out of sync" : "all in sync"), out.length > 0),
      card("Primary site", d.role === "primary" ? d.site : (d.peer && d.peer.role === "primary" ? d.peer.site : "none"), d.role === "primary" ? "this site" : "this site is the standby", !(d.role === "primary" || (d.peer && d.peer.role === "primary"))),
      card("Fleet requests/s", rps.toFixed(1), eps.toFixed(1) + " 5xx/s", eps > 0),
    );
    const parts = [cards];
    if (d.error) parts.push(make("p", d.error, "error"));
    const sites = [d.site];
    for (const n of nodes) if (!sites.includes(n.site)) sites.push(n.site);
    if (d.peer && d.peer.site && !sites.includes(d.peer.site)) sites.push(d.peer.site);
    for (const s of sites) parts.push(siteBlock(d, s, nodes.filter((n) => n.site === s)));
    parts.push(promoteBox(d));
    // Don't redraw while someone types the confirmation.
    const typing = body.querySelector("input[name=site]");
    if (typing && typing === document.activeElement) return;
    body.replaceChildren(...parts);
    if (window.dwarpalAccess) window.dwarpalAccess.apply();
  }

  async function gateways() {
    body = $("#gateways-body");
    try {
      await refresh();
    } catch (e) {
      if (e.message !== "unauthorized") body.replaceChildren(make("p", e.message, "error"));
    }
  }

  setInterval(() => {
    if (body && state.token && !$("#gateways").hidden) refresh().catch(() => {});
  }, REFRESH_MS);

  window.dwarpalPages.gateways = gateways;
})();
