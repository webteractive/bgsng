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
    // bgsng <version> (<sha>, YYYY-MM-DD)\n
    let prefix = format!("bgsng {} (", env!("CARGO_PKG_VERSION"));
    let Some(rest) = s.strip_prefix(prefix.as_str()) else {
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
            .path("/projects/111111111111111111111111/errors")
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
        &[
            "bgsng",
            "errors",
            "list",
            "--project-id",
            "111111111111111111111111",
            "--json",
        ],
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
    let (code, out, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "list",
            "--project-id",
            "111111111111111111111111",
        ],
    );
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
            .path("/projects/111111111111111111111111/errors")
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
            "111111111111111111111111",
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
        "111111111111111111111111",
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
        &[
            "bgsng",
            "errors",
            "list",
            "--project-id",
            "111111111111111111111111",
            "--dry-run",
        ],
    );
    assert_eq!(code, 0);
    assert!(
        out.contains(&format!(
            "GET {}/projects/111111111111111111111111/errors",
            server.base_url()
        )),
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
        when.method(DELETE)
            .path("/projects/111111111111111111111111/errors/e1");
        then.status(204);
    });
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "delete",
            "--project-id",
            "111111111111111111111111",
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
            "111111111111111111111111",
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
            .path("/projects/111111111111111111111111/errors/e1")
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
            "111111111111111111111111",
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
        "111111111111111111111111",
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
        when.path("/projects/111111111111111111111111/errors/e9");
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
            "111111111111111111111111",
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
            "111111111111111111111111",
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
            "111111111111111111111111",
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
        when.method(GET)
            .path("/organizations/222222222222222222222222/projects");
        then.status(200).json_body(json!([]));
    });
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "current-user",
            "list",
            "--organization-id",
            "222222222222222222222222",
        ],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
}

// ---- Task 11: config defaults and name resolution ----

const HEX: &str = "0123456789abcdef01234567";
const SHOP: &str = "aaaaaaaaaaaaaaaaaaaaaaaa";

fn orgs_and_projects(server: &MockServer) -> httpmock::Mock<'_> {
    let orgs = server.mock(|when, then| {
        when.method(GET).path("/user/organizations");
        then.status(200).json_body(json!([{"id": "o1", "name": "Acme", "slug": "acme"}, {"id": "o2", "name": "Web", "slug": "web"}]));
    });
    server.mock(|when, then| {
        when.method(GET).path("/organizations/o1/projects");
        then.status(200).json_body(json!([{"id": SHOP, "name": "Shop", "slug": "shop"}, {"id": "bbbbbbbbbbbbbbbbbbbbbbbb", "name": "Blog", "slug": "blog"}]));
    });
    server.mock(|when, then| {
        when.method(GET).path("/organizations/o2/projects");
        then.status(200).json_body(
            json!([{"id": "cccccccccccccccccccccccc", "name": "Blog", "slug": "web-blog"}]),
        );
    });
    orgs
}

fn errors_for<'a>(server: &'a MockServer, project: &str) -> httpmock::Mock<'a> {
    let path = format!("/projects/{project}/errors");
    server.mock(move |when, then| {
        when.method(GET).path(path);
        then.status(200).json_body(json!([]));
    })
}

#[test]
fn hex_id_skips_lookup() {
    let server = MockServer::start();
    let orgs = orgs_and_projects(&server);
    let errs = errors_for(&server, HEX);
    let (code, _, err) = run_api(&server, &["bgsng", "errors", "list", "--project-id", HEX]);
    assert_eq!(code, 0, "{err}");
    errs.assert_calls(1);
    orgs.assert_calls(0);
}

#[test]
fn name_resolves_across_orgs() {
    let server = MockServer::start();
    orgs_and_projects(&server);
    let errs = errors_for(&server, SHOP);
    let (code, _, err) = run_api(
        &server,
        &["bgsng", "errors", "list", "--project-id", "SHOP"],
    );
    assert_eq!(code, 0, "{err}");
    errs.assert_calls(1);
}

#[test]
fn ambiguous_name_lists_candidates_exit_2() {
    let server = MockServer::start();
    orgs_and_projects(&server);
    let (code, _, err) = run_api(
        &server,
        &["bgsng", "errors", "list", "--project-id", "blog"],
    );
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("bbbbbbbbbbbbbbbbbbbbbbbb") && err.contains("cccccccccccccccccccccccc"),
        "{err}"
    );
    assert!(err.contains("Acme") && err.contains("Web"), "{err}");
}

#[test]
fn missing_name_exit_2_with_hint() {
    let server = MockServer::start();
    orgs_and_projects(&server);
    let (code, _, err) = run_api(
        &server,
        &["bgsng", "errors", "list", "--project-id", "nope"],
    );
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("bgsng projects"), "{err}");
}

