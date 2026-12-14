//! Confirming destructive tools: the CLI asks on the terminal, the MCP server asks
//! the human through the client (elicitation).

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Map, Value, json};

use crate::ctx::Ctx;
use crate::error::Result;
use crate::safety::Confirmer;

use super::server::Channel;
use super::tools::Tool;

/// Asks through `elicitation/create`. Anything but an accepted `confirm: true`,
/// including the client going away, is a no.
pub(crate) struct ElicitConfirmer(pub Rc<RefCell<Channel>>);

impl Confirmer for ElicitConfirmer {
    fn available(&self) -> bool {
        true
    }

    fn confirm(&self, question: &str) -> Result<bool> {
        let params = json!({
            "message": question,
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

/// For a client that cannot ask.
pub(crate) struct NoConfirmer;

impl Confirmer for NoConfirmer {
    fn available(&self) -> bool {
        false
    }
    fn confirm(&self, _: &str) -> Result<bool> {
        Ok(false)
    }
    fn unavailable_hint(&self) -> String {
        "this MCP client cannot ask you to confirm; restart `bgsng mcp` with --allow-destructive to allow destructive tools".into()
    }
}

/// What to confirm before a tool that the CLI runs unasked, because through MCP the
/// caller is an agent: removing or replacing the token, replacing the binary, and
/// changing the base URL later runs send the token to.
pub(crate) fn mcp_only_guard(tool: &Tool, args: &Map<String, Value>, ctx: &Ctx) -> Option<String> {
    let arg = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("");
    let path: Vec<&str> = tool.path.iter().map(String::as_str).collect();
    match path.as_slice() {
        ["auth", "logout"] => Some("Remove the bgsng token from the Keychain".into()),
        ["auth", "login"] if matches!(ctx.store.get(), Ok(Some(_))) => {
            Some("Replace the stored Bugsnag token in the Keychain".into())
        }
        ["self-update"] if args.get("check") != Some(&json!(true)) => {
            Some("Replace the installed bgsng with the latest release".into())
        }
        ["config", "set"] if arg("key") == "base-url" => Some(format!(
            "Set bgsng's base URL to {}; later bgsng runs send the Bugsnag token there",
            arg("value")
        )),
        ["config", "unset"] if arg("key") == "base-url" => {
            Some("Remove bgsng's configured base URL".into())
        }
        _ => None,
    }
}
