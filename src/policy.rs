// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Policies: settings that apply to many routes at once.
//!
//! The global policy, `[policy]`, applies to every route. Each project can
//! have its own, `[project.policy]`, for the routes in it. Either can start
//! from a template, built in (`open`, `standard`, `strict`, `internal`) or
//! written as `[[policy_template]]`, and change a few fields.
//!
//! Each setting is taken from the most specific place that sets it: the
//! route itself, then its project's policy, then the template that policy
//! uses, then the global policy, then the global policy's template, then
//! the built-in default. Denied addresses add up instead, so a project can
//! deny more clients than the global policy but never fewer.

use crate::attacks::Attack;
use crate::config::{AttacksConfig, Config, ConfigError, RateLimitConfig, RouteConfig};
use serde::{Deserialize, Serialize};

/// One policy, as written in the config. Every field is optional: what is
/// not set comes from the next layer down.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyConfig {
    /// Start from this template: a built-in one or a `[[policy_template]]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    /// Rate limit for routes that set none of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limit: Option<RateLimitConfig>,
    /// Clients allowed on routes that list none of their own. An empty
    /// list allows any client, overriding a list set further down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_ips: Option<Vec<String>>,
    /// Clients refused, on top of what other layers and the route refuse.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny_ips: Vec<String>,
    #[serde(default, skip_serializing_if = "AttackPolicyConfig::is_empty")]
    pub attacks: AttackPolicyConfig,
    /// Global policy only: fields that keep the global value on every
    /// project and route, whatever they set, such as `allow_ips` on an
    /// internal gateway or `attacks.block`. Names as in [`FIELDS`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enforce: Vec<String>,
}

/// The fields a policy sets, by the names `enforce` and the dashboard use.
pub const FIELDS: [&str; 10] = [
    "rate_limit",
    "allow_ips",
    "attacks.enabled",
    "attacks.signatures",
    "attacks.brute_force",
    "attacks.scan",
    "attacks.flood",
    "attacks.window_secs",
    "attacks.block",
    "attacks.block_minutes",
];

/// Attack detection and blocking in a policy.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AttackPolicyConfig {
    /// Watch the traffic for attacks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Look inside each request for attack patterns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signatures: Option<bool>,
    /// Auth failures (401 or 403) from one client in a window that count
    /// as brute force. 0 turns it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brute_force: Option<u64>,
    /// 404s from one client in a window that count as scanning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan: Option<u64>,
    /// Requests from one client in a window that count as a flood.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flood: Option<u64>,
    /// The span, in seconds, the counts are taken over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_secs: Option<u64>,
    /// Which attacks get the client's address blocked: `off`, `high`
    /// (high severity), `medium` (medium and high), `all`, or a list of
    /// kinds such as `["sql_injection", "brute_force"]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<BlockRule>,
    /// How long a blocked address stays blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_minutes: Option<u64>,
    /// Addresses or CIDR blocks never reported or blocked, such as your own
    /// scanner. Global policy only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore_ips: Vec<String>,
}

impl AttackPolicyConfig {
    pub fn is_empty(&self) -> bool {
        *self == AttackPolicyConfig::default()
    }
}

/// Which attacks block the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockRule {
    Off,
    /// High severity only.
    High,
    /// Medium and high severity.
    Medium,
    All,
    Kinds(Vec<Attack>),
}

impl BlockRule {
    /// Whether an attack of this kind blocks the client.
    pub fn matches(&self, a: Attack) -> bool {
        match self {
            BlockRule::Off => false,
            BlockRule::High => a.severity() == "high",
            BlockRule::Medium => a.severity() != "low",
            BlockRule::All => true,
            BlockRule::Kinds(k) => k.contains(&a),
        }
    }
}

