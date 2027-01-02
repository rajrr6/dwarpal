// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! With the gateway-wide body budget full, a response transform still
//! applies: load must never let an answer out without its rules. Its own
//! test binary, as it holds the whole budget, which other tests share.

use dwarpal::config::RouteConfig;
use dwarpal::transform::{BodyError, Transform};

#[test]
fn a_full_body_budget_never_skips_an_answers_rules() {
    let r: RouteConfig = toml::from_str(
        r#"
name = "budget"
path_prefix = "/b"
upstream = "u"

[request_transform.json]
remove = ["secret"]

[response_transform.json]
remove = ["internal", "owner.email"]
"#,
    )
    .unwrap();
    let t = Transform::build(&r).unwrap().unwrap();
    let env = t.env(
        &dwarpal::shaping::Vars {
            consumer: None,
            client_ip: "192.0.2.1",
            request_id: "id",
            route: "budget",
        },
        |_: &str| -> Option<&'static str> { None },
        None,
    );
    // Someone holds every byte of the budget, say with slow uploads.
    let all = dwarpal::signing::reserve_body(dwarpal::signing::MAX_BUFFERED_BYTES)
        .expect("the budget is free at the start");
    assert!(dwarpal::signing::reserve_body(1).is_none());

    let answer = br#"{"id":1,"internal":"x","owner":{"name":"a","email":"a@example.com"}}"#;
    assert_eq!(
        t.response_body(answer, &env).unwrap(),
        br#"{"id":1,"owner":{"name":"a"}}"#
    );
    // A larger answer, still within max_bytes, too.
    let big = format!(r#"{{"internal":1,"list":[{}0]}}"#, "0,".repeat(100_000));
    let out = t.response_body(big.as_bytes(), &env).unwrap();
    assert!(!String::from_utf8(out).unwrap().contains("internal"));
    // A request is refused instead, and can be retried.
    assert_eq!(
        t.request_body(br#"{"secret":1}"#, &env),
        Err(BodyError::Busy)
    );
    drop(all);
    assert_eq!(t.request_body(br#"{"secret":1}"#, &env).unwrap(), b"{}");
}
