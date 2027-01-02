// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Who may do what in the admin API: roles, permissions and the one table
//! that maps each endpoint to the permission it needs.
//!
//! A user has a role on all projects, roles on single projects, or both.
//! Routes that belong to no project count as gateway-wide: only a role on
//! all projects reaches them. Owner exists only on all projects.
//!
//! | Role     | Read | Audit | Routes | Security | Access | Gateway |
//! |----------|------|-------|--------|----------|--------|---------|
//! | Owner    | yes  | yes   | yes    | yes      | yes    | yes     |
//! | Admin    | yes  | yes   | yes    | yes      | yes    |         |
//! | Security | yes  | yes   |        | yes      |        |         |
//! | Editor   | yes  |       | yes    |          |        |         |
//! | Auditor  | yes  | yes   |        |          |        |         |
//! | Viewer   | yes  |       |        |          |        |         |
//!
//! Every endpoint not in the table needs Gateway for a write and Read for a
//! read, so a new endpoint is safe by default.

use crate::config::{AdminRole, AdminUserConfig, Config};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Perm {
    /// See dashboards, config, errors and alerts.
    Read,
    /// See the history of who changed what.
    Audit,
    /// Change routes, upstreams and alert rules.
    Routes,
    /// Change policies, attack detection and blocked addresses.
    Security,
    /// Manage API keys, portal invites and who has access.
    Access,
    /// Gateway-wide settings: reload, create or delete projects, owners.
    Gateway,
}

impl Perm {
    pub const ALL: [Perm; 6] = [
        Perm::Read,
        Perm::Audit,
        Perm::Routes,
        Perm::Security,
        Perm::Access,
        Perm::Gateway,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Perm::Read => "read",
            Perm::Audit => "audit",
            Perm::Routes => "routes",
            Perm::Security => "security",
            Perm::Access => "access",
            Perm::Gateway => "gateway",
        }
    }
}

pub fn role_allows(role: AdminRole, perm: Perm) -> bool {
    use AdminRole::*;
    match perm {
        Perm::Read => true,
        Perm::Audit => matches!(role, Owner | Admin | Security | Auditor),
        Perm::Routes => matches!(role, Owner | Admin | Editor),
        Perm::Security => matches!(role, Owner | Admin | Security),
        Perm::Access => matches!(role, Owner | Admin),
        Perm::Gateway => role == Owner,
    }
}

/// The person (or script) behind one API call.
#[derive(Debug, Clone, PartialEq)]
pub struct Identity {
    /// Email address, or "admin token" for the config's admin token.
    pub who: String,
    pub name: String,
    /// How they got in: "token", "user_token" or "sso".
    pub via: &'static str,
    pub role: Option<AdminRole>,
    pub projects: BTreeMap<String, AdminRole>,
}

impl Identity {
    pub fn admin_token() -> Identity {
        Identity {
            who: "admin token".into(),
            name: "Admin token".into(),
            via: "token",
            role: Some(AdminRole::Owner),
            projects: BTreeMap::new(),
        }
    }

    pub fn from_user(u: &AdminUserConfig, via: &'static str) -> Identity {
        Identity {
            who: u.email.clone(),
            name: u.name.clone(),
            via,
            role: u.role,
            projects: u.projects.clone(),
        }
    }

    /// The permission on every project (and on routes in none).
    pub fn global(&self, perm: Perm) -> bool {
        self.role.is_some_and(|r| role_allows(r, perm))
    }

    /// The permission on one project; `""` is routes in no project.
    pub fn on(&self, project: &str, perm: Perm) -> bool {
        self.global(perm)
            || (!project.is_empty()
                && self
                    .projects
                    .get(project)
                    .is_some_and(|r| role_allows(*r, perm)))
    }

    /// The permission on at least one project.
    pub fn anywhere(&self, perm: Perm) -> bool {
        self.global(perm) || self.projects.values().any(|r| role_allows(*r, perm))
    }

    /// Sees everything, so responses need no filtering.
    pub fn sees_all(&self) -> bool {
        self.role.is_some()
    }

    /// The projects this identity may read, or `None` for all.
    pub fn visible_projects(&self) -> Option<HashSet<String>> {
        if self.sees_all() {
            None
        } else {
            Some(self.projects.keys().cloned().collect())
        }
    }

    /// What the dashboard needs to show and hide controls.
    pub fn view(&self, cfg: &Config) -> Value {
        let perms = |role: AdminRole| {
            Perm::ALL
                .iter()
                .filter(|p| role_allows(role, **p))
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
        };
        let mut per_project = serde_json::Map::new();
        for p in &cfg.projects {
            let mut set: Vec<&str> = Vec::new();
            for perm in Perm::ALL {
                if self.on(&p.name, perm) {
                    set.push(perm.as_str());
                }
            }
            if !set.is_empty() {
                per_project.insert(p.name.clone(), json!(set));
            }
        }
        json!({
            "who": self.who,
            "name": self.name,
            "via": self.via,
            "role": self.role.map(AdminRole::as_str),
            "projects": self.projects.iter().map(|(k, v)| (k.clone(), json!(v.as_str()))).collect::<serde_json::Map<_, _>>(),
            "permissions": {
                "all": self.role.map(perms).unwrap_or_default(),
                "projects": per_project,
            },
        })
    }
}

