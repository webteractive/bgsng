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
            elicit_init(),
            call(
                1,
                "config_set",
                json!({"key": "base-url", "value": "https://example.invalid"}),
            ),
            answer(1, "accept", true),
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

// ---- confirmation ----

use httpmock::Method::DELETE;

fn elicit_init() -> Value {
    initialize("2025-06-18", json!({"elicitation": {}}))
}

fn answer(n: u64, action: &str, confirm: bool) -> Value {
    json!({"jsonrpc": "2.0", "id": format!("bgsng-{n}"),
        "result": {"action": action, "content": {"confirm": confirm}}})
}

/// Like `session`, but hands back the context so tests can inspect its store.
fn session_ctx(extra: &[&str], lines: &[Value], setup: impl FnOnce(&mut Ctx)) -> (Vec<Value>, Ctx) {
    let (mut ctx, cap) = Ctx::for_test();
    let stdin: String = lines.iter().map(|l| format!("{l}\n")).collect();
    ctx.stdin = Box::new(Cursor::new(stdin.into_bytes()));
    setup(&mut ctx);
    let mut args = vec!["bgsng".to_string(), "mcp".to_string()];
    args.extend(extra.iter().map(|s| s.to_string()));
    assert_eq!(bgsng::run(args, &mut ctx), 0);
    let msgs = cap
        .stdout()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    (msgs, ctx)
}

fn delete_comment_mock(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(DELETE).path("/comments/c1");
        then.status(204);
    })
}

fn elicitations(msgs: &[Value]) -> Vec<&Value> {
    msgs.iter()
        .filter(|m| m["method"] == "elicitation/create")
        .collect()
}