impl Serialize for BlockRule {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            BlockRule::Off => s.serialize_str("off"),
            BlockRule::High => s.serialize_str("high"),
            BlockRule::Medium => s.serialize_str("medium"),
            BlockRule::All => s.serialize_str("all"),
            BlockRule::Kinds(k) => k.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for BlockRule {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Word(String),
            Kinds(Vec<Attack>),
        }
        match Raw::deserialize(d)? {
            Raw::Word(w) => match w.as_str() {
                "off" => Ok(BlockRule::Off),
                "high" => Ok(BlockRule::High),
                "medium" => Ok(BlockRule::Medium),
                "all" => Ok(BlockRule::All),
                other => Err(serde::de::Error::custom(format!(
                    "block must be off, high, medium, all or a list of attack kinds, not '{other}'"
                ))),
            },
            Raw::Kinds(k) => Ok(BlockRule::Kinds(k)),
        }
    }
}

/// A named starting point for policies.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyTemplate {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub policy: PolicyConfig,
}

/// Private and loopback ranges, for the `internal` template.
const PRIVATE_RANGES: [&str; 6] = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "127.0.0.0/8",
    "::1/128",
    "fc00::/7",
];

/// The templates that ship with the gateway.
pub fn builtin_templates() -> Vec<PolicyTemplate> {
    let attacks = |block: BlockRule, minutes: u64| AttackPolicyConfig {
        enabled: Some(true),
        signatures: Some(true),
        block: Some(block),
        block_minutes: Some(minutes),
        ..AttackPolicyConfig::default()
    };
    vec![
        PolicyTemplate {
            name: "open".into(),
            description: "Watch only: report attacks, block nothing, no rate limit.".into(),
            policy: PolicyConfig {
                attacks: attacks(BlockRule::Off, 30),
                ..PolicyConfig::default()
            },
        },
        PolicyTemplate {
            name: "standard".into(),
            description: "Block clients that send high-severity attacks for 30 minutes; 100 requests a second per client.".into(),
            policy: PolicyConfig {
                rate_limit: Some(RateLimitConfig {
                    requests_per_second: 100.0,
                    burst: 200,
                }),
                attacks: attacks(BlockRule::High, 30),
                ..PolicyConfig::default()
            },
        },
        PolicyTemplate {
            name: "strict".into(),
            description: "Block medium and high attacks for 2 hours, lower thresholds for brute force, scans and floods; 20 requests a second per client.".into(),
            policy: PolicyConfig {
                rate_limit: Some(RateLimitConfig {
                    requests_per_second: 20.0,
                    burst: 40,
                }),
                attacks: AttackPolicyConfig {
                    brute_force: Some(10),
                    scan: Some(25),
                    flood: Some(1500),
                    ..attacks(BlockRule::Medium, 120)
                },
                ..PolicyConfig::default()
            },
        },
        PolicyTemplate {
            name: "internal".into(),
            description: "Private networks only: allow 10/8, 172.16/12, 192.168/16 and loopback; watch for attacks.".into(),
            policy: PolicyConfig {
                allow_ips: Some(PRIVATE_RANGES.iter().map(|s| s.to_string()).collect()),
                attacks: attacks(BlockRule::Off, 30),
                ..PolicyConfig::default()
            },
        },
    ]
}

/// Whether a template name is taken by a built-in one.
pub fn is_builtin(name: &str) -> bool {
    builtin_templates().iter().any(|t| t.name == name)
}

/// Where a setting came from, for the dashboard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "from", content = "name")]
pub enum Source {
    Default,
    GlobalTemplate(String),
    Global,
    ProjectTemplate(String),
    Project,
}

/// A policy with every layer applied.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Effective {
    pub rate_limit: Option<RateLimitConfig>,
    pub allow_ips: Vec<String>,
    pub deny_ips: Vec<String>,
    pub attacks: AttackPolicy,
    /// Where each field came from, by field name (`attacks.block` and so
    /// on). Denied addresses add up, so they have none.
    pub sources: std::collections::BTreeMap<&'static str, Source>,
}

