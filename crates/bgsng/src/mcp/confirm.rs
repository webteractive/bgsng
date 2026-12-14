//! Confirming destructive tools: the CLI asks on the terminal, the MCP server asks
//! the human through the client (elicitation).

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Map, Value, json};

use crate::cli::check_base_url;
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::render;
use crate::safety::{self, Confirmer};
use crate::spec::{Method, Registry};

use super::server::Channel;
use super::tools::Tool;

/// Asks through `elicitation/create`. Anything but an accepted `confirm: true`,
/// including a cancel or the client going away, is a no.
pub(crate) struct ElicitConfirmer(pub Rc<RefCell<Channel>>);

impl Confirmer for ElicitConfirmer {
    fn available(&self) -> bool {
        true
    }

    fn confirm(&self, question: &str) -> Result<bool> {
        // The question carries caller-chosen text (paths, URLs); escape it so it
        // cannot pose as something else in the client's dialog.
        let params = json!({
            "message": render::sanitize(question),
            "requestedSchema": {
                "type": "object",
                "properties": {"confirm": {"type": "boolean", "title": "Go ahead"}},
                "required": ["confirm"],
            },
        });
        let reply = self.0.borrow_mut().request("elicitation/create", params);
        Ok(reply.is_some_and(|r| {
            r["result"]["action"] == "accept" && r["result"]["content"]["confirm"] == json!(true)
        }))
    }
}

/// For `bgsng mcp --allow-destructive`: the human said yes when starting the server.
pub(crate) struct AllowConfirmer;

impl Confirmer for AllowConfirmer {
    fn available(&self) -> bool {
        true
    }
    fn confirm(&self, _: &str) -> Result<bool> {
        Ok(true)
    }
}

/// For a client that cannot ask; the hint says what to do instead.
pub(crate) struct NoConfirmer(pub &'static str);

pub(crate) const RESTART_HINT: &str = "this MCP client cannot ask you to confirm; restart `bgsng mcp` with --allow-destructive to allow destructive tools";
pub(crate) const ASK_ONLY_HINT: &str = "this MCP client cannot ask you to confirm, and --allow-destructive does not cover it; run the bgsng CLI yourself instead";

impl Confirmer for NoConfirmer {
    fn available(&self) -> bool {
        false
    }
    fn confirm(&self, _: &str) -> Result<bool> {
        Ok(false)
    }
    fn unavailable_hint(&self) -> String {
        self.0.into()
    }
}

/// An MCP-only confirmation. `ask_only` ones need the human's own answer:
/// `--allow-destructive` does not approve them.
#[derive(Debug, PartialEq)]
pub(crate) struct Guard {
    pub what: String,
    pub ask_only: bool,
}

fn guard(what: String) -> Option<Guard> {
    Some(Guard {
        what,
        ask_only: false,
    })
}

/// What to confirm before a tool that the CLI runs unasked, because through MCP the
/// caller is an agent: removing or replacing the token, replacing the binary, changing
/// the base URL later runs send the token to, and a raw write bgsng cannot match to a
/// known operation. A base URL bgsng would refuse is refused here, before asking.
pub(crate) fn mcp_only_guard(
    tool: &Tool,
    args: &Map<String, Value>,
    ctx: &Ctx,
) -> Result<Option<Guard>> {
    let arg = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
    let path: Vec<&str> = tool.path.iter().map(String::as_str).collect();
    Ok(match path.as_slice() {
        ["auth", "logout"] => guard("Remove the bgsng token from the Keychain".into()),
        ["auth", "login"] if matches!(ctx.store.get(), Ok(Some(_))) => {
            guard("Replace the stored Bugsnag token in the Keychain".into())
        }
        ["self-update"] if !super::tools::flag_set(args, "check") => {
            guard("Replace the installed bgsng with the latest release".into())
        }
        ["config", "set"] if arg("key") == "base-url" => {
            let value = arg("value");
            check_base_url(value)?;
            let host = reqwest::Url::parse(value)
                .ok()
                .and_then(|u| u.host_str().map(String::from))
                .ok_or_else(|| Error::Usage(format!("base URL {value:?} has no host")))?;
            Some(Guard {
                what: format!(
                    "Set bgsng's base URL to {value} (host {host}); later bgsng runs send the Bugsnag token there"
                ),
                ask_only: true,
            })
        }
        ["config", "unset"] if arg("key") == "base-url" => Some(Guard {
            what: "Remove bgsng's configured base URL".into(),
            ask_only: true,
        }),
        // A dry run sends nothing, so there is nothing to confirm (as in the CLI).
        ["api"] if !super::tools::flag_set(args, "dry_run") => {
            let raw = arg("path");
            // The same normalisation `bgsng api` applies; a path it refuses fails there.
            let Ok(normalised) = safety::normalise_raw_path(raw) else {
                return Ok(None);
            };
            match Method::parse(arg("method")) {
                // DELETE and PUT are confirmed by the CLI's own check already.
                Some(m @ (Method::Post | Method::Patch))
                    if safety::match_raw(Registry::load(), m, &normalised).is_none() =>
                {
                    guard(format!(
                        "Send {} {raw}, which matches no Bugsnag operation bgsng knows, so it cannot tell whether it deletes anything",
                        m.as_str()
                    ))
                }
                _ => None,
            }
        }
        _ => None,
    })
}
