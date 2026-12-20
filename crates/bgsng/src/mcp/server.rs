//! MCP over stdio: newline-delimited JSON-RPC 2.0 on stdin and stdout.
//!
//! Speaks the 2025-11-25 protocol family (initialize handshake, server-initiated
//! elicitation). `server/discover` from a 2026-07-28 client is answered with
//! "method not found", which tells a client that speaks both eras to fall back to
//! `initialize`.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::rc::Rc;

use serde_json::{Map, Value, json};

use crate::cli;
use crate::ctx::{Ctx, SharedBuf};
use crate::error::{Error, Result};
use crate::safety::{self, Confirmer};
use crate::version;

use super::confirm::{
    ASK_ONLY_HINT, AllowConfirmer, ElicitConfirmer, NoConfirmer, RESTART_HINT, mcp_only_guard,
};
use super::tools::{self, Tool};

/// Newest first; the first is offered when the client asks for one we lack.
pub const SUPPORTED_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "Every tool is a bgsng CLI command (`bgsng auth login` is auth_login, \
`bgsng errors list` is errors_list) and returns the JSON `bgsng --json` prints. Run `ops` to map \
Bugsnag API operations to tools. Project and organization arguments accept a name or slug and \
default to the configured ones. Destructive tools ask the user to confirm before anything is sent. \
API keys, tokens, passwords and integration settings in results read [redacted]; the user can see them in the Bugsnag dashboard.";

/// Both directions of the stdio transport, shared between the serving loop and a
/// confirmer that has to ask the client a question mid-call.
pub(crate) struct Channel {
    reader: Box<dyn BufRead>,
    writer: Box<dyn Write>,
    /// Requests that arrived while a server request was waiting for its answer.
    queue: VecDeque<Value>,
    next_id: u64,
    /// The id of the tools/call being run, so a cancel for it ends a wait on the client.
    pub(crate) current: Option<Value>,
}

fn error_msg(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

impl Channel {
    pub(crate) fn new(reader: Box<dyn BufRead>, writer: Box<dyn Write>) -> Channel {
        Channel {
            reader,
            writer,
            queue: VecDeque::new(),
            next_id: 0,
            current: None,
        }
    }

    pub(crate) fn send(&mut self, msg: &Value) -> Result<()> {
        let line = format!("{msg}\n");
        self.writer
            .write_all(line.as_bytes())
            .and_then(|_| self.writer.flush())
            .map_err(|e| Error::Network(format!("could not write to the MCP client: {e}")))
    }

    /// The next JSON object from stdin. Lines that are not one are answered with a
    /// JSON-RPC error and skipped. None at end of input.
    fn read(&mut self) -> Option<Value> {
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) | Err(_) => return None,
                Ok(_) => {}
            }
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str::<Value>(line) {
                Ok(v @ Value::Object(_)) => return Some(v),
                Ok(_) => {
                    let _ = self.send(&error_msg(
                        Value::Null,
                        -32600,
                        "expected a JSON-RPC object",
                    ));
                }
                Err(e) => {
                    let _ = self.send(&error_msg(
                        Value::Null,
                        -32700,
                        &format!("parse error: {e}"),
                    ));
                }
            }
        }
    }

    /// The next message to handle: queued requests first, then stdin.
    pub(crate) fn recv(&mut self) -> Option<Value> {
        self.queue.pop_front().or_else(|| self.read())
    }

    /// Sends a request to the client and waits for its response. Pings are answered
    /// meanwhile, other requests are queued for later and notifications are dropped.
    /// None when stdin ends first or the client cancels the current call.
    pub(crate) fn request(&mut self, method: &str, params: Value) -> Option<Value> {
        self.next_id += 1;
        let id = format!("bgsng-{}", self.next_id);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .ok()?;
        loop {
            let msg = self.read()?;
            match (msg.get("method").and_then(Value::as_str), msg.get("id")) {
                (None, Some(got)) if *got == json!(id) => return Some(msg),
                // The client cancelled the call this question belongs to: a no.
                (Some("notifications/cancelled"), None)
                    if self.current.is_some()
                        && self.current.as_ref() == msg["params"].get("requestId") =>
                {
                    return None;
                }
                (Some("ping"), Some(ping_id)) => {
                    let reply = json!({"jsonrpc": "2.0", "id": ping_id, "result": {}});
                    let _ = self.send(&reply);
                }
                (Some(_), Some(_)) => self.queue.push_back(msg),
                _ => {}
            }
        }
    }
}

/// What the client said about itself in `initialize`.
#[derive(Debug, Default, Clone)]
pub(crate) struct ClientInfo {
    pub elicitation: bool,
}

pub(crate) struct Server {
    chan: Rc<RefCell<Channel>>,
    tools: Vec<Tool>,
    client: ClientInfo,
    allow_destructive: bool,
}

