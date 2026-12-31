// Copyright 2026 The Dwarpal Authors
// SPDX-License-Identifier: Apache-2.0

//! Tool rules for routes that front MCP (Model Context Protocol) servers.
//!
//! An MCP client talks JSON-RPC 2.0 to its server, posting one message or a
//! batch to the server's endpoint (the Streamable HTTP transport). On an
//! `[[mcp.route]]` the gateway reads each posted body whole and looks at
//! every `tools/call` in it: the tool must be allowed for the route, not
//! denied, and allowed for the caller's key when the key has a list of its
//! own. A batch with any refused call is refused whole, with a JSON-RPC
//! error for each request in it, so no part of it runs. Everything else
//! (`initialize`, `tools/list`, notifications, answers to the server's own
//! requests, and the `GET` stream) passes untouched.
//!
//! The answer to `tools/list` is not filtered: a client may still see a
//! tool it can't call, and gets a clear error when it tries.
//!
//! The engines reach this through [`crate::llm::Llm`], which reads the body
//! and keeps the per-key call limits and counts.

use crate::config::McpRouteConfig;
use serde_json::{Value, json};
use std::collections::HashMap;

/// JSON-RPC error code for a refused tool call (in the range left for
/// servers to define).
pub const DENIED_CODE: i64 = -32003;

/// One route's rules.
#[derive(Debug)]
pub struct McpRoute {
    allow: Vec<String>,
    deny: Vec<String>,
    keys: HashMap<String, Vec<String>>,
    pub calls_per_minute: u64,
}

/// What a posted body holds, as far as the rules go.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The body may go on. `tools` are the tools it calls, in order.
    Pass { tools: Vec<String> },
    /// Some calls are refused. `body` is the JSON-RPC answer to send back;
    /// `denied` are the tools refused, `tools` every tool called.
    Deny {
        body: Vec<u8>,
        denied: Vec<String>,
        tools: Vec<String>,
    },
    /// Not JSON-RPC at all.
    Bad,
}

fn matches(list: &[String], name: &str) -> bool {
    list.iter().any(|g| crate::llm::glob(g, name))
}

impl McpRoute {
    pub fn new(c: &McpRouteConfig) -> McpRoute {
        McpRoute {
            allow: c.allow_tools.clone(),
            deny: c.deny_tools.clone(),
            keys: c.keys.clone().into_iter().collect(),
            calls_per_minute: c.calls_per_minute,
        }
    }

    /// Why `consumer` may not call `tool`, or `None` when it may.
    pub fn refusal(&self, tool: &str, consumer: Option<&str>) -> Option<String> {
        if matches(&self.deny, tool) {
            return Some(format!("tool '{tool}' is not allowed on this route"));
        }
        if !self.allow.is_empty() && !matches(&self.allow, tool) {
            return Some(format!("tool '{tool}' is not allowed on this route"));
        }
        if let Some(own) = consumer.and_then(|c| self.keys.get(c))
            && !matches(own, tool)
        {
            return Some(format!("this key may not call tool '{tool}'"));
        }
        None
    }

    /// Checks one posted body.
    pub fn check(&self, body: &[u8], consumer: Option<&str>) -> Verdict {
        let Ok(v) = serde_json::from_slice::<Value>(body) else {
            return Verdict::Bad;
        };
        let (messages, batch): (Vec<&Value>, bool) = match &v {
            Value::Array(items) if !items.is_empty() => (items.iter().collect(), true),
            Value::Object(_) => (vec![&v], false),
            _ => return Verdict::Bad,
        };
        let mut tools = Vec::new();
        let mut denied = Vec::new();
        // (id, error) for each request, so a refused batch answers all.
        let mut answers: Vec<Value> = Vec::new();
        for m in &messages {
            let Some(obj) = m.as_object() else {
                return Verdict::Bad;
            };
            let id = obj.get("id").cloned();
            let reason = if obj.get("method").and_then(Value::as_str) == Some("tools/call") {
                // A call without a name can't be checked: it counts as a
                // tool named "", which no list but an empty one allows.
                let name = obj
                    .get("params")
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let r = self.refusal(&name, consumer);
                if r.is_some() {
                    denied.push(name.clone());
                }
                tools.push(name);
                r
            } else {
                None
            };
            // Notifications and answers carry no id and get no answer.
            if let Some(id) = id
                && obj.contains_key("method")
            {
                answers.push(rpc_error(id, reason));
            }
        }
        if denied.is_empty() {
            return Verdict::Pass { tools };
        }
        let body = if batch {
            serde_json::to_vec(&answers)
        } else {
            // A single call with no id is a notification: still refused,
            // with an error that has a null id.
            let refused = format!("tool '{}' is not allowed on this route", denied[0]);
            serde_json::to_vec(
                &answers
                    .into_iter()
                    .next()
                    .unwrap_or_else(|| rpc_error(Value::Null, Some(refused))),
            )
        }
        .unwrap_or_default();
        Verdict::Deny {
            body,
            denied,
            tools,
        }
    }
}

