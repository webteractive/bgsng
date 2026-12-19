//! The daily-triage shortcuts. Each one fills a CallInput for a spec operation and
//! goes through the same path as the generated commands.

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{Value, json};

use crate::client::{Client, PageOpts, Response};
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::render;
use crate::request::{CallInput, parse_filter, prepare};
use crate::spec::{Operation, Registry};
use crate::{auth, client};

use super::{GlobalOpts, emit, execute, fill_defaults, width};

/// The shortcut flags of the combined groups. They apply only when no operation is
/// given; clap's args_conflicts_with_subcommands would also reject global flags such
/// as --json there, so the check is done by hand in `reject_shortcut_flags`.
const GROUP_FLAGS: &[&str] = &["project", "status", "since", "filter", "org"];

pub fn reject_shortcut_flags(group: &str, m: &ArgMatches) -> Result<()> {
    for id in GROUP_FLAGS {
        if matches!(m.try_contains_id(id), Ok(true)) {
            return Err(Error::Usage(format!(
                "--{id} belongs to `bgsng {group}` without an operation; give the operation its own flags (see `bgsng {group} <operation> --help`)"
            )));
        }
    }
    Ok(())
}

/// Groups whose bare form runs a shortcut.
pub const COMBINED_GROUPS: &[&str] = &["errors", "projects"];
pub const NAMES: &[&str] = &[
    "orgs", "error", "events", "event", "comment", "fix", "ignore", "open", "snooze",
];
const STATUSES: &[&str] = &["open", "fixed", "snoozed", "ignored"];

fn project_arg() -> Arg {
    Arg::new("project")
        .long("project")
        .alias("project-id")
        .value_name("NAME|ID")
        .help("Project name, slug or id [default: BGSNG_PROJECT, or `bgsng config set project`]")
}

fn error_id_arg() -> Arg {
    Arg::new("error_id")
        .value_name("ERROR_ID")
        .required(true)
        .help("The error's id")
}

/// Adds the shortcut flags to the `errors` and `projects` groups, so the group with
/// no operation runs the shortcut.
pub fn augment_group(cmd: Command) -> Command {
    let cmd = cmd.subcommand_required(false).arg_required_else_help(false);
    match cmd.get_name() {
        "errors" => cmd
            .override_usage("bgsng errors [--project P] [--status S] [--since 7d]\n       bgsng errors <OPERATION> [FLAGS]")
            .arg(project_arg())
            .arg(Arg::new("status").long("status").value_parser(STATUSES.to_vec()).help("Only errors with this status"))
            .arg(Arg::new("since").long("since").value_name("WHEN").help("Only errors seen since, e.g. 7d or 2026-12-01T00:00:00Z"))
            .arg(
                Arg::new("filter")
                    .long("filter")
                    .value_name("FIELD:TYPE:VALUE")
                    .action(ArgAction::Append)
                    .help("More filters, e.g. user.email:eq:a@b.c (repeatable)"),
            ),
        "projects" => cmd
            .override_usage("bgsng projects [--org O]\n       bgsng projects <OPERATION> [FLAGS]")
            .arg(
                Arg::new("org")
                    .long("org")
                    .alias("organization-id")
                    .value_name("NAME|ID")
                    .help("Organization name, slug or id [default: BGSNG_ORG, or `bgsng config set org`]"),
            ),
        _ => cmd,
    }
}

pub fn commands() -> Vec<Command> {
    let update = |name: &'static str, about: &'static str| {
        Command::new(name)
            .about(about)
            .arg(error_id_arg())
            .arg(project_arg())
    };
    vec![
        Command::new("orgs").about("List your organizations"),
        Command::new("error")
            .about("Show an error with a summary of its latest event")
            .arg(error_id_arg())
            .arg(project_arg()),
        Command::new("events").about("List an error's events").arg(error_id_arg()).arg(project_arg()),
        Command::new("event")
            .about("Show one event")
            .arg(Arg::new("event_id").value_name("EVENT_ID").required(true))
            .arg(project_arg()),
        Command::new("comment")
            .about("Comment on an error")
            .arg(error_id_arg())
            .arg(Arg::new("message").value_name("MESSAGE").required(true))
            .arg(project_arg()),
        update("fix", "Mark an error fixed"),
        update("ignore", "Ignore an error"),
        update("open", "Reopen an error"),
        update("snooze", "Snooze an error until a reopen rule fires")
            .arg(Arg::new("for").long("for").value_name("DURATION").conflicts_with_all(["occurrences", "users"]).help("Reopen if it occurs after this long, e.g. 12h or 7d"))
            .arg(
                Arg::new("occurrences")
                    .long("occurrences")
                    .conflicts_with("users")
                    .value_name("N")
                    .value_parser(clap::value_parser!(u64))
                    .help("Reopen after N more occurrences (with --hours: N occurrences within that window)"),
            )
            .arg(Arg::new("hours").long("hours").value_name("H").value_parser(clap::value_parser!(u64)).requires("occurrences"))
            .arg(
                Arg::new("users")
                    .long("users")
                    .value_name("N")
                    .value_parser(clap::value_parser!(u64))
                    .help("Reopen after N more users are affected"),
            ),
    ]
}

