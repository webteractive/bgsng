//! Which calls cannot be undone, and the confirmation they need.

use std::io::{BufRead, Write};

use serde_json::Value;

use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::spec::{Method, Operation, ParamIn, Registry};

/// Destructive operations whose method is not DELETE or PUT, or that the design
/// names explicitly. A test checks each id still exists in the spec.
pub const DESTRUCTIVE_IDS: &[&str] = &[
    "revokeOrganizationApiKey",
    "revokeOrganizationAuthToken",
    "regenerateProjectApiKey",
    "regenerateProjectUploadApiKey",
    "organizationEventDataDeletions",
    "organizationEventDataDeletionsConfirm",
    "createProjectEventDataDeletion",
    "confirmProjectEventDataDeletion",
    "deleteAllErrorsInProject",
    // SCIM patches whose operations can remove users and group members.
    "patchScimCollaborator",
    "updateScimGroup",
];

/// Error updates whose `operation` makes them destructive.
const ERROR_UPDATE_IDS: &[&str] = &["updateErrorOnProject", "bulkUpdateErrors"];
const DESTRUCTIVE_ERROR_OPS: &[&str] = &["delete", "discard"];

/// Whether a body asks an error update to delete or discard.
pub fn body_destroys(body: Option<&Value>) -> bool {
    body.and_then(|b| b.get("operation"))
        .and_then(Value::as_str)
        .is_some_and(|o| DESTRUCTIVE_ERROR_OPS.contains(&o))
}

/// True when the URL's query asks for a destructive error operation. Bugsnag may read
/// `operation` from the query as well as the body, so a delete must not hide there.
pub fn query_destroys(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.query_pairs().any(|(k, v)| {
            k.trim_end_matches("[]") == "operation" && DESTRUCTIVE_ERROR_OPS.contains(&v.as_ref())
        })
    })
}

/// True when a write carries a query parameter the spec does not list for it. Servers
/// read odd spellings (`[operation]`, `a=1;operation=delete`) as `operation`, so rather
/// than chase each one, anything unlisted asks first.
pub fn unlisted_query(op: &Operation, url: &str) -> bool {
    if op.method == Method::Get {
        return false;
    }
    let Some((_, query)) = url.split_once('?') else {
        return false;
    };
    query
        .split(['&', ';'])
        .filter(|p| !p.is_empty())
        .any(|pair| {
            let key = percent_decoded(pair.split('=').next().unwrap_or(""));
            let name = key.split('[').next().unwrap_or("");
            !op.params
                .iter()
                .any(|p| p.location == ParamIn::Query && p.name == name)
        })
}

/// `%XX` escapes decoded, for checking what a segment means to the server.
fn percent_decoded(seg: &str) -> String {
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (
            bytes[i],
            bytes.get(i + 1).copied().and_then(hex),
            bytes.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (b, _, _) => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A raw `bgsng api` path with empty segments dropped, or an error when what would be
/// sent could differ from what is matched against the spec: dot segments (`..`, or
/// `%2e%2e`, which the URL parser resolves), encoded slashes or backslashes, and
/// whitespace or control characters (which the parser drops), and `#` (which starts a
/// fragment the parser cuts off).
pub fn normalise_raw_path(raw: &str) -> Result<String> {
    let refuse = |why: &str| {
        Err(Error::Usage(format!(
            "{:?}: {why}",
            crate::render::sanitize(raw)
        )))
    };
    if raw
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return refuse("paths may not contain spaces, control characters or backslashes");
    }
    // The URL parser cuts everything from '#' off, so the path sent would be shorter
    // than the one matched against the spec.
    if raw.contains('#') {
        return refuse("paths may not contain '#'");
    }
    let (path, query) = match raw.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (raw, None),
    };
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for seg in &segments {
        let decoded = percent_decoded(seg);
        if decoded == "." || decoded == ".." {
            return refuse("paths may not contain . or .. segments, encoded or not");
        }
        if decoded.contains('/') || decoded.contains('\\') {
            return refuse("paths may not contain encoded slashes or backslashes");
        }
    }
    let mut out = format!("/{}", segments.join("/"));
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    Ok(out)
}

/// DELETE removes and PUT replaces the whole resource (assignment rules, grouping
/// rulesets, SCIM users), so both always ask first.
pub fn method_destroys(method: Method) -> bool {
    matches!(method, Method::Delete | Method::Put)
}

pub fn is_destructive(op: &Operation, body: Option<&Value>) -> bool {
    if method_destroys(op.method) || DESTRUCTIVE_IDS.contains(&op.id.as_str()) {
        return true;
    }
    ERROR_UPDATE_IDS.contains(&op.id.as_str()) && body_destroys(body)
}

