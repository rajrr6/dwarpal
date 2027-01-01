// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

use super::*;

fn base() -> Config {
    Config::from_toml(
        r#"
[server]
listen = "127.0.0.1:8080"
[[upstream]]
name = "file"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
[[route]]
name = "from-file"
path_prefix = "/file"
upstream = "file"
"#,
    )
    .unwrap()
}

fn k() -> KubernetesConfig {
    KubernetesConfig {
        gateway_class: "dwarpal".into(),
        ..Default::default()
    }
}

fn class(controller: &str) -> Value {
    json!({
        "metadata": {"name": "dwarpal", "generation": 1},
        "spec": {"controllerName": controller}
    })
}

fn gateway(from: &str, hostname: Option<&str>) -> Value {
    let mut l = json!({"name": "http", "port": 80, "protocol": "HTTP",
                       "allowedRoutes": {"namespaces": {"from": from}}});
    if let Some(h) = hostname {
        l["hostname"] = json!(h);
    }
    json!({
        "metadata": {"namespace": "infra", "name": "edge", "generation": 3},
        "spec": {"gatewayClassName": "dwarpal", "listeners": [
            l,
            {"name": "tcp", "port": 9000, "protocol": "TCP"}
        ]}
    })
}

fn route(ns: &str, name: &str, spec: Value) -> Value {
    json!({
        "metadata": {"namespace": ns, "name": name, "generation": 2,
                     "creationTimestamp": "2026-01-01T00:00:00Z"},
        "spec": spec
    })
}

fn snap(routes: Vec<Value>) -> Snapshot {
    Snapshot {
        class: Some(class("dwarpal.dev/gateway-controller")),
        gateways: vec![gateway("All", None)],
        routes,
        grpc_routes: Vec::new(),
        grants: Vec::new(),
    }
}

fn parent() -> Value {
    json!({"name": "edge", "namespace": "infra"})
}

fn accepted(t: &Translation, ns: &str, name: &str) -> Vec<Condition> {
    t.routes_status[&(ns.to_string(), name.to_string())].parents[0]
        .1
        .clone()
}

#[test]
fn turns_an_httproute_into_routes_and_upstreams() {
    let r = route(
        "shop",
        "orders",
        json!({
            "parentRefs": [parent()],
            "hostnames": ["shop.example.com"],
            "rules": [{
                "matches": [
                    {"path": {"type": "PathPrefix", "value": "/orders"}},
                    {"path": {"type": "Exact", "value": "/health"}, "method": "GET"}
                ],
                "backendRefs": [{"name": "orders", "port": 8080}]
            }]
        }),
    );
    let t = translate(&snap(vec![r]), &k(), &base());
    assert_eq!(t.routes.len(), 2);
    let a = &t.routes[0];
    assert_eq!(a.path_prefix, "/orders");
    assert!(!a.path_exact);
    assert_eq!(a.host.as_deref(), Some("shop.example.com"));
    assert_eq!(a.kubernetes.as_deref(), Some("HTTPRoute shop/orders"));
    assert!(a.name.starts_with("k8s.shop.orders.0.0"));
    let b = &t.routes[1];
    assert!(b.path_exact);
    assert_eq!(b.methods, vec!["GET".to_string()]);
    assert_eq!(t.upstreams.len(), 1);
    let u = &t.upstreams[0];
    assert_eq!(a.upstream, u.name);
    let d = u.discovery.as_ref().unwrap();
    assert_eq!(
        (d.service.as_str(), d.namespace.as_str(), d.port.as_str()),
        ("orders", "shop", "8080")
    );
    let c = accepted(&t, "shop", "orders");
    assert!(c.iter().all(|c| c.ok), "{c:?}");
    // The Gateway counts the route on its HTTP listener only.
    let gw = &t.gateways[&("infra".into(), "edge".into())];
    assert_eq!(gw.listeners[0].1, 1);
    assert!(!gw.listeners[1].2[0].ok, "TCP listener is not supported");
    // The whole config with these validates, and the file keeps its own.
    let mut cfg = base();
    cfg.upstreams.extend(t.upstreams.clone());
    cfg.routes.extend(t.routes.clone());
    cfg.validate().unwrap();
    let text = cfg.to_toml().unwrap();
    assert!(!text.contains("k8s."), "{text}");
    assert!(text.contains("from-file"));
}

