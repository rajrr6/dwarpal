// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! WebAssembly plugins.
//!
//! The engines call [`Plugins::on_request`] after routing and auth, before
//! forwarding, and [`Plugins::on_response`] after the upstream's head. Both
//! take and return plain Rust types; nothing about WebAssembly leaks out.
//!
//! # What a plugin is (ABI v1)
//!
//! A `.wasm` module that imports nothing and exports:
//!
//! - `memory`: its linear memory.
//! - `dwarpal_alloc(len: i32) -> i32`: room for `len` bytes of input.
//! - `dwarpal_on_request(ptr: i32, len: i32) -> i64` and/or
//!   `dwarpal_on_response(ptr: i32, len: i32) -> i64`.
//!
//! The host writes the view as JSON at the address `dwarpal_alloc` gave and
//! calls the hook. The hook returns `0` for "no change", or
//! `(ptr << 32) | len` of a JSON action in its memory:
//!
//! ```json
//! {"set_headers": [["x-geo", "in"]], "remove_headers": ["cookie"],
//!  "path": "/v2/orders",
//!  "respond": {"status": 403, "headers": [["content-type", "text/plain"]], "body": "no"}}
//! ```
//!
//! Every field is optional; on a response only `set_headers` and
//! `remove_headers` apply. The request view is
//! `{"method", "path", "query", "headers": [[name, value]], "route",
//! "consumer", "client_ip"}` and the response view
//! `{"route", "consumer", "status", "headers"}`.
//!
//! # Limits
//!
//! Each call runs in a fresh instance, so nothing carries over between
//! requests, with a fuel budget (about one unit per instruction) and a
//! memory cap from the plugin's config. A plugin has no imports, so it
//! cannot reach files, the network or the clock. A call that traps, runs
//! out, or returns an action that is not valid fails closed (500) unless the
//! plugin's config says `fail_open`.
//!
//! # Where calls run
//!
//! A call first runs on the thread serving the connection, with at most
//! [`INLINE_FUEL`] of fuel for all the route's plugins together, which
//! takes well under a millisecond. Most
//! plugins (header checks and changes) end within that, and handing them
//! to another thread cost ten times the plugin's own work: about 40 us a
//! call against 3 us for the example plugin, so plugins ran at 37% of bare
//! speed (bench/load/extra.py). A call that needs more is run again, from
//! the start and with all its fuel, on the blocking thread pool. That gives
//! the same answer, since a plugin has no imports and a fresh instance: it
//! sees nothing but its input. Counts and logs are kept only for the run
//! that gave the answer.
//!
//! A call on the pool that outlives its time limit is not stopped: it runs
//! on until its fuel is spent. So the gateway runs at most [`max_running`] calls at once,
//! counting those. A call past that waits for one to end, within its time
//! limit, and fails as a timed-out one does if none ends in time. (It used
//! to fail at once: with 64 clients and 16 slots, 2% of requests got 500
//! under load; bench/load/extra.py.)

use crate::config::PluginConfig;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;
use wasmi::{Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

/// Largest body a plugin may answer with.
pub const MAX_ANSWER_BODY: usize = 64 * 1024;

/// Largest action a plugin may return.
const MAX_ACTION: usize = 256 * 1024;

/// What a plugin sees of a request.
pub struct RequestView<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub headers: &'a [(&'a str, &'a str)],
    pub route: &'a str,
    pub consumer: Option<&'a str>,
    pub client_ip: &'a str,
}

/// What a plugin sees of a response.
pub struct ResponseView<'a> {
    pub route: &'a str,
    pub consumer: Option<&'a str>,
    pub status: u16,
    pub headers: &'a [(&'a str, &'a str)],
}

/// A request as plugins see it, owned, so it can go to another thread.
#[derive(Debug, Clone, Default)]
pub struct OwnedRequest {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub headers: Vec<(String, String)>,
    pub route: String,
    pub consumer: Option<String>,
    pub client_ip: String,
}

impl OwnedRequest {
    fn run(&self, plugins: &Plugins, slice: Option<u64>) -> Option<RequestAction> {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        plugins.request_chain(
            &RequestView {
                method: &self.method,
                path: &self.path,
                query: self.query.as_deref(),
                headers: &headers,
                route: &self.route,
                consumer: self.consumer.as_deref(),
                client_ip: &self.client_ip,
            },
            slice,
        )
    }
}

/// A response as plugins see it, owned.
#[derive(Debug, Clone, Default)]
pub struct OwnedResponse {
    pub route: String,
    pub consumer: Option<String>,
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

impl OwnedResponse {
    fn run(&self, plugins: &Plugins, slice: Option<u64>) -> Option<ResponseAction> {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(n, v)| (n.as_str(), v.as_str()))
            .collect();
        plugins.response_chain(
            &ResponseView {
                route: &self.route,
                consumer: self.consumer.as_deref(),
                status: self.status,
                headers: &headers,
            },
            slice,
        )
    }
}

/// What to do with a request, after every plugin on its route ran.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RequestAction {
    /// Headers to set on the upstream request, replacing any of that name.
    pub set_headers: Vec<(String, String)>,
    /// Headers to remove from the upstream request.
    pub remove_headers: Vec<String>,
    /// A new path (without the query), already checked to be canonical.
    pub path: Option<String>,
    /// Answer the client with this instead of forwarding. Also used for the
    /// 500 when a plugin fails closed.
    pub respond: Option<Answer>,
}

/// A plugin's own answer to a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What to do with a response's head.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ResponseAction {
    pub set_headers: Vec<(String, String)>,
    pub remove_headers: Vec<String>,
    /// A plugin failed closed: answer 500 instead of the upstream's
    /// response.
    pub fail: bool,
}

