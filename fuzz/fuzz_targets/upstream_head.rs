// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Any bytes as a client request, run through the core engine's checks.
//! When the request is forwarded, the head Dwarpal writes for the upstream
//! must be one well-formed HTTP/1.x head that the upstream reads the same
//! way: no request smuggling, no client API key, and exactly one of each
//! header the gateway sets.

#![no_main]
use dwarpal::config::Config;
use dwarpal::runtime::{Runtime, Shared};
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

const CONFIG: &str = r#"
[server]
listen = "127.0.0.1:1"

[[upstream]]
name = "a"
targets = ["127.0.0.1:2"]
health_check_interval_secs = 0

[[route]]
name = "open"
path_prefix = "/"
upstream = "a"

[[route]]
name = "strip"
path_prefix = "/s"
upstream = "a"
strip_prefix = true
"#;

fn shared() -> &'static Shared {
    static SHARED: OnceLock<Shared> = OnceLock::new();
    SHARED.get_or_init(|| {
        let cfg = Config::from_toml(CONFIG).expect("config");
        Shared::new(Runtime::build(cfg).expect("runtime"), None)
    })
}

fuzz_target!(|input: (bool, &[u8])| {
    let (https, data) = input;
    let Some(out) = dwarpal::fastcore::fuzzing::prepare_request(data, shared(), https) else {
        return;
    };
    let mut raw = [httparse::EMPTY_HEADER; 128];
    let mut req = httparse::Request::new(&mut raw);
    let len = match req.parse(&out) {
        Ok(httparse::Status::Complete(n)) => n,
        other => panic!(
            "upstream head does not parse: {other:?}\n{}",
            String::from_utf8_lossy(&out)
        ),
    };
    // The head is exactly one message: nothing smuggled after it.
    assert_eq!(len, out.len(), "bytes after the upstream head");
    assert!(req.path.is_some_and(|p| p.starts_with('/')));
    let count = |name: &str| {
        req.headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name))
            .count()
    };
    assert!(count("content-length") <= 1);
    assert!(count("transfer-encoding") <= 1);
    assert!(count("content-length") == 0 || count("transfer-encoding") == 0);
    assert_eq!(count("x-request-id"), 1);
    assert_eq!(count("x-forwarded-for"), 1);
    assert_eq!(count("x-forwarded-proto"), 1);
    assert_eq!(count("x-api-key"), 0);
    assert_eq!(count("x-consumer-name"), 0);
    if req.version == Some(1) {
        assert_eq!(count("host"), 1);
    }
});
