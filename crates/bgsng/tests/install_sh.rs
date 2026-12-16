//! install.sh against a fake curl that serves a shell script as the release binary,
//! signed with a throwaway key that a copy of install.sh trusts in place of the
//! release key.

use std::path::Path;
use std::process::Command;

const KEYGEN: &str = "/usr/bin/ssh-keygen";

/// Who signs the release the fake curl serves.
#[derive(Clone, Copy)]
enum Signer {
    /// The key the copy of install.sh trusts.
    Trusted,
    /// Some other key.
    Other,
    /// Nobody: the release has no signature file.
    Nobody,
}

const PAGE: &str = "https://github.com/webteractive/bgsng/releases";

/// A curl that serves `binary` as the release asset of `tag`, with a checksum that is
/// right unless `wrong_sum` and a signature from `signer`. `/releases/latest` ends at
/// the tag's page, or at `latest` when given. Any other URL is a 404, and any call
/// that allows plain http fails. gh is there only to prove it is never run.
fn fake_curl(
    bin: &Path,
    keys: &Path,
    tag: &str,
    binary: &str,
    wrong_sum: bool,
    signer: Signer,
    latest: Option<&str>,
) {
    let version = tag.trim_start_matches('v');
    let asset = format!("bgsng-{version}-macos-arm64");
    let latest = latest.map_or(format!("{PAGE}/tag/{tag}"), String::from);
    let sum = if wrong_sum {
        "echo 0000".to_string()
    } else {
        "/usr/bin/shasum -a 256 \"$STORE/asset\" | awk '{print $1}'".to_string()
    };
    let sign = match signer {
        Signer::Nobody => "echo 'curl: (22) 404' >&2; exit 22".to_string(),
        Signer::Trusted | Signer::Other => format!(
            "{KEYGEN} -Y sign -q -f '{}' -n bgsng-release < \"$STORE/asset\" > \"$OUT\"",
            keys.join(if matches!(signer, Signer::Trusted) {
                "trusted"
            } else {
                "other"
            })
            .display()
        ),
    };
    let script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
echo "$*" >> "$HOME/curl.log"
STORE="$HOME/store"; mkdir -p "$STORE"
printf '%s' '{binary}' > "$STORE/asset"
case " $* " in *" --proto =https "*) ;; *) echo "fake curl: plain http allowed: $*" >&2; exit 1 ;; esac
OUT=""; URL=""
while [ $# -gt 0 ]; do
  case "$1" in
    -o) OUT="$2"; shift ;;
    -w|--proto|--connect-timeout) shift ;;
    https://*) URL="$1" ;;
  esac
  shift
done
case "$URL" in
  {PAGE}/latest) printf '%s' '{latest}' ;;
  {PAGE}/download/{tag}/{asset}) cp "$STORE/asset" "$OUT" ;;
  {PAGE}/download/{tag}/{asset}.sha256) {sum} > "$OUT" ;;
  {PAGE}/download/{tag}/{asset}.sig) {sign} ;;
  *) echo "curl: (22) 404 $URL" >&2; exit 22 ;;
esac
"#
    );
    for (name, text) in [
        ("curl", script.as_str()),
        ("gh", "#!/bin/sh\ntouch \"$HOME/gh-ran\"\nexit 1\n"),
    ] {
        let path = bin.join(name);
        std::fs::write(&path, text).unwrap();
        Command::new("chmod").arg("+x").arg(&path).status().unwrap();
    }
}

struct Run {
    ok: bool,
    text: String,
    tmp: tempfile::TempDir,
}

impl Run {
    fn downloaded(&self) -> bool {
        std::fs::read_to_string(self.tmp.path().join("home/curl.log"))
            .unwrap_or_default()
            .contains("/download/")
    }
    fn installed(&self) -> bool {
        self.tmp.path().join("home/.local/bin/bgsng").exists()
    }
}

fn install_sh() -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh")).unwrap()
}

/// The public half of a key `ssh-keygen` made in `dir`, without its comment.
fn public_key(dir: &Path, name: &str) -> String {
    let out = Command::new(KEYGEN)
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
        .arg(dir.join(name))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let public = std::fs::read_to_string(dir.join(format!("{name}.pub"))).unwrap();
    public
        .split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ")
}

fn install(tag: &str, binary: &str, wrong_sum: bool) -> Run {
    install_signed(tag, binary, wrong_sum, Signer::Trusted)
}

fn install_signed(tag: &str, binary: &str, wrong_sum: bool, signer: Signer) -> Run {
    install_from(tag, binary, wrong_sum, signer, None)
}

fn install_from(
    tag: &str,
    binary: &str,
    wrong_sum: bool,
    signer: Signer,
    latest: Option<&str>,
) -> Run {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    let home = tmp.path().join("home");
    let keys = tmp.path().join("keys");
    for dir in [&bin, &home, &keys] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let trusted = public_key(&keys, "trusted");
    public_key(&keys, "other");
    fake_curl(&bin, &keys, tag, binary, wrong_sum, signer, latest);
    let script = tmp.path().join("install.sh");
    std::fs::write(
        &script,
        install_sh().replace(bgsng::update::RELEASE_KEY, &trusted),
    )
    .unwrap();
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

/// A stand-in release binary that reports `version`, and leaves `$HOME/ran` behind
/// so a test can tell whether it was run.
fn reporting(version: &str) -> String {
    format!("#!/bin/sh\ntouch \"$HOME/ran\"\necho \"bgsng {version} (abc1234, 2026-12-14)\"\n")
}

impl Run {
    fn ran_the_download(&self) -> bool {
        self.tmp.path().join("home/ran").exists()
    }
}

#[test]
fn installs_a_release_that_reports_its_tag() {
    let r = install("v9.9.9", &reporting("9.9.9"), false);
    assert!(r.ok, "{}", r.text);
    assert!(r.installed());
    assert!(r.text.contains("bgsng 9.9.9"), "{}", r.text);
    assert!(!r.tmp.path().join("home/gh-ran").exists(), "ran gh");
}

#[test]
fn with_no_release_yet_it_says_so() {
    // GitHub sends /releases/latest to the releases page when there are none.
    let r = install_from("v9.9.9", "x", false, Signer::Trusted, Some(PAGE));
    assert!(!r.ok, "{}", r.text);
    assert!(r.text.contains("no release to install yet"), "{}", r.text);
    assert!(!r.downloaded());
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

#[test]
fn install_sh_trusts_exactly_the_release_key_self_update_trusts() {
    let script = install_sh();
    let line = format!("RELEASE_KEY=\"{}\"", bgsng::update::RELEASE_KEY);
    assert_eq!(
        script.matches(bgsng::update::RELEASE_KEY).count(),
        1,
        "{script}"
    );
    assert!(script.lines().any(|l| l == line), "{script}");
}

#[test]
fn a_release_signed_by_another_key_is_refused_before_it_runs() {
    let r = install_signed("v9.9.9", &reporting("9.9.9"), false, Signer::Other);
    assert!(!r.ok, "{}", r.text);
    assert!(
        r.text.contains("not signed by the bgsng release key"),
        "{}",
        r.text
    );
    assert!(!r.installed());
    assert!(!r.ran_the_download());
}

#[test]
fn an_unsigned_release_is_refused_before_it_runs() {
    let r = install_signed("v9.9.9", &reporting("9.9.9"), false, Signer::Nobody);
    assert!(!r.ok, "{}", r.text);
    assert!(
        r.text
            .contains("could not download bgsng-9.9.9-macos-arm64.sig"),
        "{}",
        r.text
    );
    assert!(!r.installed());
    assert!(!r.ran_the_download());
}