/// Attack settings with every layer applied.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AttackPolicy {
    pub enabled: bool,
    pub signatures: bool,
    pub brute_force: u64,
    pub scan: u64,
    pub flood: u64,
    pub window_secs: u64,
    pub block: BlockRule,
    pub block_minutes: u64,
}

impl Default for Effective {
    fn default() -> Self {
        let d = AttacksConfig::default();
        Effective {
            rate_limit: None,
            allow_ips: Vec::new(),
            deny_ips: Vec::new(),
            attacks: AttackPolicy {
                enabled: false,
                signatures: d.signatures,
                brute_force: d.brute_force,
                scan: d.scan,
                flood: d.flood,
                window_secs: d.window_secs,
                block: BlockRule::Off,
                block_minutes: 30,
            },
            sources: Default::default(),
        }
    }
}

impl Effective {
    fn apply(&mut self, p: &PolicyConfig, src: Source) {
        macro_rules! set {
            ($key:literal, $from:expr, $to:expr) => {
                if let Some(v) = &$from {
                    $to = v.clone();
                    self.sources.insert($key, src.clone());
                }
            };
        }
        if let Some(rl) = p.rate_limit {
            self.rate_limit = Some(rl);
            self.sources.insert("rate_limit", src.clone());
        }
        set!("allow_ips", p.allow_ips, self.allow_ips);
        for d in &p.deny_ips {
            if !self.deny_ips.contains(d) {
                self.deny_ips.push(d.clone());
            }
        }
        let a = &p.attacks;
        set!("attacks.enabled", a.enabled, self.attacks.enabled);
        set!("attacks.signatures", a.signatures, self.attacks.signatures);
        set!(
            "attacks.brute_force",
            a.brute_force,
            self.attacks.brute_force
        );
        set!("attacks.scan", a.scan, self.attacks.scan);
        set!("attacks.flood", a.flood, self.attacks.flood);
        set!(
            "attacks.window_secs",
            a.window_secs,
            self.attacks.window_secs
        );
        set!("attacks.block", a.block, self.attacks.block);
        set!(
            "attacks.block_minutes",
            a.block_minutes,
            self.attacks.block_minutes
        );
    }

    /// Takes the global value of each enforced field.
    fn enforce(&mut self, global: &Effective, fields: &[String]) {
        for f in fields {
            let g = &global.attacks;
            match f.as_str() {
                "rate_limit" => self.rate_limit = global.rate_limit,
                "allow_ips" => self.allow_ips = global.allow_ips.clone(),
                "attacks.enabled" => self.attacks.enabled = g.enabled,
                "attacks.signatures" => self.attacks.signatures = g.signatures,
                "attacks.brute_force" => self.attacks.brute_force = g.brute_force,
                "attacks.scan" => self.attacks.scan = g.scan,
                "attacks.flood" => self.attacks.flood = g.flood,
                "attacks.window_secs" => self.attacks.window_secs = g.window_secs,
                "attacks.block" => self.attacks.block = g.block.clone(),
                "attacks.block_minutes" => self.attacks.block_minutes = g.block_minutes,
                _ => continue,
            }
            let key = FIELDS.iter().find(|k| **k == f).copied().unwrap_or("");
            match global.sources.get(key) {
                Some(src) => self.sources.insert(key, src.clone()),
                None => self.sources.remove(key),
            };
        }
    }

    /// The settings attack detection runs with, email pacing included.
    pub fn detector_config(&self, cfg: &Config) -> AttacksConfig {
        let pacing = cfg.alerts.as_ref().and_then(|a| a.attacks.as_ref());
        let d = AttacksConfig::default();
        AttacksConfig {
            signatures: self.attacks.signatures,
            brute_force: self.attacks.brute_force,
            scan: self.attacks.scan,
            flood: self.attacks.flood,
            window_secs: self.attacks.window_secs,
            email_every_secs: pacing.map_or(d.email_every_secs, |p| p.email_every_secs),
            repeat_minutes: pacing.map_or(d.repeat_minutes, |p| p.repeat_minutes),
            ignore_ips: global_policy(cfg).attacks.ignore_ips.clone(),
        }
    }
}