/// What a call needs: a permission, and where it must hold.
#[derive(Debug, Clone, PartialEq)]
pub enum Need {
    /// On every project.
    Global(Perm),
    /// On each of these projects (`""` is routes in no project).
    Projects(Perm, Vec<String>),
    /// On at least one project; the answer is filtered to what they see.
    Anywhere(Perm),
}

/// The project of a route, `""` for none or an unknown route.
fn route_project<'a>(cfg: &'a Config, route: &str) -> &'a str {
    cfg.routes
        .iter()
        .find(|r| r.name == route)
        .map_or("", |r| r.project.as_str())
}

/// Whether a route sends traffic to an upstream in any way: as its own
/// upstream, its canary or its mirror.
fn route_uses(r: &crate::config::RouteConfig, upstream: &str) -> bool {
    r.upstream == upstream
        || r.canary.as_ref().is_some_and(|c| c.upstream == upstream)
        || r.mirror.as_ref().is_some_and(|m| m.upstream == upstream)
}

/// The projects of the routes that use an upstream, in any way. An
/// upstream no route uses belongs to no project yet: anyone with Routes
/// somewhere may edit it, so a project Editor can add an upstream before
/// its route.
fn upstream_projects(cfg: &Config, upstream: &str) -> Vec<String> {
    let mut v: Vec<String> = cfg
        .routes
        .iter()
        .filter(|r| route_uses(r, upstream))
        .map(|r| r.project.clone())
        .collect();
    v.sort();
    v.dedup();
    v
}

/// Whether an LLM provider sends to this upstream. The gateway adds the
/// provider's API key to those requests, so whoever moves the upstream's
/// targets gets the key: only an Owner may change it.
fn llm_provider(cfg: &Config, upstream: &str) -> bool {
    cfg.llm.as_ref().is_some_and(|l| {
        l.routes
            .iter()
            .any(|r| r.providers.iter().any(|p| p.upstream == upstream))
    })
}

/// Whether an upstream body newly points a setting that reads one of the
/// gateway's own secrets: a signing key file (which may be `secret:NAME`,
/// any value of `[secrets.env]`), or a Consul lookup that sends the token
/// in `token_env` (any environment variable or secret) to `address`.
/// Whoever sets those chooses which of the gateway's secrets goes where,
/// so only someone with Gateway on every project may. Editing the rest of
/// an upstream that already has them stays project work.
fn reads_gateway_secret(cfg: &Config, upstream: &str, body: &[u8]) -> bool {
    let Ok(new) = serde_json::from_slice::<crate::config::UpstreamConfig>(body) else {
        // The handler refuses a body that doesn't parse.
        return false;
    };
    let old = cfg.upstreams.iter().find(|u| u.name == upstream);
    let sign_changed = new.sign_secret_file.is_some()
        && old.is_none_or(|o| o.sign_secret_file != new.sign_secret_file);
    let token_sent = new
        .discovery
        .as_ref()
        .is_some_and(|d| !d.token_env.is_empty())
        && old.is_none_or(|o| o.discovery != new.discovery);
    sign_changed || token_sent
}

/// Whether a route body names a terminate bypass header's `value_file`
/// other than the one the route already has. Left out, the old one stays
/// (the admin API never shows it), which is route work.
fn sets_bypass_secret(cfg: &Config, route: &str, body: &[u8]) -> bool {
    let new = &body_json(body)["terminate"]["allow_header"]["value_file"];
    let Some(new) = new.as_str().filter(|f| !f.is_empty()) else {
        return false;
    };
    let old = cfg
        .routes
        .iter()
        .find(|r| r.name == route)
        .and_then(|r| r.terminate.as_ref())
        .and_then(|t| t.allow_header.as_ref())
        .map(|h| h.value_file.as_str());
    old != Some(new)
}

/// The upstreams a route body sends to: its own, its canary's and its
/// mirror's.
fn body_upstreams(v: &Value) -> Vec<String> {
    [
        &v["upstream"],
        &v["canary"]["upstream"],
        &v["mirror"]["upstream"],
    ]
    .into_iter()
    .filter_map(|u| u.as_str().map(str::to_string))
    .collect()
}

/// The projects a list of routes reaches. An empty list means every route
/// of its kind, so it needs all projects.
fn routes_projects(cfg: &Config, routes: &[String]) -> Option<Vec<String>> {
    if routes.is_empty() {
        return None;
    }
    let mut v: Vec<String> = routes
        .iter()
        .map(|r| route_project(cfg, r).to_string())
        .collect();
    v.sort();
    v.dedup();
    Some(v)
}