/// A JSON-RPC error answer; `reason: None` for a request that was fine but
/// is not run because its batch was refused.
fn rpc_error(id: Value, reason: Option<String>) -> Value {
    let message =
        reason.unwrap_or_else(|| "not run: another call in this batch was refused".into());
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": DENIED_CODE, "message": message },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> McpRoute {
        McpRoute::new(&McpRouteConfig {
            route: "mcp".into(),
            allow_tools: vec!["search_*".into(), "read_file".into(), "delete_*".into()],
            deny_tools: vec!["delete_*".into()],
            keys: [("bob".to_string(), vec!["search_*".to_string()])]
                .into_iter()
                .collect(),
            calls_per_minute: 0,
        })
    }

    fn call(id: u64, tool: &str) -> String {
        format!(
            r#"{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{tool}","arguments":{{}}}}}}"#
        )
    }

    #[test]
    fn allows_denies_and_limits_by_key() {
        let r = route();
        assert_eq!(
            r.check(call(1, "search_docs").as_bytes(), Some("alice")),
            Verdict::Pass {
                tools: vec!["search_docs".into()]
            }
        );
        assert!(matches!(
            r.check(call(1, "read_file").as_bytes(), Some("alice")),
            Verdict::Pass { .. }
        ));
        // Deny wins over allow.
        let Verdict::Deny { body, denied, .. } = r.check(call(7, "delete_all").as_bytes(), None)
        else {
            panic!("allowed");
        };
        assert_eq!(denied, ["delete_all"]);
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["id"], 7);
        assert_eq!(v["error"]["code"], DENIED_CODE);
        // Not on the allow list.
        assert!(matches!(
            r.check(call(1, "run_shell").as_bytes(), None),
            Verdict::Deny { .. }
        ));
        // Bob has a list of his own.
        assert!(matches!(
            r.check(call(1, "read_file").as_bytes(), Some("bob")),
            Verdict::Deny { .. }
        ));
        assert!(matches!(
            r.check(call(1, "search_web").as_bytes(), Some("bob")),
            Verdict::Pass { .. }
        ));
        // A call with no name.
        assert!(matches!(
            r.check(br#"{"jsonrpc":"2.0","id":1,"method":"tools/call"}"#, None),
            Verdict::Deny { .. }
        ));
    }

    #[test]
    fn other_messages_pass_and_batches_are_refused_whole() {
        let r = route();
        for body in [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":3,"result":{}}"#,
        ] {
            assert_eq!(
                r.check(body.as_bytes(), None),
                Verdict::Pass { tools: vec![] },
                "{body}"
            );
        }
        let batch = format!(
            "[{},{},{}]",
            call(1, "search_a"),
            call(2, "delete_b"),
            r#"{"jsonrpc":"2.0","method":"notifications/progress"}"#
        );
        let Verdict::Deny { body, tools, .. } = r.check(batch.as_bytes(), None) else {
            panic!("allowed");
        };
        assert_eq!(tools, ["search_a", "delete_b"]);
        let v: Value = serde_json::from_slice(&body).unwrap();
        let a = v.as_array().unwrap();
        assert_eq!(a.len(), 2, "no answer for the notification");
        assert_eq!(a[0]["id"], 1);
        assert!(a[0]["error"]["message"].as_str().unwrap().contains("batch"));
        assert!(
            a[1]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("delete_b")
        );
        for bad in ["not json", "[]", "3", "[1]"] {
            assert_eq!(r.check(bad.as_bytes(), None), Verdict::Bad, "{bad}");
        }
    }
}
