pub mod admin;
pub mod generated;
pub mod shortcuts;

use std::io::Write;

use clap::{Arg, ArgAction, ArgMatches, Command};

use crate::auth;
use crate::client::{self, Client, PageOpts};
use crate::config::Config;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::render;
use crate::request::{CallInput, Prepared, prepare};
use crate::resolve;
use crate::safety;
use crate::spec::{Operation, Registry};
use crate::version;

pub const DEFAULT_BASE_URL: &str = "https://api.bugsnag.com";
const DEFAULT_WIDTH: usize = 100;

/// The token travels to the base URL, so it must be https; plain http is allowed only
/// to this machine (a mock server or a local proxy).
pub(crate) fn check_base_url(raw: &str) -> Result<()> {
    // The URL parser drops tabs and newlines and keeps user:pass@, so a value can read
    // as one host and send to another. Refuse both before parsing.
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(Error::Usage(format!(
            "base URL {:?} may not contain spaces or control characters",
            render::sanitize(raw)
        )));
    }
    let url = reqwest::Url::parse(raw)
        .map_err(|e| Error::Usage(format!("base URL {raw:?} is not a URL: {e}")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Error::Usage(format!(
            "base URL {raw:?} may not contain a user name or password"
        )));
    }
    let host = url.host_str().unwrap_or("");
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match url.scheme() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        _ => Err(Error::Usage(format!(
            "base URL {raw:?} must use https (plain http only to localhost), since the token is sent to it"
        ))),
    }
}

/// Flags every command accepts.
#[derive(Debug, Clone, Default)]
pub struct GlobalOpts {
    pub json: bool,
    pub all: bool,
    pub limit: Option<usize>,
    pub per_page: Option<u32>,
    pub dry_run: bool,
    pub yes: bool,
    pub verbose: bool,
    pub show_secrets: bool,
    pub base_url: String,
}

/// `--show-secrets` also refuses when an agent program is anywhere above bgsng in the
/// process tree, which clearing the agent variables and faking a terminal do not hide.
/// `/bin/ps` is named by path so nothing earlier on PATH can answer for it, `-ww` keeps
/// it from cutting the args column to a terminal width, and a table that cannot be read
/// or walked refuses too.
fn refuse_if_agent_above(ctx: &Ctx) -> Result<()> {
    let refuse = |why: String| {
        Err(Error::Usage(format!(
            "--show-secrets works only for a person typing at a terminal ({why}). \
             When an agent, script or MCP client drives bgsng, API keys, tokens and passwords always print as [redacted]"
        )))
    };
    let table = match ctx
        .runner
        .run("/bin/ps", &["-ww", "-A", "-o", "pid=,ppid=,args="])
    {
        Ok(out) if out.ok => out.stdout,
        _ => return refuse("could not read the process table to check for an agent".into()),
    };
    match crate::ctx::agent_ancestor(&table, ctx.pid) {
        Ok(None) => Ok(()),
        Ok(Some(agent)) => refuse(format!("{agent} is running bgsng")),
        Err(e) => refuse(format!("could not check the process tree: {e}")),
    }
}

impl GlobalOpts {
    pub fn from_matches(ctx: &Ctx, m: &ArgMatches) -> Result<GlobalOpts> {
        let config = Config::load(&ctx.config_path)?;
        let flag = |id: &str| {
            m.try_get_one::<bool>(id)
                .ok()
                .flatten()
                .copied()
                .unwrap_or(false)
        };
        let base_url = m
            .try_get_one::<String>("base-url")
            .ok()
            .flatten()
            .cloned()
            .or_else(|| ctx.env("BGSNG_BASE_URL").map(String::from))
            .or(config.base_url)
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        check_base_url(&base_url)?;
        if flag("show-secrets") && !ctx.secrets_allowed {
            let why = match crate::ctx::agent_var(&ctx.env) {
                Some(var) => format!("{var} is set"),
                None => "stdin is not a terminal".to_string(),
            };
            return Err(Error::Usage(format!(
                "--show-secrets works only for a person typing at a terminal ({why}). \
                 When an agent, script or MCP client drives bgsng, API keys, tokens and passwords always print as [redacted]"
            )));
        }
        if flag("show-secrets") {
            refuse_if_agent_above(ctx)?;
        }
        Ok(GlobalOpts {
            json: flag("json"),
            all: flag("all"),
            limit: m
                .try_get_one::<u64>("limit")
                .ok()
                .flatten()
                .map(|n| usize::try_from(*n).unwrap_or(usize::MAX)),
            per_page: m.try_get_one::<u32>("per-page").ok().flatten().copied(),
            dry_run: flag("dry-run"),
            yes: flag("yes"),
            verbose: flag("verbose"),
            show_secrets: flag("show-secrets"),
            base_url,
        })
    }

