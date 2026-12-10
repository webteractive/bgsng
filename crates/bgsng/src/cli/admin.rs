//! bgsng's own commands: config, api, ops, auth and doctor.

use clap::{Arg, ArgMatches, Command};
use serde_json::{Value, json};

use crate::auth::{self, StatusReport, TokenSource};
use crate::client::Response;
use crate::config::{Config, KEYS};
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::names;
use crate::render;
use crate::request::{Prepared, QueryValue, encode_query, read_body_arg};
use crate::safety;
use crate::secret::Secret;
use crate::spec::{Method, Registry};
use crate::update::{self, Outcome};

use super::{GlobalOpts, emit, send_prepared, show};

pub fn config_command() -> Command {
    let key = || Arg::new("key").value_parser(KEYS.to_vec()).required(true);
    Command::new("config")
        .about("Defaults for project, org and base-url (no secrets)")
        .subcommand_required(true)
        .subcommand(
            Command::new("get")
                .about("Print one key, or every set key")
                .arg(Arg::new("key").value_parser(KEYS.to_vec())),
        )
        .subcommand(
            Command::new("set")
                .about("Set a key")
                .arg(key())
                .arg(Arg::new("value").required(true)),
        )
        .subcommand(Command::new("unset").about("Remove a key").arg(key()))
}

/// Exit 1 from `get` when the key is not set, so scripts can branch on it.
pub fn config(ctx: &mut Ctx, m: &ArgMatches) -> Result<i32> {
    let path = ctx.config_path.clone();
    let mut cfg = Config::load(&path)?;
    match m.subcommand() {
        Some(("get", sub)) => match sub.get_one::<String>("key") {
            Some(key) => match cfg.get(key)? {
                Some(v) => emit(ctx, &format!("{v}\n")).map(|_| 0),
                None => Ok(1),
            },
            None => {
                let mut text = String::new();
                for key in KEYS {
                    if let Some(v) = cfg.get(key)? {
                        text.push_str(&format!("{key:<9} {v}\n"));
                    }
                }
                if text.is_empty() {
                    text = format!(
                        "Nothing set in {}. Try `bgsng config set project <name>`.\n",
                        path.display()
                    );
                }
                emit(ctx, &text).map(|_| 0)
            }
        },
        Some(("set", sub)) => {
            let key = sub.get_one::<String>("key").expect("required");
            let value = sub.get_one::<String>("value").expect("required");
            if key == "base-url" {
                super::check_base_url(value)?;
            }
            cfg.set(key, Some(value.clone()))?;
            cfg.save(&path)?;
            Ok(0)
        }
        Some(("unset", sub)) => {
            let key = sub.get_one::<String>("key").expect("required");
            cfg.set(key, None)?;
            cfg.save(&path)?;
            Ok(0)
        }
        _ => Err(Error::Usage("see `bgsng config --help`".into())),
    }
}

// ---- api, ops, auth, doctor ----

pub fn commands() -> Vec<Command> {
    vec![
        Command::new("api")
            .about("Send a raw request to any Data Access API path")
            .arg(
                Arg::new("method")
                    .value_name("METHOD")
                    .required(true)
                    .help("GET, POST, PUT, PATCH or DELETE"),
            )
            .arg(
                Arg::new("path")
                    .value_name("PATH")
                    .required(true)
                    .help("e.g. /user/organizations"),
            )
            .arg(
                Arg::new("query")
                    .long("query")
                    .value_name("KEY=VALUE")
                    .action(clap::ArgAction::Append)
                    .help("Query parameter (repeatable)"),
            )
            .arg(
                Arg::new("body")
                    .long("body")
                    .value_name("JSON|@FILE|-")
                    .help("Request body"),
            ),
        Command::new("ops")
            .about("List every API operation and the command that runs it")
            .arg(
                Arg::new("search")
                    .long("search")
                    .value_name("TEXT")
                    .help("Only operations whose id, command, path or summary contains TEXT"),
            ),
        Command::new("auth")
            .about("Manage the Bugsnag token in the Keychain")
            .subcommand_required(true)
            .subcommand(
                Command::new("login")
                    .about("Validate a personal auth token and store it in the Keychain")
                    .arg(
                        Arg::new("from-env")
                            .long("from-env")
                            .action(clap::ArgAction::SetTrue)
                            .help("Import BUGSNAG_AUTH_TOKEN from this shell instead of prompting"),
                    ),
            )
            .subcommand(Command::new("logout").about("Remove the token from the Keychain"))
            .subcommand(
                Command::new("status")
                    .about("Which token is in use and whether Bugsnag accepts it"),
            ),
        Command::new("doctor").about("Check the token, base URL, config and embedded spec"),
        Command::new("self-update")
            .about("Replace this bgsng with the latest release (needs the gh CLI)")
            .arg(
                Arg::new("check")
                    .long("check")
                    .action(clap::ArgAction::SetTrue)
                    .help("Only say whether a newer release exists"),
            ),
    ]
}

