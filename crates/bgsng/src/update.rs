//! `bgsng self-update`: replaces this binary with the latest published release.
//!
//! The repository is private, so downloads go through the gh CLI and its login;
//! bgsng never holds a GitHub token. The checksum proves the download is whole, and
//! the code signature proves who built it: an intact Developer ID signature from the
//! same team as the running copy. System tools are called by absolute path so a
//! planted `codesign` earlier on PATH cannot vouch for a binary.

use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

pub const REPO: &str = "webteractive/bgsng";
const GH: &str = "gh";
const CODESIGN: &str = "/usr/bin/codesign";
const SHASUM: &str = "/usr/bin/shasum";
const IDENTIFIER: &str = "dev.webteractive.bgsng";
const DEVELOPER_ID: &str = "anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists";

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

/// The team that signed `path`, or "" when it has none.
fn team(runner: &dyn Runner, path: &Path) -> Result<String> {
    let out = run(runner, CODESIGN, &["-dv", &path.to_string_lossy()])?;
    let text = format!("{}{}", out.stdout, out.stderr);
    Ok(text
        .lines()
        .find_map(|l| l.strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|t| !t.is_empty() && *t != "not set")
        .unwrap_or("")
        .to_string())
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
    // The running copy's team is the anchor every download is checked against. Without
    // one (an ad-hoc or unsigned build) any Developer ID would pass, so refuse.
    let old_team = team(runner, exe)?;
    if old_team.is_empty() {
        return Err(Error::Update(
            "this bgsng is not Developer ID signed, so there is no team to check a download against; install a release with install.sh".into(),
        ));
    }
    // It goes into a code requirement below, so only plain letters and digits.
    if old_team.len() > 20 || !old_team.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(Error::Update(format!(
            "unexpected team identifier {old_team:?} on this bgsng; nothing was replaced"
        )));
    }

    let scratch = Scratch::new()?;
    let dir = scratch.0.to_string_lossy().into_owned();
    // The release assets are the signed binary itself and its checksum: nothing to
    // unpack, so nothing unverified is ever expanded onto disk.
    let asset = format!("bgsng-{}-macos-arm64", show(latest));
    let sum = format!("{asset}.sha256");
    gh(
        runner,
        &[
            "release", "download", &tag, "--repo", REPO, "-p", &asset, "-p", &sum, "-D", &dir,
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
    // The identifier as well as the team: the same team signs other tools, and any of
    // them published as a bgsng release would otherwise pass.
    let requirement = format!(
        r#"-R={DEVELOPER_ID} and identifier "{IDENTIFIER}" and certificate leaf[subject.OU] = "{old_team}""#
    );
    let verified = run(
        runner,
        CODESIGN,
        &["--verify", "--strict", &requirement, &new.to_string_lossy()],
    )?;
    if !verified.ok {
        return Err(Error::Update(format!(
            "the downloaded binary is not bgsng Developer ID signed by team {old_team}, or its signature is broken; nothing was replaced"
        )));
    }
    // The signature says who built it, not which version: an older signed bgsng
    // published under a newer tag would roll back. Running it is safe once verified.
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

    /// Plays gh, shasum and codesign. `latest` is the tag gh reports.
    struct Fake {
        latest: String,
        sha_file: String,
        signed: bool,
        new_team: String,
        old_team: String,
        gh_missing: bool,
        download_symlink: bool,
        /// What the downloaded binary says when run with --version.
        new_version: String,
        calls: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(latest: &str) -> Fake {
            Fake {
                latest: latest.into(),
                sha_file: format!("{HASH}\n"),
                signed: true,
                new_team: "TEAM1".into(),
                old_team: "TEAM1".into(),
                gh_missing: false,
                download_symlink: false,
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
                // The release assets are the signed binary itself and its checksum.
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
                        "-D",
                        dir,
                    ],
                ) => {
                    assert_eq!(*sum, format!("{bin}.sha256"));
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
                (CODESIGN, ["--verify", "--strict", req, _]) => {
                    // Plays codesign evaluating the requirement: Developer ID, and the
                    // pinned team when one is named.
                    let pinned = req
                        .split("subject.OU] = \"")
                        .nth(1)
                        .and_then(|r| r.split('"').next());
                    let team_ok = pinned.is_none_or(|t| t == self.new_team);
                    Ok(Output {
                        ok: self.signed && team_ok,
                        ..Default::default()
                    })
                }
                (CODESIGN, ["-dv", path]) => {
                    let team = if path.contains("bgsng-update") {
                        &self.new_team
                    } else {
                        &self.old_team
                    };
                    Ok(Output {
                        ok: true,
                        stdout: String::new(),
                        stderr: format!(
                            "Identifier=dev.webteractive.bgsng\nTeamIdentifier={team}\n"
                        ),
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
        assert!(fake.called("/usr/bin/codesign --verify --strict"));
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
    fn unsigned_download_refuses() {
        let (_d, exe) = installed();
        let mut fake = Fake::new("v0.2.0");
        fake.signed = false;
        let err = self_update(&fake, "0.1.0", &exe, false).unwrap_err();
        assert!(err.message().contains("Developer ID"), "{err:?}");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
    }

    #[test]
    fn a_different_team_refuses() {
        let (_d, exe) = installed();
        let mut fake = Fake::new("v0.2.0");
        fake.new_team = "OTHER".into();
        let err = self_update(&fake, "0.1.0", &exe, false).unwrap_err();
        assert!(err.message().contains("team"), "{err:?}");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
    }

    #[test]
    fn an_unsigned_install_is_not_replaced() {
        let (_d, exe) = installed();
        let mut fake = Fake::new("v0.2.0");
        fake.old_team = "not set".into();
        let err = self_update(&fake, "0.1.0", &exe, false).unwrap_err();
        assert!(err.message().contains("install.sh"), "{err:?}");
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
        assert!(!fake.called("download"), "refused before downloading");
    }

    #[test]
    fn the_team_is_pinned_in_the_verified_requirement() {
        let (_d, exe) = installed();
        let fake = Fake::new("v0.2.0");
        self_update(&fake, "0.1.0", &exe, false).unwrap();
        assert!(
            fake.called(r#"certificate leaf[subject.OU] = "TEAM1""#),
            "{:?}",
            fake.calls.borrow()
        );
    }

    #[test]
    fn a_team_id_that_is_not_plain_letters_and_digits_is_refused() {
        let (_d, exe) = installed();
        let mut fake = Fake::new("v0.2.0");
        fake.old_team = r#"X" or anchor trusted"#.into();
        let err = self_update(&fake, "0.1.0", &exe, false).unwrap_err();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD", "{err:?}");
        assert!(!fake.called("download"), "refused before downloading");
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
    fn downloads_exactly_the_signed_binary_and_its_checksum() {
        let (_d, exe) = installed();
        let fake = Fake::new("v0.2.0");
        self_update(&fake, "0.1.0", &exe, false).unwrap();
        assert!(
            fake.called("-p bgsng-0.2.0-macos-arm64 -p bgsng-0.2.0-macos-arm64.sha256 -D"),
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
        assert!(!fake.called("--verify"), "checked a symlink's target");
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
    fn the_identifier_is_pinned_in_the_verified_requirement() {
        let (_d, exe) = installed();
        let fake = Fake::new("v0.2.0");
        self_update(&fake, "0.1.0", &exe, false).unwrap();
        assert!(
            fake.called(r#"identifier "dev.webteractive.bgsng""#),
            "{:?}",
            fake.calls.borrow()
        );
    }

    #[test]
    fn a_binary_that_reports_another_version_is_refused() {
        // An older signed bgsng published under a newer tag would roll back.
        for reported in ["0.1.0", "0.2.1", "garbage"] {
            let (_d, exe) = installed();
            let mut fake = Fake::new("v0.2.0");
            fake.new_version = reported.into();
            let err = self_update(&fake, "0.1.0", &exe, false).unwrap_err();
            assert!(err.message().contains("reports"), "{reported}: {err:?}");
            assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
        }
    }
}