#[test]
fn ignores_other_controllers_and_classes() {
    let r = route(
        "shop",
        "x",
        json!({"parentRefs": [parent()], "rules": [{"backendRefs": [{"name": "a", "port": 80}]}]}),
    );
    let mut s = snap(vec![r.clone()]);
    s.class = Some(class("example.com/other"));
    let t = translate(&s, &k(), &base());
    assert!(t.routes.is_empty() && t.class.is_none() && t.routes_status.is_empty());
    let mut s = snap(vec![r]);
    s.gateways[0]["spec"]["gatewayClassName"] = json!("other");
    let t = translate(&s, &k(), &base());
    assert!(t.routes.is_empty() && t.routes_status.is_empty());
}

#[test]
fn listeners_decide_namespaces_and_hosts() {
    let r = route(
        "shop",
        "x",
        json!({
            "parentRefs": [parent()],
            "hostnames": ["shop.example.com", "other.org"],
            "rules": [{"backendRefs": [{"name": "a", "port": 80}]}]
        }),
    );
    let mut s = snap(vec![r.clone()]);
    s.gateways = vec![gateway("Same", None)];
    let t = translate(&s, &k(), &base());
    assert!(t.routes.is_empty());
    assert_eq!(accepted(&t, "shop", "x")[0].reason, "NotAllowedByListeners");

    s.gateways = vec![gateway("All", Some("*.example.com"))];
    let t = translate(&s, &k(), &base());
    let hosts: Vec<_> = t.routes.iter().map(|r| r.host.clone()).collect();
    assert_eq!(hosts, vec![Some("shop.example.com".to_string())]);

    s.gateways = vec![gateway("All", Some("api.example.net"))];
    let t = translate(&s, &k(), &base());
    assert!(t.routes.is_empty());
    assert_eq!(
        accepted(&t, "shop", "x")[0].reason,
        "NoMatchingListenerHostname"
    );
}

#[test]
fn hostnames_intersect() {
    assert_eq!(hosts_on(None, &[]), Some(vec![]));
    assert_eq!(hosts_on(Some("*.a.com"), &[]), Some(vec!["*.a.com".into()]));
    assert_eq!(
        hosts_on(Some("*.a.com"), &["x.a.com".into(), "b.com".into()]),
        Some(vec!["x.a.com".into()])
    );
    assert_eq!(
        hosts_on(Some("x.a.com"), &["*.a.com".into()]),
        Some(vec!["x.a.com".into()])
    );
    assert_eq!(hosts_on(Some("a.com"), &["*.a.com".into()]), None);
}

#[test]
fn cross_namespace_backends_need_a_grant() {
    let r = route(
        "shop",
        "x",
        json!({
            "parentRefs": [parent()],
            "rules": [{"backendRefs": [{"name": "db-api", "namespace": "data", "port": 80}]}]
        }),
    );
    let mut s = snap(vec![r]);
    let t = translate(&s, &k(), &base());
    assert!(t.routes.is_empty());
    let c = accepted(&t, "shop", "x");
    assert_eq!(
        (c[1].kind, c[1].ok, c[1].reason),
        ("ResolvedRefs", false, "RefNotPermitted")
    );
    s.grants = vec![json!({
        "metadata": {"namespace": "data", "name": "let-shop"},
        "spec": {
            "from": [{"group": GROUP, "kind": "HTTPRoute", "namespace": "shop"}],
            "to": [{"group": "", "kind": "Service"}]
        }
    })];
    let t = translate(&s, &k(), &base());
    assert_eq!(t.routes.len(), 1);
    assert_eq!(t.upstreams[0].discovery.as_ref().unwrap().namespace, "data");
}

