//! scripts/check-private.sh refuses a build that carries personal details: the
//! builder's home path, username, git email or hostname. Runs with a made-up
//! identity so the real one never appears in a fixture.

use std::path::Path;
use std::process::Command;

const HOME: &str = "/Users/fakeperson";
const USER: &str = "fakeperson";
const EMAIL: &str = "fake.person@example.test";

fn check(contents: &[u8]) -> (bool, String) {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("bgsng");
    std::fs::write(&file, contents).unwrap();
    let gitconfig = tmp.path().join("gitconfig");
    std::fs::write(&gitconfig, format!("[user]\n\temail = {EMAIL}\n")).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/check-private.sh");
    let out = Command::new("bash")
        .arg(script)
        .arg(&file)
        .env("HOME", HOME)
        .env("USER", USER)
        .env("GIT_CONFIG_GLOBAL", &gitconfig)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    (out.status.success(), text)
}

#[test]
fn a_clean_binary_passes() {
    let (ok, text) = check(b"\x00\x01~/.cargo/registry/src/reqwest/src/lib.rs\x00bgsng\x00");
    assert!(ok, "{text}");
}

#[test]
fn each_personal_detail_is_refused_without_repeating_it() {
    for (what, contents) in [
        ("home", format!("\x00{HOME}/.cargo/registry/src/x.rs\x00")),
        ("username", format!("\x00built by {USER}\x00")),
        ("email", format!("\x00{EMAIL}\x00")),
    ] {
        let (ok, text) = check(contents.as_bytes());
        assert!(!ok, "{what}: {text}");
        assert!(text.contains(what), "{what}: {text}");
        assert!(
            !text.contains(USER) && !text.contains(EMAIL),
            "{what}: repeated the value: {text}"
        );
    }
}
