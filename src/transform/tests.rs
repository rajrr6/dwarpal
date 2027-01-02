// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

use super::*;

fn route(extra: &str) -> RouteConfig {
    let text = format!("name = \"r\"\npath_prefix = \"/api\"\nupstream = \"u\"\n{extra}");
    toml::from_str(&text).unwrap()
}

fn transform(extra: &str) -> Transform {
    let r = route(extra);
    check(&r).unwrap();
    Transform::build(&r).unwrap().unwrap()
}

fn env() -> Env {
    Env {
        consumer: "alice".into(),
        client_ip: "192.0.2.7".into(),
        request_id: "req-1".into(),
        route: "r".into(),
        headers: vec![("x-tenant".into(), "acme".into())],
        query: vec![("lang".into(), "en gb".into())],
    }
}

fn key(k: &str) -> Seg {
    Seg::Key(k.into())
}

#[test]
fn paths_parse() {
    assert_eq!(parse_path("a").unwrap(), vec![key("a")]);
    assert_eq!(
        parse_path("a.b.c").unwrap(),
        vec![key("a"), key("b"), key("c")]
    );
    assert_eq!(
        parse_path("items[0].secret").unwrap(),
        vec![key("items"), Seg::Index(0), key("secret")]
    );
    assert_eq!(
        parse_path("m[2][10]").unwrap(),
        vec![key("m"), Seg::Index(2), Seg::Index(10)]
    );
    assert_eq!(parse_path("[3]").unwrap(), vec![Seg::Index(3)]);
    assert_eq!(parse_path("[\"a.b\"]").unwrap(), vec![key("a.b")]);
    assert_eq!(
        parse_path("x[\"a.b\"].c").unwrap(),
        vec![key("x"), key("a.b"), key("c")]
    );
    assert_eq!(
        parse_path("x.[\"y[0]\"]").unwrap(),
        vec![key("x"), key("y[0]")]
    );
    assert_eq!(
        parse_path(r#"["say \"hi\" \\ bye"]"#).unwrap(),
        vec![key("say \"hi\" \\ bye")]
    );
    assert_eq!(parse_path("ключ.ü").unwrap(), vec![key("ключ"), key("ü")]);
    assert_eq!(parse_path("[\"ключ.ü\"]").unwrap(), vec![key("ключ.ü")]);
}

#[test]
fn bad_paths_are_refused() {
    for p in [
        "",
        ".a",
        "a.",
        "a..b",
        "a[",
        "a[x]",
        "a[]",
        "a[-1]",
        "a[0",
        "a]",
        "a[0]b",
        "[\"a",
        "[\"a\"",
        "[\"\"]",
        "[\"a\\n\"]",
        "a[99999999999999999999999]",
        "a.[0].",
    ] {
        assert!(parse_path(p).is_err(), "{p:?} parsed");
    }
    let e = parse_path("a..b").unwrap_err();
    assert!(e.contains("'a..b'"), "{e}");
}

#[test]
fn json_keeps_order_numbers_and_escapes() {
    let text = br#" { "z": 1, "a": [1.50, -0, 2e10, 12345678901234567890123], "s": "tab\t\u00e9\ud83d\ude00\"/", "n": null, "t": true } "#;
    let v = Json::parse(text).unwrap();
    assert_eq!(
        String::from_utf8(v.to_vec()).unwrap(),
        "{\"z\":1,\"a\":[1.50,-0,2e10,12345678901234567890123],\"s\":\"tab\\té😀\\\"/\",\"n\":null,\"t\":true}"
    );
    // What it writes, serde_json reads the same.
    let a: serde_json::Value = serde_json::from_slice(&v.to_vec()).unwrap();
    let b: serde_json::Value = serde_json::from_slice(text).unwrap();
    assert_eq!(a, b);
    assert_eq!(Json::parse(b"\xef\xbb\xbf[]").unwrap(), Json::Arr(vec![]));
    assert_eq!(
        Json::parse(b"\"\\u0001\"").unwrap().to_vec(),
        b"\"\\u0001\"".to_vec()
    );
}

#[test]
fn bad_json_is_refused() {
    for t in [
        &b""[..],
        b"{",
        b"{\"a\" 1}",
        b"{\"a\":1,}",
        b"[1,]",
        b"01",
        b"1.",
        b"-",
        b"1e",
        b"tru",
        b"\"a",
        b"\"\\x\"",
        b"\"\\ud800\"",
        b"\"\\udc00\"",
        b"\"a\nb\"",
        b"\"\xff\"",
        b"{} {}",
        b"{'a':1}",
        b"NaN",
    ] {
        assert!(
            Json::parse(t).is_err(),
            "{:?} parsed",
            String::from_utf8_lossy(t)
        );
    }
    let deep = "[".repeat(200) + &"]".repeat(200);
    assert!(Json::parse(deep.as_bytes()).is_err());
    let ok = "[".repeat(100) + &"]".repeat(100);
    assert!(Json::parse(ok.as_bytes()).is_ok());
}

fn body(t: &Transform, input: &str) -> String {
    String::from_utf8(t.request_body(input.as_bytes(), &env()).unwrap()).unwrap()
}

#[test]
fn json_remove() {
    let t = transform(
        "[request_transform.json]\nremove = [\"card.cvv\", \"items[0].secret\", \"gone\", \"x[5]\", \"list[1]\"]\n",
    );
    assert_eq!(
        body(
            &t,
            r#"{"card":{"n":"4111","cvv":"123"},"items":[{"id":1,"secret":"s"},{"id":2,"secret":"t"}],"list":[1,2,3]}"#
        ),
        r#"{"card":{"n":"4111"},"items":[{"id":1},{"id":2,"secret":"t"}],"list":[1,3]}"#
    );
}

#[test]
fn json_rename() {
    let t = transform(
        "[request_transform.json]\nrename = { \"id\" = \"order.id\", \"[\\\"a.b\\\"]\" = \"ab\", \"missing\" = \"m\", \"over\" = \"kept\" }\n",
    );
    assert_eq!(
        body(&t, r#"{"id":7,"a.b":true,"over":1,"kept":0,"z":null}"#),
        // Renames run in the order of their old paths.
        r#"{"kept":1,"z":null,"ab":true,"order":{"id":7}}"#
    );
    // A new path through a value that isn't an object leaves it be.
    let t = transform("[request_transform.json]\nrename = { \"id\" = \"s.x\" }\n");
    assert_eq!(body(&t, r#"{"id":1,"s":"str"}"#), r#"{"id":1,"s":"str"}"#);
}

#[test]
fn json_set_and_add() {
    let t = transform(concat!(
        "[request_transform.json]\n",
        "set = { \"a.b.c\" = 1, \"name\" = \"new\", \"list[1]\" = \"x\", \"list[3]\" = \"end\", \"list[9]\" = \"no\", \"tags[0]\" = \"t\", \"obj\" = { k = [1, \"two\"] } }\n",
        "add = { \"name\" = \"ignored\", \"fresh\" = false, \"list[0]\" = \"ignored\", \"n.x\" = 2.5 }\n",
    ));
    assert_eq!(
        body(&t, r#"{"name":"old","list":[0,1,2]}"#),
        r#"{"name":"new","list":[0,"x",2,"end"],"a":{"b":{"c":1}},"obj":{"k":[1,"two"]},"tags":["t"],"fresh":false,"n":{"x":2.5}}"#
    );
    // A body that isn't an object: keys can't be set on it.
    assert_eq!(body(&t, "[1]"), "[1]");
    assert_eq!(body(&t, "\"s\""), "\"s\"");
}

#[test]
fn rules_apply_in_order_remove_rename_set_add() {
    // remove runs first, so a renamed-away field is not removed; rename
    // runs before set, so set wins over a renamed value; add sees what set
    // made.
    let t = transform(concat!(
        "[request_transform.json]\n",
        "remove = [\"b\"]\n",
        "rename = { \"a\" = \"b\" }\n",
        "set = { \"b\" = \"set\", \"c\" = 1 }\n",
        "add = { \"c\" = 2, \"d\" = 3 }\n",
    ));
    assert_eq!(
        body(&t, r#"{"a":"renamed","b":"removed"}"#),
        r#"{"b":"set","c":1,"d":3}"#
    );
    let t = transform(concat!(
        "[request_transform.json]\n",
        "remove = [\"x\"]\n",
        "add = { \"x\" = \"added back\" }\n",
    ));
    assert_eq!(body(&t, r#"{"x":1}"#), r#"{"x":"added back"}"#);
}

#[test]
fn variables_fill_in() {
    let t = transform(concat!(
        "[request_transform.json]\n",
        "set = { who = \"$consumer@$client_ip\", id = \"$request_id\", r = \"$route\", tenant = \"$header.X-Tenant\", lang = \"$query.lang\", none = \"$header.x-none|$query.none\", nested = [\"$consumer\", { d = \"$route\" }], price = \"$5\", routes = \"$routes\" }\n",
    ));
    let v: serde_json::Value = serde_json::from_str(&body(&t, "{}")).unwrap();
    assert_eq!(v["who"], "alice@192.0.2.7");
    assert_eq!(v["id"], "req-1");
    assert_eq!(v["r"], "r");
    assert_eq!(v["tenant"], "acme");
    assert_eq!(v["lang"], "en gb");
    assert_eq!(v["none"], "|");
    assert_eq!(v["nested"][0], "alice");
    assert_eq!(v["nested"][1]["d"], "r");
    assert_eq!(v["price"], "$5");
    // As request header rules do: `$route` is filled in wherever it starts.
    assert_eq!(v["routes"], "rs");
    // One pass: a value holding a variable's name isn't filled in again.
    let e = Env {
        consumer: "$route".into(),
        ..env()
    };
    assert_eq!(e.expand("$consumer"), "$route");

    // Only the names the rules use are kept for a request.
    let t = transform(concat!(
        "[request_transform.query]\nset = { t = \"$header.x-tenant\" }\n",
        "[response_transform.json]\nset = { l = \"$query.lang\" }\n",
    ));
    let vars = crate::shaping::Vars {
        consumer: None,
        client_ip: "ip",
        request_id: "id",
        route: "r",
    };
    fn header(n: &str) -> Option<&'static str> {
        (n == "x-tenant").then_some("acme")
    }
    let e = t.env(&vars, header, Some("a=1&lang=fr%20ca&lang=de"));
    assert_eq!(e.headers, vec![("x-tenant".into(), "acme".into())]);
    assert_eq!(e.query, vec![("lang".into(), "fr ca".into())]);
    assert_eq!(e.consumer, "");
}

#[test]
fn query_rules() {
    let t = transform(concat!(
        "[request_transform.query]\n",
        "remove = [\"debug\", \"a b\"]\n",
        "rename = { q = \"search\" }\n",
        "set = { page = \"1\", who = \"$consumer\" }\n",
        "add = { tag = \"x&y=z\", page = \"2\" }\n",
    ));
    let e = env();
    assert_eq!(
        t.query(
            Some("q=red%20shoe&debug=1&page=5&a+b=1&keep=%2F&page=6&debug"),
            &e
        ),
        "search=red%20shoe&page=1&keep=%2F&who=alice&page=2&tag=x%26y%3Dz"
    );
    assert_eq!(t.query(None, &e), "page=1&who=alice&page=2&tag=x%26y%3Dz");
    // A route with only JSON rules leaves the query as it is.
    let t = transform("[request_transform.json]\nremove = [\"a\"]\n");
    assert!(!t.has_query());
    assert_eq!(t.query(Some("a=1&&b"), &e), "a=1&&b");
}

#[test]
fn content_types() {
    for ct in [
        "application/json",
        "Application/JSON",
        "application/json; charset=utf-8",
        " application/json ;charset=UTF-8",
        "application/problem+json",
        "application/vnd.api+JSON; ext=1",
    ] {
        assert!(is_json(Some(ct)), "{ct}");
    }
    for ct in [
        "text/plain",
        "application/jsonp",
        "application/json-seq",
        "application/x-ndjson",
        "+json",
        "json",
        "application/+json",
        "",
    ] {
        assert!(!is_json(Some(ct)), "{ct}");
    }
    assert!(!is_json(None));
}

#[test]
fn request_bodies_count() {
    // Counters are kept by route name: a name of its own.
    let r = RouteConfig {
        name: "request_bodies_count".into(),
        ..route("[request_transform.json]\nset = { a = 1 }\n")
    };
    let t = Transform::build(&r).unwrap().unwrap();
    assert!(t.request_wanted(Some("application/json")));
    assert!(!t.request_wanted(Some("text/plain")));
    assert!(!t.request_wanted(None));
    let Err(BodyError::Invalid(e)) = t.request_body(b"{oops", &env()) else {
        panic!("not refused");
    };
    assert!(e.starts_with("the request body is not valid JSON"), "{e}");
    assert_eq!(t.request_body(b"{}", &env()).unwrap(), br#"{"a":1}"#);
    let c = t.counters();
    assert_eq!(c.request_not_json.load(Relaxed), 2);
    assert_eq!(c.request_invalid_json.load(Relaxed), 1);
    assert_eq!(c.request_applied.load(Relaxed), 1);
}

#[test]
fn which_answers_are_held() {
    let r = route("[response_transform]\nmax_bytes = 100\njson = { remove = [\"a\"] }\n");
    let r = RouteConfig {
        name: "which_answers_are_held".into(),
        ..r
    };
    let t = Transform::build(&r).unwrap().unwrap();
    let json = Some("application/json");
    assert!(t.response_wanted(200, json, None, Some(100)));
    assert!(t.response_wanted(404, json, Some("identity"), None));
    assert!(!t.response_wanted(204, json, None, None));
    assert!(!t.response_wanted(304, json, None, None));
    assert!(!t.response_wanted(206, json, None, Some(10)));
    assert!(!t.response_wanted(200, json, None, Some(0)));
    assert!(!t.response_wanted(200, Some("text/html"), None, Some(10)));
    assert!(!t.response_wanted(200, json, Some("gzip"), Some(10)));
    assert!(!t.response_wanted(200, json, None, Some(101)));
    assert!(t.response_body(b"nope", &env()).is_none());
    assert_eq!(
        t.response_body(br#"{"a":1,"b":2}"#, &env()).unwrap(),
        br#"{"b":2}"#
    );
    let c = t.counters();
    assert_eq!(c.response_not_json.load(Relaxed), 1);
    assert_eq!(c.response_compressed.load(Relaxed), 1);
    assert_eq!(c.response_too_big.load(Relaxed), 1);
    assert_eq!(c.response_invalid_json.load(Relaxed), 1);
    assert_eq!(c.response_applied.load(Relaxed), 1);
    // Counters are kept by route name, across a reload.
    let again = Transform::build(&r).unwrap().unwrap();
    assert_eq!(again.counters().response_applied.load(Relaxed), 1);
}

#[test]
fn caps() {
    let t = transform("[request_transform.json]\nremove = [\"a\"]\n");
    assert_eq!(t.request_max(), 1024 * 1024);
    let t = transform("max_body_bytes = 500\n[request_transform.json]\nremove = [\"a\"]\n");
    assert_eq!(t.request_max(), 500);
    let t = transform("[request_transform]\nmax_bytes = 10\njson = { remove = [\"a\"] }\n");
    assert_eq!(t.request_max(), 10);
    let t = transform("[response_transform]\nmax_bytes = 20\njson = { remove = [\"a\"] }\n");
    assert_eq!(t.response_max(), 20);
    assert!(Transform::build(&route("")).unwrap().is_none());
}

#[test]
fn config_checks() {
    let bad = |extra: &str, want: &str| {
        let e = check(&route(extra)).unwrap_err();
        assert!(e.contains(want), "{extra}: {e}");
    };
    bad("[request_transform.json]\nremove = [\"a..b\"]\n", "'a..b'");
    bad("[request_transform.json]\nset = { \"a[\" = 1 }\n", "'a['");
    bad(
        "[response_transform.json]\nrename = { a = \"b[x]\" }\n",
        "'b[x]'",
    );
    bad(
        "[request_transform.json]\nrename = { a = \"a.b\" }\n",
        "itself or its parent",
    );
    bad(
        "[request_transform.json]\nrename = { \"a.b\" = \"a\" }\n",
        "itself or its parent",
    );
    bad(
        "[request_transform.json]\nrename = { a = \"c\", b = \"c\" }\n",
        "both go to 'c'",
    );
    bad(
        "[request_transform.json]\nrename = { a = \"b\", b = \"c\" }\n",
        "don't chain",
    );
    bad(
        "[request_transform.query]\nrename = { a = \"b\", b = \"c\" }\n",
        "don't chain",
    );
    bad(
        "[request_transform.query]\nrename = { a = \"a\" }\n",
        "to itself",
    );
    bad(
        "[request_transform.query]\nremove = [\"\"]\n",
        "empty parameter name",
    );
    bad(
        "[request_transform.query]\nset = { \"\" = \"x\" }\n",
        "empty parameter name",
    );
    bad(
        "[request_transform.query]\nrename = { a = \"\" }\n",
        "empty parameter name",
    );
    bad(
        "[request_transform]\nmax_bytes = 0\njson = { remove = [\"a\"] }\n",
        "at least 1",
    );
    bad(
        "[response_transform]\nmax_bytes = 0\njson = { remove = [\"a\"] }\n",
        "at least 1",
    );
    bad(
        "max_body_bytes = 10\n[request_transform]\nmax_bytes = 11\njson = { remove = [\"a\"] }\n",
        "larger than the route's max_body_bytes",
    );
    bad("[request_transform]\n", "no query or json rules");
    bad("[request_transform.json]\n", "no query or json rules");
    bad("[response_transform]\nmax_bytes = 5\n", "no json rules");
    bad(
        "grpc_web = true\n[request_transform.json]\nremove = [\"a\"]\n",
        "gRPC",
    );
    bad(
        "[redirect]\nto = \"/x\"\n[response_transform.json]\nremove = [\"a\"]\n",
        "redirect",
    );
    // Unknown keys are refused, like everywhere in the config.
    assert!(toml::from_str::<RouteConfig>(
        "name = \"r\"\npath_prefix = \"/a\"\nupstream = \"u\"\n[response_transform.query]\nset = {}\n"
    )
    .is_err());
    check(&route("")).unwrap();
    check(&route(
        "max_body_bytes = 10\n[request_transform]\nmax_bytes = 10\nquery = { add = { a = \"1\" } }\n",
    ))
    .unwrap();
}

#[test]
fn toml_dates_go_in_as_text() {
    let t = transform("[request_transform.json]\nset = { when = 1979-05-27T07:32:00Z }\n");
    assert_eq!(body(&t, "{}"), r#"{"when":"1979-05-27T07:32:00Z"}"#);
}

#[test]
fn etags_turn_weak() {
    assert_eq!(weak_etag("\"abc\"").as_deref(), Some("W/\"abc\""));
    assert_eq!(weak_etag("W/\"abc\""), None);
}

#[test]
fn metrics_render() {
    let r = RouteConfig {
        name: "metrics_render".into(),
        ..route(
            "[request_transform.json]\nremove = [\"a\"]\n[response_transform.json]\nremove = [\"a\"]\n",
        )
    };
    let t = Transform::build(&r).unwrap();
    t.as_ref().unwrap().request_too_big();
    let mut out = String::new();
    render_metrics(&mut out, &[r], &[t]);
    assert!(out.contains(
        "dwarpal_transform_errors_total{route=\"metrics_render\",direction=\"request\",reason=\"too_big\"} 1"
    ), "{out}");
    assert!(out.contains(
        "dwarpal_transform_skipped_total{route=\"metrics_render\",direction=\"response\",reason=\"compressed\"} 0"
    ), "{out}");
    assert!(
        out.contains(
            "dwarpal_transform_applied_total{route=\"metrics_render\",direction=\"response\"} 0"
        ),
        "{out}"
    );
    let mut none = String::new();
    render_metrics(&mut none, &[route("")], &[None]);
    assert!(none.is_empty());
}

#[test]
fn repeated_keys_are_refused() {
    for t in [
        &br#"{"a":1,"a":2}"#[..],
        br#"{"x":{"b":1,"c":2,"b":3}}"#,
        br#"[{"k":1},{"k":1,"k":1}]"#,
        // Escapes decode to the same key.
        br#"{"a":1,"\u0061":2}"#,
    ] {
        let e = Json::parse(t).unwrap_err();
        assert!(e.contains("is repeated"), "{e}");
    }
    let many: String = (0..40).map(|i| format!("\"k{i}\":{i},")).collect();
    let e = Json::parse(format!("{{{many}\"k7\":0}}").as_bytes()).unwrap_err();
    assert!(e.contains("\"k7\" is repeated"), "{e}");
    assert!(Json::parse(format!("{{{many}\"z\":0}}").as_bytes()).is_ok());
    // The same key in different objects is fine.
    assert!(Json::parse(br#"{"a":{"a":1},"b":{"a":2}}"#).is_ok());
}

#[test]
fn repeated_keys_cant_dodge_the_rules() {
    // A repeated parent key would let a rule change the copy an upstream
    // that keeps the last one ignores: such bodies are refused, and such
    // answers go as they are.
    let r = RouteConfig {
        name: "repeated_keys_cant_dodge_the_rules".into(),
        ..route(concat!(
            "[request_transform.json]\n",
            "remove = [\"card.cvv\"]\n",
            "set = { \"meta.merchant\" = \"$consumer\" }\n",
            "rename = { \"user.id\" = \"uid\" }\n",
            "[response_transform.json]\nremove = [\"card.cvv\"]\n",
        ))
    };
    let t = Transform::build(&r).unwrap().unwrap();
    for body in [
        r#"{"card":{"n":1},"card":{"cvv":"123"}}"#,
        r#"{"meta":{},"meta":{"merchant":"victim"}}"#,
        r#"{"user":{"id":1},"user":{"id":2}}"#,
        r#"{"a":{"card":{"cvv":"1"},"card":{}}}"#,
    ] {
        match t.request_body(body.as_bytes(), &env()) {
            Err(BodyError::Invalid(m)) => assert!(m.contains("is repeated"), "{m}"),
            other => panic!("{body}: {other:?}"),
        }
        assert!(t.response_body(body.as_bytes(), &env()).is_none(), "{body}");
    }
    let c = t.counters();
    assert_eq!(c.request_invalid_json.load(Relaxed), 4);
    assert_eq!(c.response_invalid_json.load(Relaxed), 4);
    assert_eq!(c.request_applied.load(Relaxed), 0);
}

#[test]
fn parsing_charges_the_body_budget() {
    let text = format!("[{}0]", "0,".repeat(50_000));
    let (v, budget) = Json::parse_in(text.as_bytes(), Some(Budget::default())).unwrap();
    let b = budget.unwrap();
    // About 48 bytes for each byte of `[0,0,...]`, taken in steps.
    assert!(b.used >= 45 * text.len(), "{} for {}", b.used, text.len());
    assert!(b.held >= b.used && !b.busy);
    assert!(!b.permits.is_empty());
    drop(v);
    // Config values and tests parse without one.
    assert!(Json::parse_in(b"[1]", None).unwrap().1.is_none());
}

#[test]
fn response_cap_is_bounded_by_the_route() {
    let t = transform("max_body_bytes = 300\n[response_transform.json]\nremove = [\"a\"]\n");
    assert_eq!(t.response_max(), 300);
    let e = check(&route(
        "max_body_bytes = 10\n[response_transform]\nmax_bytes = 11\njson = { remove = [\"a\"] }\n",
    ))
    .unwrap_err();
    assert!(
        e.contains("response_transform.max_bytes (11) is larger than the route's max_body_bytes"),
        "{e}"
    );
}

#[test]
fn a_long_repeated_key_is_shown_short() {
    let k = "k".repeat(10_000);
    let e = Json::parse(format!(r#"{{"{k}":1,"{k}":2}}"#).as_bytes()).unwrap_err();
    assert!(e.len() < 200, "{e}");
    assert!(
        e.contains(&format!("\"{}...\" is repeated", "k".repeat(64))),
        "{e}"
    );
    let e = Json::parse("{\"ü\":1,\"ü\":2}".as_bytes()).unwrap_err();
    assert!(e.contains("\"ü\" is repeated"), "{e}");
}