#[test]
fn weights_make_a_canary_and_filters_shape() {
    let r = route(
        "shop",
        "x",
        json!({
            "parentRefs": [parent()],
            "rules": [{
                "matches": [{"path": {"type": "PathPrefix", "value": "/api"}}],
                "filters": [
                    {"type": "RequestHeaderModifier", "requestHeaderModifier": {
                        "set": [{"name": "X-Env", "value": "prod"}], "remove": ["X-Debug"]}},
                    {"type": "ResponseHeaderModifier", "responseHeaderModifier": {
                        "add": [{"name": "X-Served-By", "value": "dwarpal"}]}},
                    {"type": "URLRewrite", "urlRewrite": {"path": {"type": "ReplacePrefixMatch", "replacePrefixMatch": "/v2"}}},
                    {"type": "RequestMirror", "requestMirror": {"backendRef": {"name": "shadow", "port": 80}}}
                ],
                "backendRefs": [
                    {"name": "stable", "port": 80, "weight": 90},
                    {"name": "next", "port": 80, "weight": 10}
                ]
            }]
        }),
    );
    let t = translate(&snap(vec![r]), &k(), &base());
    assert_eq!(t.routes.len(), 1, "{:?}", t.routes_status);
    let r = &t.routes[0];
    let c = r.canary.as_ref().unwrap();
    assert_eq!(c.percent, 10);
    assert!(c.upstream.contains("next"));
    assert!(r.upstream.contains("stable"));
    assert!(r.mirror.as_ref().unwrap().upstream.contains("shadow"));
    assert_eq!(r.request_headers.as_ref().unwrap().set["x-env"], "prod");
    assert_eq!(
        r.request_headers.as_ref().unwrap().remove,
        vec!["x-debug".to_string()]
    );
    assert_eq!(
        r.response_headers.as_ref().unwrap().set["x-served-by"],
        "dwarpal"
    );
    assert!(r.strip_prefix);
    let w = r.rewrite.as_ref().unwrap();
    assert_eq!((w.from.as_str(), w.to.as_str()), ("^/(.*)$", "/v2/${1}"));
    assert_eq!(t.upstreams.len(), 3);
}

#[test]
fn redirects_and_unsupported_parts() {
    let r = route(
        "shop",
        "x",
        json!({
            "parentRefs": [parent()],
            "rules": [
                {
                    "matches": [{"path": {"value": "/old"}}],
                    "filters": [{"type": "RequestRedirect", "requestRedirect": {
                        "scheme": "https", "hostname": "new.example.com", "statusCode": 301,
                        "path": {"type": "ReplacePrefixMatch", "replacePrefixMatch": "/new"}}}]
                },
                {
                    "matches": [
                        {"path": {"value": "/h"}, "headers": [{"name": "x", "value": "1"}]},
                        {"path": {"type": "RegularExpression", "value": "/r.*"}},
                        {"path": {"value": "/ok"}}
                    ],
                    "backendRefs": [{"name": "a", "port": 80}]
                },
                {
                    "filters": [{"type": "ExtensionRef", "extensionRef": {"group": "x", "kind": "Y", "name": "z"}}],
                    "backendRefs": [{"name": "a", "port": 80}]
                }
            ]
        }),
    );
    let t = translate(&snap(vec![r]), &k(), &base());
    let paths: Vec<_> = t.routes.iter().map(|r| r.path_prefix.as_str()).collect();
    assert_eq!(paths, vec!["/old", "/ok"]);
    let d = t.routes[0].redirect.as_ref().unwrap();
    assert_eq!(
        (d.to.as_str(), d.status),
        ("https://new.example.com/new$rest", 301)
    );
    let c = accepted(&t, "shop", "x");
    assert!(c[0].ok);
    assert!(
        c[0].message.contains("headers matches are not supported"),
        "{}",
        c[0].message
    );
    assert!(c[0].message.contains("RegularExpression"));
    assert!(c[0].message.contains("ExtensionRef"));
}

