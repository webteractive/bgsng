//! The spec-driven half of the CLI: one clap group per tag, one subcommand per
//! operation, and the translation from parsed flags to a `CallInput`.

use std::io::Read;

use clap::builder::PossibleValuesParser;
use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{Map, Number, Value};

use crate::error::{Error, Result};
use crate::names::{self, Origin};
use crate::request::{CallInput, QueryValue, parse_filter, read_body_arg};
use crate::spec::{Operation, ParamIn, ParamKind, Registry};

pub const ARG_QUERY: &str = "query";
pub const ARG_BODY: &str = "body";
pub const ARG_FILTER: &str = "filter";

/// Path parameters that may be omitted and come from BGSNG_PROJECT / BGSNG_ORG or the
/// config file, and that accept a name or slug as well as an id.
pub const DEFAULTED: &[&str] = &["project_id", "organization_id"];

/// One clap group per spec tag, each holding its operations and its aliased ones.
pub fn build_groups(reg: &Registry) -> Vec<Command> {
    names::groups(reg)
        .into_iter()
        .map(|group| {
            let mut cmd = Command::new(group.clone())
                .about(group_about(&group))
                .subcommand_required(true)
                .arg_required_else_help(true);
            for op in &reg.ops {
                if names::group_of(op) == group || names::alias_groups(op).contains(&group) {
                    cmd = cmd.subcommand(op_command(op));
                }
            }
            cmd
        })
        .collect()
}

fn group_about(group: &str) -> String {
    match group {
        "current-user" => "Your organizations, saved searches and projects".into(),
        "errors" => "Errors, events, comments, pivots and trends".into(),
        "integrations" => "Configured integrations".into(),
        "organizations" => "Organizations, collaborators, teams and data requests".into(),
        "projects" => "Projects, releases, feature flags, event fields and performance".into(),
        "scim" => "SCIM users and groups".into(),
        other => format!("{other} operations"),
    }
}

/// The operation a matched `group op` pair names.
pub fn find_op<'a>(reg: &'a Registry, group: &str, command: &str) -> Option<&'a Operation> {
    reg.ops.iter().find(|op| {
        names::command_name(op) == command
            && (names::group_of(op) == group
                || names::alias_groups(op).contains(&group.to_string()))
    })
}

fn help_for(description: Option<&str>, kind: &ParamKind, default: Option<&Value>) -> String {
    let mut h = description.map(first_paragraph).unwrap_or_default();
    match kind {
        ParamKind::Object => h.push_str(" (JSON)"),
        ParamKind::Array(_) => h.push_str(" (repeatable)"),
        _ => {}
    }
    if let Some(d) = default {
        let d = match d {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        h.push_str(&format!(" [default: {d}]"));
    }
    h.trim().to_string()
}

fn first_paragraph(s: &str) -> String {
    s.split("\n\n")
        .next()
        .unwrap_or("")
        .replace('\n', " ")
        .trim()
        .to_string()
}

fn value_arg(id: String, kind: &ParamKind) -> Arg {
    let arg = Arg::new(id.clone()).long(id).value_name(value_name(kind));
    match kind {
        ParamKind::Enum(values) => arg.value_parser(PossibleValuesParser::new(values.clone())),
        ParamKind::Boolean => arg.value_parser(["true", "false"]),
        ParamKind::Array(inner) => {
            let arg = arg.action(ArgAction::Append);
            match inner.as_ref() {
                ParamKind::Enum(values) => {
                    arg.value_parser(PossibleValuesParser::new(values.clone()))
                }
                _ => arg,
            }
        }
        _ => arg,
    }
}

fn value_name(kind: &ParamKind) -> &'static str {
    match kind {
        ParamKind::Integer | ParamKind::Number => "NUMBER",
        ParamKind::Boolean => "BOOL",
        ParamKind::Object => "JSON",
        _ => "VALUE",
    }
}

