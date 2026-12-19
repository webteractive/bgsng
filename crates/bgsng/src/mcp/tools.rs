//! The MCP tool catalogue, derived from the clap command tree so that every CLI
//! command is a tool and every one of its args is a tool property.

use clap::{Arg, ArgAction, Command};
use serde_json::{Map, Value, json};

use crate::cli::{self, generated, shortcuts};
use crate::error::{Error, Result};
use crate::names;
use crate::safety;
use crate::spec::{Method, Registry};

/// Commands that are not tools: clap's help, and the server itself.
pub const EXCLUDED_COMMANDS: &[&str] = &["help", "mcp"];
/// Args no tool exposes. `json` is always on; `yes` and `base-url` would let a caller
/// skip confirmation or send the token elsewhere, and `show-secrets` would put API keys
/// and tokens into the transcript.
pub const EXCLUDED_ARGS: &[&str] = &["json", "yes", "base-url", "show-secrets", "help", "version"];

/// One CLI command served as a tool.
#[derive(Debug, Clone)]
pub struct Tool {
    pub name: String,
    pub path: Vec<String>,
    pub description: String,
    pub args: Vec<ToolArg>,
    pub annotations: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct ToolArg {
    pub id: String,
    pub long: Option<String>,
    pub position: Option<usize>,
    pub kind: ArgKind,
    pub required: bool,
    pub help: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ArgKind {
    Flag,
    Value,
    Integer,
    Number,
    Choice(Vec<String>),
    Many,
    Json,
}

impl ToolArg {
    /// The property name: the arg id with `-` as `_`.
    pub fn prop(&self) -> String {
        self.id.replace('-', "_")
    }
}

fn is_auth_login(path: &[String]) -> bool {
    path == ["auth", "login"]
}

fn kind_of(arg: &Arg) -> ArgKind {
    match arg.get_action() {
        ArgAction::SetTrue => return ArgKind::Flag,
        ArgAction::Append => return ArgKind::Many,
        _ => {}
    }
    let parser = arg.get_value_parser().type_id();
    let typed = |p: clap::builder::ValueParser| p.type_id();
    if parser == typed(clap::value_parser!(u64).into())
        || parser == typed(clap::value_parser!(u32).into())
    {
        return ArgKind::Integer;
    }
    let choices: Vec<String> = arg
        .get_possible_values()
        .iter()
        .map(|p| p.get_name().to_string())
        .collect();
    if !choices.is_empty() {
        return ArgKind::Choice(choices);
    }
    let value_name = arg
        .get_value_names()
        .and_then(|v| v.first())
        .map(|s| s.as_str());
    match (arg.get_id().as_str(), value_name) {
        (generated::ARG_BODY, _) | (_, Some("JSON")) => ArgKind::Json,
        (_, Some("NUMBER")) => ArgKind::Number,
        _ => ArgKind::Value,
    }
}

fn tool_arg(arg: &Arg) -> ToolArg {
    ToolArg {
        id: arg.get_id().to_string(),
        long: arg.get_long().map(String::from),
        position: arg.get_index(),
        kind: kind_of(arg),
        required: arg.is_required_set(),
        help: arg.get_help().map(|h| h.to_string()).unwrap_or_default(),
    }
}

fn annotations(path: &[String]) -> Option<Value> {
    let [group, command] = path else { return None };
    let op = generated::find_op(Registry::load(), group, command)?;
    Some(json!({
        "readOnlyHint": op.method == Method::Get,
        "destructiveHint": safety::is_destructive(op, None),
    }))
}

fn to_tool(cmd: &Command, path: Vec<String>, name: String) -> Tool {
    let mut description = cmd.get_about().map(|a| a.to_string()).unwrap_or_default();
    if let Some(long) = cmd.get_long_about() {
        description = long.to_string();
    }
    let args = cmd
        .get_arguments()
        .filter(|a| {
            let id = a.get_id().as_str();
            !(EXCLUDED_ARGS.contains(&id) || (is_auth_login(&path) && id == "from-env"))
        })
        .map(tool_arg)
        .collect();
    Tool {
        name,
        annotations: annotations(&path),
        path,
        description,
        args,
    }
}

/// True when `path` is an operation listed under a group other than its home one.
fn is_alias(path: &[String]) -> bool {
    let [group, command] = path else { return false };
    generated::find_op(Registry::load(), group, command)
        .is_some_and(|op| names::group_of(op) != *group)
}

/// Every runnable command under `cmd`, with its path. An operation aliased into a
/// second group is served once, at its home group.
fn walk<'a>(cmd: &'a Command, prefix: &[String], out: &mut Vec<(Vec<String>, &'a Command)>) {
    for sub in cmd.get_subcommands() {
        let name = sub.get_name().to_string();
        if EXCLUDED_COMMANDS.contains(&name.as_str()) {
            continue;
        }
        let mut path = prefix.to_vec();
        path.push(name.clone());
        let leaf = sub.get_subcommands().all(|s| s.get_name() == "help");
        let combined = prefix.is_empty() && shortcuts::COMBINED_GROUPS.contains(&name.as_str());
        if (leaf && !is_alias(&path)) || combined {
            out.push((path.clone(), sub));
        }
        walk(sub, &path, out);
    }
}

fn snake(parts: &[String]) -> String {
    parts.join("_").replace('-', "_")
}

/// Every runnable CLI command as a tool, globals included. bgsng's own commands are
/// named by their path (`auth_login`); a spec operation by its bare command name when
/// no other operation or tool shares it, else by group and command (`errors_list`).
/// Names stay within 52 characters, so `mcp__bgsng__<name>` fits Claude's 64.
pub fn catalogue() -> Vec<Tool> {
    let mut root = cli::root();
    root.build();
    let mut found = Vec::new();
    walk(&root, &[], &mut found);
    let is_op = |path: &[String]| {
        path.len() == 2 && generated::find_op(Registry::load(), &path[0], &path[1]).is_some()
    };
    let own: Vec<String> = found
        .iter()
        .filter(|(p, _)| !is_op(p))
        .map(|(p, _)| snake(p))
        .collect();
    let mut counts = std::collections::HashMap::new();
    for (p, _) in found.iter().filter(|(p, _)| is_op(p)) {
        *counts.entry(snake(&p[1..])).or_insert(0) += 1;
    }
    found
        .into_iter()
        .map(|(path, cmd)| {
            let bare = snake(&path[path.len() - 1..]);
            let name = if is_op(&path) && counts[&bare] == 1 && !own.contains(&bare) {
                bare
            } else {
                snake(&path)
            };
            to_tool(cmd, path, name)
        })
        .collect()
}

fn property(arg: &ToolArg) -> Value {
    let mut p = match &arg.kind {
        ArgKind::Flag => json!({"type": "boolean"}),
        ArgKind::Integer => json!({"type": "integer"}),
        ArgKind::Number => json!({"type": "number"}),
        ArgKind::Value => json!({"type": "string"}),
        ArgKind::Choice(values) => json!({"type": "string", "enum": values}),
        ArgKind::Many => json!({"type": "array", "items": {"type": "string"}}),
        ArgKind::Json => json!({}),
    };
    if !arg.help.is_empty() {
        p["description"] = Value::String(arg.help.clone());
    }
    p
}

/// The tool's JSON Schema: one property per arg.
pub fn input_schema(tool: &Tool) -> Value {
    let properties: Map<String, Value> =
        tool.args.iter().map(|a| (a.prop(), property(a))).collect();
    let required: Vec<String> = tool
        .args
        .iter()
        .filter(|a| a.required)
        .map(ToolArg::prop)
        .collect();
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

/// Whether a boolean argument is set; `true` and `"true"` both count, as in `to_argv`.
pub fn flag_set(args: &Map<String, Value>, key: &str) -> bool {
    args.get(key)
        .is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"))
}

/// A JSON value as one argv string. Json args are always JSON text, so a body can
/// never be `-` (stdin) or `@path` (a file).
fn text(kind: &ArgKind, v: &Value) -> String {
    match (kind, v) {
        (ArgKind::Json, v) => v.to_string(),
        (_, Value::String(s)) => s.clone(),
        (_, v) => v.to_string(),
    }
}

/// The argv that runs `tool` with `args`. Flags are `--long=value` and positionals
/// follow `--`, so no value is ever read as a flag.
pub fn to_argv(tool: &Tool, args: &Map<String, Value>) -> Result<Vec<String>> {
    for key in args.keys() {
        if !tool.args.iter().any(|a| a.prop() == *key) {
            return Err(Error::Usage(format!(
                "{} has no argument {key:?}",
                tool.name
            )));
        }
    }
    let mut argv = vec!["bgsng".to_string()];
    argv.extend(tool.path.iter().cloned());
    let mut positionals: Vec<(usize, Vec<String>)> = Vec::new();
    for arg in &tool.args {
        let Some(v) = args.get(&arg.prop()) else {
            continue;
        };
        if v.is_null() {
            continue;
        }
        let values: Vec<String> = match (&arg.kind, v) {
            (ArgKind::Flag, _) => {
                if flag_set(args, &arg.prop()) {
                    argv.push(format!("--{}", arg.long.as_deref().unwrap_or(&arg.id)));
                }
                continue;
            }
            (ArgKind::Many, Value::Array(items)) => {
                items.iter().map(|i| text(&arg.kind, i)).collect()
            }
            (kind, v) => vec![text(kind, v)],
        };
        match (arg.position, &arg.long) {
            (Some(i), _) => positionals.push((i, values)),
            (None, Some(long)) => {
                argv.extend(values.into_iter().map(|v| format!("--{long}={v}")));
            }
            (None, None) => {}
        }
    }
    argv.push("--json".into());
    if is_auth_login(&tool.path) {
        argv.push("--from-env".into());
    }
    if !positionals.is_empty() {
        positionals.sort_by_key(|(i, _)| *i);
        argv.push("--".into());
        argv.extend(positionals.into_iter().flat_map(|(_, v)| v));
    }
    Ok(argv)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    use clap::Command;
    use serde_json::{Map, Value, json};

    use crate::cli::{self, generated, shortcuts};
    use crate::error::Error;
    use crate::names;
    use crate::spec::Registry;

    fn tool(name: &str) -> Tool {
        catalogue()
            .into_iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no tool {name}"))
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    /// Every subcommand path with no subcommands of its own, plus the combined groups.
    fn runnable(cmd: &Command, prefix: &[String], out: &mut BTreeSet<Vec<String>>) {
        for sub in cmd.get_subcommands() {
            let name = sub.get_name().to_string();
            if EXCLUDED_COMMANDS.contains(&name.as_str()) {
                continue;
            }
            let mut path = prefix.to_vec();
            path.push(name.clone());
            let leaf = sub.get_subcommands().all(|s| s.get_name() == "help");
            // An operation aliased into a second group is served once, at its home group.
            let alias = path.len() == 2
                && generated::find_op(Registry::load(), &path[0], &path[1])
                    .is_some_and(|op| names::group_of(op) != path[0]);
            let combined = prefix.is_empty() && shortcuts::COMBINED_GROUPS.contains(&name.as_str());
            if (leaf && !alias) || combined {
                out.insert(path.clone());
            }
            runnable(sub, &path, out);
        }
    }

    fn built_root() -> Command {
        let mut root = cli::root();
        root.build();
        root
    }

    fn find_cmd<'a>(root: &'a Command, path: &[String]) -> &'a Command {
        path.iter().fold(root, |c, name| {
            c.get_subcommands().find(|s| s.get_name() == name).unwrap()
        })
    }

    #[test]
    fn every_runnable_command_is_a_tool() {
        let mut expected = BTreeSet::new();
        runnable(&built_root(), &[], &mut expected);
        let got: BTreeSet<Vec<String>> = catalogue().into_iter().map(|t| t.path).collect();
        assert_eq!(got, expected);
    }

    #[test]
    fn every_arg_is_a_property() {
        let root = built_root();
        for t in catalogue() {
            let cmd = find_cmd(&root, &t.path);
            let schema = input_schema(&t);
            let props = schema["properties"].as_object().unwrap();
            for arg in cmd.get_arguments() {
                let id = arg.get_id().as_str();
                if EXCLUDED_ARGS.contains(&id) || (t.name == "auth_login" && id == "from-env") {
                    continue;
                }
                assert!(
                    props.contains_key(&id.replace('-', "_")),
                    "{} lacks {id}",
                    t.name
                );
            }
        }
    }

    #[test]
    fn names_are_unique_and_valid() {
        let mut seen = BTreeSet::new();
        for t in catalogue() {
            assert!(
                !t.name.is_empty()
                    && t.name.len() <= 52
                    && t.name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "bad tool name {:?}",
                t.name
            );
            assert!(seen.insert(t.name.clone()), "duplicate tool {}", t.name);
        }
    }

    #[test]
    fn excluded_args_never_appear() {
        for t in catalogue() {
            let schema = input_schema(&t);
            let props = schema["properties"].as_object().unwrap();
            for name in ["json", "yes", "base_url", "show_secrets", "help", "version"] {
                assert!(!props.contains_key(name), "{} exposes {name}", t.name);
            }
        }
        let login = input_schema(&tool("auth_login"));
        assert!(
            !login["properties"]
                .as_object()
                .unwrap()
                .contains_key("from_env")
        );
    }

    #[test]
    fn known_tools_exist() {
        for name in [
            "orgs",
            "errors",
            "comment",
            "api",
            "ops",
            "doctor",
            "version",
            "config_get",
            "config_set",
            "config_unset",
            "auth_login",
            "auth_logout",
            "auth_status",
            "self_update",
        ] {
            tool(name);
        }
        let schema = input_schema(&tool("errors"));
        for name in ["all", "limit", "per_page"] {
            assert!(
                schema["properties"].get(name).is_some(),
                "errors lacks {name}"
            );
        }
        assert_eq!(schema["properties"]["limit"]["type"], "integer");
        assert_eq!(schema["additionalProperties"], false);
    }

    #[test]
    fn generated_names_are_bare_unless_shared() {
        let path = |g: &str, c: &str| vec![g.to_string(), c.to_string()];
        let named = |p: Vec<String>| {
            catalogue()
                .into_iter()
                .find(|t| t.path == p)
                .unwrap_or_else(|| panic!("no tool at {p:?}"))
                .name
        };
        assert_eq!(
            named(path(
                "organizations",
                "get-organization-collaborator-project-access-counts"
            )),
            "get_organization_collaborator_project_access_counts"
        );
        assert_eq!(named(path("errors", "list")), "errors_list");
        assert_eq!(named(path("projects", "list")), "projects_list");
        assert_eq!(named(path("errors", "events")), "errors_events");
    }

    #[test]
    fn argv_puts_positionals_after_double_dash() {
        let argv = to_argv(
            &tool("comment"),
            &args(json!({"error_id": "e1", "message": "-1 still broken"})),
        )
        .unwrap();
        assert_eq!(argv[..2], ["bgsng", "comment"]);
        assert!(
            argv.ends_with(&[
                "--json".into(),
                "--".into(),
                "e1".into(),
                "-1 still broken".into()
            ]),
            "{argv:?}"
        );
    }

    #[test]
    fn argv_body_is_always_json_text() {
        let api = tool("api");
        let argv = to_argv(
            &api,
            &args(json!({"method": "POST", "path": "/x", "body": "@/etc/passwd"})),
        )
        .unwrap();
        assert!(
            argv.contains(&r#"--body="@/etc/passwd""#.to_string()),
            "{argv:?}"
        );
        let argv = to_argv(
            &api,
            &args(json!({"method": "POST", "path": "/x", "body": "-"})),
        )
        .unwrap();
        assert!(argv.contains(&r#"--body="-""#.to_string()), "{argv:?}");
        let argv = to_argv(
            &api,
            &args(json!({"method": "POST", "path": "/x", "body": {"a": 1}})),
        )
        .unwrap();
        assert!(argv.contains(&r#"--body={"a":1}"#.to_string()), "{argv:?}");
    }

    #[test]
    fn argv_flags() {
        let errors = tool("errors");
        let argv = to_argv(&errors, &args(json!({"all": true, "limit": 5}))).unwrap();
        assert!(argv.contains(&"--all".to_string()), "{argv:?}");
        assert!(argv.contains(&"--limit=5".to_string()), "{argv:?}");
        let argv = to_argv(&errors, &args(json!({"all": false}))).unwrap();
        assert!(!argv.contains(&"--all".to_string()), "{argv:?}");
        let argv = to_argv(&errors, &args(json!({"filter": ["a:eq:1", "b:eq:2"]}))).unwrap();
        assert!(argv.contains(&"--filter=a:eq:1".to_string()), "{argv:?}");
        assert!(argv.contains(&"--filter=b:eq:2".to_string()), "{argv:?}");
    }

    #[test]
    fn argv_rejects_unknown_property() {
        let err = to_argv(&tool("orgs"), &args(json!({"nope": 1}))).unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("nope")),
            "{err:?}"
        );
    }

    #[test]
    fn argv_rejects_excluded_property() {
        let err = to_argv(&tool("orgs"), &args(json!({"yes": true}))).unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("yes")),
            "{err:?}"
        );
    }

    #[test]
    fn argv_stringifies_numbers_for_strings() {
        let argv = to_argv(&tool("event"), &args(json!({"event_id": 42}))).unwrap();
        assert_eq!(argv.last().unwrap(), "42");
    }

    #[test]
    fn auth_login_always_from_env() {
        let argv = to_argv(&tool("auth_login"), &Map::new()).unwrap();
        assert_eq!(argv, ["bgsng", "auth", "login", "--json", "--from-env"]);
    }

    #[test]
    fn generated_ops_carry_annotations() {
        let t = catalogue()
            .into_iter()
            .find(|t| t.path.len() == 2 && t.annotations.is_some())
            .expect("a generated op tool");
        let a = t.annotations.unwrap();
        assert!(a["readOnlyHint"].is_boolean() && a["destructiveHint"].is_boolean());
        assert!(tool("orgs").annotations.is_none());
    }
}
