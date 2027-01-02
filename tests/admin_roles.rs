// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Roles in the admin API: what each role may change, per project and on
//! all projects, what project-scoped users see, managing users, the audit
//! history, and sign-in through a stand-in OpenID Connect provider.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use dwarpal::admin::{AdminApp, AdminRequest, AdminResponse};
use dwarpal::auth;
use dwarpal::config::Config;
use dwarpal::runtime::{Runtime, Shared};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

const ADMIN: &str = "roles-admin-token";

/// One personal token per test user, named after the user.
fn tok(user: &str) -> String {
    format!("tok-{user}")
}

fn config(extra_admin: &str) -> String {
    let user = |email: &str, rest: &str| {
        format!(
            "[[admin.user]]\nemail = \"{email}\"\ntoken_sha256 = \"{}\"\n{rest}\n",
            auth::hash_key_hex(&tok(email.split('@').next().unwrap()))
        )
    };
    format!(
        r#"
[server]
listen = "127.0.0.1:1"

[admin]
listen = "127.0.0.1:2"
token_sha256 = "{admin}"
{extra_admin}
{owner}{payadmin}{payeditor}{websec}{auditor}{viewer}{mixed}
[[project]]
name = "pay"
[[project]]
name = "web"

[[upstream]]
name = "pay-up"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0
[[upstream]]
name = "web-up"
targets = ["127.0.0.1:9"]
health_check_interval_secs = 0

[[route]]
name = "charge"
path_prefix = "/charge"
upstream = "pay-up"
project = "pay"
auth = "api_key"
[[route]]
name = "home"
path_prefix = "/home"
upstream = "web-up"
project = "web"
auth = "api_key"
[[route]]
name = "loose"
path_prefix = "/loose"
upstream = "web-up"

[[api_key]]
name = "pay-key"
key_sha256 = "{k1}"
routes = ["charge"]
[[api_key]]
name = "web-key"
key_sha256 = "{k2}"
routes = ["home"]
"#,
        admin = auth::hash_key_hex(ADMIN),
        owner = user("olga@example.com", "role = \"owner\""),
        payadmin = user("pam@example.com", "projects = { pay = \"admin\" }"),
        payeditor = user("ed@example.com", "projects = { pay = \"editor\" }"),
        websec = user("sam@example.com", "projects = { web = \"security\" }"),
        auditor = user("aud@example.com", "role = \"auditor\""),
        viewer = user("vic@example.com", "role = \"viewer\""),
        mixed = user(
            "max@example.com",
            "role = \"viewer\"\nprojects = { web = \"editor\" }"
        ),
        k1 = auth::hash_key_hex("k1"),
        k2 = auth::hash_key_hex("k2"),
    )
}

fn app_with(extra_admin: &str) -> AdminApp {
    let cfg = Config::from_toml(&config(extra_admin)).unwrap();
    AdminApp::new(Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None)))
}

fn app() -> AdminApp {
    app_with("")
}

async fn call(a: &AdminApp, token: &str, method: &str, path: &str, body: Value) -> AdminResponse {
    // Boxed, as a spawned connection's future is: `#[tokio::test]` keeps
    // the test's future on the test thread's 2 MiB stack, and an unboxed
    // handler future in it overflows that in debug builds.
    Box::pin(a.handle(AdminRequest {
        method: method.into(),
        path: path.into(),
        authorization: Some(format!("Bearer {token}")),
        if_match: None,
        client_ip: "10.0.0.1".into(),
        body: if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
    }))
    .await
}

fn json_of(r: &AdminResponse) -> Value {
    serde_json::from_slice(&r.body).unwrap_or(Value::Null)
}

fn route(name: &str, upstream: &str, project: &str) -> Value {
    json!({ "name": name, "path_prefix": format!("/{name}"), "upstream": upstream, "project": project })
}

#[tokio::test]
async fn me_lists_role_and_permissions() {
    let a = app();
    let r = call(&a, &tok("pam"), "GET", "/api/me", Value::Null).await;
    assert_eq!(r.status, 200);
    let v = json_of(&r);
    assert_eq!(v["who"], "pam@example.com");
    assert_eq!(v["role"], Value::Null);
    assert_eq!(v["projects"]["pay"], "admin");
    assert!(
        v["permissions"]["projects"]["pay"]
            .as_array()
            .unwrap()
            .contains(&json!("access"))
    );
    assert!(v["permissions"]["projects"].get("web").is_none());

    let v = json_of(&call(&a, ADMIN, "GET", "/api/me", Value::Null).await);
    assert_eq!(v["role"], "owner");
    assert!(
        v["permissions"]["all"]
            .as_array()
            .unwrap()
            .contains(&json!("gateway"))
    );

    let r = call(&a, "nope", "GET", "/api/me", Value::Null).await;
    assert_eq!(r.status, 401);
}

