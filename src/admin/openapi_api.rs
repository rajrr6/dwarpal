// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! The admin API's OpenAPI calls: list specs, preview an import, save a
//! spec (with the routes made from it) and delete one.
//!
//! - `GET /api/openapi`: every spec, its routes and counts.
//! - `GET /api/openapi/<name>`: the same for one, with its operations.
//! - `POST /api/openapi/preview`: what saving would do, changing nothing.
//! - `PUT /api/openapi/<name>`: saves the spec inline in the config and,
//!   with `import`, adds its routes, replacing the ones an earlier import
//!   of it made (`<name>` and `<name>.*`).
//! - `DELETE /api/openapi/<name>`: refused while a route checks against it.

use super::*;
use crate::openapi::{ImportOptions, Layout, Mode, Spec, SpecConfig};

/// The body of a preview or save.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SpecBody {
    /// With preview only: the spec's name (a save takes it from the URL).
    #[serde(default)]
    name: Option<String>,
    /// The spec text, JSON or YAML. A save without it keeps the current
    /// spec and changes only the settings and routes.
    #[serde(default)]
    spec: Option<String>,
    #[serde(default)]
    base_path: Option<String>,
    #[serde(default)]
    max_body_bytes: Option<u64>,
    #[serde(default)]
    reject_unknown_query: Option<bool>,
    /// Routes to make from the spec.
    #[serde(default)]
    import: Option<ImportBody>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportBody {
    upstream: String,
    #[serde(default)]
    layout: Layout,
    #[serde(default)]
    project: String,
    /// `report`, `enforce`, or missing for routes only.
    #[serde(default)]
    validate: Option<Mode>,
    /// Check answers too: `report`, `enforce`, or missing for requests
    /// only.
    #[serde(default)]
    responses: Option<Mode>,
    #[serde(default)]
    auth: Option<crate::config::AuthMode>,
}

/// A spec entry and its compiled form, from a body and the entry it
/// replaces (if any).
fn entry_from(
    name: &str,
    b: &SpecBody,
    old: Option<&SpecConfig>,
) -> Result<(SpecConfig, Spec), AdminResponse> {
    let bad = |m: String| error_response(400, "invalid_spec", m);
    let mut e = old.cloned().unwrap_or(SpecConfig {
        name: name.to_string(),
        file: String::new(),
        inline: String::new(),
        base_path: None,
        max_body_bytes: 1024 * 1024,
        reject_unknown_query: false,
    });
    let doc = match (&b.spec, old) {
        (Some(text), _) => crate::openapi::parse_text(text).map_err(bad)?,
        (None, Some(o)) => {
            let text = if o.inline.is_empty() {
                std::fs::read_to_string(&o.file)
                    .map_err(|err| bad(format!("cannot read {}: {err}", o.file)))?
            } else {
                o.inline.clone()
            };
            crate::openapi::parse_text(&text).map_err(bad)?
        }
        (None, None) => return Err(bad("send the spec text in 'spec'".into())),
    };
    if b.spec.is_some() {
        // Kept in the config itself, so every gateway of a fleet has it.
        e.inline = doc.to_string();
        e.file.clear();
    }
    if let Some(p) = &b.base_path {
        e.base_path = (!p.trim().is_empty()).then(|| p.trim().to_string());
    }
    if let Some(m) = b.max_body_bytes {
        e.max_body_bytes = m;
    }
    if let Some(r) = b.reject_unknown_query {
        e.reject_unknown_query = r;
    }
    crate::openapi::check_config(std::slice::from_ref(&e), &[]).map_err(bad)?;
    let spec = Spec::compile(&e, doc).map_err(bad)?;
    Ok((e, spec))
}

fn routes_from(name: &str, spec: &Spec, b: &SpecBody) -> Result<Vec<RouteConfig>, AdminResponse> {
    let Some(i) = &b.import else {
        return Ok(Vec::new());
    };
    crate::openapi::import(
        spec,
        &ImportOptions {
            spec: name.to_string(),
            upstream: i.upstream.clone(),
            layout: i.layout,
            project: i.project.clone(),
            validate: i.validate,
            responses: i.responses,
            base_path: None,
            auth: i.auth,
        },
    )
    .map_err(|e| error_response(400, "invalid_spec", e))
}

impl AdminApp {
    pub(super) fn openapi_list(&self, rt: &Runtime) -> AdminResponse {
        let specs: Vec<Value> = rt
            .openapi_specs
            .iter()
            .map(|s| crate::openapi::view(s, &rt.cfg, false))
            .collect();
        json_response(200, json!({ "specs": specs }))
    }

