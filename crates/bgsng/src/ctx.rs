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