fn source_name(s: Option<TokenSource>) -> &'static str {
    match s {
        Some(TokenSource::Env) => "env",
        Some(TokenSource::Keychain) => "keychain",
        None => "none",
    }
}

fn status_json(r: &StatusReport) -> Value {
    json!({
        "source": r.source.map(|s| source_name(Some(s))),
        "valid": r.valid,
        "env_override": r.env_override,
    })
}

/// 0 when Bugsnag accepts the token, 6 when it could not be reached, else 3.
fn status_exit(r: &StatusReport) -> i32 {
    match (r.source, r.valid) {
        (_, Some(true)) => 0,
        (Some(_), None) => 6,
        _ => 3,
    }
}

fn valid_text(r: &StatusReport) -> &'static str {
    match (r.source, r.valid) {
        (_, Some(true)) => "yes",
        (_, Some(false)) => "no: Bugsnag rejected it",
        (Some(_), None) => "unknown: could not reach Bugsnag",
        (None, None) => "-",
    }
}

pub fn api(ctx: &mut Ctx, m: &ArgMatches, g: &GlobalOpts) -> Result<i32> {
    let raw_method = m.get_one::<String>("method").expect("required");
    let method = Method::parse(raw_method).ok_or_else(|| {
        Error::Usage(format!(
            "{raw_method:?} is not one of GET, POST, PUT, PATCH, DELETE"
        ))
    })?;
    let path = m.get_one::<String>("path").expect("required");
    // Normalise before matching against the spec, so "//" or "x/../" cannot slip a
    // destructive call past the template match. Dot segments are refused outright.
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.iter().any(|s| *s == "." || *s == "..") {
        return Err(Error::Usage(format!(
            "{path:?}: paths may not contain . or .. segments"
        )));
    }
    let path = format!("/{}", segments.join("/"));
    let mut query = Vec::new();
    for kv in m.get_many::<String>("query").into_iter().flatten() {
        let (k, v) = kv
            .split_once('=')
            .ok_or_else(|| Error::Usage(format!("--query takes KEY=VALUE, got {kv:?}")))?;
        query.push((k.to_string(), QueryValue::Scalar(v.to_string())));
    }
    let body = match m.get_one::<String>("body") {
        Some(raw) => {
            let mut stdin = std::mem::replace(&mut ctx.stdin, Box::new(std::io::empty()));
            let b = read_body_arg(raw, &mut stdin);
            ctx.stdin = stdin;
            Some(b?)
        }
        None => None,
    };
    let mut url = format!("{}{path}", g.base_url.trim_end_matches('/'));
    let q = encode_query(&query, &[]);
    if !q.is_empty() {
        url.push(if url.contains('?') { '&' } else { '?' });
        url.push_str(&q);
    }
    let req = Prepared { method, url, body };
    let op = safety::match_raw(Registry::load(), method, &path);
    send_prepared(ctx, &req, op, g).map(|_| 0)
}

pub fn ops(ctx: &mut Ctx, m: &ArgMatches, g: &GlobalOpts) -> Result<i32> {
    let needle = m.get_one::<String>("search").map(|s| s.to_lowercase());
    let rows: Vec<Value> = Registry::load()
        .ops
        .iter()
        .map(|op| {
            json!({
                "group": names::group_of(op),
                "command": names::command_name(op),
                "operation_id": op.id,
                "method": op.method.as_str(),
                "path": op.path,
                "summary": op.summary,
                "destructive": safety::is_destructive(op, None),
            })
        })
        .filter(|row| match &needle {
            None => true,
            Some(n) => ["operation_id", "command", "path", "summary"]
                .iter()
                .any(|k| {
                    row[k]
                        .as_str()
                        .unwrap_or("")
                        .to_lowercase()
                        .contains(n.as_str())
                }),
        })
        .collect();
    let resp = Response {
        status: 200,
        body: Some(Value::Array(rows)),
        total_count: None,
        next_url: None,
    };
    show(ctx, g, Some("ops"), &resp).map(|_| 0)
}

