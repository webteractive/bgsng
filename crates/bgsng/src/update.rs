//! `bgsng self-update`: replaces this binary with the latest published release.
//!
//! Downloads come straight from the repository's public release page, over https and
//! without any credential, and nothing is trusted until it passes three checks: the
//! checksum (the download is whole), an ssh-keygen signature from the release key whose
//! public half is built in (who built it), and the version the binary reports (no
//! rollback under a newer tag). Releases carry no Apple code signature. shasum, sh and
//! ssh-keygen are called by absolute path so a planted copy earlier on PATH cannot
//! vouch for a download.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::error::{Error, Result};

pub const REPO: &str = "webteractive/bgsng";
/// A release binary is a few megabytes; its checksum and signature are a few lines.
const MAX_BINARY: u64 = 64 * 1024 * 1024;
const MAX_SIDECAR: u64 = 64 * 1024;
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
/// `dir` holds the allowed-signers file ssh-keygen needs. The file is created fresh,
/// never through whatever already sits at its name.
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

/// Where releases are published. Always `Releases::github()` outside the tests.
pub struct Releases {
    base: String,
}

impl Releases {
    pub fn github() -> Releases {
        Releases::at("https://github.com")
    }

    pub fn at(base: impl Into<String>) -> Releases {
        Releases { base: base.into() }
    }

    /// The repository's releases page.
    fn page(&self) -> String {
        format!("{}/{REPO}/releases", self.base)
    }

    /// Follows redirects, since GitHub hands out releases through them, and carries no
    /// credential. Plain http is refused at every hop unless the base itself is http,
    /// which only tests use.
    fn client(&self) -> Result<reqwest::blocking::Client> {
        reqwest::blocking::Client::builder()
            .user_agent(format!("bgsng/{}", crate::version::VERSION))
            .https_only(self.base.starts_with("https://"))
            .redirect(reqwest::redirect::Policy::limited(5))
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| Error::Network(format!("could not set up the download: {e}")))
    }

    /// The newest release's tag, read from where `/releases/latest` redirects. That page
    /// needs no login and, unlike the GitHub API, has no small hourly limit.
    fn latest_tag(&self) -> Result<String> {
        let page = self.page();
        let res = self
            .client()?
            .head(format!("{page}/latest"))
            .send()
            .map_err(|e| unreachable_site(&page, e))?;
        if !res.status().is_success() {
            return Err(Error::Update(format!(
                "{page} answered HTTP {}; the repository may be private or have moved",
                res.status().as_u16()
            )));
        }
        match res.url().path().split_once("/releases/tag/") {
            Some((_, tag)) => Ok(tag.to_string()),
            None => Err(Error::Update(format!(
                "there is no release to update to yet; see {page}"
            ))),
        }
    }

    /// Saves one asset of `tag` as the new file `to`, refusing more than `max` bytes.
    fn download(&self, tag: &str, asset: &str, to: &Path, max: u64) -> Result<()> {
        let url = format!("{}/download/{tag}/{asset}", self.page());
        let res = self
            .client()?
            .get(&url)
            .send()
            .map_err(|e| unreachable_site(&url, e))?;
        if !res.status().is_success() {
            return Err(Error::Update(format!(
                "could not download {asset} from release {tag} (HTTP {}); nothing was replaced",
                res.status().as_u16()
            )));
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)
            .map_err(|e| Error::Update(format!("could not write {}: {e}", to.display())))?;
        let copied = std::io::copy(&mut res.take(max + 1), &mut file).map_err(|e| {
            Error::Network(format!(
                "the download of {asset} stopped early ({e}); nothing was replaced"
            ))
        })?;
        if copied > max {
            return Err(Error::Update(format!(
                "{asset} is larger than {max} bytes; nothing was replaced"
            )));
        }
        Ok(())
    }
}

/// `without_url` because a failed hop can be a signed storage URL, which is noise.
fn unreachable_site(url: &str, e: reqwest::Error) -> Error {
    Error::Network(format!("could not reach {url}: {}", e.without_url()))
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
/// Only its owner can enter it, whatever the umask, so nobody else can swap a download
/// after it is checked.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Scratch> {
        use std::os::unix::fs::DirBuilderExt;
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
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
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
    runner
        .run(program, args)
        .map_err(|e| Error::Update(format!("could not run {program}: {e}")))
}

/// A binary under a cargo `target/` directory is a development build; updating it
/// from a release would silently replace work in progress.
fn is_cargo_build(exe: &Path) -> bool {
    exe.components().any(|c| c.as_os_str() == "target")
}