fn body_json(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The permission an API call needs. `segments` is the path after `/api/`.
/// Bodies are only peeked at to find the projects a change touches; the
/// handler still parses and checks them.
pub fn need(cfg: &Config, method: &str, segments: &[&str], body: &[u8]) -> Need {
    use Need::*;
    match (method, segments) {
        ("GET", ["me"]) | ("POST", ["logout"]) => Anywhere(Perm::Read),
        ("GET", ["audit"]) => Anywhere(Perm::Audit),
        // The whole history, every project: only for all-project auditors.
        ("GET", ["audit", "verify"]) | ("GET", ["audit", "export"]) => Global(Perm::Audit),
        ("GET", ["users"]) => Anywhere(Perm::Access),
        // Where the gateway's secrets come from is gateway-wide.
        ("GET", ["secrets"]) => Global(Perm::Read),
        ("PUT", ["users", _]) | ("DELETE", ["users", _]) => Anywhere(Perm::Access),
        ("GET", _) => Anywhere(Perm::Read),

        ("PUT", ["routes", name]) => {
            let new = body_json(body)["project"]
                .as_str()
                .unwrap_or("")
                .to_string();
            let mut ps = vec![new];
            let old = cfg.routes.iter().find(|r| r.name == *name);
            if let Some(r) = old {
                ps.push(r.project.clone());
            }
            // Sending to an upstream other projects already use needs
            // Routes on them too, or a route could reach another project's
            // backend past its auth and policies. One the route already
            // sends to stays allowed, so shared upstreams keep working.
            for u in body_upstreams(&body_json(body)) {
                if old.is_some_and(|r| route_uses(r, &u)) {
                    continue;
                }
                ps.extend(upstream_projects(cfg, &u));
            }
            // A bypass header's value_file names one of the gateway's
            // secrets, as an upstream's sign_secret_file does.
            if sets_bypass_secret(cfg, name, body) {
                return Global(Perm::Gateway);
            }
            ps.sort();
            ps.dedup();
            Projects(Perm::Routes, ps)
        }
        ("DELETE", ["routes", name]) => {
            Projects(Perm::Routes, vec![route_project(cfg, name).to_string()])
        }
        // Reads a spec and answers what saving it would do.
        ("POST", ["openapi", "preview"]) => Anywhere(Perm::Routes),
        ("PUT", ["openapi", name]) | ("DELETE", ["openapi", name]) => {
            // A spec changes what every route checking against it lets
            // through; an import also makes and replaces routes, sending
            // to its upstream.
            let b = body_json(body);
            let mut ps: Vec<String> = cfg
                .routes
                .iter()
                .filter(|r| {
                    r.openapi.as_ref().is_some_and(|o| o.spec == *name)
                        || (b["import"].is_object() && crate::openapi::imported_by(&r.name, name))
                })
                .map(|r| r.project.clone())
                .collect();
            if let Some(i) = b["import"].as_object() {
                ps.push(
                    i.get("project")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                );
                if let Some(u) = i.get("upstream").and_then(Value::as_str) {
                    ps.extend(upstream_projects(cfg, u));
                }
            }
            ps.sort();
            ps.dedup();
            if ps.is_empty() {
                Anywhere(Perm::Routes)
            } else {
                Projects(Perm::Routes, ps)
            }
        }
        ("PUT", ["upstreams", name]) | ("DELETE", ["upstreams", name]) => {
            let ps = upstream_projects(cfg, name);
            if (method == "PUT" && reads_gateway_secret(cfg, name, body)) || llm_provider(cfg, name)
            {
                Global(Perm::Gateway)
            } else if ps.is_empty() {
                Anywhere(Perm::Routes)
            } else {
                Projects(Perm::Routes, ps)
            }
        }
        ("PUT", ["projects", name]) => {
            if cfg.projects.iter().any(|p| p.name == *name) {
                // Editing a project's description or policy.
                Projects(Perm::Access, vec![name.to_string()])
            } else {
                Global(Perm::Gateway)
            }
        }
        ("DELETE", ["projects", _]) => Global(Perm::Gateway),

        ("PUT", ["alerts", "rules", name]) => {
            let mut ps = vec![
                body_json(body)["route"]
                    .as_str()
                    .map(|r| route_project(cfg, r).to_string())
                    .unwrap_or_default(),
            ];
            if let Some(old) = cfg
                .alerts
                .as_ref()
                .and_then(|a| a.rules.iter().find(|r| r.name == *name))
            {
                ps.push(route_project(cfg, &old.route).to_string());
            }
            ps.dedup();
            Projects(Perm::Routes, ps)
        }
        ("DELETE", ["alerts", "rules", name]) => {
            let route = cfg
                .alerts
                .as_ref()
                .and_then(|a| a.rules.iter().find(|r| r.name == *name))
                .map(|r| r.route.clone())
                .unwrap_or_default();
            Projects(Perm::Routes, vec![route_project(cfg, &route).to_string()])
        }
        ("POST", ["alerts", "test"]) => Anywhere(Perm::Routes),
        // Emptying one route's cache is route work on its project; every
        // route's at once is the whole gateway's.
        ("POST", ["cache", "purge"]) => match body_json(body)["route"].as_str() {
            Some(r) if !r.is_empty() => {
                Projects(Perm::Routes, vec![route_project(cfg, r).to_string()])
            }
            _ => Global(Perm::Gateway),
        },
        ("PUT", ["slos", "targets", name]) | ("DELETE", ["slos", "targets", name]) => {
            // The target's project, before and after: a route's project,
            // the project named, or gateway-wide for every route.
            let of = |route: &str, project: &str| {
                if route.is_empty() {
                    project.to_string()
                } else {
                    route_project(cfg, route).to_string()
                }
            };
            let mut ps = Vec::new();
            if method == "PUT" {
                let b = body_json(body);
                ps.push(of(
                    b["route"].as_str().unwrap_or(""),
                    b["project"].as_str().unwrap_or(""),
                ));
            }
            if let Some(old) = cfg
                .slo
                .as_ref()
                .and_then(|s| s.targets.iter().find(|t| t.name == *name))
            {
                ps.push(of(&old.route, &old.project));
            }
            if ps.is_empty() {
                ps.push(String::new());
            }
            ps.sort();
            ps.dedup();
            Projects(Perm::Routes, ps)
        }

        // Maintenance mode for the whole gateway: Owners and Admins, the
        // roles that hold Access on every project.
        ("POST", ["maintenance"]) => Global(Perm::Access),
        ("PUT", ["attacks"]) | ("DELETE", ["attacks"]) => Global(Perm::Security),
        ("POST", ["attacks", "blocks"]) | ("DELETE", ["attacks", "blocks", _]) => {
            Global(Perm::Security)
        }
        ("PUT", ["policies", "global"]) => Global(Perm::Security),
        ("PUT", ["policies", "templates", _]) | ("DELETE", ["policies", "templates", _]) => {
            Global(Perm::Security)
        }
        ("PUT", ["policies", "projects", name]) | ("DELETE", ["policies", "projects", name]) => {
            Projects(Perm::Security, vec![name.to_string()])
        }

        ("POST", ["keys"]) => {
            let routes = str_list(&body_json(body)["routes"]);
            match routes_projects(cfg, &routes) {
                Some(ps) => Projects(Perm::Access, ps),
                None => Global(Perm::Access),
            }
        }
        ("PUT", ["keys", name]) | ("DELETE", ["keys", name]) => {
            let old = cfg
                .api_keys
                .iter()
                .find(|k| k.name == *name)
                .map(|k| k.routes.clone());
            let new = if method == "PUT" {
                Some(str_list(&body_json(body)["routes"]))
            } else {
                None
            };
            let mut ps = Vec::new();
            for routes in [old, new].into_iter().flatten() {
                match routes_projects(cfg, &routes) {
                    Some(p) => ps.extend(p),
                    None => return Global(Perm::Access),
                }
            }
            ps.sort();
            ps.dedup();
            Projects(Perm::Access, ps)
        }
        ("POST", ["invites"]) => {
            let routes = str_list(&body_json(body)["routes"]);
            match routes_projects(cfg, &routes) {
                Some(ps) => Projects(Perm::Access, ps),
                None => Global(Perm::Access),
            }
        }
        ("DELETE", ["invites", name]) => {
            let routes = cfg
                .portal
                .as_ref()
                .and_then(|p| p.invites.iter().find(|i| i.name == *name))
                .map(|i| i.routes.clone())
                .unwrap_or_default();
            match routes_projects(cfg, &routes) {
                Some(ps) => Projects(Perm::Access, ps),
                None => Global(Perm::Access),
            }
        }

        _ => Global(Perm::Gateway),
    }
}

/// Whether `id` meets `need`.
pub fn allowed(id: &Identity, need: &Need) -> bool {
    match need {
        Need::Global(p) => id.global(*p),
        Need::Projects(p, ps) => ps.iter().all(|x| id.on(x, *p)),
        Need::Anywhere(p) => id.anywhere(*p),
    }
}

/// Why a call was refused, for the 403 answer.
pub fn refusal(need: &Need) -> String {
    match need {
        Need::Global(p) => format!("this needs the {} permission on all projects", p.as_str()),
        Need::Projects(p, ps) => {
            let names: Vec<&str> = ps
                .iter()
                .map(|x| {
                    if x.is_empty() {
                        "routes in no project"
                    } else {
                        x
                    }
                })
                .collect();
            format!(
                "this needs the {} permission on {}",
                p.as_str(),
                names.join(", ")
            )
        }
        Need::Anywhere(p) => format!("this needs the {} permission", p.as_str()),
    }
}

/// Checks a change to the users list made by someone who is not an Owner:
/// they may only add, change or take away roles on projects where they
/// have Access, never a role on all projects, and never change themselves.
pub fn may_change_user(
    id: &Identity,
    old: Option<&AdminUserConfig>,
    new: Option<&AdminUserConfig>,
) -> Result<(), String> {
    if id.global(Perm::Gateway) {
        return Ok(());
    }
    let email = new.or(old).map(|u| u.email.as_str()).unwrap_or("");
    if email.eq_ignore_ascii_case(&id.who) {
        return Err("you cannot change your own access".into());
    }
    let old_role = old.and_then(|u| u.role);
    let new_role = new.and_then(|u| u.role);
    if old_role != new_role
        && !(id.global(Perm::Access)
            && new_role != Some(AdminRole::Owner)
            && old_role != Some(AdminRole::Owner))
    {
        return Err("only an Owner can change a role on all projects".into());
    }
    if old_role == Some(AdminRole::Owner) {
        return Err("only an Owner can change an Owner".into());
    }
    let empty = BTreeMap::new();
    let a = old.map_or(&empty, |u| &u.projects);
    let b = new.map_or(&empty, |u| &u.projects);
    for p in a.keys().chain(b.keys()) {
        if a.get(p) != b.get(p) && !id.on(p, Perm::Access) {
            return Err(format!("you cannot change roles on project '{p}'"));
        }
    }
    if let (Some(o), Some(n)) = (old, new) {
        if o.token_sha256 != n.token_sha256 {
            return Err("only an Owner can set a user's API token".into());
        }
    } else if new.is_some_and(|n| n.token_sha256.is_some()) {
        return Err("only an Owner can set a user's API token".into());
    }
    // Removing someone entirely is changing every role they have, so the
    // checks above already covered it.
    Ok(())
}

/// Drops from an API answer what a project-scoped user must not see.
pub fn filter(id: &Identity, cfg: &Config, segments: &[&str], v: &mut Value) {
    let Some(projects) = id.visible_projects() else {
        return;
    };
    let routes: HashSet<String> = cfg
        .routes
        .iter()
        .filter(|r| !r.project.is_empty() && projects.contains(&r.project))
        .map(|r| r.name.clone())
        .collect();
    let upstreams: HashSet<String> = cfg
        .routes
        .iter()
        .filter(|r| routes.contains(&r.name))
        .map(|r| r.upstream.clone())
        .collect();
    let sees_routes = |list: &Value| {
        let l = str_list(list);
        !l.is_empty() && l.iter().all(|r| routes.contains(r))
    };
    match segments {
        ["config"] => {
            retain(v, "routes", |x| str_in(&x["name"], &routes));
            retain(v, "upstreams", |x| str_in(&x["name"], &upstreams));
            retain(v, "projects", |x| str_in(&x["name"], &projects));
            retain(v, "api_keys", |x| sees_routes(&x["routes"]));
            retain(v, "client_certs", |x| sees_routes(&x["routes"]));
            retain(v, "basic_auth_users", |x| sees_routes(&x["routes"]));
            retain(v, "hmac_credentials", |x| sees_routes(&x["routes"]));
            if let Some(llm) = v.get_mut("llm").filter(|l| l.is_object()) {
                retain(llm, "routes", |x| str_in(&x["route"], &routes));
            }
            if let Some(mcp) = v.get_mut("mcp").filter(|m| m.is_object()) {
                retain(mcp, "routes", |x| str_in(&x["route"], &routes));
            }
        }
        ["health"] => retain_top(v, |x| str_in(&x["upstream"], &upstreams)),
        ["users"] => retain_top(v, |x| {
            x["projects"]
                .as_object()
                .is_some_and(|m| m.keys().any(|k| projects.contains(k)))
        }),
        ["attacks"] => {
            drop_other_routes(v, &routes);
            let n = v["incidents"].as_array().map_or(0, Vec::len);
            if v.get("incident_count").is_some() {
                v["incident_count"] = json!(n);
            }
            // Blocks apply to every route, so they are gateway-wide.
            if v.get("blocked").is_some() {
                v["blocked"] = json!([]);
            }
        }
        ["audit"] => retain_top(v, |x| {
            str_list(&x["projects"])
                .iter()
                .any(|p| projects.contains(p))
        }),
        ["cache"] => {
            drop_other_routes(v, &routes);
            retain(v, "cached_routes", |x| str_in(x, &routes));
            // The totals, of the routes they may see.
            let sum = |k: &str| {
                v["routes"]
                    .as_array()
                    .map_or(0, |a| a.iter().filter_map(|r| r[k].as_u64()).sum::<u64>())
            };
            let (entries, bytes) = (sum("entries"), sum("bytes"));
            v["entries"] = json!(entries);
            v["bytes"] = json!(bytes);
        }
        // A spec lists the routes that check against it, by name.
        // A spec lists the routes that check against it, by name (which
        // the general trim below would read as a list of routes seen on
        // several, and drop the spec whole).
        ["openapi"] | ["openapi", _] => {
            let keep = |spec: &mut Value| {
                let mut listed = spec.get_mut("routes").map(Value::take);
                if let Some(Value::Array(a)) = &mut listed {
                    a.retain(|x| str_in(&x["name"], &routes));
                }
                drop_other_routes(spec, &routes);
                if let (Some(l), Some(m)) = (listed, spec.as_object_mut()) {
                    m.insert("routes".into(), l);
                }
            };
            match v.get_mut("specs").and_then(Value::as_array_mut) {
                Some(specs) => specs.iter_mut().for_each(keep),
                None => keep(v),
            }
        }
        _ => drop_other_routes(v, &routes),
    }
}

fn str_in(v: &Value, set: &HashSet<String>) -> bool {
    v.as_str().is_some_and(|s| set.contains(s))
}

fn retain(v: &mut Value, key: &str, keep: impl Fn(&Value) -> bool) {
    if let Some(a) = v.get_mut(key).and_then(Value::as_array_mut) {
        a.retain(keep);
    }
}

fn retain_top(v: &mut Value, keep: impl Fn(&Value) -> bool) {
    if let Some(a) = v.as_array_mut() {
        a.retain(keep);
    }
}

/// In every list, drops objects that name a route the user cannot see,
/// such as stats rows, recent requests, errors and usage.
fn drop_other_routes(v: &mut Value, routes: &HashSet<String>) {
    match v {
        Value::Array(a) => {
            a.retain(|x| match (x.get("route"), x.get("routes")) {
                (Some(Value::String(r)), _) => routes.contains(r),
                (Some(Value::Null), _) => false,
                // Something seen on several routes, such as an attack
                // incident: kept when one of them is visible.
                (_, Some(Value::Array(rs))) => rs
                    .iter()
                    .any(|r| r.as_str().is_some_and(|r| routes.contains(r))),
                _ => true,
            });
            for x in a.iter_mut() {
                if let Some(rs) = x.get_mut("routes").and_then(Value::as_array_mut) {
                    rs.retain(|r| r.as_str().is_some_and(|r| routes.contains(r)));
                }
                drop_other_routes(x, routes);
            }
        }
        Value::Object(m) => {
            for (_, x) in m.iter_mut() {
                drop_other_routes(x, routes);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(role: Option<AdminRole>, projects: &[(&str, AdminRole)]) -> Identity {
        Identity {
            who: "a@example.com".into(),
            name: String::new(),
            via: "sso",
            role,
            projects: projects.iter().map(|(p, r)| (p.to_string(), *r)).collect(),
        }
    }

    #[test]
    fn roles_grant_what_the_table_says() {
        use AdminRole::*;
        let table = [
            (Owner, [true, true, true, true, true, true]),
            (Admin, [true, true, true, true, true, false]),
            (Security, [true, true, false, true, false, false]),
            (Editor, [true, false, true, false, false, false]),
            (Auditor, [true, true, false, false, false, false]),
            (Viewer, [true, false, false, false, false, false]),
        ];
        for (role, want) in table {
            for (perm, w) in Perm::ALL.iter().zip(want) {
                assert_eq!(role_allows(role, *perm), w, "{role:?} {perm:?}");
            }
        }
    }

    #[test]
    fn project_roles_stay_in_their_project() {
        let id = user(
            None,
            &[("pay", AdminRole::Admin), ("web", AdminRole::Viewer)],
        );
        assert!(id.on("pay", Perm::Routes));
        assert!(!id.on("web", Perm::Routes));
        assert!(id.on("web", Perm::Read));
        assert!(
            !id.on("", Perm::Read),
            "routes in no project are gateway-wide"
        );
        assert!(!id.global(Perm::Read));
        assert!(id.anywhere(Perm::Access));
        let both = user(Some(AdminRole::Viewer), &[("pay", AdminRole::Editor)]);
        assert!(both.on("pay", Perm::Routes));
        assert!(both.on("", Perm::Read));
        assert!(!both.on("web", Perm::Routes));
    }

    #[test]
    fn attack_incidents_and_blocks_follow_projects() {
        let cfg = Config::from_toml(
            r#"
[server]
listen = "127.0.0.1:1"
[[project]]
name = "pay"
[[project]]
name = "web"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
[[route]]
name = "charge"
path_prefix = "/c"
upstream = "u"
project = "pay"
[[route]]
name = "home"
path_prefix = "/h"
upstream = "u"
project = "web"
"#,
        )
        .unwrap();
        let mut v = json!({
            "incident_count": 3,
            "incidents": [
                { "client_ip": "1.1.1.1", "routes": ["charge"] },
                { "client_ip": "2.2.2.2", "routes": ["home"] },
                { "client_ip": "3.3.3.3", "routes": ["home", "charge"] },
            ],
            "blocked": [{ "client_ip": "2.2.2.2" }],
        });
        let id = user(None, &[("pay", AdminRole::Viewer)]);
        filter(&id, &cfg, &["attacks"], &mut v);
        let ips: Vec<&str> = v["incidents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["client_ip"].as_str().unwrap())
            .collect();
        assert_eq!(ips, ["1.1.1.1", "3.3.3.3"]);
        assert_eq!(v["incidents"][1]["routes"], json!(["charge"]));
        assert_eq!(v["incident_count"], 2);
        assert_eq!(v["blocked"], json!([]));
    }

    #[test]
    fn project_admins_manage_only_their_projects() {
        let id = user(None, &[("pay", AdminRole::Admin)]);
        let mk = |role: Option<AdminRole>, ps: &[(&str, AdminRole)]| AdminUserConfig {
            email: "b@example.com".into(),
            name: String::new(),
            role,
            projects: ps.iter().map(|(p, r)| (p.to_string(), *r)).collect(),
            token_sha256: None,
        };
        let pay_viewer = mk(None, &[("pay", AdminRole::Viewer)]);
        assert!(may_change_user(&id, None, Some(&pay_viewer)).is_ok());
        let web_viewer = mk(None, &[("web", AdminRole::Viewer)]);
        assert!(may_change_user(&id, None, Some(&web_viewer)).is_err());
        let global = mk(Some(AdminRole::Viewer), &[]);
        assert!(may_change_user(&id, None, Some(&global)).is_err());
        let both = mk(
            None,
            &[("pay", AdminRole::Editor), ("web", AdminRole::Viewer)],
        );
        let both2 = mk(None, &[("web", AdminRole::Viewer)]);
        assert!(may_change_user(&id, Some(&both), Some(&both2)).is_ok());
        assert!(
            may_change_user(&id, Some(&both), None).is_err(),
            "web role too"
        );
        let mut me = pay_viewer.clone();
        me.email = "A@example.com".into();
        assert!(may_change_user(&id, None, Some(&me)).is_err());
    }

    #[test]
    fn spec_views_list_only_routes_the_user_may_see() {
        let cfg = Config::from_toml(
            r#"
[server]
listen = "127.0.0.1:1"
[[project]]
name = "pay"
[[project]]
name = "web"
[[upstream]]
name = "u"
targets = ["127.0.0.1:9"]
[[route]]
name = "charge"
path_prefix = "/c"
upstream = "u"
project = "pay"
[[route]]
name = "home"
path_prefix = "/h"
upstream = "u"
project = "web"
"#,
        )
        .unwrap();
        let id = user(None, &[("web", AdminRole::Viewer)]);
        let spec = json!({ "name": "s", "routes": [{ "name": "charge" }, { "name": "home" }] });
        let mut list = json!({ "specs": [spec.clone()] });
        filter(&id, &cfg, &["openapi"], &mut list);
        assert_eq!(list["specs"][0]["routes"], json!([{ "name": "home" }]));
        let mut one = spec;
        filter(&id, &cfg, &["openapi", "s"], &mut one);
        assert_eq!(one["routes"], json!([{ "name": "home" }]));
    }

    #[test]
    fn only_gateway_admins_choose_which_secret_an_upstream_sends() {
        let cfg = Config::from_toml(
            r#"
[server]
listen = "127.0.0.1:1"
[[project]]
name = "web"
[[upstream]]
name = "web-api"
targets = ["127.0.0.1:9"]
[[upstream]]
name = "web-consul"
targets = ["127.0.0.1:9"]
discovery = { kind = "consul", service = "api", address = "http://10.0.0.5:8500", token_env = "CONSUL_TOKEN" }
[[route]]
name = "home"
path_prefix = "/h"
upstream = "web-api"
project = "web"
[[route]]
name = "home2"
path_prefix = "/h2"
upstream = "web-consul"
project = "web"
"#,
        )
        .unwrap();
        let editor = user(None, &[("web", AdminRole::Editor)]);
        let put = |name: &str, body: &str| need(&cfg, "PUT", &["upstreams", name], body.as_bytes());
        // A Consul lookup that would send any of the gateway's variables,
        // to an address of the editor's choosing: new, or moved.
        for (name, body) in [
            (
                "evil",
                r#"{"name":"evil","targets":[],"discovery":{"kind":"consul","service":"x","address":"http://attacker:8500","token_env":"DWARPAL_ADMIN_TOKEN"}}"#,
            ),
            (
                "web-api",
                r#"{"name":"web-api","targets":["127.0.0.1:9"],"discovery":{"kind":"consul","service":"x","address":"http://attacker:8500","token_env":"CONSUL_TOKEN"}}"#,
            ),
            (
                "web-consul",
                r#"{"name":"web-consul","targets":["127.0.0.1:9"],"discovery":{"kind":"consul","service":"api","address":"http://attacker:8500","token_env":"CONSUL_TOKEN"}}"#,
            ),
            // A signing key read from any file or secret.
            (
                "web-api",
                r#"{"name":"web-api","targets":["127.0.0.1:9"],"sign_secret_file":"secret:FLEET_SECRET"}"#,
            ),
        ] {
            let n = put(name, body);
            assert_eq!(n, Need::Global(Perm::Gateway), "{body}");
            assert!(!allowed(&editor, &n));
        }
        // Editing the rest of an upstream that already has them, or one
        // without a token, stays theirs.
        for (name, body) in [
            (
                "web-consul",
                r#"{"name":"web-consul","targets":["127.0.0.1:10"],"discovery":{"kind":"consul","service":"api","address":"http://10.0.0.5:8500","token_env":"CONSUL_TOKEN"}}"#,
            ),
            (
                "web-api",
                r#"{"name":"web-api","targets":["127.0.0.1:9"],"discovery":{"kind":"dns_srv","service":"_http._tcp.api.example.com"}}"#,
            ),
            (
                "web-api",
                r#"{"name":"web-api","targets":["127.0.0.1:10"]}"#,
            ),
        ] {
            assert!(allowed(&editor, &put(name, body)), "{body}");
        }
    }

    #[test]
    fn upstreams_belong_to_every_project_that_sends_to_them() {
        let cfg = Config::from_toml(
            r#"
[server]
listen = "127.0.0.1:1"
[[project]]
name = "pay"
[[project]]
name = "web"
[[upstream]]
name = "pay-api"
targets = ["127.0.0.1:9"]
[[upstream]]
name = "pay-v2"
targets = ["127.0.0.1:9"]
[[upstream]]
name = "pay-shadow"
targets = ["127.0.0.1:9"]
[[upstream]]
name = "web-api"
targets = ["127.0.0.1:9"]
[[upstream]]
name = "openai"
targets = ["127.0.0.1:9"]
[[upstream]]
name = "fresh"
targets = ["127.0.0.1:9"]
[[route]]
name = "charge"
path_prefix = "/c"
upstream = "pay-api"
project = "pay"
canary = { upstream = "pay-v2", percent = 10 }
mirror = { upstream = "pay-shadow" }
[[route]]
name = "home"
path_prefix = "/h"
upstream = "web-api"
project = "web"
[[llm.route]]
route = "home"
tokens_per_minute = 1000
[[llm.route.provider]]
upstream = "openai"
key_env = "PATH"
"#,
        )
        .unwrap();
        let web_editor = user(None, &[("web", AdminRole::Editor)]);
        let allowed = |n: &Need| match n {
            Need::Global(p) => web_editor.global(*p),
            Need::Projects(p, ps) => ps.iter().all(|x| web_editor.on(x, *p)),
            Need::Anywhere(p) => web_editor.anywhere(*p),
        };
        // Another project's canary and mirror upstreams are that project's.
        for u in ["pay-v2", "pay-shadow", "pay-api"] {
            let n = need(&cfg, "PUT", &["upstreams", u], b"{}");
            assert!(!allowed(&n), "{u}: {n:?}");
        }
        // LLM provider upstreams carry the provider's key: Owner only.
        let n = need(&cfg, "PUT", &["upstreams", "openai"], b"{}");
        assert_eq!(n, Need::Global(Perm::Gateway));
        // Their own, and a new one, are fine.
        assert!(allowed(&need(
            &cfg,
            "PUT",
            &["upstreams", "web-api"],
            b"{}"
        )));
        assert!(allowed(&need(&cfg, "PUT", &["upstreams", "fresh"], b"{}")));
        // A route of theirs may not start sending to another project's
        // upstream, as its upstream, canary or mirror.
        for body in [
            r#"{"project":"web","upstream":"pay-api"}"#,
            r#"{"project":"web","upstream":"web-api","canary":{"upstream":"pay-v2"}}"#,
            r#"{"project":"web","upstream":"web-api","mirror":{"upstream":"pay-shadow"}}"#,
        ] {
            let n = need(&cfg, "PUT", &["routes", "home"], body.as_bytes());
            assert!(!allowed(&n), "{body}: {n:?}");
            let n = need(&cfg, "PUT", &["routes", "new"], body.as_bytes());
            assert!(!allowed(&n), "{body}: {n:?}");
        }
        let ok = r#"{"project":"web","upstream":"web-api","mirror":{"upstream":"fresh"}}"#;
        assert!(allowed(&need(
            &cfg,
            "PUT",
            &["routes", "home"],
            ok.as_bytes()
        )));
        // Reliability targets follow the route or project they cover.
        for (body, ok) in [
            (r#"{"route":"home"}"#, true),
            (r#"{"project":"web"}"#, true),
            (r#"{"route":"charge"}"#, false),
            (r#"{"project":"pay"}"#, false),
            ("{}", false),
        ] {
            let n = need(&cfg, "PUT", &["slos", "targets", "t"], body.as_bytes());
            assert_eq!(allowed(&n), ok, "{body}: {n:?}");
        }
        let mut with_target = cfg.clone();
        with_target.slo = Some(crate::config::SloConfig {
            state_file: String::new(),
            targets: vec![crate::config::SloTarget {
                name: "pay-slo".into(),
                route: String::new(),
                project: "pay".into(),
                objective: 99.9,
                latency_ms: None,
                window_days: 30,
                min_requests: 20,
                email: true,
            }],
        });
        // Moving another project's target into theirs is not theirs to do.
        let n = need(
            &with_target,
            "PUT",
            &["slos", "targets", "pay-slo"],
            br#"{"project":"web"}"#,
        );
        assert!(!allowed(&n), "{n:?}");
        let n = need(&with_target, "DELETE", &["slos", "targets", "pay-slo"], b"");
        assert!(!allowed(&n), "{n:?}");
        // An upstream shared before stays editable on the route using it.
        let mut shared = cfg.clone();
        shared.routes[1].upstream = "pay-api".into();
        let keep = r#"{"project":"web","upstream":"pay-api"}"#;
        assert!(allowed(&need(
            &shared,
            "PUT",
            &["routes", "home"],
            keep.as_bytes()
        )));
    }
}