#[tokio::test]
async fn editors_change_routes_only_in_their_project() {
    let a = app();
    let ed = tok("ed");
    let r = call(
        &a,
        &ed,
        "PUT",
        "/api/routes/charge",
        route("charge", "pay-up", "pay"),
    )
    .await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    // A new route in their project.
    let r = call(
        &a,
        &ed,
        "PUT",
        "/api/routes/refund",
        route("refund", "pay-up", "pay"),
    )
    .await;
    assert_eq!(r.status, 200);
    // Not in another project, nor moving a route there, nor in no project.
    for (name, project) in [("home", "web"), ("charge", "web"), ("x", "")] {
        let r = call(
            &a,
            &ed,
            "PUT",
            &format!("/api/routes/{name}"),
            route(name, "pay-up", project),
        )
        .await;
        assert_eq!(r.status, 403, "{name} -> {project}");
    }
    let r = call(&a, &ed, "DELETE", "/api/routes/home", Value::Null).await;
    assert_eq!(r.status, 403);
    // Upstreams used only by their project, and brand-new ones.
    let up =
        |n: &str| json!({ "name": n, "targets": ["127.0.0.1:9"], "health_check_interval_secs": 0 });
    assert_eq!(
        call(&a, &ed, "PUT", "/api/upstreams/pay-up", up("pay-up"))
            .await
            .status,
        200
    );
    assert_eq!(
        call(&a, &ed, "PUT", "/api/upstreams/new-up", up("new-up"))
            .await
            .status,
        200
    );
    assert_eq!(
        call(&a, &ed, "PUT", "/api/upstreams/web-up", up("web-up"))
            .await
            .status,
        403
    );
    // Editors don't manage keys, policies or the gateway.
    let r = call(
        &a,
        &ed,
        "POST",
        "/api/keys",
        json!({ "name": "n", "routes": ["charge"] }),
    )
    .await;
    assert_eq!(r.status, 403);
    assert_eq!(
        call(&a, &ed, "POST", "/api/reload", Value::Null)
            .await
            .status,
        403
    );
    assert_eq!(
        call(&a, &ed, "PUT", "/api/attacks", json!({})).await.status,
        403
    );
}

#[tokio::test]
async fn project_admins_manage_keys_and_people_in_their_project() {
    let a = app();
    let pam = tok("pam");
    let r = call(
        &a,
        &pam,
        "POST",
        "/api/keys",
        json!({ "name": "pay2", "routes": ["charge"] }),
    )
    .await;
    assert_eq!(r.status, 200);
    // A key for every route, or another project's, is not theirs to make.
    let r = call(
        &a,
        &pam,
        "POST",
        "/api/keys",
        json!({ "name": "all", "routes": [] }),
    )
    .await;
    assert_eq!(r.status, 403);
    let r = call(
        &a,
        &pam,
        "PUT",
        "/api/keys/web-key",
        json!({ "routes": ["charge"] }),
    )
    .await;
    assert_eq!(r.status, 403, "taking over another project's key");
    let r = call(
        &a,
        &pam,
        "PUT",
        "/api/keys/pay-key",
        json!({ "routes": ["charge", "home"] }),
    )
    .await;
    assert_eq!(r.status, 403, "widening a key into another project");

    // People: a role on their project, yes; on another or all projects, no.
    let put = |email: &str, v: Value| (format!("/api/users/{email}"), v);
    let (p, v) = put(
        "new@example.com",
        json!({ "name": "New", "projects": { "pay": "viewer" } }),
    );
    assert_eq!(call(&a, &pam, "PUT", &p, v).await.status, 200);
    let (p, v) = put(
        "new2@example.com",
        json!({ "projects": { "web": "viewer" } }),
    );
    assert_eq!(call(&a, &pam, "PUT", &p, v).await.status, 403);
    let (p, v) = put("new3@example.com", json!({ "role": "viewer" }));
    assert_eq!(call(&a, &pam, "PUT", &p, v).await.status, 403);
    let (p, v) = put(
        "pam@example.com",
        json!({ "projects": { "pay": "admin", "web": "admin" } }),
    );
    assert_eq!(
        call(&a, &pam, "PUT", &p, v).await.status,
        403,
        "no raising yourself"
    );
    // They see only people on their projects.
    let users = json_of(&call(&a, &pam, "GET", "/api/users", Value::Null).await);
    let emails: Vec<&str> = users
        .as_array()
        .unwrap()
        .iter()
        .map(|u| u["email"].as_str().unwrap())
        .collect();
    assert!(emails.contains(&"new@example.com") && emails.contains(&"ed@example.com"));
    assert!(!emails.contains(&"sam@example.com") && !emails.contains(&"olga@example.com"));
    assert!(users.to_string().find("token_sha256").is_none());
    // And may take one away.
    assert_eq!(
        call(
            &a,
            &pam,
            "DELETE",
            "/api/users/new@example.com",
            Value::Null
        )
        .await
        .status,
        200
    );
    assert_eq!(
        call(
            &a,
            &pam,
            "DELETE",
            "/api/users/sam@example.com",
            Value::Null
        )
        .await
        .status,
        403
    );
}

