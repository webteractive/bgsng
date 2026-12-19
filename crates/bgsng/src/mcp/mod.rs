//! `bgsng mcp`: every CLI command served as an MCP tool over stdio.

mod confirm;
pub(crate) mod server;
pub mod tools;

use std::cell::RefCell;
use std::io::BufReader;
use std::rc::Rc;

use clap::{Arg, ArgAction, ArgMatches, Command};

use crate::cli::GlobalOpts;
use crate::ctx::Ctx;
use crate::error::Result;

use server::{Channel, Server};

pub fn command() -> Command {
    Command::new("mcp")
        .about("Serve every bgsng command as an MCP tool over stdio")
        .arg(
            Arg::new("allow-destructive")
                .long("allow-destructive")
                .action(ArgAction::SetTrue)
                .help("Run destructive tools without asking (for clients that cannot ask you)"),
        )
}

/// Serves MCP on the context's stdin and stdout until stdin ends. The base URL is
/// resolved once here and pinned for every call, so no tool can move the token.
pub fn serve(ctx: &mut Ctx, m: &ArgMatches, g: &GlobalOpts) -> Result<i32> {
    if g.show_secrets {
        return Err(crate::error::Error::Usage(
            "--show-secrets is not available for bgsng mcp: MCP results always hide API keys, tokens and passwords".into(),
        ));
    }
    // Every tool call runs as an agent, whatever terminal the server was started from.
    ctx.secrets_allowed = false;
    ctx.env.insert("BGSNG_BASE_URL".into(), g.base_url.clone());
    let reader = std::mem::replace(&mut ctx.stdin, Box::new(std::io::empty()));
    let writer = std::mem::replace(&mut ctx.out, Box::new(std::io::sink()));
    let chan = Rc::new(RefCell::new(Channel::new(
        Box::new(BufReader::new(reader)),
        writer,
    )));
    Server::new(chan, m.get_flag("allow-destructive")).run(ctx);
    Ok(0)
}