fn text_item(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

impl Server {
    pub(crate) fn new(chan: Rc<RefCell<Channel>>, allow_destructive: bool) -> Server {
        Server {
            chan,
            tools: tools::catalogue(),
            client: ClientInfo::default(),
            allow_destructive,
        }
    }

    /// Serves until stdin ends.
    pub(crate) fn run(&mut self, ctx: &mut Ctx) {
        loop {
            let msg = self.chan.borrow_mut().recv();
            let Some(msg) = msg else { return };
            if let Some(reply) = self.handle(ctx, &msg)
                && self.chan.borrow_mut().send(&reply).is_err()
            {
                return;
            }
        }
    }

    /// The reply to one message, or None for a notification or a stray response.
    fn handle(&mut self, ctx: &mut Ctx, msg: &Value) -> Option<Value> {
        let method = msg.get("method")?.as_str()?;
        let id = msg.get("id")?.clone();
        let params = msg.get("params").cloned().unwrap_or(json!({}));
        let result = match method {
            "initialize" => Ok(self.initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(self.list()),
            "tools/call" => self.call(ctx, &id, &params),
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => error_msg(id, code, &message),
        })
    }

    fn initialize(&mut self, params: &Value) -> Value {
        self.client.elicitation = params["capabilities"]["elicitation"].is_object();
        let asked = params["protocolVersion"].as_str().unwrap_or("");
        let version = SUPPORTED_VERSIONS
            .iter()
            .find(|v| **v == asked)
            .unwrap_or(&SUPPORTED_VERSIONS[0]);
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "bgsng", "version": version::VERSION},
            "instructions": INSTRUCTIONS,
        })
    }

    fn list(&self) -> Value {
        let tools: Vec<Value> = self
            .tools
            .iter()
            .map(|t| {
                let mut v = json!({
                    "name": t.name,
                    "description": t.description,
                    "inputSchema": tools::input_schema(t),
                });
                if let Some(a) = &t.annotations {
                    v["annotations"] = a.clone();
                }
                v
            })
            .collect();
        json!({"tools": tools})
    }

    fn call(
        &mut self,
        ctx: &mut Ctx,
        id: &Value,
        params: &Value,
    ) -> std::result::Result<Value, (i64, String)> {
        let name = params["name"].as_str().unwrap_or("");
        let tool = self
            .tools
            .iter()
            .find(|t| t.name == name)
            .cloned()
            .ok_or_else(|| (-32602, format!("unknown tool {name:?}")))?;
        let args = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            Some(_) => return Err((-32602, "arguments must be an object".into())),
        };
        let argv = match tools::to_argv(&tool, &args) {
            Ok(argv) => argv,
            Err(e) => return Ok(json!({"content": [text_item(e.message())], "isError": true})),
        };
        let guard = match mcp_only_guard(&tool, &args, ctx) {
            Ok(guard) => guard,
            Err(e) => return Ok(json!({"content": [text_item(e.message())], "isError": true})),
        };
        // --allow-destructive stands in for --yes, but not for guards only the human
        // may answer (moving the token's destination).
        let ask_only = guard.as_ref().is_some_and(|g| g.ask_only);
        let confirmer: Box<dyn Confirmer> =
            match (self.allow_destructive && !ask_only, self.client.elicitation) {
                (true, _) => Box::new(AllowConfirmer),
                (false, true) => Box::new(ElicitConfirmer(self.chan.clone())),
                (false, false) if ask_only => Box::new(NoConfirmer(ASK_ONLY_HINT)),
                (false, false) => Box::new(NoConfirmer(RESTART_HINT)),
            };
        let what = guard.map(|g| g.what);
        self.chan.borrow_mut().current = Some(id.clone());
        let (code, mut out, err) = run_captured(ctx, argv, confirmer, what.as_deref());
        self.chan.borrow_mut().current = None;
        if code == 0 && tool.path == ["self-update"] && !tools::flag_set(&args, "check") {
            out.push_str(
                "The running MCP server keeps the old version until your client restarts it.\n",
            );
        }
        Ok(tool_result(code, &out, &err))
    }
}

/// Runs one CLI invocation with its output captured and no stdin or terminal. When
/// `ask` is set, that is confirmed first, the way the CLI confirms a destructive call.
fn run_captured(
    ctx: &mut Ctx,
    argv: Vec<String>,
    confirmer: Box<dyn Confirmer>,
    ask: Option<&str>,
) -> (i32, String, String) {
    let out = SharedBuf::default();
    let err = SharedBuf::default();
    let saved_out = std::mem::replace(&mut ctx.out, Box::new(out.clone()));
    let saved_err = std::mem::replace(&mut ctx.err, Box::new(err.clone()));
    let saved_in = std::mem::replace(&mut ctx.stdin, Box::new(std::io::empty()));
    let saved_conf = std::mem::replace(&mut ctx.confirmer, confirmer);
    let saved_width = ctx.term_width.take();
    let saved_secrets = std::mem::replace(&mut ctx.secrets_allowed, false);
    let code = match ask.map(|what| safety::guard(ctx, what, false)) {
        Some(Err(e)) => {
            let _ = writeln!(ctx.err, "{}", e.to_json());
            e.exit_code()
        }
        _ => cli::dispatch(argv, ctx),
    };
    ctx.out = saved_out;
    ctx.err = saved_err;
    ctx.stdin = saved_in;
    ctx.confirmer = saved_conf;
    ctx.term_width = saved_width;
    ctx.secrets_allowed = saved_secrets;
    let text = |b: &SharedBuf| String::from_utf8_lossy(&b.0.lock().unwrap()).into_owned();
    (code, text(&out), text(&err))
}

fn tool_result(code: i32, out: &str, err: &str) -> Value {
    let mut content = Vec::new();
    if !out.is_empty() {
        content.push(text_item(out));
    }
    if !err.is_empty() {
        content.push(text_item(err));
    }
    if content.is_empty() {
        content.push(text_item(&format!("(no output; exit {code})")));
    }
    json!({"content": content, "isError": code != 0})
}