pub fn auth_cmd(ctx: &mut Ctx, m: &ArgMatches, g: &GlobalOpts) -> Result<i32> {
    match m.subcommand() {
        Some(("login", sub)) => {
            let from_env = sub.get_flag("from-env");
            let prompt = || {
                rpassword::prompt_password("Bugsnag personal auth token (input hidden): ")
                    .map(Secret::new)
                    .map_err(|e| Error::Usage(format!("could not read the token: {e}")))
            };
            auth::login(ctx, &g.base_url, from_env, &prompt)?;
            emit(
                ctx,
                "Token validated and stored in the Keychain (service bgsng, account default).\n",
            )?;
            Ok(0)
        }
        Some(("logout", _)) => {
            auth::logout(ctx)?;
            emit(ctx, "Removed the bgsng token from the Keychain.\n")?;
            Ok(0)
        }
        Some(("status", _)) => {
            let r = auth::status(ctx, &g.base_url);
            let text = if g.json {
                format!("{}\n", status_json(&r))
            } else {
                let mut t = format!(
                    "token  {}\nvalid  {}\n",
                    match r.source {
                        Some(TokenSource::Env) => "BGSNG_TOKEN (environment)",
                        Some(TokenSource::Keychain) => "Keychain (bgsng/default)",
                        None => "none: run `bgsng auth login`",
                    },
                    valid_text(&r)
                );
                if r.env_override {
                    t.push_str("BGSNG_TOKEN is set and overrides the Keychain token.\n");
                }
                t
            };
            emit(ctx, &text)?;
            Ok(status_exit(&r))
        }
        _ => Err(Error::Usage("see `bgsng auth --help`".into())),
    }
}

pub fn doctor(ctx: &mut Ctx, g: &GlobalOpts) -> Result<i32> {
    let r = auth::status(ctx, &g.base_url);
    let config_found = ctx.config_path.exists();
    let ops = Registry::load().ops.len();
    let ok = r.valid == Some(true);
    let text = if g.json {
        format!(
            "{}\n",
            json!({
                "version": crate::version::line(),
                "base_url": g.base_url,
                "config": {"path": ctx.config_path.display().to_string(), "found": config_found},
                "spec_operations": ops,
                "token": status_json(&r),
                "ok": ok,
            })
        )
    } else {
        let mut t = format!(
            "bgsng    {}\nbase url {}\nconfig   {} ({})\nspec     {ops} operations\ntoken    {}\nvalid    {}\n",
            crate::version::line(),
            g.base_url,
            ctx.config_path.display(),
            if config_found {
                "found"
            } else {
                "not found, using defaults"
            },
            match r.source {
                Some(TokenSource::Env) => "BGSNG_TOKEN (environment)",
                Some(TokenSource::Keychain) => "Keychain (bgsng/default)",
                None => "none: run `bgsng auth login`",
            },
            valid_text(&r)
        );
        if r.env_override {
            t.push_str("note     BGSNG_TOKEN is set and overrides the Keychain token.\n");
        }
        t.push_str(render::AGENT_HINT);
        t.push('\n');
        t
    };
    emit(ctx, &text)?;
    Ok(status_exit(&r))
}

/// `bgsng self-update [--check]`. Never contacts Bugsnag, so it runs without the
/// global options (a bad config must not block updating to a fixed release).
pub fn self_update(ctx: &mut Ctx, m: &ArgMatches, json: bool) -> Result<i32> {
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| Error::Update(format!("could not find this bgsng's path: {e}")))?;
    let check = m.get_flag("check");
    let outcome = update::self_update(&*ctx.runner, crate::version::VERSION, &exe, check)?;
    let (current, latest, available, updated) = match &outcome {
        Outcome::Current { version } => (version.clone(), version.clone(), false, false),
        Outcome::Available { current, latest } => (current.clone(), latest.clone(), true, false),
        Outcome::Updated { from, to, .. } => (from.clone(), to.clone(), false, true),
    };
    let text = if json {
        format!(
            "{}\n",
            json!({
                "current": current,
                "latest": latest,
                "available": available,
                "updated": updated,
                "path": exe.display().to_string(),
            })
        )
    } else {
        match outcome {
            Outcome::Current { version } => format!("bgsng {version} is up to date.\n"),
            Outcome::Available { current, latest } => {
                format!(
                    "bgsng {latest} is available; this is {current}. Run `bgsng self-update`.\n"
                )
            }
            Outcome::Updated { from, to, path } => {
                format!("Updated {} from {from} to {to}.\n", path.display())
            }
        }
    };
    emit(ctx, &text).map(|_| 0)
}
