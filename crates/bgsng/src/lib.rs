use std::io::Write;

pub mod auth;
pub mod cli;
pub mod client;
pub mod config;
pub mod ctx;
pub mod error;
pub mod keychain;
pub mod names;
pub mod render;
pub mod request;
pub mod resolve;
pub mod safety;
pub mod secret;
pub mod spec;
pub mod version;

use ctx::Ctx;

/// Runs bgsng with `args` (including argv[0]) and returns the exit code.
pub fn run(args: Vec<String>, ctx: &mut Ctx) -> i32 {
    let code = cli::dispatch(args, ctx);
    let _ = ctx.out.flush();
    let _ = ctx.err.flush();
    code
}
