use std::io::Write;

use bgsng::ctx::Ctx;
use httpmock::Method::{DELETE, GET, PATCH};
use httpmock::MockServer;
use serde_json::{Value, json};

const TOKEN: &str = "t0k-secret";

fn run_with(ctx: &mut Ctx, args: &[&str]) -> i32 {
    bgsng::run(args.iter().map(|s| s.to_string()).collect(), ctx)
}

fn run(args: &[&str]) -> (i32, String, String) {
    let (mut ctx, cap) = Ctx::for_test();
    let code = run_with(&mut ctx, args);
    (code, cap.stdout(), cap.stderr())
}

/// Runs with a token in the environment and --base-url pointing at `server`.
fn run_api(server: &MockServer, args: &[&str]) -> (i32, String, String) {
    let (mut ctx, cap) = Ctx::for_test();
    ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
    let base = server.base_url();
    let mut full: Vec<&str> = args.to_vec();
    full.extend(["--base-url", base.as_str()]);
    let code = run_with(&mut ctx, &full);
    (code, cap.stdout(), cap.stderr())
}

fn is_version_line(s: &str) -> bool {
    // bgsng 0.1.0 (<sha>, YYYY-MM-DD)\n
    let Some(rest) = s.strip_prefix("bgsng 0.1.0 (") else {
        return false;
    };
    let Some(inner) = rest.strip_suffix(")\n") else {
        return false;
    };
    let Some((sha, date)) = inner.split_once(", ") else {
        return false;
    };
    let d: Vec<&str> = date.split('-').collect();
    !sha.is_empty()
        && d.len() == 3
        && d[0].len() == 4
        && d[1].len() == 2
        && d[2].len() == 2
        && d.iter().all(|p| p.chars().all(|c| c.is_ascii_digit()))
}

#[test]
fn version_flag_and_subcommand_print_the_same_line() {
    for args in [
        &["bgsng", "--version"][..],
        &["bgsng", "-V"],
        &["bgsng", "version"],
    ] {
        let (code, out, _) = run(args);
        assert_eq!(code, 0, "{args:?}");
        assert!(is_version_line(&out), "{args:?} printed {out:?}");
    }
}

fn errors_mock(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(GET)
            .path("/projects/p1/errors")
            .header("Authorization", format!("token {TOKEN}"));
        then.status(200).json_body(json!([
            {"id": "e1", "error_class": "TypeError", "message": "boom", "status": "open", "events": 3, "users": 1, "last_seen": "2026-12-09"}
        ]));
    })
}

#[test]
fn errors_list_json_roundtrip() {
    let server = MockServer::start();
    let m = errors_mock(&server);
    let (code, out, err) = run_api(
        &server,
        &["bgsng", "errors", "list", "--project-id", "p1", "--json"],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v[0]["id"], "e1");
}

#[test]
fn errors_list_human_table() {
    let server = MockServer::start();
    errors_mock(&server);
    let (code, out, err) = run_api(&server, &["bgsng", "errors", "list", "--project-id", "p1"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("TypeError") && out.contains("error_class"),
        "{out}"
    );
    assert!(out.contains("--json"));
}

#[test]
fn query_flags_and_filters_reach_the_wire() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(GET)
            .path("/projects/p1/errors")
            .query_param("sort", "users")
            .query_param("filters[error.status][][value]", "open");
        then.status(200).json_body(json!([]));
    });
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "list",
            "--project-id",
            "p1",
            "--sort",
            "users",
            "--filter",
            "error.status:eq:open",
        ],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
}

#[test]
fn bad_enum_value_is_usage() {
    let (code, _, err) = run(&[
        "bgsng",
        "errors",
        "list",
        "--project-id",
        "p1",
        "--sort",
        "nope",
    ]);
    assert_eq!(code, 2, "{err}");
}