    pub fn page(&self) -> PageOpts {
        PageOpts {
            all: self.all,
            limit: self.limit,
            per_page: self.per_page,
        }
    }
}

fn global_args() -> Vec<Arg> {
    let flag = |id: &'static str, help: &'static str| {
        Arg::new(id)
            .long(id)
            .action(ArgAction::SetTrue)
            .global(true)
            .help(help)
            .help_heading("Global")
    };
    vec![
        flag(
            "json",
            "Print the response body as JSON, for agents and scripts",
        ),
        flag("all", "Follow every page of results"),
        Arg::new("limit")
            .long("limit")
            .value_name("N")
            .value_parser(clap::value_parser!(u64).range(1..))
            .global(true)
            .help("Stop after N items, fetching more pages if needed")
            .help_heading("Global"),
        Arg::new("per-page")
            .long("per-page")
            .value_name("N")
            .value_parser(clap::value_parser!(u32).range(1..=100))
            .global(true)
            .help("Items per page (Bugsnag's maximum is 100)")
            .help_heading("Global"),
        flag("dry-run", "Print the request instead of sending it"),
        flag("yes", "Skip the confirmation a destructive call asks for").short('y'),
        flag("verbose", "Print paging details to stderr"),
        flag(
            "show-secrets",
            "Print API keys, tokens, passwords and auth headers in responses instead of [redacted]",
        ),
        Arg::new("base-url")
            .long("base-url")
            .value_name("URL")
            .global(true)
            .help("API base URL, https only (http only to localhost) [default: BGSNG_BASE_URL, then config base-url, then https://api.bugsnag.com]")
            .help_heading("Global"),
    ]
}

pub fn root() -> Command {
    let mut cmd = Command::new("bgsng")
        .about("Bugsnag Data Access API from the terminal")
        .after_help(
            "For agents and scripts: add --json to any command. `bgsng ops` lists every operation.",
        )
        .version(version::line())
        .args(global_args())
        .subcommand(Command::new("version").about("Print the version, commit and build date"))
        .subcommand(admin::config_command())
        .subcommands(admin::commands())
        .subcommand(crate::mcp::command())
        .subcommands(shortcuts::commands());
    for group in generated::build_groups(Registry::load()) {
        let group = if shortcuts::COMBINED_GROUPS.contains(&group.get_name()) {
            shortcuts::augment_group(group)
        } else {
            group
        };
        cmd = cmd.subcommand(group);
    }
    cmd
}

/// Writes to stdout; a closed pipe (`| head`) is not an error worth reporting.
pub fn emit(ctx: &mut Ctx, text: &str) -> Result<()> {
    match ctx.out.write_all(text.as_bytes()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Err(Error::BrokenPipe),
        Err(e) => Err(Error::Network(format!("could not write output: {e}"))),
        Ok(()) => Ok(()),
    }
}

pub fn width(ctx: &Ctx) -> usize {
    ctx.env("COLUMNS")
        .and_then(|c| c.parse().ok())
        .or(ctx.term_width)
        .unwrap_or(DEFAULT_WIDTH)
}

/// The --verbose paging line. The next URL comes from the server, so it is escaped
/// like any other API text.
fn verbose_line(resp: &client::Response) -> String {
    format!(
        "status: {}  total: {}  next: {}",
        resp.status,
        resp.total_count.map_or("-".into(), |t| t.to_string()),
        render::sanitize(resp.next_url.as_deref().unwrap_or("-"))
    )
}

/// Prints a response the way the global flags ask for.
pub fn show(
    ctx: &mut Ctx,
    g: &GlobalOpts,
    op_id: Option<&str>,
    resp: &client::Response,
) -> Result<()> {
    if g.verbose {
        let _ = writeln!(ctx.err, "{}", verbose_line(resp));
    }
    let mut shown = resp.clone();
    if !g.show_secrets
        && let Some(body) = shown.body.as_mut()
    {
        render::redact_secrets(body);
    }
    let text = if g.json {
        render::render_json(&shown)
    } else {
        render::render_human(op_id, &shown, width(ctx))
    };
    emit(ctx, &text)
}

