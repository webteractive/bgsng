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