fn op(id: &str) -> &'static Operation {
    Registry::load()
        .get(id)
        .unwrap_or_else(|| panic!("spec operation {id} exists (checked by tests)"))
}

fn input(m: &ArgMatches, pairs: &[(&str, &str)]) -> CallInput {
    let mut input = CallInput::default();
    if let Ok(Some(p)) = m.try_get_one::<String>("project") {
        input.path.insert("project_id".into(), p.clone());
    }
    for (k, arg) in pairs {
        if let Some(v) = m.get_one::<String>(arg) {
            input.path.insert(k.to_string(), v.clone());
        }
    }
    input
}

fn run_op(ctx: &mut Ctx, id: &str, mut input: CallInput, g: &GlobalOpts) -> Result<i32> {
    let op = op(id);
    fill_defaults(ctx, op, &mut input, g)?;
    execute(ctx, op, &input, g).map(|_| 0)
}

/// "90s", "30m", "12h", "7d", or a bare number of seconds.
pub fn parse_duration(s: &str) -> Result<u64> {
    let s = s.trim();
    let (num, unit) = match s.char_indices().last() {
        Some((i, c)) if c.is_ascii_alphabetic() => (&s[..i], c),
        _ => (s, 's'),
    };
    let n: u64 = num
        .parse()
        .map_err(|_| Error::Usage(format!("{s:?} is not a duration; use e.g. 30m, 12h or 7d")))?;
    let factor = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        'w' => 604_800,
        _ => {
            return Err(Error::Usage(format!(
                "{s:?} is not a duration; use e.g. 30m, 12h or 7d"
            )));
        }
    };
    n.checked_mul(factor)
        .ok_or_else(|| Error::Usage(format!("{s:?} is too long a duration")))
}

fn reopen_rules(m: &ArgMatches) -> Result<Value> {
    if let Some(d) = m.get_one::<String>("for") {
        return Ok(json!({"reopen_if": "occurs_after", "seconds": parse_duration(d)?}));
    }
    if let Some(n) = m.get_one::<u64>("occurrences") {
        return Ok(match m.get_one::<u64>("hours") {
            Some(h) => {
                json!({"reopen_if": "n_occurrences_in_m_hours", "occurrences": n, "hours": h})
            }
            None => json!({"reopen_if": "n_additional_occurrences", "additional_occurrences": n}),
        });
    }
    if let Some(n) = m.get_one::<u64>("users") {
        return Ok(json!({"reopen_if": "n_additional_users", "additional_users": n}));
    }
    Err(Error::Usage("snooze needs a reopen rule: --for <duration>, --occurrences <n> [--hours <h>] or --users <n>".into()))
}

/// The bare `bgsng errors` / `bgsng projects`.
pub fn run_group_default(
    ctx: &mut Ctx,
    group: &str,
    m: &ArgMatches,
    g: &GlobalOpts,
) -> Result<i32> {
    match group {
        "errors" => {
            let mut inp = input(m, &[]);
            if let Some(s) = m.get_one::<String>("status") {
                inp.filters
                    .push(parse_filter(&format!("error.status:eq:{s}"))?);
            }
            if let Some(s) = m.get_one::<String>("since") {
                inp.filters
                    .push(parse_filter(&format!("event.since:eq:{s}"))?);
            }
            for f in m.get_many::<String>("filter").into_iter().flatten() {
                inp.filters.push(parse_filter(f)?);
            }
            run_op(ctx, "listProjectErrors", inp, g)
        }
        _ => {
            let mut inp = CallInput::default();
            if let Some(o) = m.get_one::<String>("org") {
                inp.path.insert("organization_id".into(), o.clone());
            }
            run_op(ctx, "getOrganizationProjects", inp, g)
        }
    }
}

pub fn run(ctx: &mut Ctx, name: &str, m: &ArgMatches, g: &GlobalOpts) -> Result<i32> {
    match name {
        "orgs" => run_op(ctx, "listUserOrganizations", CallInput::default(), g),
        "error" => show_error(ctx, m, g),
        "events" => run_op(
            ctx,
            "listEventsOnError",
            input(m, &[("error_id", "error_id")]),
            g,
        ),
        "event" => run_op(
            ctx,
            "viewEventById",
            input(m, &[("event_id", "event_id")]),
            g,
        ),
        "comment" => {
            let mut inp = input(m, &[("error_id", "error_id")]);
            let msg = m.get_one::<String>("message").cloned().unwrap_or_default();
            inp.body_fields.insert("message".into(), Value::String(msg));
            run_op(ctx, "createCommentOnError", inp, g)
        }
        "fix" | "ignore" | "open" | "snooze" => {
            let mut inp = input(m, &[("error_id", "error_id")]);
            inp.body_fields
                .insert("operation".into(), Value::String(name.into()));
            if name == "snooze" {
                inp.body_fields
                    .insert("reopen_rules".into(), reopen_rules(m)?);
            }
            run_op(ctx, "updateErrorOnProject", inp, g)
        }
        other => Err(Error::Usage(format!("unknown shortcut {other}"))),
    }
}

