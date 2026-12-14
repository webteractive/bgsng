//! install.sh against a fake gh that serves a shell script as the release binary.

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

fn install(tag: &str, binary: &str, wrong_sum: bool) -> Run {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    fake_gh(&bin, tag, binary, wrong_sum);
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
    let out = Command::new("bash")
        .arg(script)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", &home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let text =
        String::from_utf8_lossy(&out.stderr).into_owned() + &String::from_utf8_lossy(&out.stdout);
    Run {
        ok: out.status.success(),
        text,
        tmp,
    }
}

/// A stand-in release binary that reports `version`.
fn reporting(version: &str) -> String {
    format!("#!/bin/sh\necho \"bgsng {version} (abc1234, 2026-12-14)\"\n")
}

#[test]
fn installs_a_release_that_reports_its_tag() {
    let r = install("v9.9.9", &reporting("9.9.9"), false);
    assert!(r.ok, "{}", r.text);
    assert!(r.installed());
    assert!(r.text.contains("bgsng 9.9.9"), "{}", r.text);
}

#[test]
fn a_binary_that_reports_another_version_is_refused() {
    for binary in [reporting("9.9.8"), "not a binary".to_string()] {
        let r = install("v9.9.9", &binary, false);
        assert!(!r.ok, "{}", r.text);
        assert!(r.text.contains("reports version"), "{}", r.text);
        assert!(!r.installed());
    }
}

#[test]
fn a_checksum_mismatch_is_refused() {
    let r = install("v9.9.9", &reporting("9.9.9"), true);
    assert!(!r.ok, "{}", r.text);
    assert!(r.text.contains("checksum"), "{}", r.text);
    assert!(!r.installed());
}

#[test]
fn a_tag_that_is_not_a_version_is_refused_before_downloading() {
    let r = install("v1.0/../../x", "x", false);
    assert!(!r.ok, "{}", r.text);
    assert!(r.text.contains("not a version"), "{}", r.text);
    assert!(!r.downloaded());
}
