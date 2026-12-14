//! `bgsng mcp` driven through stdin and stdout, the way an MCP client drives it.

use std::io::Cursor;

use bgsng::ctx::{Captured, Ctx};
use httpmock::Method::GET;
use httpmock::MockServer;
use serde_json::{Value, json};

const TOKEN: &str = "t0k-secret";

fn initialize(version: &str, capabilities: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": version,
        "capabilities": capabilities,
        "clientInfo": {"name": "test", "version": "1"}
    }})
}

fn init() -> Value {
    initialize("2025-06-18", json!({}))
}

fn call(id: u64, name: &str, args: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": args}})
}

/// Runs `bgsng mcp <extra>` with `lines` on stdin and returns the exit code and every
/// stdout line parsed as JSON. A line that is not JSON fails the test: stdout must
/// carry nothing but protocol messages.
fn session_raw(
    extra: &[&str],
    stdin: String,
    setup: impl FnOnce(&mut Ctx),
) -> (i32, Vec<Value>, Captured) {
    let (mut ctx, cap) = Ctx::for_test();
    ctx.stdin = Box::new(Cursor::new(stdin.into_bytes()));
    setup(&mut ctx);
    let mut args = vec!["bgsng".to_string(), "mcp".to_string()];
    args.extend(extra.iter().map(|s| s.to_string()));
    let code = bgsng::run(args, &mut ctx);
    let out = cap.stdout();
    let msgs = out
        .lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("not JSON ({e}): {l:?}")))
        .collect();
    (code, msgs, cap)
}

fn session(extra: &[&str], lines: &[Value], setup: impl FnOnce(&mut Ctx)) -> Vec<Value> {
    let stdin: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let (code, msgs, _) = session_raw(extra, stdin, setup);
    assert_eq!(code, 0);
    msgs
}

/// A session against `server` with a token in the environment.
fn api_session(server: &MockServer, lines: &[Value]) -> Vec<Value> {
    let base = server.base_url();
    session(&["--base-url", &base], lines, |ctx| {
        ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
    })
}

fn response(msgs: &[Value], id: u64) -> &Value {
    msgs.iter()
        .find(|m| m["id"] == json!(id) && m.get("method").is_none())
        .unwrap_or_else(|| panic!("no response {id} in {msgs:#?}"))
}

fn result_text(msgs: &[Value], id: u64) -> (String, bool) {
    let r = &response(msgs, id)["result"];
    let text = r["content"]
        .as_array()
        .unwrap_or_else(|| panic!("no content in {r}"))
        .iter()
        .map(|c| c["text"].as_str().unwrap().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    (text, r["isError"] == json!(true))
}

#[test]
fn initialize_reports_server_and_echoes_version() {
    let msgs = session(&[], &[init()], |_| {});
    let r = &response(&msgs, 0)["result"];
    assert_eq!(r["protocolVersion"], "2025-06-18");
    assert_eq!(r["serverInfo"]["name"], "bgsng");
    assert!(r["capabilities"]["tools"].is_object(), "{r}");
    assert!(r["instructions"].is_string(), "{r}");
}

#[test]
fn unsupported_version_gets_latest() {
    let msgs = session(&[], &[initialize("1999-01-01", json!({}))], |_| {});
    assert_eq!(
        response(&msgs, 0)["result"]["protocolVersion"],
        "2025-11-25"
    );
}

#[test]
fn tools_list_has_parity_names() {
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let msgs = session(&[], &[init(), list], |_| {});
    let tools = response(&msgs, 1)["result"]["tools"]
        .as_array()
        .unwrap()
        .clone();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for name in ["orgs", "auth_login", "self_update", "errors_list"] {
        assert!(names.contains(&name), "missing {name}");
    }
    assert!(!names.contains(&"mcp"));
    assert_eq!(tools.len(), bgsng::mcp::tools::catalogue().len());
    let orgs = tools.iter().find(|t| t["name"] == "orgs").unwrap();
    assert_eq!(orgs["inputSchema"]["type"], "object");
    assert!(
        orgs["description"]
            .as_str()
            .unwrap()
            .contains("organizations")
    );
}

#[test]
fn call_orgs_returns_json_body() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(GET)
            .path("/user/organizations")
            .header("authorization", format!("token {TOKEN}"));
        then.status(200)
            .json_body(json!([{"id": "o1", "name": "Acme"}]));
    });
    let msgs = api_session(&server, &[init(), call(1, "orgs", json!({}))]);
    let (text, is_error) = result_text(&msgs, 1);
    assert!(!is_error, "{text}");
    let body: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(body, json!([{"id": "o1", "name": "Acme"}]));
    m.assert_calls(1);
}