/// The event's first exception and where it was thrown: the first in-project frame,
/// else the top frame. The v2 API uses snake_case keys.
fn event_summary(ev: &Value) -> Value {
    let exc = ev.pointer("/exceptions/0");
    let text = |v: Option<&Value>, key: &str| {
        v.and_then(|v| v.get(key))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let class = text(exc, "error_class");
    let message = text(exc, "message");
    let frames = exc
        .and_then(|e| e.get("stacktrace"))
        .and_then(Value::as_array);
    let frame = frames.and_then(|f| {
        f.iter()
            .find(|fr| fr.get("in_project").and_then(Value::as_bool) == Some(true))
            .or_else(|| f.first())
    });
    let at = frame.map(|f| {
        let line = f
            .get("line_number")
            .filter(|l| !l.is_null())
            .map(|l| l.to_string())
            .unwrap_or_else(|| "?".into());
        format!(
            "{}:{line} {}",
            text(Some(f), "file"),
            text(Some(f), "method")
        )
        .trim()
        .to_string()
    });
    let mut out = serde_json::Map::new();
    for key in ["id", "received_at", "context", "severity"] {
        if let Some(v) = ev.get(key) {
            out.insert(key.into(), v.clone());
        }
    }
    if !class.is_empty() || !message.is_empty() {
        out.insert(
            "exception".into(),
            Value::String(format!("{class}: {message}")),
        );
    }
    if let Some(at) = at {
        out.insert("at".into(), Value::String(at));
    }
    Value::Object(out)
}

fn show_error(ctx: &mut Ctx, m: &ArgMatches, g: &GlobalOpts) -> Result<i32> {
    let view = op("viewErrorOnProject");
    let latest = op("viewLatestEventOnError");
    let mut inp = input(m, &[("error_id", "error_id")]);
    fill_defaults(ctx, view, &mut inp, g)?;
    let error_req = prepare(&g.base_url, view, &inp)?;
    let latest_req = prepare(&g.base_url, latest, &inp)?;
    if g.dry_run {
        return emit(
            ctx,
            &format!(
                "{}\n{}",
                client::describe(&error_req),
                client::describe(&latest_req)
            ),
        )
        .map(|_| 0);
    }
    let (token, _) = auth::resolve_token(ctx)?;
    let client = Client::new(token);
    let one = PageOpts::default();
    let mut error = client
        .send(&error_req, &one, Some(&view.id))?
        .body
        .unwrap_or(Value::Null);
    let mut event = client
        .send(&latest_req, &one, Some(&latest.id))?
        .body
        .unwrap_or(Value::Null);
    if !g.show_secrets {
        render::redact_secrets(&mut error);
        render::redact_secrets(&mut event);
    }
    if g.json {
        let body = json!({"error": error, "latest_event": event});
        return emit(
            ctx,
            &render::render_json(&Response {
                status: 200,
                body: Some(body),
                total_count: None,
                next_url: None,
            }),
        )
        .map(|_| 0);
    }
    let w = width(ctx);
    let mut text = String::new();
    if let Value::Object(map) = &error {
        text.push_str(&render::key_values(map, w));
    }
    if let Value::Object(map) = &event_summary(&event) {
        text.push_str("\nLatest event\n");
        text.push_str(&render::key_values(map, w));
    }
    text.push_str(render::AGENT_HINT);
    text.push('\n');
    emit(ctx, &text).map(|_| 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_operations_exist() {
        for id in [
            "listProjectErrors",
            "getOrganizationProjects",
            "listUserOrganizations",
            "viewErrorOnProject",
            "viewLatestEventOnError",
            "listEventsOnError",
            "viewEventById",
            "createCommentOnError",
            "updateErrorOnProject",
        ] {
            assert!(Registry::load().get(id).is_some(), "{id}");
        }
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("7d").unwrap(), 604_800);
        assert_eq!(parse_duration("30m").unwrap(), 1800);
        assert_eq!(parse_duration("90").unwrap(), 90);
        assert!(parse_duration("soon").is_err());
        assert!(parse_duration("3y").is_err());
        assert!(parse_duration("999999999999999d").is_err());
        assert!(parse_duration("99999999999999999999").is_err());
    }
}