pub fn op_command(op: &Operation) -> Command {
    let mut cmd = Command::new(names::command_name(op)).about(op.summary.clone());
    if let Some(d) = &op.description {
        cmd = cmd.long_about(format!("{}\n\n{d}", op.summary));
    }
    for p in &op.params {
        let origin = match p.location {
            ParamIn::Path => Origin::Path,
            ParamIn::Query => Origin::Query,
        };
        let flag = names::flag_name(op, &p.name, origin);
        if flag == "per-page" {
            continue;
        }
        let arg = value_arg(flag, &p.kind)
            .help(help_for(
                p.description.as_deref(),
                &p.kind,
                p.default.as_ref(),
            ))
            .required(p.location == ParamIn::Path && !DEFAULTED.contains(&p.name.as_str()))
            .help_heading(if p.location == ParamIn::Path {
                "Path"
            } else {
                "Query"
            });
        cmd = cmd.arg(arg);
    }
    if op.param("filters").is_some() {
        cmd = cmd.arg(
            Arg::new(ARG_FILTER)
                .long(ARG_FILTER)
                .value_name("FIELD:TYPE:VALUE")
                .action(ArgAction::Append)
                .help(
                    "Filter shorthand, e.g. error.status:eq:open or event.since:eq:7d (repeatable)",
                )
                .help_heading("Query"),
        );
    }
    cmd = cmd.arg(
        Arg::new(ARG_QUERY)
            .long(ARG_QUERY)
            .value_name("KEY=VALUE")
            .action(ArgAction::Append)
            .help("Extra query parameter the spec does not list (repeatable)")
            .help_heading("Query"),
    );
    if let Some(fields) = &op.body {
        for f in fields {
            let flag = names::flag_name(op, &f.name, Origin::Body);
            let mut help = help_for(f.description.as_deref(), &f.kind, None);
            if f.required {
                help = format!("(required) {help}");
            }
            cmd = cmd.arg(value_arg(flag, &f.kind).help(help).help_heading("Body"));
        }
        cmd = cmd.arg(
            Arg::new(ARG_BODY)
                .long(ARG_BODY)
                .value_name("JSON|@FILE|-")
                .help("The whole request body; field flags are merged over it")
                .help_heading("Body"),
        );
    }
    cmd
}

fn typed(kind: &ParamKind, raw: &str, flag: &str) -> Result<Value> {
    let bad = |what: &str| Error::Usage(format!("--{flag} needs {what}, got {raw:?}"));
    Ok(match kind {
        ParamKind::Integer => Value::Number(
            raw.parse::<i64>()
                .map_err(|_| bad("a whole number"))?
                .into(),
        ),
        ParamKind::Number => Value::Number(
            raw.parse::<f64>()
                .ok()
                .and_then(Number::from_f64)
                .ok_or_else(|| bad("a number"))?,
        ),
        ParamKind::Boolean => Value::Bool(raw == "true"),
        ParamKind::Object => serde_json::from_str(raw).map_err(|_| bad("JSON"))?,
        _ => Value::String(raw.to_string()),
    })
}

fn values(m: &ArgMatches, id: &str) -> Vec<String> {
    m.get_many::<String>(id)
        .map(|v| v.cloned().collect())
        .unwrap_or_default()
}

pub fn to_call_input(op: &Operation, m: &ArgMatches, stdin: &mut dyn Read) -> Result<CallInput> {
    let mut input = CallInput::default();
    for p in &op.params {
        let origin = match p.location {
            ParamIn::Path => Origin::Path,
            ParamIn::Query => Origin::Query,
        };
        let flag = names::flag_name(op, &p.name, origin);
        if flag == "per-page" {
            continue;
        }
        let given = values(m, &flag);
        if given.is_empty() {
            continue;
        }
        match (p.location, &p.kind) {
            (ParamIn::Path, _) => {
                input.path.insert(p.name.clone(), given[0].clone());
            }
            (ParamIn::Query, ParamKind::Array(_)) => {
                input.query.push((p.name.clone(), QueryValue::List(given)))
            }
            (ParamIn::Query, ParamKind::Object) => input.query.push((
                p.name.clone(),
                QueryValue::Json(typed(&p.kind, &given[0], &flag)?),
            )),
            (ParamIn::Query, _) => input
                .query
                .push((p.name.clone(), QueryValue::Scalar(given[0].clone()))),
        }
    }
    if op.param("filters").is_some() {
        for f in values(m, ARG_FILTER) {
            input.filters.push(parse_filter(&f)?);
        }
    }
    for kv in values(m, ARG_QUERY) {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| Error::Usage(format!("--query takes KEY=VALUE, got {kv:?}")))?;
        input
            .query
            .push((k.to_string(), QueryValue::Scalar(v.to_string())));
    }
    if let Some(fields) = &op.body {
        if let Some(raw) = m.get_one::<String>(ARG_BODY) {
            input.body = Some(read_body_arg(raw, stdin)?);
        }
        let mut map = Map::new();
        for f in fields {
            let flag = names::flag_name(op, &f.name, Origin::Body);
            let given = values(m, &flag);
            if given.is_empty() {
                continue;
            }
            let v = match &f.kind {
                ParamKind::Array(inner) => Value::Array(
                    given
                        .iter()
                        .map(|g| typed(inner, g, &flag))
                        .collect::<Result<Vec<_>>>()?,
                ),
                kind => typed(kind, &given[0], &flag)?,
            };
            map.insert(f.name.clone(), v);
        }
        input.body_fields = map;
    }
    Ok(input)
}
