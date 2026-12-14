//! release.sh refusals that happen before it touches anything.

use std::path::Path;
use std::process::Command;

#[test]
fn a_version_that_is_not_plain_x_y_z_is_refused() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/release.sh");
    for version in ["1.2.3-rc1", "1.2", "v1.2.3", "1.2.3/../x"] {
        let out = Command::new("bash")
            .arg(&script)
            .arg(version)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{version}: {err}");
        assert!(err.contains("version must look like"), "{version}: {err}");
    }
}

#[test]
fn a_release_key_other_than_the_one_install_sh_trusts_is_refused_first() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/release.sh");
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("other");
    let made = Command::new("/usr/bin/ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
        .arg(&other)
        .status()
        .unwrap();
    assert!(made.success());
    for (key, says) in [
        (dir.path().join("missing"), "no release key"),
        (other, "not the release key install.sh trusts"),
    ] {
        let out = Command::new("bash")
            .arg(&script)
            .arg("9.9.9")
            .env("BGSNG_RELEASE_KEY_FILE", &key)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{err}");
        assert!(err.contains(says), "{says}: {err}");
    }
}