#[test]
fn org_name_resolves() {
    let server = MockServer::start();
    orgs_and_projects(&server);
    let teams = server.mock(|when, then| {
        when.method(GET).path("/organizations/o2/teams");
        then.status(200).json_body(json!([]));
    });
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "organizations",
            "list-organization-teams",
            "--organization-id",
            "web",
        ],
    );
    assert_eq!(code, 0, "{err}");
    teams.assert_calls(1);
}

fn ctx_with_config(
    server: &MockServer,
    toml: &str,
) -> (Ctx, bgsng::ctx::Captured, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, toml).unwrap();
    let (mut ctx, cap) = Ctx::for_test();
    ctx.config_path = path;
    ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
    ctx.env.insert("BGSNG_BASE_URL".into(), server.base_url());
    (ctx, cap, dir)
}

#[test]
fn config_default_project_used_when_flag_absent() {
    let server = MockServer::start();
    let errs = errors_for(&server, HEX);
    let (mut ctx, cap, _dir) = ctx_with_config(&server, &format!("project = \"{HEX}\"\n"));
    let code = run_with(&mut ctx, &["bgsng", "errors", "list"]);
    assert_eq!(code, 0, "{}", cap.stderr());
    errs.assert_calls(1);
}

#[test]
fn env_project_beats_config() {
    let server = MockServer::start();
    let errs = errors_for(&server, SHOP);
    let (mut ctx, cap, _dir) = ctx_with_config(&server, &format!("project = \"{HEX}\"\n"));
    ctx.env.insert("BGSNG_PROJECT".into(), SHOP.into());
    let code = run_with(&mut ctx, &["bgsng", "errors", "list"]);
    assert_eq!(code, 0, "{}", cap.stderr());
    errs.assert_calls(1);
}

#[test]
fn config_base_url_is_used() {
    let server = MockServer::start();
    let errs = errors_for(&server, HEX);
    let (mut ctx, cap, _dir) =
        ctx_with_config(&server, &format!("base-url = \"{}\"\n", server.base_url()));
    ctx.env.remove("BGSNG_BASE_URL");
    let code = run_with(&mut ctx, &["bgsng", "errors", "list", "--project-id", HEX]);
    assert_eq!(code, 0, "{}", cap.stderr());
    errs.assert_calls(1);
}

#[test]
fn config_set_get_unset_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/config.toml");
    let run_cfg = |args: &[&str]| {
        let (mut ctx, cap) = Ctx::for_test();
        ctx.config_path = path.clone();
        let code = run_with(&mut ctx, args);
        (code, cap.stdout(), cap.stderr())
    };
    assert_eq!(run_cfg(&["bgsng", "config", "set", "project", "shop"]).0, 0);
    assert_eq!(run_cfg(&["bgsng", "config", "get", "project"]).1, "shop\n");
    let (code, all, _) = run_cfg(&["bgsng", "config", "get"]);
    assert_eq!(code, 0);
    assert!(all.contains("project") && all.contains("shop"), "{all}");
    assert_eq!(run_cfg(&["bgsng", "config", "unset", "project"]).0, 0);
    let (code, out, _) = run_cfg(&["bgsng", "config", "get", "project"]);
    assert_eq!((code, out.as_str()), (1, ""));
    let (code, _, err) = run_cfg(&["bgsng", "config", "set", "token", "x"]);
    assert_eq!(code, 2, "{err}");
}

// ---- Task 12: shortcuts, api, ops, auth, doctor ----

const PROJ: &str = "111111111111111111111111";

#[test]
fn errors_shortcut_builds_status_and_since_filters() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(GET)
            .path(format!("/projects/{PROJ}/errors"))
            .query_param("filters[error.status][][type]", "eq")
            .query_param("filters[error.status][][value]", "open")
            .query_param("filters[event.since][][value]", "7d");
        then.status(200).json_body(json!([]));
    });
    let (code, out, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "--project",
            PROJ,
            "--status",
            "open",
            "--since",
            "7d",
        ],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
    assert!(out.contains("No results"), "{out}");
}