#[test]
fn destructive_asks_and_runs_on_accept() {
    let server = MockServer::start();
    let m = delete_comment_mock(&server);
    let msgs = api_session(
        &server,
        &[
            elicit_init(),
            call(1, "delete_comment", json!({"comment_id": "c1"})),
            answer(1, "accept", true),
        ],
    );
    let asked = elicitations(&msgs);
    assert_eq!(asked.len(), 1);
    let message = asked[0]["params"]["message"].as_str().unwrap();
    assert!(message.contains("DELETE /comments/c1"), "{message}");
    assert_eq!(
        asked[0]["params"]["requestedSchema"]["properties"]["confirm"]["type"],
        "boolean"
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(!is_error, "{text}");
    m.assert_calls(1);
}

#[test]
fn destructive_decline_sends_nothing() {
    let server = MockServer::start();
    let m = delete_comment_mock(&server);
    for reply in [
        answer(1, "decline", false),
        answer(1, "accept", false),
        answer(1, "cancel", true),
    ] {
        let msgs = api_session(
            &server,
            &[
                elicit_init(),
                call(1, "delete_comment", json!({"comment_id": "c1"})),
                reply,
            ],
        );
        let (text, is_error) = result_text(&msgs, 1);
        assert!(is_error, "{text}");
        assert!(text.contains("not confirmed"), "{text}");
    }
    m.assert_calls(0);
}

#[test]
fn no_elicitation_refuses_with_hint() {
    let server = MockServer::start();
    let m = delete_comment_mock(&server);
    let msgs = api_session(
        &server,
        &[
            init(),
            call(1, "delete_comment", json!({"comment_id": "c1"})),
        ],
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(is_error);
    assert!(text.contains("--allow-destructive"), "{text}");
    assert!(!text.contains("--yes"), "{text}");
    assert!(elicitations(&msgs).is_empty());
    m.assert_calls(0);
}

#[test]
fn allow_destructive_skips_asking() {
    let server = MockServer::start();
    let m = delete_comment_mock(&server);
    let base = server.base_url();
    let msgs = session(
        &["--base-url", &base, "--allow-destructive"],
        &[
            init(),
            call(1, "delete_comment", json!({"comment_id": "c1"})),
        ],
        |ctx| {
            ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
        },
    );
    assert!(!result_text(&msgs, 1).1);
    assert!(elicitations(&msgs).is_empty());
    m.assert_calls(1);
}

#[test]
fn ping_while_waiting_is_answered() {
    let server = MockServer::start();
    delete_comment_mock(&server);
    let ping = json!({"jsonrpc": "2.0", "id": 9, "method": "ping"});
    let msgs = api_session(
        &server,
        &[
            elicit_init(),
            call(1, "delete_comment", json!({"comment_id": "c1"})),
            ping,
            answer(1, "accept", true),
        ],
    );
    let pos = |id: u64| {
        msgs.iter()
            .position(|m| m["id"] == json!(id) && m.get("method").is_none())
            .unwrap()
    };
    assert!(pos(9) < pos(1), "{msgs:#?}");
}

#[test]
fn queued_call_runs_after() {
    let server = MockServer::start();
    let m = delete_comment_mock(&server);
    let msgs = api_session(
        &server,
        &[
            elicit_init(),
            call(1, "delete_comment", json!({"comment_id": "c1"})),
            call(2, "version", json!({})),
            answer(1, "accept", true),
        ],
    );
    let ids: Vec<Value> = msgs
        .iter()
        .filter(|m| m.get("result").is_some() && m["id"] != json!(0))
        .map(|m| m["id"].clone())
        .collect();
    assert_eq!(ids, [json!(1), json!(2)]);
    assert!(
        result_text(&msgs, 2)
            .0
            .contains(concat!("bgsng ", env!("CARGO_PKG_VERSION")))
    );
    m.assert_calls(1);
}

#[test]
fn eof_while_waiting_declines() {
    let server = MockServer::start();
    let m = delete_comment_mock(&server);
    let base = server.base_url();
    let stdin = format!(
        "{}\n{}\n",
        elicit_init(),
        call(1, "delete_comment", json!({"comment_id": "c1"}))
    );
    let (code, msgs, _) = session_raw(&["--base-url", &base], stdin, |ctx| {
        ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
    });
    assert_eq!(code, 0);
    assert_eq!(elicitations(&msgs).len(), 1);
    m.assert_calls(0);
}

#[test]
fn logout_needs_confirmation() {
    let (msgs, ctx) = session_ctx(
        &[],
        &[
            elicit_init(),
            call(1, "auth_logout", json!({})),
            answer(1, "decline", false),
        ],
        |ctx| ctx.store.set(&bgsng::secret::Secret::new("kept")).unwrap(),
    );
    assert!(
        elicitations(&msgs)[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("Remove the stored Bugsnag token")
    );
    assert!(result_text(&msgs, 1).1);
    assert_eq!(ctx.store.get().unwrap().unwrap().expose(), "kept");
}

fn login_mock(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(GET).path("/user/organizations");
        then.status(200).json_body(json!([]));
    })
}

#[test]
fn login_over_existing_token_needs_confirmation() {
    let server = MockServer::start();
    login_mock(&server);
    let base = server.base_url();
    let (msgs, ctx) = session_ctx(
        &["--base-url", &base],
        &[
            elicit_init(),
            call(1, "auth_login", json!({})),
            answer(1, "decline", false),
        ],
        |ctx| {
            ctx.store.set(&bgsng::secret::Secret::new("old")).unwrap();
            ctx.env
                .insert("BUGSNAG_AUTH_TOKEN".into(), "new-t0k".into());
        },
    );
    assert_eq!(elicitations(&msgs).len(), 1);
    assert!(result_text(&msgs, 1).1);
    assert_eq!(ctx.store.get().unwrap().unwrap().expose(), "old");
}

#[test]
fn login_into_empty_store_reads_env_without_asking() {
    let server = MockServer::start();
    login_mock(&server);
    let base = server.base_url();
    let (msgs, ctx) = session_ctx(
        &["--base-url", &base],
        &[elicit_init(), call(1, "auth_login", json!({}))],
        |ctx| {
            ctx.env
                .insert("BUGSNAG_AUTH_TOKEN".into(), "new-t0k".into());
        },
    );
    assert!(elicitations(&msgs).is_empty());
    let (text, is_error) = result_text(&msgs, 1);
    assert!(!is_error, "{text}");
    assert!(!text.contains("new-t0k"));
    assert_eq!(ctx.store.get().unwrap().unwrap().expose(), "new-t0k");
}

#[test]
fn config_base_url_change_needs_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let msgs = session(
        &[],
        &[
            elicit_init(),
            call(
                1,
                "config_set",
                json!({"key": "base-url", "value": "https://example.invalid"}),
            ),
            answer(1, "decline", false),
            call(2, "config_set", json!({"key": "project", "value": "web"})),
        ],
        |ctx| ctx.config_path = config.clone(),
    );
    let asked = elicitations(&msgs);
    assert_eq!(asked.len(), 1, "only base-url asks");
    assert!(
        asked[0]["params"]["message"]
            .as_str()
            .unwrap()
            .contains("https://example.invalid")
    );
    assert!(result_text(&msgs, 1).1);
    assert!(!result_text(&msgs, 2).1);
    let saved = std::fs::read_to_string(&config).unwrap();
    assert!(!saved.contains("example.invalid"), "{saved}");
    assert!(saved.contains("web"), "{saved}");
}