#[tokio::test]
async fn security_role_manages_policy_not_routes() {
    let a = app();
    let sam = tok("sam");
    assert_eq!(
        call(
            &a,
            &sam,
            "PUT",
            "/api/routes/home",
            route("home", "web-up", "web")
        )
        .await
        .status,
        403
    );
    // Attack settings are gateway-wide, so a project's Security role is not enough.
    assert_eq!(
        call(&a, &sam, "PUT", "/api/attacks", json!({}))
            .await
            .status,
        403
    );
    assert_eq!(
        call(
            &a,
            &sam,
            "POST",
            "/api/attacks/blocks",
            json!({ "ip": "1.2.3.4" })
        )
        .await
        .status,
        403
    );
    // Their project's policy, yes; another's or the global one, no.
    let r = call(&a, &sam, "PUT", "/api/policies/projects/web", json!({})).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    assert_eq!(
        call(&a, &sam, "PUT", "/api/policies/projects/pay", json!({}))
            .await
            .status,
        403
    );
    assert_eq!(
        call(&a, &sam, "PUT", "/api/policies/global", json!({}))
            .await
            .status,
        403
    );
    assert_eq!(
        call(
            &a,
            &tok("ed"),
            "PUT",
            "/api/policies/projects/pay",
            json!({})
        )
        .await
        .status,
        403
    );
    // An Owner may.
    let r = call(&a, &tok("olga"), "DELETE", "/api/attacks", Value::Null).await;
    assert_eq!(r.status, 200);
}

#[tokio::test]
async fn read_only_roles_change_nothing() {
    let a = app();
    for who in ["vic", "aud"] {
        let t = tok(who);
        assert_eq!(
            call(&a, &t, "GET", "/api/config", Value::Null).await.status,
            200
        );
        let r = call(
            &a,
            &t,
            "PUT",
            "/api/routes/charge",
            route("charge", "pay-up", "pay"),
        )
        .await;
        assert_eq!(r.status, 403, "{who}");
        assert_eq!(
            call(&a, &t, "DELETE", "/api/keys/pay-key", Value::Null)
                .await
                .status,
            403
        );
        assert_eq!(
            call(
                &a,
                &t,
                "PUT",
                "/api/users/x@example.com",
                json!({ "role": "viewer" })
            )
            .await
            .status,
            403
        );
    }
    // Only the Auditor sees the history.
    assert_eq!(
        call(&a, &tok("vic"), "GET", "/api/audit", Value::Null)
            .await
            .status,
        403
    );
    assert_eq!(
        call(&a, &tok("aud"), "GET", "/api/audit", Value::Null)
            .await
            .status,
        200
    );
}