#[test]
fn errors_group_subcommand_still_works_and_help_shows_both() {
    let server = MockServer::start();
    let m = errors_for(&server, PROJ);
    let (code, _, err) = run_api(&server, &["bgsng", "errors", "list", "--project-id", PROJ]);
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
    let (code, out, _) = run(&["bgsng", "errors", "--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("--status") && out.contains("list"), "{out}");
}

#[test]
fn projects_shortcut_lists_an_orgs_projects() {
    let server = MockServer::start();
    orgs_and_projects(&server);
    let (code, out, err) = run_api(&server, &["bgsng", "projects", "--org", "acme"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("Shop") && out.contains("Blog"), "{out}");
}

#[test]
fn orgs_shortcut() {
    let server = MockServer::start();
    orgs_and_projects(&server);
    let (code, out, _) = run_api(&server, &["bgsng", "orgs"]);
    assert_eq!(code, 0);
    assert!(out.contains("Acme"), "{out}");
}

#[test]
fn error_shortcut_shows_latest_event() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path(format!("/projects/{PROJ}/errors/e1"));
        then.status(200)
            .json_body(json!({"id": "e1", "error_class": "TypeError", "status": "open"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/errors/e1/latest_event");
        then.status(200).json_body(json!({"id": "ev1", "context": "/checkout", "exceptions": [{"error_class": "TypeError", "message": "x is undefined", "stacktrace": [
            {"file": "vendor/lib.js", "line_number": 3, "method": "call", "in_project": false},
            {"file": "app.js", "line_number": 10, "method": "pay", "in_project": true}
        ]}]}));
    });
    let (code, out, err) = run_api(&server, &["bgsng", "error", "e1", "--project", PROJ]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains("TypeError") && out.contains("Latest event") && out.contains("app.js:10"),
        "{out}"
    );
    let (code, out, _) = run_api(
        &server,
        &["bgsng", "error", "e1", "--project", PROJ, "--json"],
    );
    assert_eq!(code, 0);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["error"]["id"], "e1");
    assert_eq!(v["latest_event"]["id"], "ev1");
}

#[test]
fn snooze_for_7d_builds_occurs_after() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(PATCH)
            .path(format!("/projects/{PROJ}/errors/e1"))
            .json_body(json!({"operation": "snooze", "reopen_rules": {"reopen_if": "occurs_after", "seconds": 604800}}));
        then.status(200).json_body(json!({"id": "e1", "status": "snoozed"}));
    });
    let (code, _, err) = run_api(
        &server,
        &["bgsng", "snooze", "e1", "--project", PROJ, "--for", "7d"],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
    let (code, _, _) = run_api(&server, &["bgsng", "snooze", "e1", "--project", PROJ]);
    assert_eq!(code, 2, "snooze needs a reopen rule");
}

#[test]
fn snooze_occurrence_rules() {
    let server = MockServer::start();
    let a = server.mock(|when, then| {
        when.method(PATCH).json_body(json!({"operation": "snooze", "reopen_rules": {"reopen_if": "n_occurrences_in_m_hours", "occurrences": 10, "hours": 2}}));
        then.status(200).json_body(json!({}));
    });
    let b = server.mock(|when, then| {
        when.method(PATCH).json_body(json!({"operation": "snooze", "reopen_rules": {"reopen_if": "n_additional_users", "additional_users": 5}}));
        then.status(200).json_body(json!({}));
    });
    run_api(
        &server,
        &[
            "bgsng",
            "snooze",
            "e1",
            "--project",
            PROJ,
            "--occurrences",
            "10",
            "--hours",
            "2",
        ],
    );
    run_api(
        &server,
        &["bgsng", "snooze", "e1", "--project", PROJ, "--users", "5"],
    );
    a.assert_calls(1);
    b.assert_calls(1);
}

#[test]
fn fix_shortcut_updates_status() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(PATCH)
            .path(format!("/projects/{PROJ}/errors/e1"))
            .json_body(json!({"operation": "fix"}));
        then.status(200)
            .json_body(json!({"id": "e1", "status": "fixed"}));
    });
    let (code, _, err) = run_api(&server, &["bgsng", "fix", "e1", "--project", PROJ]);
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
}

#[test]
fn comment_posts_message() {
    let server = MockServer::start();
    let m = server.mock(|when, then| {
        when.method(httpmock::Method::POST)
            .path(format!("/projects/{PROJ}/errors/e1/comments"))
            .json_body(json!({"message": "Fixed in PR #9"}));
        then.status(201)
            .json_body(json!({"id": "c1", "message": "Fixed in PR #9"}));
    });
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "comment",
            "e1",
            "Fixed in PR #9",
            "--project",
            PROJ,
        ],
    );
    assert_eq!(code, 0, "{err}");
    m.assert_calls(1);
}