fn global_policy(cfg: &Config) -> PolicyConfig {
    cfg.policy.clone().unwrap_or_default()
}

/// Finds a template by name: the config's own first, then the built-ins.
pub fn template<'a>(
    cfg: &'a Config,
    builtins: &'a [PolicyTemplate],
    name: &str,
) -> Option<&'a PolicyTemplate> {
    cfg.policy_templates
        .iter()
        .find(|t| t.name == name)
        .or_else(|| builtins.iter().find(|t| t.name == name))
}

/// Every policy, resolved once per config load.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub global: Effective,
    /// By project index, in config order.
    pub projects: Vec<Effective>,
    /// Each route's project index; `None` for a route in no project.
    route_project: Vec<Option<usize>>,
    /// Each route's own settings layered on its policy.
    routes: Vec<Effective>,
}

impl Resolved {
    /// Resolves every policy of a validated config.
    pub fn new(cfg: &Config) -> Resolved {
        let builtins = builtin_templates();
        let mut global = Effective::default();
        let gp = global_policy(cfg);
        if let Some(t) = gp
            .template
            .as_deref()
            .and_then(|n| template(cfg, &builtins, n))
        {
            global.apply(&t.policy, Source::GlobalTemplate(t.name.clone()));
        }
        global.apply(&gp, Source::Global);
        let projects: Vec<Effective> = cfg
            .projects
            .iter()
            .map(|p| {
                let mut e = global.clone();
                if let Some(pp) = &p.policy {
                    if let Some(t) = pp
                        .template
                        .as_deref()
                        .and_then(|n| template(cfg, &builtins, n))
                    {
                        e.apply(&t.policy, Source::ProjectTemplate(t.name.clone()));
                    }
                    e.apply(pp, Source::Project);
                }
                e.enforce(&global, &gp.enforce);
                e
            })
            .collect();
        let route_project: Vec<Option<usize>> = cfg
            .routes
            .iter()
            .map(|r| cfg.projects.iter().position(|p| p.name == r.project))
            .collect();
        let routes = cfg
            .routes
            .iter()
            .zip(&route_project)
            .map(|(r, p)| {
                let base = p.map_or(&global, |i| &projects[i]);
                let mut e = on_route(base, r);
                e.enforce(&global, &gp.enforce);
                e
            })
            .collect();
        Resolved {
            global,
            projects,
            route_project,
            routes,
        }
    }

    /// A route's project index; `None` for a route in no project.
    pub fn project_of(&self, route: usize) -> Option<usize> {
        self.route_project.get(route).copied().flatten()
    }

    /// A project's policy; `None` gives the global one.
    pub fn for_project(&self, project: Option<usize>) -> &Effective {
        project
            .and_then(|i| self.projects.get(i))
            .unwrap_or(&self.global)
    }

    /// The settings a route runs with: its own, then its policy's.
    pub fn for_route(&self, route: usize) -> &Effective {
        self.routes.get(route).unwrap_or(&self.global)
    }

    /// Whether attack detection is on anywhere.
    pub fn attacks_anywhere(&self) -> bool {
        self.global.attacks.enabled || self.projects.iter().any(|p| p.attacks.enabled)
    }
}

/// A route's own settings over its policy.
fn on_route(base: &Effective, r: &RouteConfig) -> Effective {
    let mut e = base.clone();
    if r.rate_limit.is_some() {
        e.rate_limit = r.rate_limit;
        e.sources.remove("rate_limit");
    }
    if !r.allow_ips.is_empty() {
        e.allow_ips = r.allow_ips.clone();
        e.sources.remove("allow_ips");
    }
    for d in &r.deny_ips {
        if !e.deny_ips.contains(d) {
            e.deny_ips.push(d.clone());
        }
    }
    e
}

/// Most addresses a policy may list.
const MAX_POLICY_IPS: usize = 1_000;