/// Prepares, guards, sends and prints one spec operation.
pub fn execute(ctx: &mut Ctx, op: &Operation, input: &CallInput, g: &GlobalOpts) -> Result<()> {
    let req = prepare(&g.base_url, op, input)?;
    send_prepared(ctx, &req, Some(op), g)
}

/// The shared tail of generated commands, shortcuts and `bgsng api`.
pub fn send_prepared(
    ctx: &mut Ctx,
    req: &Prepared,
    op: Option<&Operation>,
    g: &GlobalOpts,
) -> Result<()> {
    let destructive = match op {
        Some(op) => {
            safety::is_destructive(op, req.body.as_ref()) || safety::unlisted_query(op, &req.url)
        }
        // A raw path no spec template matches: treat any DELETE or PUT, and any body
        // that asks to delete or discard, as destructive.
        None => safety::method_destroys(req.method) || safety::body_destroys(req.body.as_ref()),
    } || safety::query_destroys(&req.url);
    if g.dry_run {
        let shown = Prepared {
            url: client::page_url(&req.url, g.per_page),
            ..req.clone()
        };
        let mut text = client::describe(&shown);
        if destructive {
            text.push_str("\n(destructive: would ask for confirmation unless --yes)\n");
        }
        return emit(ctx, &text);
    }
    if destructive {
        let label = op.map(|o| format!(" ({})", o.id)).unwrap_or_default();
        let path = req
            .url
            .strip_prefix(g.base_url.trim_end_matches('/'))
            .unwrap_or(&req.url);
        safety::guard(
            ctx,
            &format!("{} {path}{label}", req.method.as_str()),
            g.yes,
        )?;
    }
    let (token, _) = auth::resolve_token(ctx)?;
    let resp = Client::new(token).send(req, &g.page(), op.map(|o| o.id.as_str()))?;
    show(ctx, g, op.map(|o| o.id.as_str()), &resp)
}

/// Fills an omitted project_id / organization_id from BGSNG_PROJECT / BGSNG_ORG or
/// the config file, and turns a name or slug into an id. An organization nobody named
/// defaults to the token's only one. Dry runs skip the lookups so they never need
/// the token.
pub fn fill_defaults(
    ctx: &Ctx,
    op: &Operation,
    input: &mut CallInput,
    g: &GlobalOpts,
) -> Result<()> {
    let config = Config::load(&ctx.config_path)?;
    for name in generated::DEFAULTED {
        if op.param(name).is_none() {
            continue;
        }
        let (env_key, configured) = match *name {
            "project_id" => ("BGSNG_PROJECT", config.project.clone()),
            _ => ("BGSNG_ORG", config.org.clone()),
        };
        let value = input
            .path
            .get(*name)
            .cloned()
            .or_else(|| ctx.env(env_key).map(String::from))
            .or(configured);
        let Some(value) = value else {
            if *name == "organization_id" && !g.dry_run {
                let (token, _) = auth::resolve_token(ctx)?;
                let org = resolve::only_org(&Client::new(token), &g.base_url)?;
                input.path.insert(name.to_string(), org);
            }
            continue;
        };
        let value = if g.dry_run || resolve::looks_like_id(&value) {
            value
        } else {
            let (token, _) = auth::resolve_token(ctx)?;
            let client = Client::new(token);
            match *name {
                "project_id" => resolve::resolve_project(&client, &g.base_url, &value)?,
                _ => resolve::resolve_org(&client, &g.base_url, &value)?,
            }
        };
        input.path.insert(name.to_string(), value);
    }
    Ok(())
}

fn report(ctx: &mut Ctx, err: &Error, json: bool) -> i32 {
    if matches!(err, Error::BrokenPipe) {
        return 0;
    }
    if json {
        let _ = writeln!(ctx.err, "{}", err.to_json());
    } else {
        let _ = writeln!(ctx.err, "error: {}", render::sanitize(err.message()));
    }
    err.exit_code()
}