#[test]
fn api_raw_get_and_guarded_patch() {
    let server = MockServer::start();
    let get = server.mock(|when, then| {
        when.method(GET)
            .path("/user/organizations")
            .query_param("admin", "true");
        then.status(200).json_body(json!([{"id": "o1"}]));
    });
    let (code, out, err) = run_api(
        &server,
        &[
            "bgsng",
            "api",
            "GET",
            "/user/organizations",
            "--query",
            "admin=true",
            "--json",
        ],
    );
    assert_eq!(code, 0, "{err}");
    get.assert_calls(1);
    assert!(out.contains("o1"));
    let patch = server.mock(|when, then| {
        when.method(PATCH).path("/projects/p/errors/e");
        then.status(200).json_body(json!({}));
    });
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "api",
            "PATCH",
            "/projects/p/errors/e",
            "--body",
            r#"{"operation":"delete"}"#,
        ],
    );
    assert_eq!(code, 5, "{err}");
    patch.assert_calls(0);
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "api",
            "PATCH",
            "/projects/p/errors/e",
            "--body",
            r#"{"operation":"fix"}"#,
        ],
    );
    assert_eq!(code, 0, "{err}");
    patch.assert_calls(1);
    let (code, _, _) = run(&["bgsng", "api", "BREW", "/x"]);
    assert_eq!(code, 2);
}

#[test]
fn ops_json_lists_141_rows() {
    let (code, out, _) = run(&["bgsng", "ops", "--json"]);
    assert_eq!(code, 0);
    let v: Vec<Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(v.len(), 141);
    let row = v
        .iter()
        .find(|r| r["operation_id"] == "listProjectErrors")
        .unwrap();
    assert_eq!(row["group"], "errors");
    assert_eq!(row["command"], "list");
    assert_eq!(row["method"], "GET");
    assert_eq!(row["destructive"], false);
    let (code, out, _) = run(&["bgsng", "ops", "--search", "comment"]);
    assert_eq!(code, 0);
    assert!(
        out.contains("createCommentOnError") || out.contains("comment"),
        "{out}"
    );
    assert!(!out.contains("scim"), "{out}");
}

#[test]
fn auth_status_and_login_from_env() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET)
            .path("/user/organizations")
            .header("Authorization", "token imported");
        then.status(200).json_body(json!([]));
    });
    let (mut ctx, cap) = Ctx::for_test();
    let base = server.base_url();
    ctx.env
        .insert("BUGSNAG_AUTH_TOKEN".into(), "imported".into());
    assert_eq!(
        run_with(&mut ctx, &["bgsng", "auth", "status", "--base-url", &base]),
        3
    );
    assert_eq!(
        run_with(
            &mut ctx,
            &["bgsng", "auth", "login", "--from-env", "--base-url", &base]
        ),
        0
    );
    assert_eq!(
        run_with(
            &mut ctx,
            &["bgsng", "auth", "status", "--json", "--base-url", &base]
        ),
        0
    );
    let out = cap.stdout();
    assert!(
        out.contains(r#""source":"file""#) || out.contains(r#""source": "file""#),
        "{out}"
    );
    assert!(!out.contains("imported") && !cap.stderr().contains("imported"));
    assert_eq!(run_with(&mut ctx, &["bgsng", "auth", "logout"]), 0);
    assert!(ctx.store.get().unwrap().is_none());
}

#[test]
fn doctor_reports_without_token_value() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/user/organizations");
        then.status(200).json_body(json!([]));
    });
    let (code, out, err) = run_api(&server, &["bgsng", "doctor"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("141") && out.contains("BGSNG_TOKEN"), "{out}");
    assert!(!out.contains(TOKEN) && !err.contains(TOKEN));
    let (code, _, _) = run(&["bgsng", "doctor", "--base-url", "http://127.0.0.1:1"]);
    assert_eq!(code, 3);
}

#[test]
fn the_only_org_is_used_when_none_is_given() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/user/organizations");
        then.status(200)
            .json_body(json!([{"id": "o1", "name": "Acme", "slug": "acme"}]));
    });
    let projects = server.mock(|when, then| {
        when.method(GET).path("/organizations/o1/projects");
        then.status(200)
            .json_body(json!([{"id": SHOP, "name": "Shop"}]));
    });
    let (code, out, err) = run_api(&server, &["bgsng", "projects"]);
    assert_eq!(code, 0, "{err}");
    projects.assert_calls(1);
    assert!(out.contains("Shop"));
}

#[test]
fn several_orgs_and_none_given_says_how_to_choose() {
    let server = MockServer::start();
    orgs_and_projects(&server);
    let (code, _, err) = run_api(&server, &["bgsng", "projects"]);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("--org") && err.contains("bgsng config set org"),
        "{err}"
    );
}

// ---- Final review fixes ----

