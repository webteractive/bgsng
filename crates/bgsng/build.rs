use std::process::Command;

fn run(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn main() {
    let sha = std::env::var("BGSNG_GIT_SHA")
        .ok()
        .or_else(|| run("git", &["rev-parse", "--short", "HEAD"]))
        .unwrap_or_else(|| "unknown".into());
    let date = std::env::var("BGSNG_BUILD_DATE")
        .ok()
        .or_else(|| run("date", &["-u", "+%Y-%m-%d"]))
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=BGSNG_GIT_SHA={sha}");
    println!("cargo:rustc-env=BGSNG_BUILD_DATE={date}");
    println!("cargo:rerun-if-env-changed=BGSNG_GIT_SHA");
    println!("cargo:rerun-if-env-changed=BGSNG_BUILD_DATE");
    // HEAD only changes on a branch switch; the reflog changes on every commit,
    // checkout and reset, so the reported commit can never go stale.
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/logs/HEAD");
}