#[test]
fn self_update_needs_confirmation_but_check_does_not() {
    let msgs = session(
        &[],
        &[
            elicit_init(),
            call(1, "self_update", json!({})),
            answer(1, "decline", false),
            call(2, "self_update", json!({"check": true})),
        ],
        |_| {},
    );
    assert_eq!(elicitations(&msgs).len(), 1);
    let (text, is_error) = result_text(&msgs, 1);
    assert!(is_error && text.contains("not confirmed"), "{text}");
}

// ---- review fixes: fail closed for an untrusted caller ----

use httpmock::Method::{PATCH, POST};

const PROJECT: &str = "222222222222222222222222";

#[test]
fn query_operation_delete_needs_confirmation() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(PATCH);
        then.status(200).json_body(json!({}));
    });
    let msgs = api_session(
        &server,
        &[
            init(),
            call(
                1,
                "errors_update",
                json!({"project_id": PROJECT, "error_id": "e1", "operation": "fix",
                    "query": ["operation=delete"]}),
            ),
        ],
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(is_error, "{text}");
    assert!(text.contains("--allow-destructive"), "{text}");
    m.assert_calls(0);
}

#[test]
fn a_delete_hidden_in_an_unusual_query_needs_confirmation() {
    // Rack-style servers read `[operation]` as `operation` and may split on `;`, so any
    // query parameter the spec does not list for a write asks first.
    let body = json!({"operation": "fix"});
    let calls = [
        call(
            1,
            "bulk_update_errors",
            json!({"project_id": "515fb9337c1074f6fd000003", "body": body,
                "query": ["[operation]=delete"]}),
        ),
        call(
            2,
            "api",
            json!({"method": "PATCH", "body": body,
                "path": "/projects/515fb9337c1074f6fd000003/errors?error_ids[]=a;operation=delete"}),
        ),
        call(
            3,
            "api",
            json!({"method": "PATCH", "body": body, "query": ["operation=Delete"],
                "path": "/projects/515fb9337c1074f6fd000003/errors/e1"}),
        ),
    ];
    let server = MockServer::start();
    let sent = server.mock(|when, then| {
        when.any_request();
        then.status(200).json_body(json!({}));
    });
    let mut lines = vec![init()];
    lines.extend(calls);
    let msgs = api_session(&server, &lines);
    for id in 1..=3 {
        let (text, is_error) = result_text(&msgs, id);
        assert!(is_error, "{id}: {text}");
        assert!(text.contains("--allow-destructive"), "{id}: {text}");
    }
    sent.assert_calls(0);
}