#[test]
fn api_unnormalized_paths_are_still_guarded() {
    let server = MockServer::start();
    let patch = server.mock(|when, then| {
        when.method(PATCH);
        then.status(200).json_body(json!({}));
    });
    let del = r#"{"operation":"delete"}"#;
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "api",
            "PATCH",
            "/projects/p1//errors/e1",
            "--body",
            del,
        ],
    );
    assert_eq!(code, 5, "{err}");
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "api",
            "PATCH",
            "/projects/p1/errors/x/../e1",
            "--body",
            del,
        ],
    );
    assert_eq!(code, 2, "{err}");
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "api",
            "PATCH",
            "/not/a/spec/path",
            "--body",
            r#"{"operation":"discard"}"#,
        ],
    );
    assert_eq!(code, 5, "{err}");
    patch.assert_calls(0);
}

#[test]
fn global_flags_work_between_group_and_operation() {
    let server = MockServer::start();
    errors_for(&server, PROJ);
    let (code, out, err) = run_api(
        &server,
        &["bgsng", "errors", "--json", "list", "--project-id", PROJ],
    );
    assert_eq!(code, 0, "{err}");
    assert!(out.trim_start().starts_with('['), "{out}");
    let (code, _, err) = run_api(
        &server,
        &[
            "bgsng",
            "errors",
            "--status",
            "open",
            "list",
            "--project-id",
            PROJ,
        ],
    );
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--status"), "{err}");
}

#[test]
fn auth_status_network_failure_exits_6() {
    let (mut ctx, cap) = Ctx::for_test();
    ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
    assert_eq!(
        run_with(
            &mut ctx,
            &[
                "bgsng",
                "auth",
                "status",
                "--base-url",
                "http://127.0.0.1:1"
            ]
        ),
        6
    );
    assert_eq!(
        run_with(
            &mut ctx,
            &["bgsng", "doctor", "--base-url", "http://127.0.0.1:1"]
        ),
        6
    );
    assert!(!cap.stdout().contains(TOKEN));
}

// ---- Deferred minors ----

#[test]
fn dry_run_shows_per_page() {
    let (code, out, _) = run(&[
        "bgsng",
        "errors",
        "list",
        "--project-id",
        PROJ,
        "--per-page",
        "50",
        "--dry-run",
    ]);
    assert_eq!(code, 0);
    assert!(out.contains("per_page=50"), "{out}");
}

#[test]
fn limit_zero_is_refused() {
    let (code, _, err) = run(&["bgsng", "orgs", "--limit", "0", "--dry-run"]);
    assert_eq!(code, 2, "{err}");
}

#[test]
fn snooze_rules_are_exclusive() {
    for args in [
        &["--for", "7d", "--users", "5"][..],
        &["--for", "7d", "--occurrences", "3"][..],
        &["--occurrences", "3", "--users", "5"][..],
    ] {
        let mut argv = vec!["bgsng", "snooze", "e1", "--project", PROJ, "--dry-run"];
        argv.extend_from_slice(args);
        let (code, _, err) = run(&argv);
        assert_eq!(code, 2, "{args:?}: {err}");
    }
}

#[test]
fn an_unreadable_org_does_not_break_project_lookup() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/user/organizations");
        then.status(200)
            .json_body(json!([{"id": "o1", "name": "Locked"}, {"id": "o2", "name": "Open"}]));
    });
    server.mock(|when, then| {
        when.method(GET).path("/organizations/o1/projects");
        then.status(403).json_body(json!({"errors": ["forbidden"]}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/organizations/o2/projects");
        then.status(200)
            .json_body(json!([{"id": SHOP, "name": "Shop"}]));
    });
    let errors = errors_for(&server, SHOP);
    let (code, _, err) = run_api(&server, &["bgsng", "errors", "--project", "shop"]);
    assert_eq!(code, 0, "{err}");
    errors.assert_calls(1);
    let (code, _, err) = run_api(&server, &["bgsng", "errors", "--project", "nope"]);
    assert_eq!(code, 2);
    assert!(
        err.contains("Locked"),
        "names the org it could not read: {err}"
    );
}

// ---- Release security review ----

#[test]
fn plain_http_base_url_is_refused_except_loopback() {
    let (code, _, err) = run(&[
        "bgsng",
        "orgs",
        "--dry-run",
        "--base-url",
        "http://api.example.com",
    ]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("https"), "{err}");
    let (mut ctx, _) = Ctx::for_test();
    ctx.env
        .insert("BGSNG_BASE_URL".into(), "http://10.0.0.5".into());
    assert_eq!(run_with(&mut ctx, &["bgsng", "orgs", "--dry-run"]), 2);
    for ok in [
        "https://api.example.com",
        "http://127.0.0.1:9",
        "http://localhost:9",
        "http://[::1]:9",
    ] {
        let (code, _, err) = run(&["bgsng", "orgs", "--dry-run", "--base-url", ok]);
        assert_eq!(code, 0, "{ok}: {err}");
    }
}

#[test]
fn a_bad_base_url_in_config_can_still_be_fixed_with_config() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, "base-url = \"http://api.example.com\"\n").unwrap();
    let (mut ctx, _) = Ctx::for_test();
    ctx.config_path = path.clone();
    assert_eq!(run_with(&mut ctx, &["bgsng", "orgs", "--dry-run"]), 2);
    assert_eq!(
        run_with(&mut ctx, &["bgsng", "config", "get", "base-url"]),
        0
    );
    assert_eq!(
        run_with(&mut ctx, &["bgsng", "config", "unset", "base-url"]),
        0
    );
    assert_eq!(run_with(&mut ctx, &["bgsng", "orgs", "--dry-run"]), 0);
    assert_eq!(
        run_with(
            &mut ctx,
            &["bgsng", "config", "set", "base-url", "http://10.0.0.5"]
        ),
        2
    );
    assert_eq!(
        run_with(
            &mut ctx,
            &[
                "bgsng",
                "config",
                "set",
                "base-url",
                "https://api.example.com"
            ]
        ),
        0
    );
}

