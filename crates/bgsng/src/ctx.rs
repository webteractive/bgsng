use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::credentials::{FileStore, MemoryStore, SecretStore};
use crate::safety::{Confirmer, FakeConfirmer, TerminalConfirmer};
use crate::update::{Output, Releases, Runner, SystemRunner};

/// Everything a command touches outside its own arguments. main.rs builds the real
/// one; tests build one with captured output and no access to the real machine.
pub struct Ctx {
    pub env: HashMap<String, String>,
    pub config_path: PathBuf,
    pub out: Box<dyn Write>,
    pub err: Box<dyn Write>,
    pub stdin: Box<dyn Read>,
    pub store: Box<dyn SecretStore>,
    pub confirmer: Box<dyn Confirmer>,
    /// The terminal's width when stdout is one; read once at startup.
    pub term_width: Option<usize>,
    /// Runs the programs self-update verifies a download with.
    pub runner: Box<dyn Runner>,
    /// Where self-update looks for releases.
    pub releases: Releases,
    /// Whether `--show-secrets` may print secrets: only for a person at a terminal.
    pub secrets_allowed: bool,
    /// This process's id, the start of the walk up the process tree.
    pub pid: u32,
}

/// Variables agent tools set in the shells they run commands in. Seeing any of them
/// means an agent is driving, even at a terminal. A best-effort list: the terminal
/// check below does not depend on it.
pub const AGENT_VARS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "AI_AGENT",
    "CODEX_SANDBOX",
    "GEMINI_CLI",
    "CURSOR_AGENT",
    "OPENCODE",
];

/// The first agent variable that is set, if any.
pub fn agent_var(env: &HashMap<String, String>) -> Option<&'static str> {
    AGENT_VARS
        .iter()
        .copied()
        .find(|v| env.get(*v).is_some_and(|x| !x.is_empty()))
}

/// Secrets may be shown only to a person typing at a terminal: stdin is a terminal and
/// no agent variable is set. Agents, scripts, cron jobs and MCP clients never qualify.
pub fn secrets_allowed(env: &HashMap<String, String>, stdin_is_terminal: bool) -> bool {
    stdin_is_terminal && agent_var(env).is_none()
}

/// Agent programs. A command any of them started, however many shells, `script`s or
/// `env -u`s in between, has it as an ancestor.
pub const AGENT_PROGRAMS: &[&str] = &["claude", "codex", "gemini", "cursor-agent", "opencode"];
/// Interpreters whose script is the real program (`node /opt/homebrew/bin/gemini`),
/// matched without a version suffix (`python3.12`, `node22`).
const INTERPRETERS: &[&str] = &["node", "bun", "deno", "python"];

/// The agent program a `ps` args column runs, if any: the first word's file name, or,
/// after an interpreter, any later word's, since an interpreter option can take a value
/// (`node -r ./hook claude`). Lowercase, and without a login shell's leading `-`.
fn agent_in(args: &str) -> Option<&'static str> {
    let base = |w: &str| {
        w.trim_start_matches('-')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let agent = |w: &str| {
        let name = base(w);
        AGENT_PROGRAMS.iter().copied().find(|a| *a == name)
    };
    let mut words = args.split_whitespace();
    let first = words.next()?;
    if let Some(a) = agent(first) {
        return Some(a);
    }
    let unversioned = base(first);
    let unversioned = unversioned.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    if INTERPRETERS.contains(&unversioned) {
        return words.find_map(agent);
    }
    None
}

/// Walks up from `me` through a `ps -A -o pid=,ppid=,args=` table and names the first
/// agent program above it. Fails closed: a table without `me`, a missing parent or a
/// cycle is an error, never "no agent".
pub fn agent_ancestor(table: &str, me: u32) -> Result<Option<String>, String> {
    let mut procs = HashMap::new();
    for line in table.lines() {
        let mut parts = line.split_whitespace();
        let (Some(pid), Some(ppid)) = (parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(pid), Ok(ppid)) = (pid.parse::<u32>(), ppid.parse::<u32>()) else {
            continue;
        };
        procs.insert(pid, (ppid, parts.collect::<Vec<_>>().join(" ")));
    }
    let Some(mut cur) = procs.get(&me).map(|(ppid, _)| *ppid) else {
        return Err("bgsng is not in the process table".into());
    };
    let mut seen = std::collections::HashSet::new();
    while cur > 1 {
        if !seen.insert(cur) {
            return Err("the process table has a cycle".into());
        }
        let Some((ppid, args)) = procs.get(&cur) else {
            return Err(format!("process {cur} is not in the process table"));
        };
        if let Some(agent) = agent_in(args) {
            return Ok(Some(agent.into()));
        }
        cur = *ppid;
    }
    Ok(None)
}