struct Plugin {
    name: String,
    routes: Vec<String>,
    fail_open: bool,
    timeout: Duration,
    fuel: u64,
    max_memory: usize,
    module: Module,
    has_request: bool,
    has_response: bool,
    calls: AtomicU64,
    failures: AtomicU64,
}

/// What the dashboard shows of one plugin, counted since the config loaded.
#[derive(Debug, Clone, serde::Serialize)]
pub struct PluginInfo {
    pub name: String,
    /// Routes it runs on; empty means every route.
    pub routes: Vec<String>,
    pub on_request: bool,
    pub on_response: bool,
    pub fail_open: bool,
    pub fuel: u64,
    pub timeout_ms: u64,
    pub calls: u64,
    pub failures: u64,
}

/// The plugins of one config, compiled.
pub struct Plugins {
    engine: Engine,
    plugins: Vec<Plugin>,
    /// Calls that ran past their time, which no one plugin is blamed for.
    timeouts: AtomicU64,
}

impl std::fmt::Debug for Plugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.plugins.iter().map(|p| &p.name))
            .finish()
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct WireAction {
    #[serde(default)]
    set_headers: Vec<(String, String)>,
    #[serde(default)]
    remove_headers: Vec<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    respond: Option<WireAnswer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireAnswer {
    status: u16,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    body: String,
}

/// Headers about framing and the connection, which only the gateway sets.
fn reserved(name: &str) -> bool {
    matches!(
        name,
        "content-length"
            | "transfer-encoding"
            | "connection"
            | "keep-alive"
            | "te"
            | "trailer"
            | "upgrade"
            | "host"
            | "proxy-connection"
    )
}

fn check_header(name: &str, value: Option<&str>) -> Result<String, String> {
    let lower = name.to_ascii_lowercase();
    if http::HeaderName::from_bytes(lower.as_bytes()).is_err() {
        return Err(format!("'{name}' is not a header name"));
    }
    if reserved(&lower) {
        return Err(format!("'{name}' is set by the gateway only"));
    }
    if let Some(v) = value
        && http::HeaderValue::from_str(v).is_err()
    {
        return Err(format!(
            "the value for '{name}' is not a valid header value"
        ));
    }
    Ok(lower)
}

fn check_headers(h: Vec<(String, String)>) -> Result<Vec<(String, String)>, String> {
    h.into_iter()
        .map(|(n, v)| Ok((check_header(&n, Some(&v))?, v)))
        .collect()
}

fn check_removals(h: Vec<String>) -> Result<Vec<String>, String> {
    h.into_iter().map(|n| check_header(&n, None)).collect()
}

/// Fuel the plugins on one request or response may use between them on
/// the thread serving connections, before the call moves to the blocking
/// pool (see the module docs). A tight loop spends it in 0.13 ms here, and
/// growing memory by 6 MiB (about as much fuel) takes 0.26 ms.
pub const INLINE_FUEL: u64 = 100_000;

/// Why one plugin call gave no action.
enum CallError {
    /// It used up the inline fuel, with more of its own left: run it again
    /// on the pool.
    OutOfSlice,
    /// It failed: trapped, ran out of its own fuel or memory, or broke the
    /// ABI.
    Failed(String),
}

impl From<String> for CallError {
    fn from(e: String) -> Self {
        CallError::Failed(e)
    }
}

impl From<&str> for CallError {
    fn from(e: &str) -> Self {
        CallError::Failed(e.to_string())
    }
}

/// What one chain of calls leaves to count and log once its answer stands.
#[derive(Default)]
struct Tally<'a> {
    calls: Vec<&'a Plugin>,
    failures: Vec<(&'a Plugin, String)>,
}

impl Tally<'_> {
    fn commit(self, on: &str) {
        for p in self.calls {
            p.calls.fetch_add(1, Ordering::Relaxed);
        }
        for (p, e) in self.failures {
            p.failures.fetch_add(1, Ordering::Relaxed);
            eprintln!("dwarpal: plugin '{}' failed on a {on}: {e}", p.name);
        }
    }
}

/// Plugin calls running now, the ones past their time limit included.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Most plugin calls that may run at once: four for each CPU, and at
/// least 16.
pub fn max_running() -> usize {
    static MAX: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *MAX.get_or_init(|| {
        std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .saturating_mul(4)
            .max(16)
    })
}

/// One running call, counted until the plugin code ends.
struct Slot(&'static AtomicUsize);

impl Slot {
    fn take() -> Option<Slot> {
        Slot::take_in(&RUNNING, max_running())
    }

    fn take_in(count: &'static AtomicUsize, max: usize) -> Option<Slot> {
        let mut n = count.load(Ordering::Acquire);
        loop {
            if n >= max {
                return None;
            }
            match count.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(Slot(count)),
                Err(seen) => n = seen,
            }
        }
    }
}

/// Wakes a call waiting for a slot when one ends.
static SLOT_FREED: tokio::sync::Notify = tokio::sync::Notify::const_new();

impl Slot {
    /// A slot, waiting until `deadline` for one to come free.
    async fn wait(deadline: tokio::time::Instant) -> Option<Slot> {
        loop {
            let freed = SLOT_FREED.notified();
            tokio::pin!(freed);
            freed.as_mut().enable();
            if let Some(slot) = Slot::take() {
                return Some(slot);
            }
            tokio::time::timeout_at(deadline, freed).await.ok()?;
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
        SLOT_FREED.notify_one();
    }
}

fn failure() -> Answer {
    Answer {
        status: 500,
        headers: vec![("content-type".into(), "application/json".into())],
        body: json!({"error": "plugin_failed", "message": "a gateway plugin failed"})
            .to_string()
            .into_bytes(),
    }
}

struct CallState {
    limits: StoreLimits,
}

impl Plugins {
    /// No plugins.
    pub fn none() -> Plugins {
        Plugins {
            engine: Engine::default(),
            plugins: Vec::new(),
            timeouts: AtomicU64::new(0),
        }
    }