#[test]
fn dry_run_prints_request_without_token() {
    let server = MockServer::start();
    let m = errors_mock(&server);
    let (code, out, _) = run_api(
        &server,
        &["bgsng", "errors", "list", "--project-id", "p1", "--dry-run"],
    );
    assert_eq!(code, 0);
    assert!(
        out.contains(&format!("GET {}/projects/p1/errors", server.base_url())),
        "{out}"
    );
    assert!(out.contains("token ***"), "{out}");
    assert!(!out.contains(TOKEN));
    m.assert_calls(0);
}

#[test]
fn delete_without_yes_in_non_tty_exits_5() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(DELETE).path("/projects/p1/errors/e1");
        then.status(204);
    });
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "delete",
            "--project-id",
            "p1",
            "--error-id",
            "e1",
        ],
    );
    assert_eq!(code, 5, "{err}");
    m.assert_calls(0);
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "delete",
            "--project-id",
            "p1",
            "--error-id",
            "e1",
            "--yes",
        ],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
}

#[test]
fn body_flags_reach_the_wire() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(PATCH)
            .path("/projects/p1/errors/e1")
            .json_body(json!({"operation": "fix"}));
        then.status(200)
            .json_body(json!({"id": "e1", "status": "fixed"}));
    });
    let (code, out, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "update",
            "--project-id",
            "p1",
            "--error-id",
            "e1",
            "--operation",
            "fix",
        ],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
    assert!(out.contains("fixed"), "{out}");
}

#[test]
fn unknown_flag_exits_2() {
    let (code, _, err) = run(&["bgsng", "errors", "list", "--nope"]);
    assert_eq!(code, 2);
    assert!(!err.is_empty());
}

#[test]
fn missing_token_exits_3() {
    let (code, _, err) = run(&[
        "bgsng",
        "errors",
        "list",
        "--project-id",
        "p1",
        "--base-url",
        "http://127.0.0.1:1",
    ]);
    assert_eq!(code, 3, "{err}");
    assert!(err.contains("bgsng auth login"));
}

#[test]
fn api_404_json_error_on_stderr() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.path("/projects/p1/errors/e9");
        then.status(404)
            .json_body(json!({"errors": ["Error not found"]}));
    });
    let (code, out, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "show",
            "--project-id",
            "p1",
            "--error-id",
            "e9",
            "--json",
        ],
    );
    assert_eq!(code, 1);
    assert_eq!(out, "");
    let v: Value = serde_json::from_str(&err).unwrap();
    assert_eq!(v["error"]["status"], 404);
    assert_eq!(v["error"]["operation"], "viewErrorOnProject");
    let (_, _, human) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "show",
            "--project-id",
            "p1",
            "--error-id",
            "e9",
        ],
    );
    assert!(human.starts_with("error: Error not found"), "{human}");
}

struct BrokenPipe;
impl Write for BrokenPipe {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }
}

#[test]
fn broken_pipe_exits_quietly() {
    let server = MockServer::start();
    errors_mock(&server);
    let (mut ctx, cap) = Ctx::for_test();
    ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
    ctx.out = Box::new(BrokenPipe);
    let base = server.base_url();
    let code = run_with(
        &mut ctx,
        &[
            "bgsng",
            "errors",
            "list",
            "--project-id",
            "p1",
            "--json",
            "--base-url",
            &base,
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(cap.stderr(), "");
}

#[test]
fn every_group_help_renders() {
    for g in [
        "current-user",
        "errors",
        "integrations",
        "organizations",
        "projects",
        "scim",
    ] {
        let (code, out, err) = run(&["bgsng", g, "--help"]);
        assert_eq!(code, 0, "{g}: {err}");
        assert!(!out.is_empty(), "{g}");
    }
    let (code, out, _) = run(&["bgsng", "errors", "list", "--help"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("--project-id") && out.contains("--filter"),
        "{out}"
    );
}

#[test]
fn alias_group_reaches_the_same_operation() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(GET).path("/organizations/o1/projects");
        then.status(200).json_body(json!([]));
    });
    let (code, _, err) = run_api(
        &server,
        &["bgsng", "current-user", "list", "--organization-id", "o1"],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
}
