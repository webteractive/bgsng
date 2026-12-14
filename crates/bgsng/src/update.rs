//! `bgsng self-update`: replaces this binary with the latest published release.
//!
//! Downloads go through the gh CLI, so bgsng never holds a GitHub token, and
//! nothing gh returns is trusted until it passes three checks: the checksum (the
//! download is whole), an ssh-keygen signature from the release key whose public half
//! is built in (who built it), and the version the binary reports (no rollback under a
//! newer tag). Releases carry no Apple code signature. shasum, sh and ssh-keygen are
//! called by absolute path so a planted copy earlier on PATH cannot vouch for a
//! download.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

pub const REPO: &str = "webteractive/bgsng";
const GH: &str = "gh";
const SHASUM: &str = "/usr/bin/shasum";
const SH: &str = "/bin/sh";
/// The public half of the release-signing key. install.sh carries the same line.
pub const RELEASE_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIC5DgLWfu3BhbVDmJXH3VLF4jF4RzieORH5gK4ZNfn3k";
/// The ssh-keygen signature namespace, so a signature made for anything else with
/// the same key cannot pass as a release.
pub const NAMESPACE: &str = "bgsng-release";
/// `ssh-keygen -Y verify` reads the signed bytes from stdin, which `Runner` does not
/// pass, so a fixed script does the redirect; the paths arrive as $1..$3, never as
/// script text.
const VERIFY_SCRIPT: &str = "exec /usr/bin/ssh-keygen -Y verify -f \"$1\" -I bgsng-release -n bgsng-release -s \"$2\" < \"$3\"";

/// Checks that `sig` is `key`'s signature over `file` in the release namespace.
/// `dir` holds the allowed-signers file ssh-keygen needs; keep it apart from the
/// download, so nothing the download put there can stand in for it. The file is
/// created fresh, never through whatever already sits at its name.
fn verify_signature(
    runner: &dyn Runner,
    dir: &Path,
    key: &str,
    file: &Path,
    sig: &Path,
) -> Result<()> {
    use std::io::Write;
    let signers = dir.join("allowed_signers");
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&signers)
        .and_then(|mut f| {
            f.write_all(format!("{NAMESPACE} namespaces=\"{NAMESPACE}\" {key}\n").as_bytes())
        })
        .map_err(|e| Error::Update(format!("could not write {}: {e}", signers.display())))?;
    let out = run(
        runner,
        SH,
        &[
            "-c",
            VERIFY_SCRIPT,
            "sh",
            &signers.to_string_lossy(),
            &sig.to_string_lossy(),
            &file.to_string_lossy(),
        ],
    )?;
    if out.ok {
        Ok(())
    } else {
        Err(Error::Update(format!(
            "{} is not signed by the bgsng release key; nothing was replaced",
            file.file_name().unwrap_or_default().to_string_lossy()
        )))
    }
}

/// What an external command printed and whether it succeeded.
#[derive(Debug, Clone, Default)]
pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs external programs; tests substitute a fake.
pub trait Runner {
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<Output>;
}

pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<Output> {
        let out = std::process::Command::new(program).args(args).output()?;
        Ok(Output {
            ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Current {
        version: String,
    },
    Available {
        current: String,
        latest: String,
    },
    Updated {
        from: String,
        to: String,
        path: PathBuf,
    },
}

/// "1.2.3" or "v1.2.3".
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let mut parts = s.trim().trim_start_matches('v').split('.');
    let v = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(v)
}

fn show(v: (u64, u64, u64)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// A scratch directory removed when dropped, so a refused update leaves nothing behind.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        // The counter keeps two updates in one process (tests) apart, since the clock
        // only resolves microseconds here.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("bgsng-update-{}-{nanos}-{n}", std::process::id()));
        std::fs::create_dir(&dir)
            .map_err(|e| Error::Update(format!("could not create {}: {e}", dir.display())))?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(runner: &dyn Runner, program: &str, args: &[&str]) -> Result<Output> {
    runner.run(program, args).map_err(|e| {
        if program == GH && e.kind() == std::io::ErrorKind::NotFound {
            Error::Usage(
                "self-update needs the gh CLI: brew install gh, then gh auth login with an account that can see webteractive/bgsng".into(),
            )
        } else {
            Error::Update(format!("could not run {program}: {e}"))
        }
    })
}

fn gh(runner: &dyn Runner, args: &[&str], what: &str) -> Result<Output> {
    let out = run(runner, GH, args)?;
    if out.ok {
        Ok(out)
    } else {
        Err(Error::Network(format!(
            "gh could not {what} ({}); check `gh auth status` and that the account can see {REPO}",
            out.stderr.trim()
        )))
    }
}

/// A binary under a cargo `target/` directory is a development build; updating it
/// from a release would silently replace work in progress.
fn is_cargo_build(exe: &Path) -> bool {
    exe.components().any(|c| c.as_os_str() == "target")
}

pub fn self_update(runner: &dyn Runner, current: &str, exe: &Path, check: bool) -> Result<Outcome> {
    let installed = parse_version(current)
        .ok_or_else(|| Error::Update(format!("this build's version {current:?} is not x.y.z")))?;
    let tag = gh(
        runner,
        &[
            "release", "view", "--repo", REPO, "--json", "tagName", "-q", ".tagName",
        ],
        "read the latest release",
    )?
    .stdout
    .trim()
    .to_string();
    let latest = parse_version(&tag)
        .ok_or_else(|| Error::Update(format!("the latest release tag {tag:?} is not a version")))?;
    if latest <= installed {
        return Ok(Outcome::Current {
            version: show(installed),
        });
    }
    if check {
        return Ok(Outcome::Available {
            current: show(installed),
            latest: show(latest),
        });
    }
    // Only an actual replacement is refused; "up to date" and --check still answer.
    if is_cargo_build(exe) {
        return Err(Error::Usage(format!(
            "{} is a cargo build; rebuild it from the repository instead, or install a release with install.sh",
            exe.display()
        )));
    }
    let scratch = Scratch::new()?;
    let dir = scratch.0.to_string_lossy().into_owned();
    // The release assets are the binary itself, its checksum and its signature:
    // nothing to unpack, so nothing unverified is ever expanded onto disk.
    let asset = format!("bgsng-{}-macos-arm64", show(latest));
    let sum = format!("{asset}.sha256");
    let sig = format!("{asset}.sig");
    gh(
        runner,
        &[
            "release", "download", &tag, "--repo", REPO, "-p", &asset, "-p", &sum, "-p", &sig,
            "-D", &dir,
        ],
        "download the release",
    )?;
    let new = scratch.0.join(&asset);
    if !std::fs::symlink_metadata(&new).is_ok_and(|m| m.file_type().is_file()) {
        return Err(Error::Update(format!(
            "the release did not download {asset} as a plain file; nothing was replaced"
        )));
    }
    let expected = std::fs::read_to_string(scratch.0.join(&sum))
        .map_err(|e| Error::Update(format!("the release has no checksum file: {e}")))?;
    let actual = run(runner, SHASUM, &["-a", "256", &new.to_string_lossy()])?.stdout;
    let actual = actual.split_whitespace().next().unwrap_or("");
    if actual.is_empty() || actual != expected.trim() {
        return Err(Error::Update(format!(
            "checksum mismatch for {asset}; nothing was replaced"
        )));
    }
    // The checksum says the download is whole, not who built it: anyone who can
    // publish a release can publish a matching checksum. The signature is what ties
    // the binary to the release key, and it is checked before the binary ever runs.
    let trust = Scratch::new()?;
    verify_signature(runner, &trust.0, RELEASE_KEY, &new, &scratch.0.join(&sig))?;
    // Neither says which version it is: an older
    // bgsng published under a newer tag would roll back.
    let unreadable = |e: std::io::Error| Error::Update(format!("could not run the download: {e}"));
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o700))
            .map_err(unreadable)?;
    }
    let reported = run(runner, &new.to_string_lossy(), &["--version"])?;
    let mut words = reported.stdout.split_whitespace();
    let reported_version = match (words.next(), words.next()) {
        (Some("bgsng"), Some(v)) if reported.ok => v.to_string(),
        _ => String::new(),
    };
    if reported_version != show(latest) {
        return Err(Error::Update(format!(
            "the {tag} download reports version {reported_version:?}, not {}; nothing was replaced",
            show(latest)
        )));
    }

    // Copy next to the target first, so the final rename stays on one filesystem
    // and swaps the file atomically; a running bgsng keeps its old inode.
    let staged = exe.with_file_name(format!(".bgsng.update-{}", std::process::id()));
    let replace = || -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        // Whatever sits at the staging name (a symlink planted there, a leftover) is
        // removed, not followed, and the file is created fresh.
        if std::fs::symlink_metadata(&staged).is_ok() {
            std::fs::remove_file(&staged)?;
        }
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o755)
            .open(&staged)?;
        std::io::copy(&mut std::fs::File::open(&new)?, &mut out)?;
        out.sync_all()?;
        drop(out);
        std::fs::rename(&staged, exe)
    };
    if let Err(e) = replace() {
        let _ = std::fs::remove_file(&staged);
        return Err(Error::Update(format!(
            "could not replace {}: {e}",
            exe.display()
        )));
    }
    Ok(Outcome::Updated {
        from: show(installed),
        to: show(latest),
        path: exe.to_path_buf(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const HASH: &str = "abc123";
    const SSH_KEYGEN: &str = "/usr/bin/ssh-keygen";

    /// Plays gh, shasum and the ssh-keygen check; any other program (codesign
    /// included) fails the test.
    /// `latest` is the tag gh reports.
    struct Fake {
        latest: String,
        sha_file: String,
        gh_missing: bool,
        download_symlink: bool,
        /// A file the download plants a symlink to, named as ssh-keygen's trust file.
        plant_signers: Option<PathBuf>,
        /// Whether ssh-keygen accepts the downloaded signature.
        sig_valid: bool,
        /// The allowed-signers file ssh-keygen was given.
        signers: RefCell<String>,
        /// What the downloaded binary says when run with --version.
        new_version: String,
        calls: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(latest: &str) -> Fake {
            Fake {
                latest: latest.into(),
                sha_file: format!("{HASH}\n"),
                gh_missing: false,
                download_symlink: false,
                plant_signers: None,
                sig_valid: true,
                signers: RefCell::new(String::new()),
                new_version: latest.trim_start_matches('v').into(),
                calls: RefCell::new(Vec::new()),
            }
        }
        fn called(&self, what: &str) -> bool {
            self.calls.borrow().iter().any(|c| c.contains(what))
        }
    }

    fn ok(stdout: &str) -> std::io::Result<Output> {
        Ok(Output {
            ok: true,
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    impl Runner for Fake {
        fn run(&self, program: &str, args: &[&str]) -> std::io::Result<Output> {
            self.calls
                .borrow_mut()
                .push(format!("{program} {}", args.join(" ")));
            match (program, args) {
                (GH, _) if self.gh_missing => Err(std::io::ErrorKind::NotFound.into()),
                (GH, ["release", "view", ..]) => ok(&format!("{}\n", self.latest)),
                // The release assets are the binary, its checksum and its signature.
                (
                    GH,
                    [
                        "release",
                        "download",
                        _tag,
                        "--repo",
                        REPO,
                        "-p",
                        bin,
                        "-p",
                        sum,
                        "-p",
                        sig,
                        "-D",
                        dir,
                    ],
                ) => {
                    assert_eq!(*sum, format!("{bin}.sha256"));
                    assert_eq!(*sig, format!("{bin}.sig"));
                    std::fs::write(Path::new(dir).join(sig), "SIG").unwrap();
                    if let Some(victim) = &self.plant_signers {
                        std::os::unix::fs::symlink(victim, Path::new(dir).join("allowed_signers"))
                            .unwrap();
                    }
                    let path = Path::new(dir).join(bin);
                    if self.download_symlink {
                        let target = Path::new(dir).join("elsewhere");
                        std::fs::write(&target, "NEW").unwrap();
                        std::os::unix::fs::symlink(&target, &path).unwrap();
                    } else {
                        std::fs::write(&path, "NEW").unwrap();
                    }
                    std::fs::write(Path::new(dir).join(sum), &self.sha_file).unwrap();
                    ok("")
                }
                (SHASUM, ["-a", "256", file]) => ok(&format!("{HASH}  {file}\n")),
                (SH, ["-c", script, "sh", signers, _sig, _file]) if *script == VERIFY_SCRIPT => {
                    *self.signers.borrow_mut() = std::fs::read_to_string(signers).unwrap();
                    Ok(Output {
                        ok: self.sig_valid,
                        ..Default::default()
                    })
                }
                (bin, ["--version"]) if bin.contains("bgsng-update") => ok(&format!(
                    "bgsng {} (abc1234, 2026-12-10)\n",
                    self.new_version
                )),
                other => panic!("unexpected command {other:?}"),
            }
        }
    }

    fn installed() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("bgsng");
        std::fs::write(&exe, "OLD").unwrap();
        (dir, exe)
    }

    #[test]
    fn versions_parse_and_compare() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.10.0"), Some((0, 10, 0)));
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert_eq!(parse_version("latest"), None);
        assert_eq!(parse_version("1.2"), None);
    }

    #[test]
    fn up_to_date_when_latest_is_not_newer() {
        let (_d, exe) = installed();
        let fake = Fake::new("v0.1.0");
        let out = self_update(&fake, "0.1.0", &exe, false).unwrap();
        assert_eq!(
            out,
            Outcome::Current {
                version: "0.1.0".into()
            }
        );
        assert!(!fake.called("download"));
    }

    #[test]
    fn check_reports_without_downloading() {
        let (_d, exe) = installed();
        let fake = Fake::new("v0.2.0");
        let out = self_update(&fake, "0.1.0", &exe, true).unwrap();
        assert_eq!(
            out,
            Outcome::Available {
                current: "0.1.0".into(),
                latest: "0.2.0".into()
            }
        );
        assert!(!fake.called("download"));
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
    }

    #[test]
    fn updates_the_binary_in_place() {
        let (dir, exe) = installed();
        let fake = Fake::new("v0.2.0");
        let out = self_update(&fake, "0.1.0", &exe, false).unwrap();
        assert_eq!(
            out,
            Outcome::Updated {
                from: "0.1.0".into(),
                to: "0.2.0".into(),
                path: exe.clone()
            }
        );
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "NEW");
        assert!(!fake.called("codesign"), "{:?}", fake.calls.borrow());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers.len(), 1, "{leftovers:?}");
    }

    #[test]
    fn checksum_mismatch_refuses() {
        let (_d, exe) = installed();
        let mut fake = Fake::new("v0.2.0");
        fake.sha_file = "different\n".into();
        let err = self_update(&fake, "0.1.0", &exe, false).unwrap_err();
        assert!(err.message().contains("checksum"), "{err:?}");
        assert_eq!(err.exit_code(), 1);
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
    }

    #[test]
    fn a_planted_symlink_at_the_staging_name_is_not_followed() {
        let (dir, exe) = installed();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "VICTIM").unwrap();
        let staged = dir
            .path()
            .join(format!(".bgsng.update-{}", std::process::id()));
        std::os::unix::fs::symlink(&victim, &staged).unwrap();
        let _ = self_update(&Fake::new("v0.2.0"), "0.1.0", &exe, false);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "VICTIM");
    }

    #[test]
    fn downloads_exactly_the_binary_its_checksum_and_signature() {
        let (_d, exe) = installed();
        let fake = Fake::new("v0.2.0");
        self_update(&fake, "0.1.0", &exe, false).unwrap();
        assert!(
            fake.called("-p bgsng-0.2.0-macos-arm64 -p bgsng-0.2.0-macos-arm64.sha256 -p bgsng-0.2.0-macos-arm64.sig -D"),
            "{:?}",
            fake.calls.borrow()
        );
        assert!(!fake.called("ditto") && !fake.called("zipinfo"));
    }

    #[test]
    fn a_downloaded_symlink_is_refused() {
        let (_d, exe) = installed();
        let mut fake = Fake::new("v0.2.0");
        fake.download_symlink = true;
        assert!(self_update(&fake, "0.1.0", &exe, false).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
        assert!(!fake.called("--version"), "ran a symlink's target");
    }

    #[test]
    fn a_cargo_build_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("target/release/bgsng");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "OLD").unwrap();
        let err = self_update(&Fake::new("v0.2.0"), "0.1.0", &exe, false).unwrap_err();
        assert_eq!(err.exit_code(), 2, "{err:?}");
        assert!(
            self_update(&Fake::new("v0.2.0"), "0.1.0", &exe, true).is_ok(),
            "--check still works"
        );
    }

    #[test]
    fn missing_gh_says_how_to_get_it() {
        let (_d, exe) = installed();
        let mut fake = Fake::new("v0.2.0");
        fake.gh_missing = true;
        let err = self_update(&fake, "0.1.0", &exe, true).unwrap_err();
        assert!(err.message().contains("gh"), "{err:?}");
        assert_eq!(err.exit_code(), 2);
    }

    #[test]
    fn a_binary_that_reports_another_version_is_refused() {
        // An older bgsng published under a newer tag would roll back.
        for reported in ["0.1.0", "0.2.1", "garbage"] {
            let (_d, exe) = installed();
            let mut fake = Fake::new("v0.2.0");
            fake.new_version = reported.into();
            let err = self_update(&fake, "0.1.0", &exe, false).unwrap_err();
            assert!(err.message().contains("reports"), "{reported}: {err:?}");
            assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
        }
    }

    #[test]
    fn downloads_are_checked_by_checksum_signature_and_version() {
        // No Apple code signature is involved: an ad-hoc build updates like any other.
        let (_d, exe) = installed();
        let fake = Fake::new("v0.2.0");
        self_update(&fake, "0.1.0", &exe, false).unwrap();
        let calls = fake.calls.borrow();
        assert!(
            calls.iter().any(|c| c.starts_with("/usr/bin/shasum")),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| c.starts_with("/bin/sh -c")),
            "{calls:?}"
        );
        assert!(calls.iter().any(|c| c.ends_with("--version")), "{calls:?}");
        assert!(!calls.iter().any(|c| c.contains("codesign")), "{calls:?}");
    }

    #[test]
    fn a_bad_signature_refuses_before_running_the_download() {
        let (_d, exe) = installed();
        let mut fake = Fake::new("v0.2.0");
        fake.sig_valid = false;
        let err = self_update(&fake, "0.1.0", &exe, false).unwrap_err();
        assert!(err.message().contains("release key"), "{err:?}");
        assert_eq!(err.exit_code(), 1);
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
        assert!(!fake.called("--version"), "ran an unverified download");
    }

    #[test]
    fn the_signature_is_checked_against_the_embedded_release_key() {
        let (_d, exe) = installed();
        let fake = Fake::new("v0.2.0");
        self_update(&fake, "0.1.0", &exe, false).unwrap();
        assert_eq!(
            *fake.signers.borrow(),
            format!("bgsng-release namespaces=\"bgsng-release\" {RELEASE_KEY}\n")
        );
    }

    #[test]
    fn ssh_keygen_accepts_only_the_right_key_over_the_right_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let keygen = |args: &[&str]| {
            let out = std::process::Command::new(SSH_KEYGEN)
                .args(args)
                .current_dir(d)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        keygen(&["-q", "-t", "ed25519", "-N", "", "-C", "t", "-f", "good"]);
        keygen(&["-q", "-t", "ed25519", "-N", "", "-C", "t", "-f", "other"]);
        std::fs::write(d.join("bin"), "release bytes").unwrap();
        std::fs::write(d.join("tampered"), "release bytes!").unwrap();
        keygen(&["-Y", "sign", "-q", "-f", "good", "-n", NAMESPACE, "bin"]);
        keygen(&[
            "-Y",
            "sign",
            "-q",
            "-f",
            "good",
            "-n",
            "other",
            "-O",
            "hashalg=sha512",
            "tampered",
        ]);
        let key = |name: &str| {
            let public = std::fs::read_to_string(d.join(format!("{name}.pub"))).unwrap();
            public
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        };
        let check = |key: &str, file: &str, sig: &str| {
            verify_signature(&SystemRunner, d, key, &d.join(file), &d.join(sig)).is_ok()
        };
        assert!(check(&key("good"), "bin", "bin.sig"));
        assert!(!check(&key("good"), "tampered", "bin.sig"), "other bytes");
        assert!(!check(&key("other"), "bin", "bin.sig"), "another key");
        assert!(
            !check(&key("good"), "tampered", "tampered.sig"),
            "another namespace"
        );
    }

    #[test]
    fn the_trust_file_is_not_written_where_the_download_can_reach() {
        let (dir, exe) = installed();
        let victim = dir.path().join("victim");
        std::fs::write(&victim, "VICTIM").unwrap();
        let mut fake = Fake::new("v0.2.0");
        fake.plant_signers = Some(victim.clone());
        let _ = self_update(&fake, "0.1.0", &exe, false);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "VICTIM");
    }
}
