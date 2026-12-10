use clap::Command;
use std::io::Write;

use crate::ctx::Ctx;
use crate::version;

pub fn root() -> Command {
    Command::new("bgsng")
        .about("Bugsnag Data Access API from the terminal")
        .version(version::line())
        .subcommand(Command::new("version").about("Print the version, commit and build date"))
}

/// Parses and dispatches. Returns the process exit code.
pub fn dispatch(args: Vec<String>, ctx: &mut Ctx) -> i32 {
    let matches = match root().try_get_matches_from(args) {
        Ok(m) => m,
        Err(e) => {
            use clap::error::ErrorKind::*;
            let text = e.render().to_string();
            return match e.kind() {
                DisplayHelp | DisplayVersion | DisplayHelpOnMissingArgumentOrSubcommand => {
                    let _ = ctx.out.write_all(text.as_bytes());
                    0
                }
                _ => {
                    let _ = ctx.err.write_all(text.as_bytes());
                    2
                }
            };
        }
    };
    match matches.subcommand() {
        Some(("version", _)) => {
            let _ = writeln!(ctx.out, "bgsng {}", version::line());
            0
        }
        _ => {
            let _ = root().write_help(&mut ctx.out);
            0
        }
    }
}
