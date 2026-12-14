//! Which token a request uses, and storing one in the encrypted credentials file.

use crate::client::{Client, PageOpts};
use crate::ctx::Ctx;
use crate::error::{Error, Result};
use crate::request::Prepared;
use crate::secret::Secret;
use crate::spec::Method;

pub const TOKEN_ENV: &str = "BGSNG_TOKEN";
pub const IMPORT_ENV: &str = "BUGSNAG_AUTH_TOKEN";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    Env,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// `valid` is Some(true) when Bugsnag accepts the token, Some(false) when it rejects
/// it, and None when there is no token or Bugsnag could not be reached (a token
/// with `valid: None` means unreachable).
pub struct StatusReport {
    pub source: Option<TokenSource>,
    pub valid: Option<bool>,
    pub env_override: bool,
}

/// BGSNG_TOKEN, then the credentials file. BUGSNAG_AUTH_TOKEN is never read here.
pub fn resolve_token(ctx: &Ctx) -> Result<(Secret, TokenSource)> {
    if let Some(t) = ctx.env(TOKEN_ENV) {
        return Ok((Secret::new(t), TokenSource::Env));
    }
    match ctx.store.get()? {
        Some(t) if !t.expose().is_empty() => Ok((t, TokenSource::File)),
        _ => Err(Error::Auth(
            "no Bugsnag token: run `bgsng auth login` (or `bgsng auth login --from-env` to import BUGSNAG_AUTH_TOKEN)".into(),
        )),
    }
}

/// Checks the token against GET /user/organizations.
pub fn validate(base_url: &str, token: &Secret) -> Result<()> {
    let req = Prepared {
        method: Method::Get,
        url: format!("{}/user/organizations", base_url.trim_end_matches('/')),
        body: None,
    };
    Client::new(token.clone())
        .send(
            &req,
            &PageOpts {
                per_page: Some(1),
                ..Default::default()
            },
            Some("listUserOrganizations"),
        )
        .map(|_| ())
}

/// Stores a validated token in the credentials file. With `from_env` the value comes from
/// BUGSNAG_AUTH_TOKEN in bgsng's own environment; otherwise from `prompt`.
pub fn login(
    ctx: &mut Ctx,
    base_url: &str,
    from_env: bool,
    prompt: &dyn Fn() -> Result<Secret>,
) -> Result<()> {
    let token = if from_env {
        Secret::new(ctx.env(IMPORT_ENV).ok_or_else(|| {
            Error::Usage(format!(
                "{IMPORT_ENV} is not set in this shell; export it first or run `bgsng auth login` to paste the token"
            ))
        })?)
    } else {
        prompt()?
    };
    if token.expose().trim().is_empty() {
        return Err(Error::Usage(
            "the token is empty; nothing was stored".into(),
        ));
    }
    let token = Secret::new(token.expose().trim());
    validate(base_url, &token)?;
    ctx.store.set(&token)
}

pub fn logout(ctx: &mut Ctx) -> Result<()> {
    ctx.store.delete()
}

/// Never fails: a missing token is reported as no source, a rejected one as not
/// valid, and an unreachable Bugsnag as `valid: None` with a source.
pub fn status(ctx: &Ctx, base_url: &str) -> StatusReport {
    match resolve_token(ctx) {
        Ok((token, source)) => StatusReport {
            source: Some(source),
            valid: match validate(base_url, &token) {
                Ok(()) => Some(true),
                Err(Error::Network(_)) => None,
                Err(_) => Some(false),
            },
            env_override: source == TokenSource::Env,
        },
        Err(_) => StatusReport {
            source: None,
            valid: None,
            env_override: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::Method::GET;
    use httpmock::MockServer;
    use serde_json::json;

    fn never_prompt() -> Result<Secret> {
        panic!("prompt must not be called")
    }

    fn orgs_ok<'a>(server: &'a MockServer, token: &str) -> httpmock::Mock<'a> {
        let token = format!("token {token}");
        server.mock(|when, then| {
            when.method(GET)
                .path("/user/organizations")
                .header("Authorization", token);
            then.status(200).json_body(json!([]));
        })
    }

    #[test]
    fn env_beats_the_stored_token() {
        let (mut ctx, _) = Ctx::for_test();
        ctx.store.set(&Secret::new("from-file")).unwrap();
        assert_eq!(resolve_token(&ctx).unwrap().1, TokenSource::File);
        ctx.env.insert(TOKEN_ENV.into(), "from-env".into());
        let (t, src) = resolve_token(&ctx).unwrap();
        assert_eq!((t.expose(), src), ("from-env", TokenSource::Env));
    }

    #[test]
    fn import_variable_is_not_read_at_request_time() {
        let (mut ctx, _) = Ctx::for_test();
        ctx.env.insert(IMPORT_ENV.into(), "legacy".into());
        let err = resolve_token(&ctx).unwrap_err();
        assert_eq!(err.exit_code(), 3);
        assert!(err.message().contains("bgsng auth login"));
    }

    #[test]
    fn login_from_env_validates_then_stores() {
        let server = MockServer::start();
        let m = orgs_ok(&server, "legacy-t0k");
        let (mut ctx, cap) = Ctx::for_test();
        ctx.env.insert(IMPORT_ENV.into(), "legacy-t0k".into());
        login(&mut ctx, &server.base_url(), true, &never_prompt).unwrap();
        m.assert_calls(1);
        assert_eq!(ctx.store.get().unwrap().unwrap().expose(), "legacy-t0k");
        assert!(!cap.stdout().contains("legacy-t0k") && !cap.stderr().contains("legacy-t0k"));
    }

    #[test]
    fn login_from_env_without_the_variable_is_usage() {
        let (mut ctx, _) = Ctx::for_test();
        let err = login(&mut ctx, "http://127.0.0.1:1", true, &never_prompt).unwrap_err();
        assert_eq!(err.exit_code(), 2);
        assert!(err.message().contains(IMPORT_ENV));
    }

    #[test]
    fn login_with_rejected_token_stores_nothing() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path("/user/organizations");
            then.status(401)
                .json_body(json!({"errors": ["Unauthorized"]}));
        });
        let (mut ctx, _) = Ctx::for_test();
        let err = login(&mut ctx, &server.base_url(), false, &|| {
            Ok(Secret::new("bad"))
        })
        .unwrap_err();
        assert_eq!(err.exit_code(), 3);
        assert!(ctx.store.get().unwrap().is_none());
    }

    #[test]
    fn status_reports_source_not_value() {
        let server = MockServer::start();
        orgs_ok(&server, "k1");
        let (mut ctx, _) = Ctx::for_test();
        assert_eq!(
            status(&ctx, &server.base_url()),
            StatusReport {
                source: None,
                valid: None,
                env_override: false
            }
        );
        ctx.store.set(&Secret::new("k1")).unwrap();
        assert_eq!(
            status(&ctx, &server.base_url()),
            StatusReport {
                source: Some(TokenSource::File),
                valid: Some(true),
                env_override: false
            }
        );
        ctx.env.insert(TOKEN_ENV.into(), "other".into());
        let r = status(&ctx, &server.base_url());
        assert_eq!(
            (r.source, r.valid, r.env_override),
            (Some(TokenSource::Env), Some(false), true)
        );
    }

    #[test]
    fn logout_removes_the_item() {
        let (mut ctx, _) = Ctx::for_test();
        ctx.store.set(&Secret::new("x")).unwrap();
        logout(&mut ctx).unwrap();
        assert!(ctx.store.get().unwrap().is_none());
    }
}