/// The test runner: every program is missing, so nothing outside the test runs.
struct NoPrograms;

impl Runner for NoPrograms {
    fn run(&self, _: &str, _: &[&str]) -> std::io::Result<Output> {
        Err(std::io::ErrorKind::NotFound.into())
    }
}

impl Ctx {
    pub fn real() -> Ctx {
        let env = utf8_env(std::env::vars_os());
        let config_path = env
            .get("BGSNG_CONFIG")
            .map(PathBuf::from)
            .unwrap_or_else(|| default_config_path(&env));
        let store = FileStore::new(credentials_dir(&env));
        let secrets_allowed = {
            use std::io::IsTerminal;
            secrets_allowed(&env, std::io::stdin().is_terminal())
        };
        Ctx {
            env,
            config_path,
            out: Box::new(std::io::stdout()),
            err: Box::new(std::io::stderr()),
            stdin: Box::new(std::io::stdin()),
            store: Box::new(store),
            confirmer: Box::new(TerminalConfirmer),
            term_width: stdout_width(),
            runner: Box::new(SystemRunner),
            releases: Releases::github(),
            secrets_allowed,
            pid: std::process::id(),
        }
    }

    /// A context whose stdout and stderr are captured, with an empty environment and a
    /// config path that does not exist.
    pub fn for_test() -> (Ctx, Captured) {
        let cap = Captured::default();
        let ctx = Ctx {
            env: HashMap::new(),
            config_path: std::env::temp_dir().join("bgsng-test-no-config.toml"),
            out: Box::new(cap.out.clone()),
            err: Box::new(cap.err.clone()),
            stdin: Box::new(std::io::empty()),
            store: Box::new(MemoryStore::default()),
            confirmer: Box::new(FakeConfirmer::new(None)),
            term_width: None,
            runner: Box::new(NoPrograms),
            // Nothing listens on port 1, so no test reaches GitHub by accident.
            releases: Releases::at("http://127.0.0.1:1"),
            secrets_allowed: false,
            pid: 0,
        };
        (ctx, cap)
    }

    pub fn env(&self, key: &str) -> Option<&str> {
        self.env
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
}

/// The environment, skipping variables whose name or value is not UTF-8 (none that
/// bgsng reads), since std::env::vars() would panic on them.
pub fn utf8_env(
    vars: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> HashMap<String, String> {
    vars.into_iter()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect()
}

/// Columns of the terminal on stdout, or None when stdout is not a terminal.
fn stdout_width() -> Option<usize> {
    // SAFETY: TIOCGWINSZ only writes into the winsize struct we pass, and fd 1 is
    // either a terminal or the call fails.
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
    (ok && ws.ws_col > 0).then_some(ws.ws_col as usize)
}

fn default_config_path(env: &HashMap<String, String>) -> PathBuf {
    credentials_dir(env).join("config.toml")
}

/// `~/.config/bgsng`, where the encrypted token and its key live. Not moved by
/// BGSNG_CONFIG, which can point at a shared or temporary place.
pub fn credentials_dir(env: &HashMap<String, String>) -> PathBuf {
    let home = env.get("HOME").cloned().unwrap_or_else(|| ".".into());
    PathBuf::from(home).join(".config/bgsng")
}

/// A cloneable in-memory sink.
#[derive(Clone, Default)]
pub struct SharedBuf(pub Arc<Mutex<Vec<u8>>>);

impl Write for SharedBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Captured {
    pub out: SharedBuf,
    pub err: SharedBuf,
}

impl Captured {
    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.out.0.lock().unwrap()).into_owned()
    }
    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.err.0.lock().unwrap()).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_live_under_home_whatever_the_config_path() {
        let env: HashMap<String, String> = [
            ("HOME".to_string(), "/Users/me".to_string()),
            (
                "BGSNG_CONFIG".to_string(),
                "/tmp/elsewhere.toml".to_string(),
            ),
        ]
        .into();
        assert_eq!(
            credentials_dir(&env),
            PathBuf::from("/Users/me/.config/bgsng")
        );
    }
}