// ---- self-update ----

/// A release site whose newest release is `tag`.
fn latest_is(tag: &str) -> MockServer {
    let site = MockServer::start();
    let page = format!("/webteractive/bgsng/releases/tag/{tag}");
    site.mock(|when, then| {
        when.method(httpmock::Method::HEAD)
            .path("/webteractive/bgsng/releases/latest");
        then.status(302).header("Location", &page);
    });
    site.mock(|when, then| {
        when.method(httpmock::Method::HEAD).path(&page);
        then.status(200);
    });
    site
}

fn updating_from(site: &MockServer) -> (Ctx, bgsng::ctx::Captured) {
    let (mut ctx, cap) = Ctx::for_test();
    ctx.releases = bgsng::update::Releases::at(site.base_url());
    (ctx, cap)
}

#[test]
fn self_update_reports_up_to_date_and_available() {
    let current = env!("CARGO_PKG_VERSION");
    let site = latest_is(&format!("v{current}"));
    let (mut ctx, cap) = updating_from(&site);
    assert_eq!(run_with(&mut ctx, &["bgsng", "self-update"]), 0);
    assert!(cap.stdout().contains("up to date"), "{}", cap.stdout());

    let site = latest_is("v99.0.0");
    let (mut ctx, cap) = updating_from(&site);
    assert_eq!(
        run_with(&mut ctx, &["bgsng", "self-update", "--check", "--json"]),
        0
    );
    let v: Value = serde_json::from_str(&cap.stdout()).unwrap();
    assert_eq!(v["available"], true);
    assert_eq!(v["latest"], "99.0.0");
    assert_eq!(v["current"], current);
}

#[test]
fn self_update_never_replaces_a_cargo_build() {
    let site = latest_is("v99.0.0");
    let (mut ctx, cap) = updating_from(&site);
    assert_eq!(run_with(&mut ctx, &["bgsng", "self-update"]), 2);
    assert!(cap.stderr().contains("cargo build"), "{}", cap.stderr());
}

#[test]
fn self_update_offline_is_a_network_failure() {
    let (mut ctx, cap) = Ctx::for_test();
    assert_eq!(run_with(&mut ctx, &["bgsng", "self-update", "--check"]), 6);
    assert!(cap.stderr().contains("releases"), "{}", cap.stderr());
}

#[test]
fn a_raw_put_to_an_unknown_path_asks_first() {
    let server = MockServer::start();
    let put = server.mock(|when, then| {
        when.method(httpmock::Method::PUT).path("/somewhere/new");
        then.status(200).json_body(json!({}));
    });
    let (code, _, err) = run_api(
        &server,
        &["bgsng", "api", "PUT", "/somewhere/new", "--body", "{}"],
    );
    assert_eq!(code, 5, "{err}");
    put.assert_calls(0);
}

#[test]
fn a_dry_run_write_accepts_a_project_name_with_a_slash() {
    // Dry runs show the name as given; a real send looks it up and uses the id.
    let (mut ctx, cap) = Ctx::for_test();
    let args = ["bgsng", "fix", "e1", "--project", "team/app", "--dry-run"];
    assert_eq!(run_with(&mut ctx, &args), 0, "{}", cap.stderr());
    assert!(cap.stdout().contains("team%2Fapp"), "{}", cap.stdout());
}

// ---- Secrets in responses ----