    pub(super) fn openapi_get(&self, rt: &Runtime, name: &str) -> AdminResponse {
        match rt.openapi_specs.iter().find(|s| s.name == name) {
            Some(s) => json_response(200, crate::openapi::view(s, &rt.cfg, true)),
            None => error_response(404, "not_found", format!("no spec named '{name}'")),
        }
    }

    pub(super) fn openapi_preview(&self, rt: &Runtime, body: &[u8]) -> AdminResponse {
        let b: SpecBody = match parse(body) {
            Ok(b) => b,
            Err(e) => return e,
        };
        let name = b.name.clone().unwrap_or_default();
        if !valid_name(&name) {
            return error_response(
                400,
                "invalid_name",
                "give the spec a name: letters, digits, '.', '_' or '-'",
            );
        }
        let old = rt.cfg.openapi.iter().find(|s| s.name == name);
        let (entry, spec) = match entry_from(&name, &b, old) {
            Ok(x) => x,
            Err(e) => return e,
        };
        let routes = match routes_from(&name, &spec, &b) {
            Ok(r) => r,
            Err(e) => return e,
        };
        let replaces: Vec<&str> = if b.import.is_some() {
            rt.cfg
                .routes
                .iter()
                .filter(|r| crate::openapi::imported_by(&r.name, &name))
                .map(|r| r.name.as_str())
                .collect()
        } else {
            Vec::new()
        };
        json_response(
            200,
            json!({
                "name": name,
                "exists": old.is_some(),
                "title": spec.title,
                "api_version": spec.version,
                "openapi": spec.openapi,
                "base_path": spec.base_path,
                "max_body_bytes": entry.max_body_bytes,
                "operations": spec.operations(),
                "skipped_patterns": spec.skipped_patterns,
                "routes": routes,
                "replaces": replaces,
            }),
        )
    }

    pub(super) async fn openapi_put(
        &self,
        ip: &str,
        rt: &Runtime,
        name: &str,
        body: &[u8],
    ) -> AdminResponse {
        let b: SpecBody = match parse(body) {
            Ok(b) => b,
            Err(e) => return e,
        };
        if b.name.as_deref().is_some_and(|n| n != name) {
            return error_response(400, "name_mismatch", "name in the body must match the URL");
        }
        let old = rt.cfg.openapi.iter().find(|s| s.name == name);
        let (entry, spec) = match entry_from(name, &b, old) {
            Ok(x) => x,
            Err(e) => return e,
        };
        let routes = match routes_from(name, &spec, &b) {
            Ok(r) => r,
            Err(e) => return e,
        };
        let import = b.import.is_some();
        let name = name.to_string();
        self.change(ip, "put_openapi", &name.clone(), move |c| {
            match c.openapi.iter_mut().find(|s| s.name == entry.name) {
                Some(s) => *s = entry,
                None => c.openapi.push(entry),
            }
            if !import {
                return Ok(());
            }
            let keep: Vec<String> = routes.iter().map(|r| r.name.clone()).collect();
            let gone: Vec<String> = c
                .routes
                .iter()
                .filter(|r| crate::openapi::imported_by(&r.name, &name) && !keep.contains(&r.name))
                .map(|r| r.name.clone())
                .collect();
            c.routes.retain(|r| !gone.contains(&r.name));
            for k in &mut c.api_keys {
                if k.routes.iter().any(|r| gone.contains(r)) {
                    k.routes.retain(|r| !gone.contains(r));
                    if k.routes.is_empty() {
                        return Err(ApplyError::Invalid(format!(
                            "key '{}' may call only routes this import removes; \
                             change or delete the key first",
                            k.name
                        )));
                    }
                }
            }
            for r in routes {
                match c.routes.iter_mut().find(|o| o.name == r.name) {
                    Some(o) => *o = r,
                    None => c.routes.push(r),
                }
            }
            Ok(())
        })
        .await
    }

    pub(super) async fn openapi_delete(&self, ip: &str, name: &str) -> AdminResponse {
        let name = name.to_string();
        self.change(ip, "delete_openapi", &name.clone(), move |c| {
            let users: Vec<&str> = c
                .routes
                .iter()
                .filter(|r| r.openapi.as_ref().is_some_and(|o| o.spec == name))
                .map(|r| r.name.as_str())
                .collect();
            if !users.is_empty() {
                return Err(ApplyError::Invalid(format!(
                    "routes {} check requests against '{name}'; turn that off or delete them first",
                    users.join(", ")
                )));
            }
            let before = c.openapi.len();
            c.openapi.retain(|s| s.name != name);
            if c.openapi.len() == before {
                return Err(ApplyError::Invalid(format!("no spec named '{name}'")));
            }
            Ok(())
        })
        .await
    }
}
