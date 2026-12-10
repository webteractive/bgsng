//! install.sh against a fake gh: refusals that must happen before anything is
//! installed. A real signed release cannot be made here, so the happy path is
//! covered by the release itself (scripts/release.sh installs with it).

use std::path::Path;
use std::process::Command;

/// A gh that serves `binary` as the release asset of `tag`, with a checksum that is
/// right unless `wrong_sum`. It fails unless asked for exactly the binary and its
/// checksum by name.
fn fake_gh(bin: &Path, tag: &str, binary: &str, wrong_sum: bool) {
    let sum = if wrong_sum {
        "echo 0000 > \"$DIR/$SUM\"".to_string()
    } else {
        "/usr/bin/shasum -a 256 \"$DIR/$BIN\" | awk '{print $1}' > \"$DIR/$SUM\"".to_string()
    };
    let script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
echo "$*" >> "$HOME/gh.log"
case "$1 $2" in
  "release view") echo '{tag}' ;;
  "release download")
    # release download TAG --repo REPO -p BIN -p SUM -D DIR
    [ "$6" = -p ] && [ "$8" = -p ] && [ "${{10}}" = -D ] || {{ echo "fake gh: unexpected $*" >&2; exit 1; }}
    BIN="$7"; SUM="$9"; DIR="${{11}}"
    [ "$SUM" = "$BIN.sha256" ] || {{ echo "fake gh: unexpected $*" >&2; exit 1; }}
    printf '%s' '{binary}' > "$DIR/$BIN"
    {sum}
    ;;
  *) echo "fake gh: $*" >&2; exit 1 ;;
esac
"#
    );
    let gh = bin.join("gh");
    std::fs::write(&gh, script).unwrap();
    Command::new("chmod").arg("+x").arg(&gh).status().unwrap();
}

struct Run {
    ok: bool,
    text: String,
    tmp: tempfile::TempDir,
}

impl Run {
    fn downloaded(&self) -> bool {
        std::fs::read_to_string(self.tmp.path().join("home/gh.log"))
            .unwrap_or_default()
            .contains("release download")
    }
    fn installed(&self) -> bool {
        self.tmp.path().join("home/.local/bin/bgsng").exists()
    }
}

fn install(tag: &str, team: Option<&str>, binary: &str, wrong_sum: bool) -> Run {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    fake_gh(&bin, tag, binary, wrong_sum);
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
    let mut cmd = Command::new("bash");
    cmd.arg(script)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", &home)
        .env_remove("BGSNG_TEAM_ID")
        .stdin(std::process::Stdio::null());
    if let Some(team) = team {
        cmd.env("BGSNG_TEAM_ID", team);
    }
    let out = cmd.output().unwrap();
    let text =
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    Run {
        ok: out.status.success(),
        text,
        tmp,
    }
}

/// A first install with the team pinned, so the checks after download are reached.
fn pinned(binary: &str, wrong_sum: bool) -> Run {
    install("v9.9.9", Some("ABCDE12345"), binary, wrong_sum)
}

#[test]
fn an_unsigned_binary_is_refused() {
    let r = pinned("not a binary", false);
    assert!(!r.ok, "{}", r.text);
    assert!(r.downloaded(), "{}", r.text);
    assert!(r.text.contains("Developer ID"), "{}", r.text);
    assert!(!r.installed());
}

#[test]
fn a_checksum_mismatch_is_refused() {
    let r = pinned("not a binary", true);
    assert!(!r.ok, "{}", r.text);
    assert!(r.text.contains("checksum"), "{}", r.text);
    assert!(!r.installed());
}

#[test]
fn a_tag_that_is_not_a_version_is_refused_before_downloading() {
    let r = install("v1.0/../../x", Some("ABCDE12345"), "x", false);
    assert!(!r.ok, "{}", r.text);
    assert!(r.text.contains("not a version"), "{}", r.text);
    assert!(!r.downloaded());
}

#[test]
fn a_first_install_with_no_team_and_no_terminal_is_refused_before_downloading() {
    let r = install("v9.9.9", None, "x", false);
    assert!(!r.ok, "{}", r.text);
    assert!(r.text.contains("BGSNG_TEAM_ID"), "{}", r.text);
    assert!(!r.downloaded(), "downloaded anyway");
}

#[test]
fn a_team_id_that_is_not_plain_letters_and_digits_is_refused() {
    let r = install("v9.9.9", Some(r#"X" or anchor trusted"#), "x", false);
    assert!(!r.ok, "{}", r.text);
    assert!(r.text.contains("BGSNG_TEAM_ID"), "{}", r.text);
    assert!(!r.downloaded(), "downloaded anyway");
}