/// Checks one policy. `global` says whether it is the global one.
pub fn validate(
    p: &PolicyConfig,
    cfg: &Config,
    what: &str,
    global: bool,
) -> Result<(), ConfigError> {
    let e = |m: String| Err(ConfigError(format!("{what}: {m}")));
    if let Some(t) = &p.template
        && cfg.policy_templates.iter().all(|x| &x.name != t)
        && !is_builtin(t)
    {
        return e(format!("no policy template named '{t}'"));
    }
    check_fields(p, what)?;
    if !global && !p.attacks.ignore_ips.is_empty() {
        return e("attacks.ignore_ips may only be set in the global [policy]".into());
    }
    if !global && !p.enforce.is_empty() {
        return e("enforce may only be set in the global [policy]".into());
    }
    if let Some(f) = p.enforce.iter().find(|f| !FIELDS.contains(&f.as_str())) {
        return e(format!(
            "enforce names '{f}', which is not one of {}",
            FIELDS.join(", ")
        ));
    }
    Ok(())
}

fn check_fields(p: &PolicyConfig, what: &str) -> Result<(), ConfigError> {
    let e = |m: String| Err(ConfigError(format!("{what}: {m}")));
    if let Some(rl) = &p.rate_limit
        && !(rl.requests_per_second > 0.0 && rl.requests_per_second.is_finite() && rl.burst >= 1)
    {
        return e("rate_limit needs requests_per_second above 0 and burst of at least 1".into());
    }
    let allow = p.allow_ips.as_deref().unwrap_or(&[]);
    if allow.len() + p.deny_ips.len() + p.attacks.ignore_ips.len() > MAX_POLICY_IPS {
        return e(format!("lists more than {MAX_POLICY_IPS} addresses"));
    }
    for b in allow.iter().chain(&p.deny_ips).chain(&p.attacks.ignore_ips) {
        if let Err(m) = crate::iplist::Block::parse(b) {
            return e(m);
        }
    }
    let a = &p.attacks;
    if let Some(w) = a.window_secs
        && !(10..=3600).contains(&w)
    {
        return e("attacks.window_secs must be 10 to 3600".into());
    }
    for (name, n) in [
        ("brute_force", a.brute_force),
        ("scan", a.scan),
        ("flood", a.flood),
    ] {
        if n.is_some_and(|n| n > 10_000_000) {
            return e(format!("attacks.{name} must be at most 10000000"));
        }
    }
    if let Some(m) = a.block_minutes
        && !(1..=7 * 24 * 60).contains(&m)
    {
        return e("attacks.block_minutes must be 1 to 10080 (a week)".into());
    }
    if let Some(BlockRule::Kinds(k)) = &a.block
        && k.is_empty()
    {
        return e("attacks.block lists no attack kinds; use \"off\"".into());
    }
    Ok(())
}