#[cfg(test)]
mod secrets_tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn only_a_person_at_a_terminal_may_see_secrets() {
        assert!(secrets_allowed(&env(&[("TERM", "xterm")]), true));
        assert!(!secrets_allowed(&env(&[]), false), "no terminal");
        for var in AGENT_VARS {
            assert!(!secrets_allowed(&env(&[(var, "1")]), true), "{var}");
        }
        assert!(
            secrets_allowed(&env(&[("CLAUDECODE", "")]), true),
            "empty means unset"
        );
        assert_eq!(agent_var(&env(&[("AI_AGENT", "x")])), Some("AI_AGENT"));
    }
}

#[cfg(test)]
mod ancestry_tests {
    use super::*;

    // pid ppid args, as `ps -A -o pid=,ppid=,args=` prints them.
    const PERSON: &str = "    1     0 /sbin/launchd
  500     1 /Applications/Ghostty.app/Contents/MacOS/ghostty
  600   500 -zsh
  700   600 bgsng projects list --show-secrets
";

    #[test]
    fn a_person_s_shell_has_no_agent_above_it() {
        assert_eq!(agent_ancestor(PERSON, 700), Ok(None));
    }

    #[test]
    fn an_agent_anywhere_above_is_found_through_wrappers() {
        let table = "    1     0 /sbin/launchd
  9037     1 /Users/me/.zetty/zmx/1.0.2/zmx
  9038  9037 claude --resume
  55633  9038 /bin/zsh -c env -u CLAUDECODE script -q /dev/null bgsng
  55700 55633 script -q /dev/null env -u CLAUDECODE bgsng
  55701 55700 env -u CLAUDECODE bgsng projects list --show-secrets
  55702 55701 bgsng projects list --show-secrets
";
        assert_eq!(agent_ancestor(table, 55702), Ok(Some("claude".into())));
    }

    #[test]
    fn script_agents_are_found_behind_their_interpreter() {
        for (args, agent) in [
            ("node /opt/homebrew/bin/gemini", "gemini"),
            (
                "/usr/local/bin/node --no-warnings /Users/me/.npm/bin/codex",
                "codex",
            ),
            ("bun /Users/me/.opencode/bin/opencode run", "opencode"),
            (
                "/Applications/Cursor.app/Contents/Resources/cursor-agent",
                "cursor-agent",
            ),
            ("/Users/me/.local/bin/Claude", "claude"),
            // An option that takes a value hides nothing behind it.
            (
                "node --require /tmp/hook.js /Users/me/.npm/bin/codex",
                "codex",
            ),
            ("node -r ./hook /opt/homebrew/bin/claude", "claude"),
            // Versioned interpreter names.
            ("python3.12 /Users/me/.local/bin/opencode", "opencode"),
            (
                "/opt/homebrew/bin/node22 /opt/homebrew/bin/gemini",
                "gemini",
            ),
        ] {
            let table = format!("    1     0 launchd\n   10     1 {args}\n   11    10 bgsng\n");
            assert_eq!(agent_ancestor(&table, 11), Ok(Some(agent.into())), "{args}");
        }
    }

    #[test]
    fn look_alikes_are_not_agents() {
        for args in [
            "node /srv/claude-tools/server.js",
            "vim claude.md",
            "-zsh",
            "claudette",
        ] {
            let table = format!("    1     0 launchd\n   10     1 {args}\n   11    10 bgsng\n");
            assert_eq!(agent_ancestor(&table, 11), Ok(None), "{args}");
        }
    }

    #[test]
    fn an_unreadable_or_looping_table_fails_closed() {
        assert!(agent_ancestor("", 700).is_err(), "own pid missing");
        assert!(agent_ancestor("garbage", 700).is_err());
        let looped = "  10    11 sh\n  11    10 sh\n  12    10 bgsng\n";
        assert!(
            agent_ancestor(looped, 12).is_err(),
            "a cycle never reaches pid 1"
        );
    }
}