#[test]
fn older_routes_win_conflicts() {
    let spec =
        json!({"parentRefs": [parent()], "rules": [{"backendRefs": [{"name": "a", "port": 80}]}]});
    let mut newer = route("shop", "newer", spec.clone());
    newer["metadata"]["creationTimestamp"] = json!("2026-06-01T00:00:00Z");
    let older = route("shop", "older", spec);
    let t = translate(&snap(vec![newer, older]), &k(), &base());
    assert_eq!(t.routes.len(), 1);
    assert_eq!(
        t.routes[0].kubernetes.as_deref(),
        Some("HTTPRoute shop/older")
    );
    assert!(
        accepted(&t, "shop", "newer")[0]
            .message
            .contains("another route already takes")
    );
}

#[test]
fn status_is_written_only_when_it_changes() {
    let r = route(
        "shop",
        "x",
        json!({"parentRefs": [parent()], "rules": [{"backendRefs": [{"name": "a", "port": 80}]}]}),
    );
    let mut s = snap(vec![r]);
    let ctl = "dwarpal.dev/gateway-controller";
    let t = translate(&s, &k(), &base());
    let patches = status_patches(&t, &s, ctl);
    assert_eq!(patches.len(), 3, "class, gateway and route");
    // Put what was written back on the objects, as the API would.
    for (path, patch) in &patches {
        let obj = if path.contains("gatewayclasses") {
            s.class.as_mut().unwrap()
        } else if path.contains("/gateways/") {
            &mut s.gateways[0]
        } else {
            &mut s.routes[0]
        };
        obj["status"] = patch["status"].clone();
    }
    // Another controller's entry is kept beside ours.
    s.routes[0]["status"]["parents"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!({"parentRef": {"name": "theirs"}, "controllerName": "example.com/x", "conditions": []}));
    let t = translate(&s, &k(), &base());
    let again = status_patches(&t, &s, ctl);
    assert!(again.is_empty(), "{again:?}");
    // A newer generation is written again, with the other entry kept.
    s.routes[0]["metadata"]["generation"] = json!(5);
    let t = translate(&s, &k(), &base());
    let again = status_patches(&t, &s, ctl);
    assert_eq!(again.len(), 1);
    let parents = again[0].1["status"]["parents"].as_array().unwrap();
    assert_eq!(parents.len(), 2);
    assert_eq!(parents[0]["controllerName"], "example.com/x");
}

#[test]
fn long_names_are_cut_with_a_hash() {
    let long = "a".repeat(80);
    let n = generated_name(&["ns", &long, "0"]);
    assert!(n.len() <= 64 && n.starts_with("k8s.ns.aaa"), "{n}");
    assert_ne!(n, generated_name(&["ns", &long, "1"]));
    assert!(crate::config::valid_name(&n));
}

type Patches = Arc<std::sync::Mutex<Vec<(String, Value)>>>;

/// A stand-in Kubernetes API on loopback: answers GETs from `objects` by
/// path and records PATCHes.
fn fake_api(objects: HashMap<String, Value>) -> (String, Patches) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let patches = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&patches);
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let mut r = BufReader::new(conn.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_err() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (method, path) = (
                parts.next().unwrap_or("").to_string(),
                parts.next().unwrap_or("").to_string(),
            );
            let mut len = 0;
            let mut auth = String::new();
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                    break;
                }
                let lower = h.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                if lower.starts_with("authorization:") {
                    auth = h.trim().to_string();
                }
            }
            let mut body = vec![0; len];
            let _ = r.read_exact(&mut body);
            let (status, answer) = if auth != "authorization: Bearer test-token" {
                (401, json!({"message": "Unauthorized"}))
            } else if method == "PATCH" {
                seen.lock().unwrap().push((
                    path.clone(),
                    serde_json::from_slice(&body).unwrap_or(Value::Null),
                ));
                (200, json!({}))
            } else {
                match objects.get(&path) {
                    Some(v) => (200, v.clone()),
                    None => (404, json!({"message": "not found"})),
                }
            };
            let text = answer.to_string();
            let _ = write!(
                conn,
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, patches)
}