/// Parses and dispatches. Returns the process exit code.
pub fn dispatch(args: Vec<String>, ctx: &mut Ctx) -> i32 {
    let matches = match root().try_get_matches_from(args) {
        Ok(m) => m,
        Err(e) => {
            use clap::error::ErrorKind::*;
            let text = e.render().to_string();
            return match e.kind() {
                DisplayHelp | DisplayVersion | DisplayHelpOnMissingArgumentOrSubcommand => {
                    let _ = ctx.out.write_all(text.as_bytes());
                    0
                }
                _ => {
                    let _ = ctx.err.write_all(text.as_bytes());
                    2
                }
            };
        }
    };
    let (leaf, json) = {
        let mut m = &matches;
        while let Some((_, sub)) = m.subcommand() {
            m = sub;
        }
        (
            m.clone(),
            m.try_get_one::<bool>("json")
                .ok()
                .flatten()
                .copied()
                .unwrap_or(false),
        )
    };
    match run_matched(ctx, &matches, &leaf) {
        Ok(code) => code,
        Err(e) => report(ctx, &e, json),
    }
}

fn run_matched(ctx: &mut Ctx, matches: &ArgMatches, leaf: &ArgMatches) -> Result<i32> {
    // These never contact Bugsnag, and must keep working when the config file holds
    // a value GlobalOpts would refuse.
    match matches.subcommand() {
        Some(("version", _)) => {
            return emit(ctx, &format!("bgsng {}\n", version::line())).map(|_| 0);
        }
        Some(("config", sub)) => return admin::config(ctx, sub),
        Some(("self-update", sub)) => {
            let json = matches!(leaf.try_get_one::<bool>("json"), Ok(Some(true)));
            return admin::self_update(ctx, sub, json);
        }
        _ => {}
    }
    let g = GlobalOpts::from_matches(ctx, leaf)?;
    match matches.subcommand() {
        Some(("mcp", sub)) => crate::mcp::serve(ctx, sub, &g),
        Some(("api", sub)) => admin::api(ctx, sub, &g),
        Some(("ops", sub)) => admin::ops(ctx, sub, &g),
        Some(("auth", sub)) => admin::auth_cmd(ctx, sub, &g),
        Some(("doctor", _)) => admin::doctor(ctx, &g),
        Some((name, sub)) if shortcuts::NAMES.contains(&name) => shortcuts::run(ctx, name, sub, &g),
        Some((group, sub)) => {
            let Some((command, op_m)) = sub.subcommand() else {
                if shortcuts::COMBINED_GROUPS.contains(&group) {
                    return shortcuts::run_group_default(ctx, group, sub, &g);
                }
                return Err(Error::Usage(format!(
                    "`bgsng {group}` needs an operation; see `bgsng {group} --help`"
                )));
            };
            if shortcuts::COMBINED_GROUPS.contains(&group) {
                shortcuts::reject_shortcut_flags(group, sub)?;
            }
            let op = generated::find_op(Registry::load(), group, command)
                .ok_or_else(|| Error::Usage(format!("unknown operation {group} {command}")))?;
            let mut stdin = std::mem::replace(&mut ctx.stdin, Box::new(std::io::empty()));
            let input = generated::to_call_input(op, op_m, &mut stdin);
            ctx.stdin = stdin;
            let mut input = input?;
            fill_defaults(ctx, op, &mut input, &g)?;
            execute(ctx, op, &input, &g).map(|_| 0)
        }
        None => {
            let mut help = Vec::new();
            let _ = root().write_help(&mut help);
            emit(ctx, &String::from_utf8_lossy(&help)).map(|_| 0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_refuses_userinfo_and_control_characters() {
        for bad in [
            "https://api.bugsnag.com@attacker.example",
            "https://user:pw@api.bugsnag.com",
            "https://api.bugsnag.com\n.attacker.example",
            "https://api.bugsnag.com\t",
            " https://api.bugsnag.com",
        ] {
            assert!(check_base_url(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(check_base_url("https://api.bugsnag.com").is_ok());
        assert!(check_base_url("http://127.0.0.1:8080").is_ok());
    }

    #[test]
    fn verbose_line_escapes_the_next_url() {
        let resp = client::Response {
            status: 200,
            body: None,
            total_count: Some(3),
            next_url: Some("http://x/\u{1b}[31mred".into()),
        };
        let line = verbose_line(&resp);
        assert!(!line.contains('\u{1b}'), "{line}");
        assert!(line.contains("total: 3"), "{line}");
    }

    #[test]
    fn width_prefers_columns_then_terminal_then_default() {
        let (mut ctx, _) = Ctx::for_test();
        assert_eq!(width(&ctx), DEFAULT_WIDTH);
        ctx.term_width = Some(150);
        assert_eq!(width(&ctx), 150);
        ctx.env.insert("COLUMNS".into(), "90".into());
        assert_eq!(width(&ctx), 90);
    }
}