#[tokio::test]
async fn a_role_on_all_projects_adds_to_project_roles() {
    let a = app();
    let max = tok("max");
    assert_eq!(
        call(
            &a,
            &max,
            "PUT",
            "/api/routes/home",
            route("home", "web-up", "web")
        )
        .await
        .status,
        200
    );
    assert_eq!(
        call(
            &a,
            &max,
            "PUT",
            "/api/routes/charge",
            route("charge", "pay-up", "pay")
        )
        .await
        .status,
        403
    );
    // A Viewer on all projects sees everything.
    let cfg = json_of(&call(&a, &max, "GET", "/api/config", Value::Null).await);
    assert_eq!(cfg["routes"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn project_users_see_only_their_projects_basic_users() {
    let pw = auth::hash_password_with("pw", b"0123456789abcdef", auth::MIN_ITERATIONS);
    let users = format!(
        "[[basic_auth_user]]\nname = \"pay-user\"\npassword_hash = \"{pw}\"\nroutes = [\"charge\"]\n\
         [[basic_auth_user]]\nname = \"web-user\"\npassword_hash = \"{pw}\"\nroutes = [\"home\"]\n\
         [[basic_auth_user]]\nname = \"any-user\"\npassword_hash = \"{pw}\"\n"
    );
    let cfg = Config::from_toml(&(config("") + &users)).unwrap();
    let a = AdminApp::new(Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None)));
    let names = |cfg: &Value| -> Vec<String> {
        cfg["basic_auth_users"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap().to_string())
            .collect()
    };
    // A user scoped to every route belongs to no one project.
    let ed = json_of(&call(&a, &tok("ed"), "GET", "/api/config", Value::Null).await);
    assert_eq!(names(&ed), ["pay-user"]);
    let olga = json_of(&call(&a, &tok("olga"), "GET", "/api/config", Value::Null).await);
    assert_eq!(names(&olga), ["pay-user", "web-user", "any-user"]);
    assert!(!olga.to_string().contains("pbkdf2"));
}

#[tokio::test]
async fn project_users_see_only_their_projects() {
    let a = app();
    let cfg = json_of(&call(&a, &tok("ed"), "GET", "/api/config", Value::Null).await);
    let names = |k: &str| -> Vec<String> {
        cfg[k]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names("routes"), ["charge"]);
    assert_eq!(names("upstreams"), ["pay-up"]);
    assert_eq!(names("projects"), ["pay"]);
    assert_eq!(names("api_keys"), ["pay-key"]);
    let stats = json_of(&call(&a, &tok("ed"), "GET", "/api/stats", Value::Null).await);
    assert!(
        stats["routes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["route"] == "charge")
    );
}

#[tokio::test]
async fn projects_owners_and_users() {
    let a = app();
    let pam = tok("pam");
    // A project Admin edits their project but cannot make or delete one.
    assert_eq!(
        call(
            &a,
            &pam,
            "PUT",
            "/api/projects/pay",
            json!({ "name": "pay", "description": "Payments" })
        )
        .await
        .status,
        200
    );
    assert_eq!(
        call(
            &a,
            &pam,
            "PUT",
            "/api/projects/new",
            json!({ "name": "new" })
        )
        .await
        .status,
        403
    );
    assert_eq!(
        call(&a, &pam, "DELETE", "/api/projects/web", Value::Null)
            .await
            .status,
        403
    );
    // An Owner can make other Owners, but the last Owner stays.
    let olga = tok("olga");
    let r = call(
        &a,
        &olga,
        "PUT",
        "/api/users/olga@example.com",
        json!({ "role": "viewer" }),
    )
    .await;
    assert_eq!(r.status, 409);
    let r = call(
        &a,
        &olga,
        "PUT",
        "/api/users/o2@example.com",
        json!({ "role": "owner" }),
    )
    .await;
    assert_eq!(r.status, 200);
    // Owner only on all projects.
    let r = call(
        &a,
        &olga,
        "PUT",
        "/api/users/o3@example.com",
        json!({ "projects": { "pay": "owner" } }),
    )
    .await;
    assert_eq!(r.status, 400);
    // Deleting a project takes its roles away; a user left with none goes.
    assert_eq!(
        call(&a, &olga, "DELETE", "/api/routes/charge", Value::Null)
            .await
            .status,
        400,
        "pay-key needs it"
    );
    assert_eq!(
        call(&a, &olga, "DELETE", "/api/keys/pay-key", Value::Null)
            .await
            .status,
        200
    );
    assert_eq!(
        call(&a, &olga, "DELETE", "/api/routes/charge", Value::Null)
            .await
            .status,
        200
    );
    assert_eq!(
        call(&a, &olga, "DELETE", "/api/projects/pay", Value::Null)
            .await
            .status,
        200
    );
    let users = json_of(&call(&a, &olga, "GET", "/api/users", Value::Null).await);
    assert!(!users.to_string().contains("pam@example.com"));
    // So their token no longer works.
    assert_eq!(
        call(&a, &pam, "GET", "/api/me", Value::Null).await.status,
        401
    );
}

#[tokio::test]
async fn the_audit_history_names_who_did_what() {
    let a = app();
    let r = call(
        &a,
        &tok("ed"),
        "PUT",
        "/api/routes/charge",
        route("charge", "pay-up", "pay"),
    )
    .await;
    assert_eq!(r.status, 200);
    let r = call(&a, &tok("ed"), "DELETE", "/api/routes/home", Value::Null).await;
    assert_eq!(r.status, 403);
    let log = json_of(&call(&a, &tok("aud"), "GET", "/api/audit", Value::Null).await);
    let log = log.as_array().unwrap();
    assert!(log.iter().any(|e| e["user"] == "ed@example.com"
        && e["action"] == "put_route"
        && e["target"] == "charge"
        && e["ok"] == true));
    assert!(
        log.iter()
            .any(|e| e["user"] == "ed@example.com" && e["action"] == "denied" && e["ok"] == false)
    );
    // A project Admin sees only their projects' history.
    let mine = json_of(&call(&a, &tok("pam"), "GET", "/api/audit", Value::Null).await);
    assert!(
        mine.as_array()
            .unwrap()
            .iter()
            .all(|e| e["projects"].as_array().unwrap().contains(&json!("pay")))
    );
}

#[tokio::test]
async fn the_history_is_a_hash_chain_all_project_auditors_can_check() {
    let a = app();
    let r = call(
        &a,
        &tok("ed"),
        "PUT",
        "/api/routes/chained",
        route("chained", "pay-up", "pay"),
    )
    .await;
    assert_eq!(r.status, 200);
    let log = json_of(&call(&a, &tok("aud"), "GET", "/api/audit", Value::Null).await);
    let newest = &log.as_array().unwrap()[0];
    assert!(newest["seq"].as_u64().unwrap() >= 1);
    assert_eq!(newest["hash"].as_str().unwrap().len(), 64);
    assert_eq!(newest["prev"].as_str().unwrap().len(), 64);

    let v = json_of(&call(&a, &tok("aud"), "GET", "/api/audit/verify", Value::Null).await);
    assert_eq!(v["report"]["status"], "intact", "{v}");
    assert!(v["report"]["entries"].as_u64().unwrap() >= 1);
    assert_eq!(v["file"], false);

    let r = call(&a, &tok("aud"), "GET", "/api/audit/export", Value::Null).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.content_type, "application/x-ndjson");
    let text = String::from_utf8(r.body).unwrap();
    assert_eq!(
        dwarpal::audit::verify(text.lines(), None, None).status,
        "intact"
    );

    // A project Admin sees their projects' history but not the whole
    // chain, which holds every project's entries.
    for path in ["/api/audit/verify", "/api/audit/export"] {
        assert_eq!(
            call(&a, &tok("pam"), "GET", path, Value::Null).await.status,
            403
        );
        assert_eq!(
            call(&a, &tok("vic"), "GET", path, Value::Null).await.status,
            403
        );
    }
}

// ---- sign-in through a stand-in OpenID Connect provider ------------------

/// A tiny OIDC provider: discovery, keys and a token endpoint that hands
/// out an ID token for `email` with whatever nonce the last authorize URL
/// carried.
struct Provider {
    url: String,
    nonce: Arc<Mutex<String>>,
}

fn sign(key: &Ed25519KeyPair, claims: Value) -> String {
    let h = URL_SAFE_NO_PAD.encode(json!({ "alg": "EdDSA", "kid": "k1" }).to_string());
    let c = URL_SAFE_NO_PAD.encode(claims.to_string());
    let msg = format!("{h}.{c}");
    let sig = URL_SAFE_NO_PAD.encode(key.sign(msg.as_bytes()).as_ref());
    format!("{msg}.{sig}")
}

fn start_provider(email: &'static str, client_id: &'static str) -> Provider {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let x = URL_SAFE_NO_PAD.encode(key.public_key().as_ref());
    let nonce = Arc::new(Mutex::new(String::new()));
    let (u, n) = (url.clone(), nonce.clone());
    thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            // Head, then the body by content-length.
            loop {
                let n = s.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let text = String::from_utf8_lossy(&buf).to_string();
            let path = text.split_whitespace().nth(1).unwrap_or("").to_string();
            let body = match path.as_str() {
                "/.well-known/openid-configuration" => json!({
                    "issuer": u,
                    "authorization_endpoint": format!("{u}/authorize"),
                    "token_endpoint": format!("{u}/token"),
                    "jwks_uri": format!("{u}/jwks"),
                }),
                "/jwks" => {
                    json!({ "keys": [{ "kty": "OKP", "crv": "Ed25519", "kid": "k1", "x": x }] })
                }
                "/token" => {
                    assert!(text.contains("grant_type=authorization_code"));
                    assert!(text.contains("code=the-code"));
                    assert!(text.contains("code_verifier="));
                    assert!(text.contains("client_secret=s3cret"));
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_secs();
                    json!({ "id_token": sign(&key, json!({
                        "iss": u, "aud": client_id, "sub": "123", "email": email,
                        "email_verified": true, "name": "Pam", "nonce": *n.lock().unwrap(),
                        "iat": now, "exp": now + 300,
                    })) })
                }
                _ => json!({}),
            }
            .to_string();
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    Provider { url, nonce }
}

fn sso_app(p: &Provider) -> AdminApp {
    let secret = std::env::temp_dir().join(format!("dwarpal-sso-secret-{}", std::process::id()));
    std::fs::write(&secret, "s3cret\n").unwrap();
    app_with(&format!(
        "[admin.sso]\nlabel = \"Test SSO\"\nissuer = \"{}\"\nclient_id = \"dash\"\nclient_secret_file = \"{}\"\nredirect_url = \"http://127.0.0.1:2/auth/callback\"\n",
        p.url,
        secret.display()
    ))
}

async fn page(a: &AdminApp, path: &str) -> AdminResponse {
    a.handle(AdminRequest {
        method: "GET".into(),
        path: path.into(),
        authorization: None,
        if_match: None,
        client_ip: "10.0.0.9".into(),
        body: Vec::new(),
    })
    .await
}

fn param(url: &str, key: &str) -> String {
    dwarpal::sso::query_param(url.split_once('?').unwrap().1, key).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_through_the_provider() {
    let p = start_provider("pam@example.com", "dash");
    let a = sso_app(&p);
    let info = json_of(&page(&a, "/auth/info").await);
    assert_eq!(info["sso"]["label"], "Test SSO");

    let r = page(&a, "/auth/login").await;
    assert_eq!(r.status, 302);
    let to = r.location.unwrap();
    assert!(to.starts_with(&format!("{}/authorize?", p.url)));
    assert_eq!(param(&to, "client_id"), "dash");
    assert_eq!(param(&to, "code_challenge_method"), "S256");
    assert_eq!(
        param(&to, "redirect_uri"),
        "http://127.0.0.1:2/auth/callback"
    );
    *p.nonce.lock().unwrap() = param(&to, "nonce");
    let state = param(&to, "state");

    // A forged state gets nowhere.
    let r = page(&a, "/auth/callback?code=the-code&state=forged").await;
    assert!(r.location.unwrap().starts_with("/#signin-error="));

    let r = page(
        &a,
        &format!(
            "/auth/callback?code=the-code&state={}",
            dwarpal::sso::enc(&state)
        ),
    )
    .await;
    let to = r.location.unwrap();
    let session = to
        .strip_prefix("/#session=")
        .unwrap_or_else(|| panic!("{to}"));
    let me = json_of(&call(&a, session, "GET", "/api/me", Value::Null).await);
    assert_eq!(me["who"], "pam@example.com");
    assert_eq!(me["via"], "sso");

    // The same state works once.
    let r = page(
        &a,
        &format!(
            "/auth/callback?code=the-code&state={}",
            dwarpal::sso::enc(&state)
        ),
    )
    .await;
    assert!(r.location.unwrap().starts_with("/#signin-error="));

    // Signing out ends the session.
    assert_eq!(
        call(&a, session, "POST", "/api/logout", Value::Null)
            .await
            .status,
        200
    );
    assert_eq!(
        call(&a, session, "GET", "/api/me", Value::Null)
            .await
            .status,
        401
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_not_listed_cannot_sign_in() {
    let p = start_provider("stranger@example.com", "dash");
    let a = sso_app(&p);
    let to = page(&a, "/auth/login").await.location.unwrap();
    *p.nonce.lock().unwrap() = param(&to, "nonce");
    let state = param(&to, "state");
    let r = page(
        &a,
        &format!(
            "/auth/callback?code=the-code&state={}",
            dwarpal::sso::enc(&state)
        ),
    )
    .await;
    let to = r.location.unwrap();
    assert!(to.starts_with("/#signin-error="), "{to}");
    assert!(dwarpal::sso::dec(&to).contains("no access"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_for_another_client_is_refused() {
    let p = start_provider("pam@example.com", "someone-else");
    let a = sso_app(&p);
    let to = page(&a, "/auth/login").await.location.unwrap();
    *p.nonce.lock().unwrap() = param(&to, "nonce");
    let state = param(&to, "state");
    let r = page(
        &a,
        &format!(
            "/auth/callback?code=the-code&state={}",
            dwarpal::sso::enc(&state)
        ),
    )
    .await;
    assert!(r.location.unwrap().starts_with("/#signin-error="));
}

#[test]
fn bad_user_entries_are_refused() {
    let base = |users: &str| {
        format!(
            "[server]\nlisten = \"127.0.0.1:1\"\n[admin]\nlisten = \"127.0.0.1:2\"\ntoken_sha256 = \"{}\"\n{users}\n[[project]]\nname = \"pay\"\n",
            auth::hash_key_hex(ADMIN)
        )
    };
    assert!(
        Config::from_toml(&base(
            "[[admin.user]]\nemail = \"a@example.com\"\nrole = \"viewer\""
        ))
        .is_ok()
    );
    for bad in [
        "[[admin.user]]\nemail = \"not-an-email\"\nrole = \"viewer\"",
        "[[admin.user]]\nemail = \"a@example.com\"",
        "[[admin.user]]\nemail = \"a@example.com\"\nprojects = { nope = \"viewer\" }",
        "[[admin.user]]\nemail = \"a@example.com\"\nprojects = { pay = \"owner\" }",
        "[[admin.user]]\nemail = \"a@example.com\"\nrole = \"root\"",
        "[[admin.user]]\nemail = \"a@example.com\"\nrole = \"viewer\"\n[[admin.user]]\nemail = \"A@example.com\"\nrole = \"viewer\"",
        "[admin.sso]\nissuer = \"http://accounts.example.com\"\nclient_id = \"c\"\nclient_secret_file = \"/s\"\nredirect_url = \"https://a.example.com/auth/callback\"",
        "[admin.sso]\nissuer = \"https://accounts.example.com\"\nclient_id = \"c\"\nclient_secret_file = \"/s\"\nredirect_url = \"https://a.example.com/\"",
    ] {
        assert!(Config::from_toml(&base(bad)).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn ext_auth_routes_are_route_work_and_the_config_hides_header_files() {
    let dir = std::env::temp_dir().join(format!("dwarpal-roles-ext-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let token = dir.join("token");
    std::fs::write(&token, "gateway-token").unwrap();
    let a = app_with(&format!(
        "[[ext_auth]]\nname = \"idp\"\nurl = \"http://127.0.0.1:9/check\"\nconsumer_header = \"x-user\"\nheader_files = {{ x-gateway-token = \"{}\" }}\n",
        token.display()
    ));
    let mut body = route("charge", "pay-up", "pay");
    body["auth"] = json!("ext");
    body["ext_auth"] = json!("idp");
    // A project Editor sets its own route to ask the service, as for the
    // other sign-in kinds; a Viewer may not.
    assert_eq!(
        call(&a, &tok("vic"), "PUT", "/api/routes/charge", body.clone())
            .await
            .status,
        403
    );
    assert_eq!(
        call(&a, &tok("ed"), "PUT", "/api/routes/charge", body.clone())
            .await
            .status,
        200
    );
    body["ext_auth"] = json!("nope");
    let r = call(&a, &tok("ed"), "PUT", "/api/routes/charge", body).await;
    assert_eq!(r.status, 400);
    let cfg = json_of(&call(&a, &tok("ed"), "GET", "/api/config", Value::Null).await);
    let charge = cfg["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "charge")
        .unwrap()
        .clone();
    assert_eq!(
        (charge["auth"].as_str(), charge["ext_auth"].as_str()),
        (Some("ext"), Some("idp"))
    );
    let svc = &cfg["ext_auth"][0];
    assert_eq!(svc["name"], "idp");
    assert_eq!(svc["consumer_header"], "x-user");
    assert_eq!(svc["header_files"], json!(["x-gateway-token"]));
    assert!(!cfg.to_string().contains(&token.display().to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn oauth_routes_are_route_work_and_the_config_hides_the_client_secret() {
    let dir = std::env::temp_dir().join(format!("dwarpal-roles-oauth-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let secret = dir.join("client-secret");
    std::fs::write(&secret, "very-secret-client-value").unwrap();
    let a = app_with(&format!(
        "[[oauth_introspection]]\nname = \"kc\"\nurl = \"http://127.0.0.1:9/introspect\"\nclient_id = \"gateway\"\nclient_secret_file = \"{}\"\nrequired_scopes = [\"orders\"]\nforward_claims = {{ sub = \"x-user-id\" }}\n",
        secret.display()
    ));
    let mut body = route("charge", "pay-up", "pay");
    body["auth"] = json!("oauth");
    body["oauth_introspection"] = json!("kc");
    // A project Editor sets its own route to take opaque tokens, as for
    // the other sign-in kinds; a Viewer may not.
    assert_eq!(
        call(&a, &tok("vic"), "PUT", "/api/routes/charge", body.clone())
            .await
            .status,
        403
    );
    assert_eq!(
        call(&a, &tok("ed"), "PUT", "/api/routes/charge", body.clone())
            .await
            .status,
        200
    );
    body["oauth_introspection"] = json!("nope");
    let r = call(&a, &tok("ed"), "PUT", "/api/routes/charge", body.clone()).await;
    assert_eq!(r.status, 400);
    body.as_object_mut().unwrap().remove("oauth_introspection");
    let r = call(&a, &tok("ed"), "PUT", "/api/routes/charge", body).await;
    assert_eq!(r.status, 400);
    let cfg = json_of(&call(&a, &tok("ed"), "GET", "/api/config", Value::Null).await);
    let charge = cfg["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "charge")
        .unwrap()
        .clone();
    assert_eq!(
        (
            charge["auth"].as_str(),
            charge["oauth_introspection"].as_str()
        ),
        (Some("oauth"), Some("kc"))
    );
    let svc = &cfg["oauth_introspection"][0];
    assert_eq!(svc["name"], "kc");
    assert_eq!(svc["client_id"], "gateway");
    assert_eq!(svc["required_scopes"], json!(["orders"]));
    assert!(svc.get("client_secret_file").is_none(), "{svc}");
    let text = cfg.to_string();
    assert!(!text.contains(&secret.display().to_string()), "{text}");
    assert!(!text.contains("very-secret-client-value"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn maintenance_is_for_owners_and_admins_and_the_config_hides_secrets() {
    let dir = std::env::temp_dir().join(format!("dwarpal-roles-maint-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bypass = dir.join("bypass");
    std::fs::write(&bypass, "a-bypass-value-that-is-32-bytes-long").unwrap();
    let other = dir.join("other");
    std::fs::write(&other, "another-bypass-value-of-32-bytes-or-more").unwrap();
    let hmac = dir.join("hmac");
    std::fs::write(&hmac, "an-hmac-secret-that-is-32-bytes-long!").unwrap();
    let ada = format!(
        "[[admin.user]]\nemail = \"ada@example.com\"\ntoken_sha256 = \"{}\"\nrole = \"admin\"\n",
        auth::hash_key_hex(&tok("ada"))
    );
    let extra = format!(
        r#"
[[route]]
name = "signed"
path_prefix = "/signed"
upstream = "pay-up"
project = "pay"
auth = "hmac"
hmac_validate_body = true

[[route]]
name = "closed"
path_prefix = "/closed"
upstream = "pay-up"
project = "pay"
[route.terminate]
retry_after_secs = 30
allow_header = {{ name = "x-tester", value_file = "{bypass}" }}

[[hmac_credential]]
name = "ci"
key_id = "ci-key"
secret_file = "{hmac}"
routes = ["signed"]

[[hmac_credential]]
name = "web-ci"
key_id = "web-key-id"
secret_file = "{hmac}"
routes = ["home"]

[maintenance]
allow_header = {{ name = "x-ops", value_file = "{bypass}" }}
"#,
        bypass = bypass.display(),
        hmac = hmac.display(),
    );
    let cfg = Config::from_toml(&(config(&ada) + &extra)).unwrap();
    let a = AdminApp::new(Arc::new(Shared::new(Runtime::build(cfg).unwrap(), None)));
    let on = json!({ "enabled": true, "retry_after_secs": 120 });

    // Only Owners and Admins on every project switch it.
    for who in ["vic", "ed", "pam", "aud", "sam"] {
        let r = call(&a, &tok(who), "POST", "/api/maintenance", on.clone()).await;
        assert_eq!(r.status, 403, "{who}");
    }
    let r = call(&a, &tok("olga"), "POST", "/api/maintenance", on.clone()).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let m = json_of(&call(&a, &tok("vic"), "GET", "/api/maintenance", Value::Null).await);
    assert_eq!(m["enabled"], true);
    assert_eq!(m["status"], 503);
    assert_eq!(m["retry_after_secs"], 120);
    assert_eq!(m["allow_header"]["name"], "x-ops");
    assert_eq!(m["allow_header"]["value_set"], true);
    assert!(m["allow_header"].get("value_file").is_none(), "{m}");
    // The bypass header's file can't be set through the API, and a bad
    // status is refused by the config check.
    let r = call(
        &a,
        &tok("olga"),
        "POST",
        "/api/maintenance",
        json!({ "enabled": true, "allow_header": { "name": "x", "value_file": "/etc/passwd" } }),
    )
    .await;
    assert_eq!(r.status, 400);
    let r = call(
        &a,
        &tok("olga"),
        "POST",
        "/api/maintenance",
        json!({ "enabled": true, "status": 42 }),
    )
    .await;
    assert_eq!(r.status, 400);
    let r = call(
        &a,
        &tok("ada"),
        "POST",
        "/api/maintenance",
        json!({ "enabled": false }),
    )
    .await;
    assert_eq!(r.status, 200);
    let m = json_of(&call(&a, &tok("ada"), "GET", "/api/maintenance", Value::Null).await);
    assert_eq!(
        (m["enabled"].as_bool(), m["retry_after_secs"].as_u64()),
        (Some(false), Some(120))
    );

    // The history names who did it, and who was refused.
    let log = json_of(&call(&a, &tok("aud"), "GET", "/api/audit", Value::Null).await);
    let log = log.as_array().unwrap();
    let has = |user: &str, action: &str, ok: bool| {
        log.iter()
            .any(|e| e["user"] == user && e["action"] == action && e["ok"] == ok)
    };
    assert!(has("olga@example.com", "maintenance_on", true), "{log:?}");
    assert!(has("ada@example.com", "maintenance_off", true), "{log:?}");
    assert!(has("vic@example.com", "denied", false), "{log:?}");

    // The config view has no secret, nor where one is kept; HMAC
    // credentials are listed by key id, per project.
    let cfg = json_of(&call(&a, &tok("olga"), "GET", "/api/config", Value::Null).await);
    let text = cfg.to_string();
    for hidden in [
        bypass.display().to_string(),
        hmac.display().to_string(),
        "value_file".into(),
        "secret_file".into(),
        "32-bytes".into(),
    ] {
        assert!(!text.contains(&hidden), "{hidden}: {text}");
    }
    let closed = cfg["routes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "closed")
        .unwrap()
        .clone();
    assert_eq!(closed["terminate"]["allow_header"]["value_set"], true);
    assert_eq!(cfg["maintenance"]["allow_header"]["value_set"], true);
    let ids = |v: &Value| -> Vec<String> {
        v["hmac_credentials"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["key_id"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(ids(&cfg), ["ci-key", "web-key-id"]);
    let ed = json_of(&call(&a, &tok("ed"), "GET", "/api/config", Value::Null).await);
    assert_eq!(ids(&ed), ["ci-key"]);

    // An Editor saves the route back as the dashboard does, without the
    // file: it stays. Naming another file needs an Owner.
    let mut body = closed.clone();
    body["terminate"]["status"] = json!(410);
    body["terminate"]["allow_header"]
        .as_object_mut()
        .unwrap()
        .remove("value_set");
    let r = call(&a, &tok("ed"), "PUT", "/api/routes/closed", body.clone()).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let mut moved = body.clone();
    moved["terminate"]["allow_header"]["value_file"] = json!(other.display().to_string());
    let r = call(&a, &tok("ed"), "PUT", "/api/routes/closed", moved.clone()).await;
    assert_eq!(r.status, 403);
    let r = call(&a, &tok("olga"), "PUT", "/api/routes/closed", moved).await;
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    // A Viewer changes no route.
    let r = call(&a, &tok("vic"), "PUT", "/api/routes/closed", body).await;
    assert_eq!(r.status, 403);
    let _ = std::fs::remove_dir_all(&dir);
}