const ORG: &str = "222222222222222222222222";
// Made-up values shaped like Bugsnag's keys and tokens.
const PROJECT_KEY: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
const UPLOAD_KEY: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
const SECRETS: [&str; 6] = [
    PROJECT_KEY,
    UPLOAD_KEY,
    "Bearer abc.def.ghi",
    "sid=s3ss10n",
    "sk_live_made_up",
    "hunter2",
];

fn projects_with_keys(server: &MockServer) -> httpmock::Mock<'_> {
    server.mock(|when, then| {
        when.method(GET)
            .path(format!("/organizations/{ORG}/projects"));
        then.status(200).json_body(json!([{
            "id": PROJ, "name": "Shop", "slug": "shop",
            "api_key": PROJECT_KEY, "upload_api_key": UPLOAD_KEY,
            "must_use_upload_api_key": true, "integration_key": "jira",
            "password_updated_on": "2026-01-01"
        }]));
    })
}

fn assert_no_secrets(out: &str) {
    for s in SECRETS {
        assert!(!out.contains(s), "{s:?} printed in {out}");
    }
}

#[test]
fn project_keys_are_redacted_in_json_and_tables() {
    let server = MockServer::start();
    let m = projects_with_keys(&server);
    let list = ["bgsng", "projects", "list", "--organization-id", ORG];
    let (code, out, err) = run_api(&server, &[&list[..], &["--json"]].concat());
    assert_eq!(code, 0, "{err}");
    assert_no_secrets(&out);
    let v: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v[0]["api_key"], "[redacted]");
    assert_eq!(v[0]["upload_api_key"], "[redacted]");
    // Not secrets: a flag, an integration's name, a date.
    assert_eq!(v[0]["must_use_upload_api_key"], true);
    assert_eq!(v[0]["integration_key"], "jira");
    assert_eq!(v[0]["password_updated_on"], "2026-01-01");
    assert_eq!(v[0]["slug"], "shop");

    let (code, out, err) = run_api(&server, &list);
    assert_eq!(code, 0, "{err}");
    assert_no_secrets(&out);
    let (code, out, err) = run_api(
        &server,
        &[
            "bgsng",
            "api",
            "GET",
            &format!("/organizations/{ORG}/projects"),
            "--json",
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert_no_secrets(&out);
    assert!(out.contains("[redacted]"), "{out}");
    m.assert_calls(3);
}

/// Answers `/bin/ps` with a fixed process table, or fails when there is none.
struct Ps(Option<String>);

impl bgsng::update::Runner for Ps {
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<bgsng::update::Output> {
        assert_eq!(
            (program, args),
            ("/bin/ps", &["-ww", "-A", "-o", "pid=,ppid=,args="][..])
        );
        match &self.0 {
            Some(t) => Ok(bgsng::update::Output {
                ok: true,
                stdout: t.clone(),
                stderr: String::new(),
            }),
            None => Err(std::io::ErrorKind::NotFound.into()),
        }
    }
}

/// A person's terminal: bgsng (pid 700) under a login shell, no agent above it.
const PERSON_PS: &str = "  1 0 /sbin/launchd\n  500 1 /Applications/Ghostty.app/Contents/MacOS/ghostty\n  600 500 -zsh\n  700 600 bgsng\n";

fn run_api_ps(server: &MockServer, args: &[&str], ps: Option<&str>) -> (i32, String, String) {
    let (mut ctx, cap) = Ctx::for_test();
    ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
    ctx.secrets_allowed = true;
    ctx.pid = 700;
    ctx.runner = Box::new(Ps(ps.map(String::from)));
    let base = server.base_url();
    let mut full: Vec<&str> = args.to_vec();
    full.extend(["--base-url", base.as_str()]);
    let code = run_with(&mut ctx, &full);
    (code, cap.stdout(), cap.stderr())
}

#[test]
fn show_secrets_is_refused_when_an_agent_started_the_shell() {
    let server = MockServer::start();
    let m = projects_with_keys(&server);
    let args = [
        "bgsng",
        "projects",
        "list",
        "--organization-id",
        ORG,
        "--show-secrets",
    ];
    let agent = "  1 0 launchd\n  9038 1 claude\n  650 9038 script -q /dev/null env -u CLAUDECODE bgsng\n  700 650 bgsng\n";
    let (code, out, err) = run_api_ps(&server, &args, Some(agent));
    assert_eq!(code, 2, "{err}");
    assert_no_secrets(&out);
    assert!(err.contains("claude"), "{err}");
    let (code, out, err) = run_api_ps(&server, &args, None);
    assert_eq!(code, 2, "an unreadable process table must refuse: {err}");
    assert_no_secrets(&out);
    m.assert_calls(0);
}

/// Like run_api, but as a person at a terminal: no agent variables, no agent above.
fn run_api_person(server: &MockServer, args: &[&str]) -> (i32, String, String) {
    let (mut ctx, cap) = Ctx::for_test();
    ctx.env.insert("BGSNG_TOKEN".into(), TOKEN.into());
    ctx.secrets_allowed = true;
    ctx.pid = 700;
    ctx.runner = Box::new(Ps(Some(PERSON_PS.into())));
    let base = server.base_url();
    let mut full: Vec<&str> = args.to_vec();
    full.extend(["--base-url", base.as_str()]);
    let code = run_with(&mut ctx, &full);
    (code, cap.stdout(), cap.stderr())
}

#[test]
fn show_secrets_is_refused_without_a_person_at_a_terminal() {
    let server = MockServer::start();
    let m = projects_with_keys(&server);
    for args in [
        &[
            "bgsng",
            "projects",
            "list",
            "--organization-id",
            ORG,
            "--show-secrets",
        ][..],
        &["bgsng", "--show-secrets", "error", "e1", "--project", PROJ],
        &[
            "bgsng",
            "api",
            "GET",
            "/user/organizations",
            "--show-secrets",
        ],
    ] {
        let (code, out, err) = run_api(&server, args);
        assert_eq!(code, 2, "{args:?}: {err}");
        assert_no_secrets(&out);
        assert!(
            err.contains("--show-secrets") && err.contains("agent"),
            "{err}"
        );
    }
    m.assert_calls(0);
}

#[test]
fn show_secrets_prints_them_for_a_person_at_a_terminal() {
    let server = MockServer::start();
    projects_with_keys(&server);
    let (code, out, err) = run_api_person(
        &server,
        &[
            "bgsng",
            "projects",
            "list",
            "--organization-id",
            ORG,
            "--json",
            "--show-secrets",
        ],
    );
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains(PROJECT_KEY) && out.contains(UPLOAD_KEY),
        "{out}"
    );
}