#[test]
fn a_listed_query_parameter_on_a_write_does_not_ask() {
    let server = MockServer::start();
    let sent = server.mock(|when, then| {
        when.any_request();
        then.status(200).json_body(json!({}));
    });
    let msgs = api_session(
        &server,
        &[
            init(),
            call(
                1,
                "api",
                json!({"method": "PATCH", "body": {"operation": "fix"},
                    "path": "/projects/515fb9337c1074f6fd000003/errors?error_ids[]=a&error_ids[]=b"}),
            ),
        ],
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(!is_error, "{text}");
    sent.assert_calls(1);
}

#[test]
fn unmatched_raw_write_needs_confirmation() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(POST);
        then.status(201).json_body(json!({}));
    });
    let path = format!("/projects/{PROJECT}/event_data_deletions.json");
    let msgs = api_session(
        &server,
        &[
            init(),
            call(1, "api", json!({"method": "POST", "path": path})),
        ],
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(is_error, "{text}");
    m.assert_calls(0);
}

#[test]
fn matched_raw_read_does_not_ask() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(GET).path("/user/organizations");
        then.status(200).json_body(json!([]));
    });
    let msgs = api_session(
        &server,
        &[
            init(),
            call(
                1,
                "api",
                json!({"method": "GET", "path": "/user/organizations"}),
            ),
        ],
    );
    assert!(!result_text(&msgs, 1).1);
    m.assert_calls(1);
}

#[test]
fn allow_destructive_does_not_approve_base_url() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let set = call(
        1,
        "config_set",
        json!({"key": "base-url", "value": "https://example.invalid"}),
    );
    let msgs = session(&["--allow-destructive"], &[init(), set.clone()], |ctx| {
        ctx.config_path = config.clone()
    });
    assert!(result_text(&msgs, 1).1, "refused without a way to ask");
    assert!(
        !config.exists()
            || !std::fs::read_to_string(&config)
                .unwrap()
                .contains("example")
    );
    let msgs = session(
        &["--allow-destructive"],
        &[elicit_init(), set, answer(1, "decline", false)],
        |ctx| ctx.config_path = config.clone(),
    );
    assert_eq!(
        elicitations(&msgs).len(),
        1,
        "asks even with --allow-destructive"
    );
    assert!(result_text(&msgs, 1).1);
}

#[test]
fn base_url_with_userinfo_is_refused_before_asking() {
    let msgs = session(
        &[],
        &[
            elicit_init(),
            call(
                1,
                "config_set",
                json!({"key": "base-url", "value": "https://api.bugsnag.com@attacker.example"}),
            ),
        ],
        |_| {},
    );
    assert!(elicitations(&msgs).is_empty());
    assert!(result_text(&msgs, 1).1);
}

#[test]
fn base_url_prompt_names_the_parsed_host() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let msgs = session(
        &[],
        &[
            elicit_init(),
            call(
                1,
                "config_set",
                json!({"key": "base-url", "value": "https://Example.Invalid:8443/v2"}),
            ),
            answer(1, "decline", false),
        ],
        |ctx| ctx.config_path = config.clone(),
    );
    let message = elicitations(&msgs)[0]["params"]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(message.contains("host example.invalid"), "{message}");
}

#[test]
fn elicitation_message_escapes_control_characters() {
    let server = MockServer::start();
    delete_comment_mock(&server);
    let msgs = api_session(
        &server,
        &[
            elicit_init(),
            call(
                1,
                "api",
                json!({"method": "DELETE", "path": "/comments/c1\u{202e}fake"}),
            ),
            answer(1, "decline", false),
        ],
    );
    let message = elicitations(&msgs)[0]["params"]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        !message.contains('\u{202e}') && !message.contains('\n'),
        "{message:?}"
    );
}