pub fn self_update(
    releases: &Releases,
    runner: &dyn Runner,
    current: &str,
    exe: &Path,
    check: bool,
) -> Result<Outcome> {
    let installed = parse_version(current)
        .ok_or_else(|| Error::Update(format!("this build's version {current:?} is not x.y.z")))?;
    let tag = releases.latest_tag()?;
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
    // The release assets are the binary itself, its checksum and its signature:
    // nothing to unpack, so nothing unverified is ever expanded onto disk.
    let asset = format!("bgsng-{}-macos-arm64", show(latest));
    let sum = format!("{asset}.sha256");
    let sig = format!("{asset}.sig");
    let new = scratch.0.join(&asset);
    releases.download(&tag, &asset, &new, MAX_BINARY)?;
    releases.download(&tag, &sum, &scratch.0.join(&sum), MAX_SIDECAR)?;
    releases.download(&tag, &sig, &scratch.0.join(&sig), MAX_SIDECAR)?;
    let expected = std::fs::read_to_string(scratch.0.join(&sum))
        .map_err(|e| Error::Update(format!("could not read the checksum file: {e}")))?;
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
    verify_signature(runner, &scratch.0, RELEASE_KEY, &new, &scratch.0.join(&sig))?;
    // Neither says which version it is: an older bgsng published under a newer tag
    // would roll back.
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
    use httpmock::Method::{GET, HEAD};
    use httpmock::MockServer;
    use std::cell::RefCell;

    const HASH: &str = "abc123";
    const SSH_KEYGEN: &str = "/usr/bin/ssh-keygen";

    /// Plays shasum, the ssh-keygen check and the downloaded binary; any other program
    /// (gh and codesign included) fails the test.
    struct Fake {
        /// Whether ssh-keygen accepts the downloaded signature.
        sig_valid: bool,
        /// The allowed-signers file ssh-keygen was given.
        signers: RefCell<String>,
        /// What the downloaded binary says when run with --version.
        new_version: String,
        calls: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(new_version: &str) -> Fake {
            Fake {
                sig_valid: true,
                signers: RefCell::new(String::new()),
                new_version: new_version.into(),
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
                (SHASUM, ["-a", "256", file]) => ok(&format!("{HASH}  {file}\n")),
                (SH, ["-c", script, "sh", signers, sig, file]) if *script == VERIFY_SCRIPT => {
                    assert_eq!(std::fs::read_to_string(sig).unwrap(), "SIG");
                    assert_eq!(std::fs::read_to_string(file).unwrap(), "NEW");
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

    const PAGE: &str = "/webteractive/bgsng/releases";
    const ASSET: &str = "bgsng-0.2.0-macos-arm64";

    /// `/releases/latest` redirects to the newest tag's page, as GitHub does.
    fn serve_latest(site: &MockServer, tag: &str) {
        let page = format!("{PAGE}/tag/{tag}");
        site.mock(|when, then| {
            when.method(HEAD).path(format!("{PAGE}/latest"));
            then.status(302).header("Location", site.url(&page));
        });
        site.mock(|when, then| {
            when.method(HEAD).path(&page);
            then.status(200);
        });
    }

    /// Serves one asset of v0.2.0 the way GitHub does: a redirect to where it is stored.
    fn serve_asset(site: &MockServer, name: &str, body: &str) {
        let stored = format!("/storage/{name}");
        site.mock(|when, then| {
            when.method(GET)
                .path(format!("{PAGE}/download/v0.2.0/{name}"));
            then.status(302).header("Location", site.url(&stored));
        });
        site.mock(|when, then| {
            when.method(GET).path(&stored);
            then.status(200).body(body);
        });
    }

    /// A site whose newest release is v0.2.0, with a checksum file that says `sum`.
    fn site_with_sum(sum: &str) -> MockServer {
        let site = MockServer::start();
        serve_latest(&site, "v0.2.0");
        serve_asset(&site, ASSET, "NEW");
        serve_asset(&site, &format!("{ASSET}.sha256"), sum);
        serve_asset(&site, &format!("{ASSET}.sig"), "SIG");
        site
    }

    fn site() -> MockServer {
        site_with_sum(&format!("{HASH}\n"))
    }

    fn update(site: &MockServer, fake: &Fake, exe: &Path, check: bool) -> Result<Outcome> {
        self_update(&Releases::at(site.base_url()), fake, "0.1.0", exe, check)
    }

    fn installed() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("bgsng");
        std::fs::write(&exe, "OLD").unwrap();
        (dir, exe)
    }

    #[test]
    fn the_scratch_directory_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::new().unwrap();
        let mode = std::fs::metadata(&scratch.0).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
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
        // Only the latest-release page is served, so a download would fail.
        for tag in ["v0.1.0", "v0.0.9"] {
            let site = MockServer::start();
            serve_latest(&site, tag);
            assert_eq!(
                update(&site, &Fake::new("0.1.0"), &exe, false).unwrap(),
                Outcome::Current {
                    version: "0.1.0".into()
                }
            );
        }
    }

    #[test]
    fn check_reports_without_downloading() {
        let (_d, exe) = installed();
        let site = MockServer::start();
        serve_latest(&site, "v0.2.0");
        assert_eq!(
            update(&site, &Fake::new("0.2.0"), &exe, true).unwrap(),
            Outcome::Available {
                current: "0.1.0".into(),
                latest: "0.2.0".into()
            }
        );
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
    }

    #[test]
    fn no_release_yet_says_so() {
        // With no releases, GitHub redirects /releases/latest to the releases page.
        let (_d, exe) = installed();
        let site = MockServer::start();
        site.mock(|when, then| {
            when.method(HEAD).path(format!("{PAGE}/latest"));
            then.status(302).header("Location", site.url(PAGE));
        });
        site.mock(|when, then| {
            when.method(HEAD).path(PAGE);
            then.status(200);
        });
        let err = update(&site, &Fake::new("0.2.0"), &exe, true).unwrap_err();
        assert!(err.message().contains("no release"), "{err:?}");
        assert_eq!(err.exit_code(), 1);
    }

    #[test]
    fn a_repository_that_is_not_public_says_so() {
        let (_d, exe) = installed();
        let site = MockServer::start(); // answers 404 to everything
        let err = update(&site, &Fake::new("0.2.0"), &exe, true).unwrap_err();
        assert!(err.message().contains("404"), "{err:?}");
        assert!(err.message().contains("private"), "{err:?}");
        assert_eq!(err.exit_code(), 1);
    }

    #[test]
    fn an_unreachable_site_is_a_network_error() {
        let (_d, exe) = installed();
        let gone = Releases::at("http://127.0.0.1:1");
        let err = self_update(&gone, &Fake::new("0.2.0"), "0.1.0", &exe, true).unwrap_err();
        assert_eq!(err.exit_code(), 6, "{err:?}");
    }

    #[test]
    fn a_tag_that_is_not_a_version_is_refused() {
        let (_d, exe) = installed();
        let site = MockServer::start();
        serve_latest(&site, "nightly");
        let err = update(&site, &Fake::new("0.2.0"), &exe, false).unwrap_err();
        assert!(err.message().contains("not a version"), "{err:?}");
    }

    #[test]
    fn releases_come_from_github_over_https_only() {
        let releases = Releases::github();
        assert_eq!(releases.base, "https://github.com");
        // The client for an https base refuses plain http, so a redirect cannot
        // downgrade the download.
        let plain = site();
        let sent = releases.client().unwrap().get(plain.base_url()).send();
        assert!(sent.is_err(), "{sent:?}");
    }

    #[test]
    fn an_oversized_or_missing_asset_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let site = site();
        let releases = Releases::at(site.base_url());
        let to = dir.path().join("asset");
        let err = releases.download("v0.2.0", ASSET, &to, 2).unwrap_err();
        assert!(err.message().contains("larger than"), "{err:?}");
        releases
            .download("v0.2.0", ASSET, &dir.path().join("fits"), 3)
            .unwrap();
        let to = dir.path().join("absent");
        let err = releases.download("v0.2.0", "absent", &to, 9).unwrap_err();
        assert!(err.message().contains("absent"), "{err:?}");
        assert!(err.message().contains("404"), "{err:?}");
        assert_eq!(err.exit_code(), 1);
        assert!(!to.exists());
    }

    #[test]
    fn updates_the_binary_in_place() {
        let (dir, exe) = installed();
        let fake = Fake::new("0.2.0");
        let out = update(&site(), &fake, &exe, false).unwrap();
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
        let fake = Fake::new("0.2.0");
        let err = update(&site_with_sum("different\n"), &fake, &exe, false).unwrap_err();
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
        let _ = update(&site(), &Fake::new("0.2.0"), &exe, false);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "VICTIM");
    }

    #[test]
    fn a_cargo_build_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("target/release/bgsng");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "OLD").unwrap();
        let err = update(&site(), &Fake::new("0.2.0"), &exe, false).unwrap_err();
        assert_eq!(err.exit_code(), 2, "{err:?}");
        assert!(
            update(&site(), &Fake::new("0.2.0"), &exe, true).is_ok(),
            "--check still works"
        );
    }

    #[test]
    fn a_binary_that_reports_another_version_is_refused() {
        // An older bgsng published under a newer tag would roll back.
        for reported in ["0.1.0", "0.2.1", "garbage"] {
            let (_d, exe) = installed();
            let mut fake = Fake::new("0.2.0");
            fake.new_version = reported.into();
            let err = update(&site(), &fake, &exe, false).unwrap_err();
            assert!(err.message().contains("reports"), "{reported}: {err:?}");
            assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
        }
    }

    #[test]
    fn downloads_are_checked_by_checksum_signature_and_version() {
        // No Apple code signature is involved: an ad-hoc build updates like any other.
        let (_d, exe) = installed();
        let fake = Fake::new("0.2.0");
        update(&site(), &fake, &exe, false).unwrap();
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
        let mut fake = Fake::new("0.2.0");
        fake.sig_valid = false;
        let err = update(&site(), &fake, &exe, false).unwrap_err();
        assert!(err.message().contains("release key"), "{err:?}");
        assert_eq!(err.exit_code(), 1);
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "OLD");
        assert!(!fake.called("--version"), "ran an unverified download");
    }

    #[test]
    fn the_signature_is_checked_against_the_embedded_release_key() {
        let (_d, exe) = installed();
        let fake = Fake::new("0.2.0");
        update(&site(), &fake, &exe, false).unwrap();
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
}