    /// Reads and compiles each plugin's file.
    pub fn load(cfgs: &[PluginConfig]) -> Result<Plugins, String> {
        Plugins::load_with(cfgs, &|path| {
            std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))
        })
    }

    fn load_with(
        cfgs: &[PluginConfig],
        read: &dyn Fn(&str) -> Result<Vec<u8>, String>,
    ) -> Result<Plugins, String> {
        let mut config = wasmi::Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let mut plugins = Vec::new();
        for c in cfgs {
            let bytes = read(&c.file).map_err(|e| format!("plugin '{}': {e}", c.name))?;
            let module = Module::new(&engine, &bytes)
                .map_err(|e| format!("plugin '{}': not a valid WebAssembly module: {e}", c.name))?;
            if let Some(i) = module.imports().next() {
                return Err(format!(
                    "plugin '{}' imports {}::{}; plugins may not import anything",
                    c.name,
                    i.module(),
                    i.name()
                ));
            }
            let exports: Vec<String> = module.exports().map(|e| e.name().to_string()).collect();
            let has = |n: &str| exports.iter().any(|e| e == n);
            for needed in ["memory", "dwarpal_alloc"] {
                if !has(needed) {
                    return Err(format!("plugin '{}' does not export {needed}", c.name));
                }
            }
            let (has_request, has_response) =
                (has("dwarpal_on_request"), has("dwarpal_on_response"));
            if !has_request && !has_response {
                return Err(format!(
                    "plugin '{}' exports neither dwarpal_on_request nor dwarpal_on_response",
                    c.name
                ));
            }
            plugins.push(Plugin {
                name: c.name.clone(),
                routes: c.routes.clone(),
                fail_open: c.fail_open,
                timeout: Duration::from_millis(c.timeout_ms),
                fuel: c.fuel,
                max_memory: c.max_memory_mb as usize * 1024 * 1024,
                module,
                has_request,
                has_response,
                calls: AtomicU64::new(0),
                failures: AtomicU64::new(0),
            });
        }
        Ok(Plugins {
            engine,
            plugins,
            timeouts: AtomicU64::new(0),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// True when some plugin runs on `route`, so the engine needs to call.
    pub fn applies_to(&self, route: &str) -> bool {
        self.plugins.iter().any(|p| p.runs_on(route))
    }

    /// Runs one hook of one plugin on `input`; returns its action text.
    ///
    /// With `slice`, the fuel left for the chain this call is in on the
    /// thread serving connections: the call gets at most that, what it
    /// uses is taken off, and one that runs out of it (with more of its own)
    /// is `OutOfSlice`.
    fn call(
        &self,
        p: &Plugin,
        hook: &str,
        input: &[u8],
        slice: Option<&mut u64>,
    ) -> Result<Option<Vec<u8>>, CallError> {
        let fuel = slice.as_deref().map_or(p.fuel, |&s| s.min(p.fuel));
        let capped = fuel < p.fuel;
        let trap = |what: String, e: wasmi::Error| {
            if capped && e.as_trap_code() == Some(wasmi::TrapCode::OutOfFuel) {
                CallError::OutOfSlice
            } else {
                CallError::Failed(format!("{what}: {e}"))
            }
        };
        let limits = StoreLimitsBuilder::new()
            .memory_size(p.max_memory)
            .memories(1)
            .instances(1)
            .tables(1)
            .table_elements(10_000)
            .build();
        let mut store = Store::new(&self.engine, CallState { limits });
        store.limiter(|s| &mut s.limits);
        store.set_fuel(fuel).map_err(|e| e.to_string())?;
        let out = self.run_hook(&mut store, p, hook, input, &trap);
        if let Some(left) = slice {
            *left -= fuel - store.get_fuel().unwrap_or(0);
        }
        out
    }

    fn run_hook(
        &self,
        mut store: &mut Store<CallState>,
        p: &Plugin,
        hook: &str,
        input: &[u8],
        trap: &dyn Fn(String, wasmi::Error) -> CallError,
    ) -> Result<Option<Vec<u8>>, CallError> {
        let linker = Linker::<CallState>::new(&self.engine);
        let instance = linker
            .instantiate_and_start(&mut store, &p.module)
            .map_err(|e| trap("cannot start".into(), e))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or("no memory export")?;
        let alloc: TypedFunc<i32, i32> = instance
            .get_typed_func(&store, "dwarpal_alloc")
            .map_err(|e| format!("dwarpal_alloc: {e}"))?;
        let hook_fn: TypedFunc<(i32, i32), i64> = instance
            .get_typed_func(&store, hook)
            .map_err(|e| format!("{hook}: {e}"))?;

        let len = i32::try_from(input.len()).map_err(|_| "input too large")?;
        let ptr = alloc
            .call(&mut store, len)
            .map_err(|e| trap("dwarpal_alloc".into(), e))?;
        memory
            .write(&mut store, ptr as u32 as usize, input)
            .map_err(|_| "dwarpal_alloc gave an address outside memory")?;
        let packed = hook_fn
            .call(&mut store, (ptr, len))
            .map_err(|e| trap(hook.into(), e))? as u64;
        if packed == 0 {
            return Ok(None);
        }
        let (out_ptr, out_len) = ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize);
        if out_len > MAX_ACTION {
            return Err(CallError::Failed(format!(
                "action is {out_len} bytes; the most is {MAX_ACTION}"
            )));
        }
        let mut out = vec![0; out_len];
        memory
            .read(&store, out_ptr, &mut out)
            .map_err(|_| "action is outside memory")?;
        Ok(Some(out))
    }

    /// Each plugin with its counts, and the calls that ran past their time.
    pub fn summary(&self) -> (Vec<PluginInfo>, u64) {
        let list = self
            .plugins
            .iter()
            .map(|p| PluginInfo {
                name: p.name.clone(),
                routes: p.routes.clone(),
                on_request: p.has_request,
                on_response: p.has_response,
                fail_open: p.fail_open,
                fuel: p.fuel,
                timeout_ms: p.timeout.as_millis() as u64,
                calls: p.calls.load(Ordering::Relaxed),
                failures: p.failures.load(Ordering::Relaxed),
            })
            .collect();
        (list, self.timeouts.load(Ordering::Relaxed))
    }

    /// The plugins with this hook on this route: the longest a call may
    /// take (their timeouts added), and whether all of them fail open.
    fn budget(&self, route: &str, request: bool) -> (Duration, bool) {
        let on = self.plugins.iter().filter(|p| {
            (if request {
                p.has_request
            } else {
                p.has_response
            }) && p.runs_on(route)
        });
        on.fold((Duration::ZERO, true), |(t, open), p| {
            (t + p.timeout, open && p.fail_open)
        })
    }

    /// As `on_request`, on the calling thread while that takes no more than
    /// [`INLINE_FUEL`], else on a thread of the blocking pool, so the thread
    /// serving connections never runs long plugin code. A call that takes longer
    /// than the route's plugins allow counts as failed: it fails closed
    /// unless every plugin on the route fails open.
    pub async fn on_request_away(self: Arc<Self>, req: OwnedRequest) -> RequestAction {
        let (within, open) = self.budget(&req.route, true);
        if within.is_zero() {
            // No plugin on this route has this hook.
            return RequestAction::default();
        }
        if let Some(action) = req.run(&self, Some(INLINE_FUEL)) {
            return action;
        }
        let route = req.route.clone();
        let me = Arc::clone(&self);
        let deadline = tokio::time::Instant::now() + within;
        let outcome = match Slot::wait(deadline).await {
            Some(slot) => {
                let job = tokio::task::spawn_blocking(move || {
                    let _slot = slot;
                    req.run(&me, None).expect("no fuel slice on the pool")
                });
                match tokio::time::timeout_at(deadline, job).await {
                    Ok(Ok(action)) => Ok(action),
                    Ok(Err(_)) => Err("stopped"),
                    Err(_) => Err("took too long"),
                }
            }
            None => Err("could not start in time, as too many plugin calls were running,"),
        };
        match outcome {
            Ok(action) => action,
            Err(why) => {
                eprintln!("dwarpal: plugins on route '{route}' {why} on a request");
                self.timeouts.fetch_add(1, Ordering::Relaxed);
                if open {
                    RequestAction::default()
                } else {
                    RequestAction {
                        respond: Some(failure()),
                        ..RequestAction::default()
                    }
                }
            }
        }
    }

    /// As `on_response`, inline or on the blocking pool as
    /// `on_request_away` does.
    pub async fn on_response_away(self: Arc<Self>, resp: OwnedResponse) -> ResponseAction {
        let (within, open) = self.budget(&resp.route, false);
        if within.is_zero() {
            // No plugin on this route has this hook.
            return ResponseAction::default();
        }
        if let Some(action) = resp.run(&self, Some(INLINE_FUEL)) {
            return action;
        }
        let route = resp.route.clone();
        let me = Arc::clone(&self);
        let deadline = tokio::time::Instant::now() + within;
        let outcome = match Slot::wait(deadline).await {
            Some(slot) => {
                let job = tokio::task::spawn_blocking(move || {
                    let _slot = slot;
                    resp.run(&me, None).expect("no fuel slice on the pool")
                });
                match tokio::time::timeout_at(deadline, job).await {
                    Ok(Ok(action)) => Ok(action),
                    Ok(Err(_)) => Err("stopped"),
                    Err(_) => Err("took too long"),
                }
            }
            None => Err("could not start in time, as too many plugin calls were running,"),
        };
        match outcome {
            Ok(action) => action,
            Err(why) => {
                eprintln!("dwarpal: plugins on route '{route}' {why} on a response");
                self.timeouts.fetch_add(1, Ordering::Relaxed);
                ResponseAction {
                    fail: !open,
                    ..ResponseAction::default()
                }
            }
        }
    }

    /// Runs every plugin on the request's route, in config order. Each sees
    /// the request as the ones before it left it; one that answers stops
    /// the rest.
    pub fn on_request(&self, view: &RequestView<'_>) -> RequestAction {
        self.request_chain(view, None)
            .expect("no fuel slice, so never out of it")
    }

    /// As `on_request`; with `slice`, `None` when a call used up that much
    /// fuel and the chain must run again without it. Nothing is counted
    /// then.
    fn request_chain(
        &self,
        view: &RequestView<'_>,
        mut slice: Option<u64>,
    ) -> Option<RequestAction> {
        let mut action = RequestAction::default();
        if !self.applies_to(view.route) {
            return Some(action);
        }
        let mut tally = Tally::default();
        let mut headers: Vec<(String, String)> = view
            .headers
            .iter()
            .map(|(n, v)| (n.to_ascii_lowercase(), v.to_string()))
            .collect();
        let mut path = view.path.to_string();
        for p in self
            .plugins
            .iter()
            .filter(|p| p.has_request && p.runs_on(view.route))
        {
            let input = json!({
                "method": view.method,
                "path": path,
                "query": view.query,
                "headers": headers,
                "route": view.route,
                "consumer": view.consumer,
                "client_ip": view.client_ip,
            })
            .to_string();
            let result = self
                .call(p, "dwarpal_on_request", input.as_bytes(), slice.as_mut())
                .and_then(|out| Ok(parse_request_action(out.as_deref())?));
            tally.calls.push(p);
            let step = match result {
                Ok(step) => step,
                Err(CallError::OutOfSlice) => return None,
                Err(CallError::Failed(e)) => {
                    tally.failures.push((p, e));
                    if p.fail_open {
                        continue;
                    }
                    tally.commit("request");
                    return Some(RequestAction {
                        respond: Some(failure()),
                        ..RequestAction::default()
                    });
                }
            };
            for name in &step.remove_headers {
                headers.retain(|(n, _)| n != name);
                action.set_headers.retain(|(n, _)| n != name);
                action.remove_headers.push(name.clone());
            }
            for (name, value) in step.set_headers {
                headers.retain(|(n, _)| *n != name);
                headers.push((name.clone(), value.clone()));
                action.set_headers.retain(|(n, _)| *n != name);
                action.set_headers.push((name, value));
            }
            if let Some(new) = step.path {
                path = new.clone();
                action.path = Some(new);
            }
            if step.respond.is_some() {
                action.respond = step.respond;
                tally.commit("request");
                return Some(action);
            }
        }
        tally.commit("request");
        Some(action)
    }

    /// Runs every plugin on the response's route, in reverse config order,
    /// so the first plugin is outermost on both sides.
    pub fn on_response(&self, view: &ResponseView<'_>) -> ResponseAction {
        self.response_chain(view, None)
            .expect("no fuel slice, so never out of it")
    }

    /// As `on_response`, with a fuel slice as `request_chain` has.
    fn response_chain(
        &self,
        view: &ResponseView<'_>,
        mut slice: Option<u64>,
    ) -> Option<ResponseAction> {
        let mut action = ResponseAction::default();
        if !self.applies_to(view.route) {
            return Some(action);
        }
        let mut tally = Tally::default();
        let mut headers: Vec<(String, String)> = view
            .headers
            .iter()
            .map(|(n, v)| (n.to_ascii_lowercase(), v.to_string()))
            .collect();
        for p in self
            .plugins
            .iter()
            .rev()
            .filter(|p| p.has_response && p.runs_on(view.route))
        {
            let input = json!({
                "route": view.route,
                "consumer": view.consumer,
                "status": view.status,
                "headers": headers,
            })
            .to_string();
            let result = self
                .call(p, "dwarpal_on_response", input.as_bytes(), slice.as_mut())
                .and_then(|out| Ok(parse_response_action(out.as_deref())?));
            tally.calls.push(p);
            let (set, remove) = match result {
                Ok(step) => step,
                Err(CallError::OutOfSlice) => return None,
                Err(CallError::Failed(e)) => {
                    tally.failures.push((p, e));
                    if p.fail_open {
                        continue;
                    }
                    tally.commit("response");
                    return Some(ResponseAction {
                        fail: true,
                        ..ResponseAction::default()
                    });
                }
            };
            for name in remove {
                headers.retain(|(n, _)| *n != name);
                action.set_headers.retain(|(n, _)| *n != name);
                action.remove_headers.push(name);
            }
            for (name, value) in set {
                headers.retain(|(n, _)| *n != name);
                headers.push((name.clone(), value.clone()));
                action.set_headers.retain(|(n, _)| *n != name);
                action.set_headers.push((name, value));
            }
        }
        tally.commit("response");
        Some(action)
    }
}

impl Plugin {
    fn runs_on(&self, route: &str) -> bool {
        self.routes.is_empty() || self.routes.iter().any(|r| r == route)
    }
}

fn parse_wire(out: Option<&[u8]>) -> Result<WireAction, String> {
    match out {
        None => Ok(WireAction::default()),
        Some(bytes) => {
            serde_json::from_slice(bytes).map_err(|e| format!("action is not valid JSON: {e}"))
        }
    }
}

fn parse_request_action(out: Option<&[u8]>) -> Result<RequestAction, String> {
    let w = parse_wire(out)?;
    let path = match w.path {
        None => None,
        Some(p) => {
            if let Some(problem) = crate::router::path_problem(&p) {
                return Err(format!("path '{p}' is not allowed: {problem}"));
            }
            Some(p)
        }
    };
    let respond = match w.respond {
        None => None,
        Some(a) => {
            if !(200..=599).contains(&a.status) {
                return Err(format!("status {} is not between 200 and 599", a.status));
            }
            if a.body.len() > MAX_ANSWER_BODY {
                return Err(format!(
                    "answer body is {} bytes; the most is {MAX_ANSWER_BODY}",
                    a.body.len()
                ));
            }
            Some(Answer {
                status: a.status,
                headers: check_headers(a.headers)?,
                body: a.body.into_bytes(),
            })
        }
    };
    Ok(RequestAction {
        set_headers: check_headers(w.set_headers)?,
        remove_headers: check_removals(w.remove_headers)?,
        path,
        respond,
    })
}

type HeaderChanges = (Vec<(String, String)>, Vec<String>);

fn parse_response_action(out: Option<&[u8]>) -> Result<HeaderChanges, String> {
    let w = parse_wire(out)?;
    if w.path.is_some() || w.respond.is_some() {
        return Err("a response action may only set or remove headers".into());
    }
    Ok((
        check_headers(w.set_headers)?,
        check_removals(w.remove_headers)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A plugin whose hooks return fixed JSON (or 0 for an empty string).
    fn fixed(on_request: Option<&str>, on_response: Option<&str>) -> String {
        let mut data = String::new();
        let mut funcs = String::new();
        let mut offset = 0;
        for (hook, text) in [
            ("dwarpal_on_request", on_request),
            ("dwarpal_on_response", on_response),
        ] {
            let Some(text) = text else { continue };
            let result = if text.is_empty() {
                "(i64.const 0)".to_string()
            } else {
                data.push_str(&format!(
                    "(data (i32.const {offset}) \"{}\")\n",
                    text.replace('\\', "\\\\").replace('"', "\\\"")
                ));
                let r = format!(
                    "(i64.const {})",
                    ((offset as u64) << 32) | text.len() as u64
                );
                offset += text.len();
                r
            };
            funcs.push_str(&format!(
                "(func (export \"{hook}\") (param i32 i32) (result i64) {result})\n"
            ));
        }
        format!(
            r#"(module
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 32768))
  (func (export "dwarpal_alloc") (param $n i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $n)))
    (local.get $p))
  {data}
  {funcs})"#
        )
    }

    fn cfg(name: &str, routes: &[&str], fail_open: bool) -> PluginConfig {
        PluginConfig {
            name: name.into(),
            file: name.into(),
            routes: routes.iter().map(|r| r.to_string()).collect(),
            fail_open,
            fuel: 1_000_000,
            max_memory_mb: 2,
            timeout_ms: 1_000,
        }
    }

    /// Loads plugins from WAT text, by file name.
    fn load(plugins: &[(PluginConfig, String)]) -> Result<Plugins, String> {
        let files: HashMap<String, Vec<u8>> = plugins
            .iter()
            .map(|(c, wat)| (c.file.clone(), wat::parse_str(wat).unwrap()))
            .collect();
        let cfgs: Vec<PluginConfig> = plugins.iter().map(|(c, _)| c.clone()).collect();
        Plugins::load_with(&cfgs, &|f| Ok(files[f].clone()))
    }

    fn request<'a>(route: &'a str, headers: &'a [(&'a str, &'a str)]) -> RequestView<'a> {
        RequestView {
            method: "GET",
            path: "/orders/1",
            query: Some("x=1"),
            headers,
            route,
            consumer: Some("alice"),
            client_ip: "10.0.0.1",
        }
    }

    fn response<'a>(route: &'a str) -> ResponseView<'a> {
        ResponseView {
            route,
            consumer: None,
            status: 200,
            headers: &[("server", "app")],
        }
    }

    #[test]
    fn changes_headers_and_path() {
        let p = load(&[(
            cfg("a", &[], false),
            fixed(
                Some(r#"{"set_headers":[["X-Geo","in"]],"remove_headers":["Cookie"],"path":"/v2/orders/1"}"#),
                Some(r#"{"set_headers":[["x-frame-options","DENY"]],"remove_headers":["server"]}"#),
            ),
        )])
        .unwrap();
        assert!(p.applies_to("anything"));
        let a = p.on_request(&request("orders", &[("cookie", "s=1")]));
        assert_eq!(a.set_headers, [("x-geo".into(), "in".into())]);
        assert_eq!(a.remove_headers, ["cookie"]);
        assert_eq!(a.path.as_deref(), Some("/v2/orders/1"));
        assert!(a.respond.is_none());
        let r = p.on_response(&response("orders"));
        assert_eq!(r.set_headers, [("x-frame-options".into(), "DENY".into())]);
        assert_eq!(r.remove_headers, ["server"]);
        assert!(!r.fail);
    }

    #[test]
    fn answers_and_stops_the_chain() {
        let p = load(&[
            (
                cfg("deny", &["admin"], false),
                fixed(Some(r#"{"respond":{"status":403,"headers":[["content-type","text/plain"]],"body":"no"}}"#), None),
            ),
            (cfg("after", &[], false), fixed(Some(r#"{"set_headers":[["x-after","1"]]}"#), None)),
        ])
        .unwrap();
        let a = p.on_request(&request("admin", &[]));
        let answer = a.respond.unwrap();
        assert_eq!((answer.status, answer.body.as_slice()), (403, &b"no"[..]));
        assert!(a.set_headers.is_empty(), "later plugins did not run");
        // On another route only the second plugin runs.
        let a = p.on_request(&request("orders", &[]));
        assert!(a.respond.is_none());
        assert_eq!(a.set_headers, [("x-after".into(), "1".into())]);
        // A plugin with no response hook is skipped there.
        assert_eq!(
            p.on_response(&response("orders")),
            ResponseAction::default()
        );
    }

    #[test]
    fn no_change_and_no_plugins() {
        let p = load(&[(cfg("a", &["orders"], false), fixed(Some(""), Some("")))]).unwrap();
        assert_eq!(
            p.on_request(&request("orders", &[])),
            RequestAction::default()
        );
        assert!(!p.applies_to("other"));
        assert!(Plugins::none().is_empty());
        assert_eq!(
            Plugins::none().on_request(&request("x", &[])),
            RequestAction::default()
        );
    }

    fn fails_closed(wat: String) {
        let p = load(&[(cfg("bad", &[], false), wat.clone())]).unwrap();
        let a = p.on_request(&request("orders", &[]));
        assert_eq!(a.respond.map(|r| r.status), Some(500));
        let open = load(&[(cfg("bad", &[], true), wat)]).unwrap();
        assert_eq!(
            open.on_request(&request("orders", &[])),
            RequestAction::default()
        );
    }

    #[test]
    fn bad_actions_fail_closed_or_open() {
        for action in [
            "not json",
            r#"{"unknown":1}"#,
            r#"{"path":"/a/../b"}"#,
            r#"{"path":"relative"}"#,
            r#"{"set_headers":[["content-length","1"]]}"#,
            r#"{"set_headers":[["x-a","line\nbreak"]]}"#,
            r#"{"set_headers":[["bad name","1"]]}"#,
            r#"{"respond":{"status":99}}"#,
        ] {
            fails_closed(fixed(Some(action), None));
        }
        let big = format!(
            r#"{{"respond":{{"status":200,"body":"{}"}}}}"#,
            "a".repeat(MAX_ANSWER_BODY + 1)
        );
        fails_closed(fixed(Some(&big), None));
    }

    #[test]
    fn runaway_plugins_are_stopped() {
        let header = r#"(memory (export "memory") 1)
  (func (export "dwarpal_alloc") (param i32) (result i32) (i32.const 0))"#;
        // Loops for ever: out of fuel.
        fails_closed(format!(
            r#"(module {header}
  (func (export "dwarpal_on_request") (param i32 i32) (result i64)
    (loop $l (br $l)) (i64.const 0)))"#
        ));
        // Recurses for ever: out of stack.
        fails_closed(format!(
            r#"(module {header}
  (func $f (export "dwarpal_on_request") (param i32 i32) (result i64)
    (call $f (local.get 0) (local.get 1))))"#
        ));
        // Asks for 64 MiB with a 2 MiB cap.
        fails_closed(format!(
            r#"(module {header}
  (func (export "dwarpal_on_request") (param i32 i32) (result i64)
    (if (i32.eq (memory.grow (i32.const 1024)) (i32.const -1)) (then unreachable))
    (i64.const 0)))"#
        ));
        // Points its action outside its memory.
        fails_closed(format!(
            r#"(module {header}
  (func (export "dwarpal_on_request") (param i32 i32) (result i64)
    (i64.const 0x7fff000000000010)))"#
        ));
        // Gives an input address outside its memory.
        fails_closed(
            r#"(module (memory (export "memory") 1)
  (func (export "dwarpal_alloc") (param i32) (result i32) (i32.const 70000))
  (func (export "dwarpal_on_request") (param i32 i32) (result i64) (i64.const 0)))"#
                .into(),
        );
    }

    #[test]
    fn response_failures_fail_closed_or_open() {
        let bad = fixed(None, Some(r#"{"path":"/x"}"#));
        let p = load(&[(cfg("r", &[], false), bad.clone())]).unwrap();
        assert!(p.on_response(&response("orders")).fail);
        let p = load(&[(cfg("r", &[], true), bad)]).unwrap();
        assert!(!p.on_response(&response("orders")).fail);
    }

    #[test]
    fn the_plugin_gets_the_request_as_json() {
        // Traps unless the input starts with `{"` and is over 100 bytes.
        let wat = r#"(module
  (memory (export "memory") 1)
  (func (export "dwarpal_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "dwarpal_on_request") (param $p i32) (param $n i32) (result i64)
    (if (i32.ne (i32.load16_u (local.get $p)) (i32.const 0x227b)) (then unreachable))
    (if (i32.lt_u (local.get $n) (i32.const 100)) (then unreachable))
    (i64.const 0)))"#;
        let p = load(&[(cfg("j", &[], false), wat.into())]).unwrap();
        assert_eq!(
            p.on_request(&request("orders", &[("a", "b")])),
            RequestAction::default()
        );
    }

    #[test]
    fn loading_checks_the_module() {
        let with = |wat: &str| {
            load(&[(cfg("p", &[], false), wat.into())])
                .err()
                .unwrap_or_default()
        };
        assert!(
            with(r#"(module (import "env" "f" (func)) (memory (export "memory") 1))"#)
                .contains("may not import")
        );
        assert!(with("(module)").contains("does not export memory"));
        assert!(
            with(
                r#"(module (memory (export "memory") 1)
  (func (export "dwarpal_alloc") (param i32) (result i32) (i32.const 0)))"#
            )
            .contains("neither")
        );
        let bad = Plugins::load_with(&[cfg("x", &[], false)], &|_| Ok(b"not wasm".to_vec()));
        assert!(
            bad.err()
                .unwrap()
                .contains("not a valid WebAssembly module")
        );
        let missing = Plugins::load(&[cfg("/nonexistent/x.wasm", &[], false)]);
        assert!(missing.err().unwrap().contains("cannot read"));
    }

    #[test]
    fn the_example_plugin_works() {
        let wat = include_str!("../examples/plugins/security-headers.wat");
        let p = load(&[(cfg("example", &[], false), wat.into())]).unwrap();
        let r = p.on_response(&response("orders"));
        assert!(!r.fail);
        assert_eq!(
            r.set_headers,
            [
                (
                    "strict-transport-security".into(),
                    "max-age=31536000".into()
                ),
                ("x-content-type-options".into(), "nosniff".into()),
            ]
        );
        assert_eq!(r.remove_headers, ["server"]);
    }

    // Paused time makes a zero time limit run out at once, as it can on a
    // busy gateway.
    #[tokio::test(start_paused = true)]
    async fn a_hook_no_plugin_has_is_not_a_timeout() {
        // The example plugin has only a response hook.
        let wat = include_str!("../examples/plugins/security-headers.wat");
        let p = Arc::new(load(&[(cfg("example", &[], false), wat.into())]).unwrap());
        for _ in 0..50 {
            let a = Arc::clone(&p)
                .on_request_away(OwnedRequest {
                    method: "GET".into(),
                    path: "/orders".into(),
                    query: None,
                    headers: vec![],
                    route: "orders".into(),
                    consumer: None,
                    client_ip: "127.0.0.1".into(),
                })
                .await;
            assert!(a.respond.is_none());
        }
        assert_eq!(p.summary().1, 0);
    }

    /// A request hook that spends `work` (a loop of `spin` turns, then
    /// `grow` pages of memory) before it sets `x-done: 1`.
    fn slow(spin: u32, grow: u32) -> String {
        let action = r#"{"set_headers":[["x-done","1"]]}"#;
        format!(
            r#"(module
  (memory (export "memory") 1)
  (data (i32.const 0) "{}")
  (func (export "dwarpal_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "dwarpal_on_request") (param i32 i32) (result i64) (local $i i32)
    (local.set $i (i32.const {spin}))
    (block $out (loop $l
      (br_if $out (i32.eqz (local.get $i)))
      (local.set $i (i32.sub (local.get $i) (i32.const 1)))
      (br $l)))
    (if (i32.eq (memory.grow (i32.const {grow})) (i32.const -1)) (then unreachable))
    (i64.const {})))"#,
            action.replace('"', "\\\""),
            action.len()
        )
    }

    fn owned(route: &str) -> OwnedRequest {
        OwnedRequest {
            method: "GET".into(),
            path: "/orders".into(),
            route: route.into(),
            client_ip: "127.0.0.1".into(),
            ..OwnedRequest::default()
        }
    }

    #[tokio::test]
    async fn calls_past_the_inline_fuel_run_again_on_the_pool() {
        let quick = fixed(Some(r#"{"set_headers":[["x-quick","1"]]}"#), None);
        let mut big = cfg("grows", &[], false);
        big.fuel = 10_000_000;
        big.max_memory_mb = 16;
        let mut long = cfg("spins", &[], false);
        long.fuel = 10_000_000;
        let p = Arc::new(
            load(&[
                (cfg("quick", &[], false), quick),
                (long, slow(1_000_000, 0)),
                // 12.5 MiB of memory costs 200,000 fuel: past the inline
                // fuel, which must not read as the memory cap (memory.grow
                // giving -1).
                (big, slow(0, 200)),
            ])
            .unwrap(),
        );
        // Too much for the thread serving connections...
        assert!(
            p.request_chain(&request("any", &[]), Some(INLINE_FUEL))
                .is_none()
        );
        assert!(
            p.plugins
                .iter()
                .all(|p| p.calls.load(Ordering::Relaxed) == 0)
        );
        // ...so it runs on the pool and gets the same answer.
        let a = Arc::clone(&p).on_request_away(owned("any")).await;
        assert!(a.respond.is_none(), "{a:?}");
        assert_eq!(
            a.set_headers,
            [
                ("x-quick".into(), "1".into()),
                ("x-done".into(), "1".into())
            ]
        );
        let (info, timeouts) = p.summary();
        assert_eq!(timeouts, 0);
        for i in info {
            assert_eq!(
                (i.name.as_str(), i.calls, i.failures),
                (i.name.as_str(), 1, 0)
            );
        }

        // The inline fuel is for the whole chain: each of these fits in
        // it alone, but not all four together.
        let one = |n| (cfg(n, &[], false), slow(12_000, 0));
        let p = Arc::new(load(&[one("a")]).unwrap());
        let mut left = INLINE_FUEL;
        assert!(
            p.call(&p.plugins[0], "dwarpal_on_request", b"{}", Some(&mut left))
                .is_ok()
        );
        let used = INLINE_FUEL - left;
        assert!(used > INLINE_FUEL / 4 && used < INLINE_FUEL / 2, "{used}");
        assert!(
            p.request_chain(&request("any", &[]), Some(INLINE_FUEL))
                .is_some()
        );
        let p = Arc::new(load(&[one("a"), one("b"), one("c"), one("d")]).unwrap());
        assert!(
            p.request_chain(&request("any", &[]), Some(INLINE_FUEL))
                .is_none()
        );
        let a = Arc::clone(&p).on_request_away(owned("any")).await;
        assert_eq!(a.set_headers, [("x-done".into(), "1".into())]);

        // A short call stays inline and is counted once.
        let p = Arc::new(load(&[(cfg("short", &[], false), slow(100, 1))]).unwrap());
        assert!(
            p.request_chain(&request("any", &[]), Some(INLINE_FUEL))
                .is_some()
        );
        let a = Arc::clone(&p).on_request_away(owned("any")).await;
        assert_eq!(a.set_headers, [("x-done".into(), "1".into())]);
        assert_eq!(p.summary().0[0].calls, 2);

        // One that runs out of its own fuel still fails, once.
        let p = Arc::new(load(&[(cfg("spins", &[], false), slow(u32::MAX, 0))]).unwrap());
        let a = Arc::clone(&p).on_request_away(owned("any")).await;
        assert_eq!(a.respond.map(|r| r.status), Some(500));
        let i = &p.summary().0[0];
        assert_eq!((i.calls, i.failures), (1, 1));
    }

    #[test]
    fn running_calls_are_capped() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let held: Vec<Slot> = (0..3).map(|_| Slot::take_in(&COUNT, 3).unwrap()).collect();
        assert!(Slot::take_in(&COUNT, 3).is_none());
        drop(held);
        assert_eq!(COUNT.load(Ordering::Relaxed), 0);
        assert!(max_running() >= 16);
    }

    #[test]
    fn config_is_checked() {
        use crate::config::Config;
        let base = |plugin: &str| {
            Config::from_toml(&format!(
                "[server]\nlisten = \"127.0.0.1:8080\"\n[[upstream]]\nname = \"u\"\ntargets = [\"127.0.0.1:1\"]\n[[route]]\nname = \"r\"\npath_prefix = \"/r\"\nupstream = \"u\"\n{plugin}"
            ))
        };
        let ok = "[[plugin]]\nname = \"p\"\nfile = \"p.wasm\"\n";
        let c = base(ok).unwrap();
        assert_eq!(
            (c.plugins[0].fuel, c.plugins[0].max_memory_mb),
            (10_000_000, 16)
        );
        assert_eq!(Config::from_toml(&c.to_toml().unwrap()).unwrap(), c);
        for (bad, want) in [
            (format!("{ok}{ok}"), "defined twice"),
            (
                "[[plugin]]\nname = \"p\"\nfile = \"\"\n".into(),
                "needs a file",
            ),
            (format!("{ok}routes = [\"nope\"]\n"), "unknown route"),
            (format!("{ok}fuel = 0\n"), "fuel"),
            (format!("{ok}fuel = 1000000001\n"), "fuel"),
            (format!("{ok}timeout_ms = 0\n"), "timeout_ms"),
            (format!("{ok}timeout_ms = 10001\n"), "timeout_ms"),
            (format!("{ok}max_memory_mb = 2048\n"), "max_memory_mb"),
            (
                "[[plugin]]\nname = \"a b\"\nfile = \"x\"\n".into(),
                "may use only",
            ),
        ] {
            let e = base(&bad).unwrap_err();
            assert!(e.0.contains(want), "{bad}: {e}");
        }
    }

    #[test]
    fn plugins_cross_threads() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<Plugins>();
    }
}