#[tokio::test]
async fn syncs_from_a_cluster_and_follows_endpoints() {
    let dir = std::env::temp_dir().join(format!("dwarpal-k8s-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let token = dir.join("token");
    std::fs::write(&token, "test-token\n").unwrap();
    let route = route(
        "shop",
        "orders",
        json!({
            "parentRefs": [parent()],
            "hostnames": ["shop.example.com"],
            "rules": [{"backendRefs": [{"name": "orders", "port": 80}]}]
        }),
    );
    let mut objects = HashMap::new();
    objects.insert(
        format!("{API}/gatewayclasses/dwarpal"),
        class("dwarpal.dev/gateway-controller"),
    );
    objects.insert(
        format!("{API}/gateways"),
        json!({"items": [gateway("All", None)]}),
    );
    objects.insert(format!("{API}/httproutes"), json!({"items": [route]}));
    objects.insert(
        "/api/v1/namespaces/shop/services/orders".into(),
        json!({"spec": {"ports": [{"name": "http", "port": 80, "targetPort": 8080}]}}),
    );
    objects.insert(
        "/apis/discovery.k8s.io/v1/namespaces/shop/endpointslices?labelSelector=kubernetes.io%2Fservice-name%3Dorders".into(),
        json!({"items": [{
            "addressType": "IPv4",
            "ports": [{"name": "http", "port": 8080}],
            "endpoints": [{"addresses": ["10.0.0.7"], "conditions": {"ready": true}},
                          {"addresses": ["10.0.0.8"], "conditions": {"ready": false}}]
        }]}),
    );
    let (url, patches) = fake_api(objects);
    let cfg = Config::from_toml(&format!(
        r#"
[server]
listen = "127.0.0.1:1"
[kubernetes]
api_url = "{url}"
token_file = "{}"
gateway_class = "dwarpal"
[[upstream]]
name = "file"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
[[route]]
name = "from-file"
path_prefix = "/file"
upstream = "file"
"#,
        token.display()
    ))
    .unwrap();
    let shared = Arc::new(Shared::new(
        crate::runtime::Runtime::build(cfg.clone()).unwrap(),
        None,
    ));
    let ctl = GatewayController {
        shared: Arc::clone(&shared),
    };
    let k = cfg.kubernetes.clone().unwrap();
    ctl.sync(&cfg, &k).await.unwrap();
    let rt = shared.current();
    let made: Vec<_> = rt
        .cfg
        .routes
        .iter()
        .filter(|r| r.kubernetes.is_some())
        .collect();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].host.as_deref(), Some("shop.example.com"));
    let lb = rt.balancers.get(&made[0].upstream).unwrap();
    let addrs: Vec<_> = lb.addrs().into_iter().map(|a| a.0.to_string()).collect();
    assert_eq!(
        addrs,
        vec!["10.0.0.7:8080"],
        "only the ready endpoint, on the target port"
    );
    let written: Vec<String> = patches
        .lock()
        .unwrap()
        .iter()
        .map(|p| p.0.clone())
        .collect();
    assert_eq!(written.len(), 3, "{written:?}");
    assert!(
        written
            .iter()
            .any(|p| p.ends_with("/namespaces/shop/httproutes/orders/status"))
    );
    // A second sync with nothing changed changes nothing.
    let before = Arc::as_ptr(&shared.current());
    let cfg2 = shared.current().cfg.clone();
    ctl.sync(&cfg2, &k).await.unwrap();
    assert_eq!(before, Arc::as_ptr(&shared.current()));
    // A bad token is an error, and the routes made before stay.
    std::fs::write(&token, "wrong").unwrap();
    assert!(ctl.sync(&cfg2, &k).await.is_err());
    assert!(shared.current().cfg.has_kubernetes_parts());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn grpc_routes_become_http2_routes() {
    let mut sn = snap(Vec::new());
    sn.grpc_routes = vec![route(
        "shop",
        "greeter",
        json!({
            "parentRefs": [parent()],
            "hostnames": ["grpc.shop.test"],
            "rules": [
                {
                    "matches": [
                        {"method": {"service": "helloworld.Greeter", "method": "SayHello"}},
                        {"method": {"service": "helloworld.Admin"}},
                        {"method": {"type": "RegularExpression", "service": "x.*"}},
                        {"method": {"method": "Alone"}},
                        {"headers": [{"name": "x-a", "value": "1"}]}
                    ],
                    "filters": [{"type": "RequestHeaderModifier",
                                 "requestHeaderModifier": {"set": [{"name": "x-via", "value": "gw"}]}}],
                    "backendRefs": [{"name": "greeter", "port": 50051}]
                },
                {"backendRefs": [{"name": "greeter", "port": 50051}]}
            ]
        }),
    )];
    // The same Service from an HTTPRoute keeps an HTTP/1.1 upstream.
    sn.routes = vec![route(
        "shop",
        "greeter",
        json!({
            "parentRefs": [parent()],
            "rules": [{"matches": [{"path": {"type": "PathPrefix", "value": "/web"}}],
                       "backendRefs": [{"name": "greeter", "port": 50051}]}]
        }),
    )];
    let t = translate(&sn, &k(), &base());
    let grpc: Vec<&RouteConfig> = t
        .routes
        .iter()
        .filter(|r| r.kubernetes.as_deref() == Some("GRPCRoute shop/greeter"))
        .collect();
    assert_eq!(grpc.len(), 3, "{:?}", t.grpc_routes_status);
    let exact = grpc.iter().find(|r| r.path_exact).unwrap();
    assert_eq!(exact.path_prefix, "/helloworld.Greeter/SayHello");
    assert_eq!(exact.host.as_deref(), Some("grpc.shop.test"));
    assert!(
        exact.name.starts_with("k8s.grpc.shop.greeter."),
        "{}",
        exact.name
    );
    assert!(exact.request_headers.is_some());
    assert!(
        grpc.iter()
            .any(|r| r.path_prefix == "/helloworld.Admin/" && !r.path_exact)
    );
    assert!(grpc.iter().any(|r| r.path_prefix == "/" && !r.path_exact));
    let up = t
        .upstreams
        .iter()
        .find(|u| u.name == exact.upstream)
        .unwrap();
    assert!(up.http2);
    let web = t
        .routes
        .iter()
        .find(|r| r.kubernetes.as_deref() == Some("HTTPRoute shop/greeter"))
        .unwrap();
    assert_ne!(web.upstream, exact.upstream);
    assert!(
        !t.upstreams
            .iter()
            .find(|u| u.name == web.upstream)
            .unwrap()
            .http2
    );

    // Status: taken in part, naming what was left out; written to the
    // GRPCRoute.
    let st = &t.grpc_routes_status[&("shop".to_string(), "greeter".to_string())];
    let msg = &st.parents[0].1[0].message;
    assert!(msg.contains("RegularExpression"), "{msg}");
    assert!(msg.contains("without a service"), "{msg}");
    assert!(msg.contains("headers matches"), "{msg}");
    let patches = status_patches(&t, &sn, "dwarpal.dev/gateway-controller");
    assert!(
        patches
            .iter()
            .any(|(p, _)| p.ends_with("/namespaces/shop/grpcroutes/greeter/status"))
    );
    assert!(
        patches
            .iter()
            .any(|(p, _)| p.ends_with("/namespaces/shop/httproutes/greeter/status"))
    );
}

#[test]
fn grpc_method_matches() {
    let m = |v: Value| grpc_match(&v);
    assert_eq!(m(json!({})), Ok(("/".into(), false)));
    assert_eq!(
        m(json!({"method": {"service": "a.B", "method": "C"}})),
        Ok(("/a.B/C".into(), true))
    );
    assert_eq!(
        m(json!({"method": {"service": "a.B"}})),
        Ok(("/a.B/".into(), false))
    );
    assert!(m(json!({"method": {"service": "a B"}})).is_err());
    assert!(m(json!({"method": {"type": "RegularExpression", "service": "a"}})).is_err());
}