#[test]
fn token_never_in_results() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/user/organizations");
        then.status(200).json_body(json!([{"id": "o1"}]));
    });
    let msgs = api_session(
        &server,
        &[
            init(),
            call(1, "orgs", json!({})),
            call(2, "auth_status", json!({})),
            call(3, "doctor", json!({})),
        ],
    );
    let (status, _) = result_text(&msgs, 2);
    assert!(status.contains("\"valid\":true"), "{status}");
    for m in &msgs {
        assert!(!m.to_string().contains(TOKEN), "token leaked in {m}");
    }
}

#[test]
fn body_at_file_is_not_read() {
    let server = MockServer::start();
    let msgs = api_session(
        &server,
        &[
            init(),
            call(
                1,
                "api",
                json!({"method": "POST", "path": "/x", "body": "@/etc/passwd", "dry_run": true}),
            ),
        ],
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(!is_error, "{text}");
    assert!(text.contains("\"@/etc/passwd\""), "{text}");
    assert!(!text.contains("root:"), "{text}");
}

#[test]
fn base_url_is_pinned() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(GET).path("/user/organizations");
        then.status(200).json_body(json!([]));
    });
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let base = server.base_url();
    let msgs = session(
        &["--base-url", &base],
        &[
            init(),
            call(
                1,
                "config_set",
                json!({"key": "base-url", "value": "https://example.invalid"}),
            ),
            call(2, "orgs", json!({})),
        ],
        |ctx| {
            ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
            ctx.config_path = config.clone();
        },
    );
    assert!(!result_text(&msgs, 1).1);
    let (text, is_error) = result_text(&msgs, 2);
    assert!(!is_error, "{text}");
    m.assert_calls(1);
}

#[test]
fn usage_error_is_tool_error() {
    let msgs = session(&[], &[init(), call(1, "event", json!({}))], |_| {});
    assert!(response(&msgs, 1).get("error").is_none());
    let (text, is_error) = result_text(&msgs, 1);
    assert!(is_error);
    assert!(text.contains("EVENT_ID"), "{text}");
}

#[test]
fn wrong_type_is_tool_error() {
    let msgs = session(
        &[],
        &[init(), call(1, "errors", json!({"limit": "lots"}))],
        |_| {},
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(is_error, "{text}");
}

#[test]
fn unknown_property_is_tool_error() {
    let msgs = session(
        &[],
        &[init(), call(1, "orgs", json!({"yes": true}))],
        |_| {},
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(is_error);
    assert!(text.contains("yes"), "{text}");
}

#[test]
fn unknown_tool_is_protocol_error() {
    let msgs = session(&[], &[init(), call(1, "nope", json!({}))], |_| {});
    assert_eq!(response(&msgs, 1)["error"]["code"], -32602);
}

#[test]
fn bad_lines_get_errors_and_serving_continues() {
    let stdin = format!(
        "{}\nnot json\n[1]\n{}\n",
        init(),
        json!({"jsonrpc": "2.0", "id": 7, "method": "ping"})
    );
    let (code, msgs, _) = session_raw(&[], stdin, |_| {});
    assert_eq!(code, 0);
    let errors: Vec<i64> = msgs
        .iter()
        .filter(|m| m["id"].is_null())
        .map(|m| m["error"]["code"].as_i64().unwrap())
        .collect();
    assert_eq!(errors, [-32700, -32600]);
    assert_eq!(response(&msgs, 7)["result"], json!({}));
}

#[test]
fn unknown_method_is_method_not_found() {
    let req = json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"});
    let msgs = session(&[], &[init(), req], |_| {});
    assert_eq!(response(&msgs, 3)["error"]["code"], -32601);
}

#[test]
fn notifications_get_no_reply() {
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let msgs = session(&[], &[init(), note], |_| {});
    assert_eq!(msgs.len(), 1, "{msgs:#?}");
}