/// The spec operation a raw `bgsng api` request addresses, if any.
/// Placeholders match any segment; when several templates match, the one with the
/// most literal segments wins (bulk_invite over {id}).
pub fn match_raw<'a>(reg: &'a Registry, method: Method, path: &str) -> Option<&'a Operation> {
    let path = path.split('?').next().unwrap_or("");
    let segs: Vec<&str> = path.trim_matches('/').split('/').collect();
    reg.ops
        .iter()
        .filter(|op| op.method == method)
        .filter_map(|op| {
            let tpl: Vec<&str> = op.path.trim_matches('/').split('/').collect();
            if tpl.len() != segs.len() {
                return None;
            }
            let mut literal = 0;
            for (t, s) in tpl.iter().zip(&segs) {
                if t.starts_with('{') && t.ends_with('}') {
                    if s.is_empty() {
                        return None;
                    }
                } else if t == s {
                    literal += 1;
                } else {
                    return None;
                }
            }
            Some((literal, op))
        })
        .max_by_key(|(literal, _)| *literal)
        .map(|(_, op)| op)
}

/// Ok when `yes`, or when a person at a terminal agrees. Otherwise NotConfirmed (exit 5).
pub fn guard(ctx: &Ctx, what: &str, yes: bool) -> Result<()> {
    if yes {
        return Ok(());
    }
    if !ctx.confirmer.available() {
        return Err(Error::NotConfirmed(format!(
            "{what} cannot be undone; {}",
            ctx.confirmer.unavailable_hint()
        )));
    }
    if ctx
        .confirmer
        .confirm(&format!("{what}. This cannot be undone. Continue?"))?
    {
        Ok(())
    } else {
        Err(Error::NotConfirmed(format!(
            "{what}: not confirmed, nothing was sent"
        )))
    }
}

pub trait Confirmer {
    fn available(&self) -> bool;
    fn confirm(&self, question: &str) -> Result<bool>;
    /// What to do instead, said when `available` is false.
    fn unavailable_hint(&self) -> String {
        "there is no terminal to confirm on, so pass --yes to go ahead".into()
    }
}

/// Asks on the controlling terminal. Unavailable when there is no /dev/tty.
pub struct TerminalConfirmer;

fn tty() -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .ok()
}

impl Confirmer for TerminalConfirmer {
    fn available(&self) -> bool {
        tty().is_some()
    }

    fn confirm(&self, question: &str) -> Result<bool> {
        let Some(tty) = tty() else { return Ok(false) };
        let mut writer = tty.try_clone().map_err(|e| Error::Network(e.to_string()))?;
        let _ = write!(writer, "{question} [y/N] ");
        let _ = writer.flush();
        let mut line = String::new();
        std::io::BufReader::new(tty)
            .read_line(&mut line)
            .map_err(|e| Error::Network(e.to_string()))?;
        Ok(matches!(line.trim(), "y" | "Y" | "yes"))
    }
}

/// `answer: None` means there is no terminal. Questions asked are recorded.
pub struct FakeConfirmer {
    pub answer: Option<bool>,
    pub asked: std::sync::Mutex<Vec<String>>,
}