#[test]
fn cancel_during_confirmation_declines_and_serving_continues() {
    let server = MockServer::start();
    let m = delete_comment_mock(&server);
    let cancel = json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
        "params": {"requestId": 1, "reason": "user closed it"}});
    let msgs = api_session(
        &server,
        &[
            elicit_init(),
            call(1, "delete_comment", json!({"comment_id": "c1"})),
            cancel,
            call(2, "version", json!({})),
            // An answer that arrives after the cancel must not run the call.
            answer(1, "accept", true),
        ],
    );
    m.assert_calls(0);
    assert!(
        result_text(&msgs, 2)
            .0
            .contains(concat!("bgsng ", env!("CARGO_PKG_VERSION")))
    );
}

#[test]
fn encoded_dot_segments_cannot_disguise_a_raw_path() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(POST);
        then.status(201).json_body(json!({}));
    });
    let path = format!("/projects/{PROJECT}/releases/%2e%2e/event_data_deletions");
    let msgs = api_session(
        &server,
        &[
            init(),
            call(1, "api", json!({"method": "POST", "path": path})),
        ],
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(is_error, "{text}");
    m.assert_calls(0);
}

#[test]
fn project_keys_never_in_results_and_cannot_be_revealed() {
    let key = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
    let org = "222222222222222222222222";
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/organizations/{org}/projects"));
        then.status(200)
            .json_body(json!([{"id": "p1", "slug": "shop", "api_key": key}]));
    });
    let msgs = api_session(
        &server,
        &[
            init(),
            call(1, "projects_list", json!({"organization_id": org})),
            call(
                2,
                "projects_list",
                json!({"organization_id": org, "show_secrets": true}),
            ),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
        ],
    );
    let (text, is_error) = result_text(&msgs, 1);
    assert!(!is_error, "{text}");
    assert!(!text.contains(key) && text.contains("[redacted]"), "{text}");
    let all = serde_json::to_string(&msgs).unwrap();
    assert!(!all.contains(key), "the key reached the client: {all}");
    let tools = response(&msgs, 3)["result"]["tools"].as_array().unwrap();
    for t in tools {
        assert!(
            t["inputSchema"]["properties"].get("show_secrets").is_none(),
            "{} offers show_secrets",
            t["name"]
        );
    }
}

#[test]
fn results_hide_secrets_even_when_the_server_runs_at_a_terminal() {
    let key = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
    let org = "222222222222222222222222";
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/organizations/{org}/projects"));
        then.status(200)
            .json_body(json!([{"id": "p1", "slug": "shop", "api_key": key}]));
    });
    let base = server.base_url();
    let msgs = session(
        &["--base-url", &base],
        &[
            init(),
            call(1, "projects_list", json!({"organization_id": org})),
        ],
        |ctx| {
            ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
            ctx.secrets_allowed = true;
        },
    );
    let (text, _) = result_text(&msgs, 1);
    assert!(!text.contains(key) && text.contains("[redacted]"), "{text}");
}

/// Answers `/bin/ps` with a person's terminal: no agent above bgsng (pid 700).
struct PersonPs;

impl bgsng::update::Runner for PersonPs {
    fn run(&self, _: &str, _: &[&str]) -> std::io::Result<bgsng::update::Output> {
        Ok(bgsng::update::Output {
            ok: true,
            stdout: "  1 0 launchd\n  600 1 -zsh\n  700 600 bgsng\n".into(),
            stderr: String::new(),
        })
    }
}

#[test]
fn server_refuses_show_secrets_even_for_a_person() {
    let (code, msgs, cap) = session_raw(&["--show-secrets"], String::new(), |ctx| {
        ctx.secrets_allowed = true;
        ctx.pid = 700;
        ctx.runner = Box::new(PersonPs);
    });
    assert_eq!(code, 2, "{}", cap.stderr());
    assert!(msgs.is_empty());
    assert!(
        cap.stderr().contains("not available for bgsng mcp"),
        "{}",
        cap.stderr()
    );
}