/// Checks every policy and template in a config.
pub fn validate_all(cfg: &Config) -> Result<(), ConfigError> {
    let mut names = std::collections::HashSet::new();
    if cfg.policy_templates.len() > 100 {
        return Err(ConfigError("at most 100 policy templates".into()));
    }
    for t in &cfg.policy_templates {
        if !crate::config::valid_name(&t.name) {
            return Err(ConfigError(format!(
                "policy template name '{}' may use only letters, digits, - _ .",
                t.name
            )));
        }
        if is_builtin(&t.name) {
            return Err(ConfigError(format!(
                "policy template '{}' has the name of a built-in template",
                t.name
            )));
        }
        if !names.insert(t.name.as_str()) {
            return Err(ConfigError(format!(
                "policy template '{}' is defined twice",
                t.name
            )));
        }
        if t.description.chars().count() > crate::config::MAX_PROJECT_DESCRIPTION {
            return Err(ConfigError(format!(
                "policy template '{}' description is too long",
                t.name
            )));
        }
        let what = format!("policy template '{}'", t.name);
        if t.policy.template.is_some() {
            return Err(ConfigError(format!(
                "{what}: a template cannot use another template"
            )));
        }
        if !t.policy.attacks.ignore_ips.is_empty() {
            return Err(ConfigError(format!(
                "{what}: attacks.ignore_ips may only be set in the global [policy]"
            )));
        }
        if !t.policy.enforce.is_empty() {
            return Err(ConfigError(format!(
                "{what}: enforce may only be set in the global [policy]"
            )));
        }
        check_fields(&t.policy, &what)?;
    }
    if let Some(p) = &cfg.policy {
        validate(p, cfg, "policy", true)?;
    }
    for pr in &cfg.projects {
        if let Some(p) = &pr.policy {
            validate(p, cfg, &format!("project '{}' policy", pr.name), false)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(extra: &str) -> Result<Config, ConfigError> {
        Config::from_toml(&format!(
            r#"
[server]
listen = "127.0.0.1:1"

[[upstream]]
name = "u"
targets = ["127.0.0.1:2"]

[[project]]
name = "billing"

[[project]]
name = "public"

[[route]]
name = "pay"
path_prefix = "/pay"
upstream = "u"
project = "billing"

[[route]]
name = "docs"
path_prefix = "/docs"
upstream = "u"
project = "public"
rate_limit = {{ requests_per_second = 5, burst = 5 }}

[[route]]
name = "loose"
path_prefix = "/loose"
upstream = "u"
deny_ips = ["192.0.2.9"]
{extra}
"#
        ))
    }

    #[test]
    fn nothing_set_means_the_old_behaviour() {
        let c = cfg("").unwrap();
        let r = Resolved::new(&c);
        assert!(!r.attacks_anywhere());
        for i in 0..3 {
            assert_eq!(r.for_route(i).allow_ips, Vec::<String>::new());
        }
        assert_eq!(r.for_route(0).rate_limit, None);
        assert_eq!(r.for_route(2).deny_ips, vec!["192.0.2.9".to_string()]);
    }

    #[test]
    fn the_most_specific_setting_wins_and_denies_add_up() {
        let c = cfg(r#"
[policy]
template = "standard"
deny_ips = ["198.51.100.0/24"]
[policy.attacks]
block_minutes = 45
"#)
        .unwrap();
        // Projects come before routes in the file, so set them up here.
        let mut c = c;
        c.projects[0].policy = Some(PolicyConfig {
            template: Some("strict".into()),
            deny_ips: vec!["203.0.113.1".into()],
            attacks: AttackPolicyConfig {
                block: Some(BlockRule::Kinds(vec![Attack::SqlInjection])),
                ..Default::default()
            },
            ..Default::default()
        });
        c.validate().unwrap();
        let r = Resolved::new(&c);
        // Global: standard template plus its own change.
        let g = &r.global;
        assert_eq!(g.rate_limit.unwrap().requests_per_second, 100.0);
        assert_eq!(g.attacks.block, BlockRule::High);
        assert_eq!(g.attacks.block_minutes, 45);
        assert_eq!(
            g.sources["attacks.block"],
            Source::GlobalTemplate("standard".into())
        );
        assert_eq!(g.sources["attacks.block_minutes"], Source::Global);
        // Billing: strict over global, then its own block list.
        let pay = r.for_route(0);
        assert_eq!(r.project_of(0), Some(0));
        assert_eq!(pay.rate_limit.unwrap().requests_per_second, 20.0);
        assert_eq!(pay.attacks.block_minutes, 120);
        assert!(pay.attacks.block.matches(Attack::SqlInjection));
        assert!(!pay.attacks.block.matches(Attack::Xss));
        assert_eq!(pay.deny_ips, vec!["198.51.100.0/24", "203.0.113.1"]);
        // Public has no policy: global, but the route's own limit wins.
        let docs = r.for_route(1);
        assert_eq!(docs.rate_limit.unwrap().requests_per_second, 5.0);
        assert_eq!(docs.attacks.block, BlockRule::High);
        // No project: global, plus the route's own deny list.
        assert_eq!(r.project_of(2), None);
        assert_eq!(
            r.for_route(2).deny_ips,
            vec!["198.51.100.0/24", "192.0.2.9"]
        );
        assert!(r.for_project(None).attacks.enabled);
    }

    #[test]
    fn own_templates_and_bad_policies() {
        let c = cfg(r#"
[policy]
template = "partner"

[[policy_template]]
name = "partner"
description = "For partner APIs"
[policy_template.policy]
allow_ips = ["203.0.113.0/24"]
[policy_template.policy.attacks]
enabled = true
block = ["brute_force", "flood"]
"#)
        .unwrap();
        let r = Resolved::new(&c);
        assert_eq!(r.for_route(0).allow_ips, vec!["203.0.113.0/24"]);
        assert!(r.global.attacks.block.matches(Attack::Flood));
        // Saved and read back the same.
        let again = Config::from_toml(&c.to_toml().unwrap()).unwrap();
        assert_eq!(again, c);

        for (bad, want) in [
            ("[policy]\ntemplate = \"nope\"", "no policy template"),
            ("[policy.attacks]\nblock = \"some\"", "block must be"),
            ("[policy.attacks]\nblock = [\"nope\"]", "invalid config"),
            ("[policy.attacks]\nblock_minutes = 0", "block_minutes"),
            ("[policy]\ndeny_ips = [\"x\"]", "policy"),
            ("[[policy_template]]\nname = \"strict\"", "built-in"),
            (
                "[[policy_template]]\nname = \"a\"\n[policy_template.policy]\ntemplate = \"open\"",
                "cannot use another",
            ),
        ] {
            let e = cfg(bad).unwrap_err();
            assert!(e.0.contains(want), "{bad}: {e}");
        }
    }

    #[test]
    fn ignore_ips_is_global_only() {
        let mut c = cfg("").unwrap();
        c.projects[0].policy = Some(PolicyConfig {
            attacks: AttackPolicyConfig {
                ignore_ips: vec!["10.0.0.1".into()],
                ..Default::default()
            },
            ..Default::default()
        });
        assert!(c.validate().unwrap_err().0.contains("global"));
    }

    #[test]
    fn block_rules_by_severity() {
        assert!(BlockRule::High.matches(Attack::SqlInjection));
        assert!(!BlockRule::High.matches(Attack::BruteForce));
        assert!(BlockRule::Medium.matches(Attack::BruteForce));
        assert!(!BlockRule::Medium.matches(Attack::Scanning));
        assert!(BlockRule::All.matches(Attack::Scanning));
        assert!(!BlockRule::Off.matches(Attack::Log4shell));
    }

    #[test]
    fn enforced_fields_keep_the_global_value() {
        let c = cfg(r#"
[policy]
template = "internal"
enforce = ["allow_ips", "attacks.block"]
[policy.attacks]
block = "high"
[[project]]
name = "pay"
[project.policy]
allow_ips = []
rate_limit = { requests_per_second = 5.0, burst = 5 }
[project.policy.attacks]
block = "off"
"#)
        .unwrap();
        let r = Resolved::new(&c);
        let p = r.for_project(Some(2));
        assert_eq!(p.allow_ips, r.global.allow_ips);
        assert!(!p.allow_ips.is_empty());
        assert_eq!(p.attacks.block, BlockRule::High);
        assert_eq!(p.sources.get("attacks.block"), Some(&Source::Global));
        // What is not enforced still comes from the project.
        assert_eq!(p.rate_limit.map(|l| l.burst), Some(5));
        let e = cfg("[policy]\nenforce = [\"nope\"]").unwrap_err();
        assert!(e.0.contains("not one of"), "{e}");
        let e = cfg("[[project]]\nname = \"pay\"\n[project.policy]\nenforce = [\"allow_ips\"]")
            .unwrap_err();
        assert!(e.0.contains("global"), "{e}");
    }
}