#[test]
fn integration_settings_and_credential_shapes_are_redacted() {
    let hook = concat!(
        "https://hooks.slack.com/services/",
        "T000/B000/made-up-hook"
    );
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/configured_integrations/ci1");
        then.status(200)
            .json_body(json!({"id": "ci1", "integration_key": "slack",
            "configuration": {"webhook_url": hook, "channel": "#errors"},
            "description": format!("posts to {hook}")}));
    });
    for json in [true, false] {
        let mut args = vec![
            "bgsng",
            "integrations",
            "configured-integrations",
            "--id",
            "ci1",
        ];
        if json {
            args.push("--json");
        }
        let (code, out, err) = run_api(&server, &args);
        assert_eq!(code, 0, "{err}");
        assert!(!out.contains("made-up-hook"), "{out}");
        assert!(!out.contains("#errors"), "{out}");
        assert!(out.contains("slack"), "{out}");
    }
    let (code, out, _) = run_api_person(
        &server,
        &[
            "bgsng",
            "integrations",
            "configured-integrations",
            "--id",
            "ci1",
            "--json",
            "--show-secrets",
        ],
    );
    assert_eq!(code, 0);
    assert!(out.contains("made-up-hook"), "{out}");
}

#[test]
fn credentials_in_event_metadata_are_redacted() {
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path(format!("/projects/{PROJ}/errors/e1"));
        then.status(200)
            .json_body(json!({"id": "e1", "error_class": "TypeError", "status": "open"}));
    });
    server.mock(|when, then| {
        when.method(GET).path("/errors/e1/latest_event");
        then.status(200).json_body(json!({"id": "ev1",
            "request": {"headers": {"Authorization": "Bearer abc.def.ghi", "Cookie": "sid=s3ss10n", "Accept": "text/html"}},
            "metaData": {"app": {"stripe-secret": "sk_live_made_up"}, "form": {"Password": "hunter2"}}}));
    });
    for json in [true, false] {
        let mut args = vec!["bgsng", "error", "e1", "--project", PROJ];
        if json {
            args.push("--json");
        }
        let (code, out, err) = run_api(&server, &args);
        assert_eq!(code, 0, "{err}");
        assert_no_secrets(&out);
        if json {
            let v: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(
                v["latest_event"]["request"]["headers"]["Accept"],
                "text/html"
            );
            assert_eq!(
                v["latest_event"]["request"]["headers"]["Authorization"],
                "[redacted]"
            );
        }
    }
    let (code, out, _) = run_api_person(
        &server,
        &[
            "bgsng",
            "error",
            "e1",
            "--project",
            PROJ,
            "--json",
            "--show-secrets",
        ],
    );
    assert_eq!(code, 0);
    assert!(out.contains("hunter2"), "{out}");
}
