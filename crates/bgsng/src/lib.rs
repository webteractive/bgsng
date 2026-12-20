use std::io::Write;

pub mod auth;
pub mod cli;
pub mod client;
pub mod config;
pub mod credentials;
pub mod ctx;
pub mod error;
pub mod mcp;
pub mod names;
pub mod render;
pub mod request;
pub mod resolve;
pub mod safety;
pub mod scrub;
pub mod secret;
pub mod spec;
pub mod update;
pub mod version;

use ctx::Ctx;

/// Arguments as Strings; bytes that are not UTF-8 become U+FFFD instead of a panic.
pub fn lossy_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Vec<String> {
    args.into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

/// Runs bgsng with `args` (including argv[0]) and returns the exit code.
pub fn run(args: Vec<String>, ctx: &mut Ctx) -> i32 {
    let code = cli::dispatch(args, ctx);
    let _ = ctx.out.flush();
    let _ = ctx.err.flush();
    code
}

#[cfg(test)]
mod os_input_tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn non_utf8_args_and_env_do_not_panic() {
        let bad = OsString::from_vec(vec![b'a', 0xff]);
        let args = crate::lossy_args(vec![OsString::from("bgsng"), bad.clone()]);
        assert_eq!(args[0], "bgsng");
        assert!(args[1].starts_with('a'));
        let env = crate::ctx::utf8_env(vec![
            (OsString::from("GOOD"), OsString::from("1")),
            (OsString::from("BAD"), bad),
        ]);
        assert_eq!(env.get("GOOD").map(String::as_str), Some("1"));
        assert!(!env.contains_key("BAD"));
    }
}