impl FakeConfirmer {
    pub fn new(answer: Option<bool>) -> FakeConfirmer {
        FakeConfirmer {
            answer,
            asked: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl Confirmer for FakeConfirmer {
    fn available(&self) -> bool {
        self.answer.is_some()
    }
    fn confirm(&self, question: &str) -> Result<bool> {
        self.asked.lock().unwrap().push(question.to_string());
        Ok(self.answer.unwrap_or(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reg() -> &'static Registry {
        Registry::load()
    }

    struct Hinted;
    impl Confirmer for Hinted {
        fn available(&self) -> bool {
            false
        }
        fn confirm(&self, _: &str) -> Result<bool> {
            Ok(false)
        }
        fn unavailable_hint(&self) -> String {
            "ask elsewhere".into()
        }
    }

    #[test]
    fn raw_paths_are_normalised_or_refused() {
        assert_eq!(
            normalise_raw_path("//projects/p//errors/").unwrap(),
            "/projects/p/errors"
        );
        assert_eq!(
            normalise_raw_path("/user/organizations?x=1").unwrap(),
            "/user/organizations?x=1"
        );
        for bad in [
            "/projects/p/x/../events",
            "/projects/p/./events",
            "/projects/p/x/%2e%2e/event_data_deletions",
            "/projects/p/x/%2E%2e/y",
            "/projects/p/%2e/y",
            "/projects/p%2fevents",
            "/projects/p%5Cevents",
            "/projects\\p",
            "/projects/p/eve\nnts",
            "/projects/p/eve nts",
            "/projects/p/event_data_deletions#/x",
            "/projects/p/errors#",
        ] {
            assert!(normalise_raw_path(bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn query_destroys_reads_operation_from_the_url() {
        for url in [
            "https://x/projects/p/errors/e?operation=delete",
            "https://x/projects/p/errors?a=1&operation=discard",
            "https://x/e?operation%5B%5D=delete",
        ] {
            assert!(query_destroys(url), "{url}");
        }
        for url in [
            "https://x/e?operation=fix",
            "https://x/e",
            "https://x/e?op=delete",
        ] {
            assert!(!query_destroys(url), "{url}");
        }
    }

    #[test]
    fn guard_uses_confirmers_hint() {
        let (mut ctx, _) = crate::ctx::Ctx::for_test();
        let err = guard(&ctx, "DELETE /x", false).unwrap_err();
        assert!(err.message().contains("--yes"), "{}", err.message());
        ctx.confirmer = Box::new(Hinted);
        let err = guard(&ctx, "DELETE /x", false).unwrap_err();
        assert!(err.message().contains("ask elsewhere"), "{}", err.message());
        assert!(!err.message().contains("--yes"), "{}", err.message());
    }

    fn op(id: &str) -> &'static Operation {
        reg().get(id).unwrap()
    }

    #[test]
    fn destructive_ids_exist_in_spec() {
        for id in DESTRUCTIVE_IDS.iter().chain(ERROR_UPDATE_IDS) {
            assert!(reg().get(id).is_some(), "{id}");
        }
    }

    #[test]
    fn delete_methods_and_listed_ids_are_destructive() {
        assert!(is_destructive(op("deleteProject"), None));
        assert!(is_destructive(op("deleteComment"), None));
        assert!(is_destructive(op("revokeOrganizationApiKey"), None));
        assert!(is_destructive(op("confirmProjectEventDataDeletion"), None));
        assert!(!is_destructive(op("listProjectErrors"), None));
        assert!(!is_destructive(op("createCommentOnError"), None));
    }

    #[test]
    fn error_update_delete_is_destructive_fix_is_not() {
        let upd = op("updateErrorOnProject");
        assert!(is_destructive(upd, Some(&json!({"operation": "delete"}))));
        assert!(is_destructive(upd, Some(&json!({"operation": "discard"}))));
        assert!(!is_destructive(upd, Some(&json!({"operation": "fix"}))));
        assert!(is_destructive(
            op("bulkUpdateErrors"),
            Some(&json!({"operation": "delete"}))
        ));
    }

    #[test]
    fn raw_paths_match_spec_templates() {
        let m = match_raw(reg(), Method::Patch, "/projects/p1/errors/e1?x=1").unwrap();
        assert_eq!(m.id, "updateErrorOnProject");
        assert!(is_destructive(m, Some(&json!({"operation": "delete"}))));
        let bulk = match_raw(
            reg(),
            Method::Post,
            "/organizations/o1/collaborators/bulk_invite",
        )
        .unwrap();
        assert_eq!(bulk.id, "bulkInviteOrganizationCollaborators");
        assert!(match_raw(reg(), Method::Get, "/nope/1").is_none());
    }

    #[test]
    fn no_tty_no_yes_refuses_with_5() {
        let (ctx, _) = Ctx::for_test();
        let err = guard(&ctx, "Delete error e1", false).unwrap_err();
        assert_eq!(err.exit_code(), 5);
        assert!(err.message().contains("--yes"), "{err:?}");
    }

    #[test]
    fn yes_skips_prompt_and_terminal_is_asked() {
        let (mut ctx, _) = Ctx::for_test();
        guard(&ctx, "Delete error e1", true).unwrap();
        ctx.confirmer = Box::new(FakeConfirmer::new(Some(true)));
        guard(&ctx, "Delete error e1", false).unwrap();
        ctx.confirmer = Box::new(FakeConfirmer::new(Some(false)));
        assert_eq!(
            guard(&ctx, "Delete error e1", false)
                .unwrap_err()
                .exit_code(),
            5
        );
    }

    #[test]
    fn put_replacements_and_scim_removals_are_destructive() {
        for id in [
            "replaceProjectErrorAssignmentRules",
            "updateProjectNetworkGroupingRuleset",
            "updateScimCollaborator",
            "patchScimCollaborator",
            "updateScimGroup",
        ] {
            assert!(is_destructive(op(id), None), "{id}");
        }
        assert!(!is_destructive(op("updateProject"), None));
    }
}
