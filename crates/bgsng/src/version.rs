use std::sync::OnceLock;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("BGSNG_GIT_SHA");
pub const BUILT: &str = env!("BGSNG_BUILD_DATE");

/// "0.1.0 (abc1234, 2026-12-10)". The version comes from Cargo.toml; the commit and
/// build date are injected by build.rs, never written into the source.
pub fn line() -> &'static str {
    static LINE: OnceLock<String> = OnceLock::new();
    LINE.get_or_init(|| format!("{VERSION} ({COMMIT}, {BUILT})"))
}
