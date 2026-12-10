//! The HTTP side: auth and version headers, Link pagination, 429 retry, and turning
//! Bugsnag's error responses into `Error`s that never carry the token.

use std::io::Read;
use std::time::Duration;

use serde_json::Value;

use crate::error::{Error, Result};
use crate::request::Prepared;
use crate::secret::Secret;
use crate::spec::Method;

pub const MAX_RETRIES: u32 = 3;
pub const RETRY_CAP: Duration = Duration::from_secs(60);
const DEFAULT_RETRY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Default)]
pub struct PageOpts {
    pub all: bool,
    pub limit: Option<usize>,
    pub per_page: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: Option<Value>,
    pub total_count: Option<u64>,
    pub next_url: Option<String>,
}

/// The largest response body bgsng reads; Bugsnag's pages are far smaller.
pub const MAX_RESPONSE: u64 = 64 * 1024 * 1024;

pub struct Client {
    http: reqwest::blocking::Client,
    token: Secret,
    sleeper: Box<dyn Fn(Duration)>,
    max_body: u64,
}

impl Client {
    pub fn new(token: Secret) -> Client {
        let http = reqwest::blocking::Client::builder()
            .user_agent(format!("bgsng/{}", crate::version::VERSION))
            .timeout(Duration::from_secs(60))
            // A redirect would replay a DELETE or PATCH, with the token, at a path
            // nobody asked for; a 3xx is reported instead.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("the HTTP client builds with static settings");
        Client {
            http,
            token,
            sleeper: Box::new(std::thread::sleep),
            max_body: MAX_RESPONSE,
        }
    }

    pub fn with_max_body(mut self, bytes: u64) -> Client {
        self.max_body = bytes;
        self
    }

    pub fn with_sleeper(mut self, f: impl Fn(Duration) + 'static) -> Client {
        self.sleeper = Box::new(f);
        self
    }

    /// Sends `req`, then follows `Link: rel="next"` while --all is set or --limit is
    /// not yet met, concatenating top-level arrays.
    pub fn send(
        &self,
        req: &Prepared,
        page: &PageOpts,
        operation: Option<&str>,
    ) -> Result<Response> {
        let url = page_url(&req.url, page.per_page);
        let mut visited = std::collections::HashSet::from([url.clone()]);
        let first = self.send_one(req.method, &url, req.body.as_ref(), operation)?;
        let mut resp = Response {
            status: first.status,
            body: first.body,
            total_count: first.total_count,
            next_url: first.next_url,
        };
        let mut items = match resp.body.take() {
            Some(Value::Array(items)) => items,
            other => {
                resp.body = other;
                return Ok(resp);
            }
        };
        let wants_more = |items: &Vec<Value>| match page.limit {
            Some(limit) => items.len() < limit,
            None => page.all,
        };
        while wants_more(&items) {
            let Some(next) = resp.next_url.take() else {
                break;
            };
            // A link back to a page already fetched would loop forever.
            if !visited.insert(next.clone()) {
                break;
            }
            if !same_origin(&url, &next) {
                return Err(Error::Api {
                    status: resp.status,
                    message: format!(
                        "Bugsnag's next-page link points at another host ({}); not sending the token there",
                        self.scrub(&next)
                    ),
                    operation: operation.map(String::from),
                });
            }
            let more = self.send_one(Method::Get, &next, None, operation)?;
            resp.next_url = more.next_url;
            match more.body {
                Some(Value::Array(more_items)) => items.extend(more_items),
                _ => break,
            }
        }
        if let Some(limit) = page.limit {
            items.truncate(limit);
        }
        resp.body = Some(Value::Array(items));
        Ok(resp)
    }

    fn send_one(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
        operation: Option<&str>,
    ) -> Result<Response> {
        let mut attempt = 0;
        loop {
            let mut auth = reqwest::header::HeaderValue::from_str(&format!("token {}", self.token.expose()))
                .map_err(|_| Error::Auth("the stored token contains characters a header cannot carry; run `bgsng auth login`".into()))?;
            auth.set_sensitive(true);
            let mut rb = self
                .http
                .request(reqwest_method(method), url)
                .header(reqwest::header::AUTHORIZATION, auth)
                .header("X-Version", "2")
                .header(reqwest::header::ACCEPT, "application/json");
            if let Some(b) = body {
                rb = rb.json(b);
            }
            let mut res = rb
                .send()
                .map_err(|e| Error::Network(self.scrub(&e.to_string())))?;
            let status = res.status().as_u16();
            let header = |name: &str| {
                res.headers()
                    .get(name)
                    .and_then(|v| v.to_str().ok())
                    .map(String::from)
            };
            let retry_after = header("Retry-After");
            let link = header("Link");
            let total = header("X-Total-Count").and_then(|v| v.trim().parse().ok());
            let location = header("Location");
            let mut raw = Vec::new();
            (&mut res)
                .take(self.max_body + 1)
                .read_to_end(&mut raw)
                .map_err(|e| Error::Network(self.scrub(&e.to_string())))?;
            if raw.len() as u64 > self.max_body {
                return Err(Error::Api {
                    status,
                    message: format!(
                        "the response is larger than {} bytes; bgsng stopped reading it",
                        self.max_body
                    ),
                    operation: operation.map(String::from),
                });
            }
            if (300..400).contains(&status) {
                return Err(Error::Api {
                    status,
                    message: format!(
                        "Bugsnag answered with a redirect (HTTP {status}) to {}; bgsng does not follow redirects, so nothing was sent there",
                        self.scrub(&truncate(
                            location.as_deref().unwrap_or("nowhere").trim(),
                            200
                        ))
                    ),
                    operation: operation.map(String::from),
                });
            }
            let text = String::from_utf8_lossy(&raw).into_owned();
            if status == 429 {
                if attempt >= MAX_RETRIES {
                    return Err(Error::RateLimited(format!(
                        "Bugsnag is rate-limiting this token and still was after {MAX_RETRIES} retries; try again in a minute"
                    )));
                }
                attempt += 1;
                let wait = retry_after
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .map(Duration::from_secs)
                    .unwrap_or(DEFAULT_RETRY)
                    .min(RETRY_CAP);
                (self.sleeper)(wait);
                continue;
            }
            if status >= 400 {
                return Err(self.api_error(status, &text, operation));
            }
            let body = if text.trim().is_empty() {
                None
            } else {
                Some(serde_json::from_str(&text).unwrap_or(Value::String(text)))
            };
            return Ok(Response {
                status,
                body,
                total_count: total,
                next_url: link.as_deref().and_then(next_link),
            });
        }
    }

    fn api_error(&self, status: u16, text: &str, operation: Option<&str>) -> Error {
        let parsed: Option<Value> = serde_json::from_str(text).ok();
        let from_json = parsed.as_ref().and_then(|v| {
            if let Some(errs) = v.get("errors").and_then(Value::as_array) {
                let msgs: Vec<String> = errs
                    .iter()
                    .map(|e| {
                        e.as_str()
                            .map(String::from)
                            .unwrap_or_else(|| e.to_string())
                    })
                    .collect();
                return Some(msgs.join("; "));
            }
            v.get("error").and_then(Value::as_str).map(String::from)
        });
        let message = match from_json {
            Some(m) => self.scrub(&m),
            None => {
                let body = self.scrub(&truncate(text.trim(), 200));
                if body.is_empty() {
                    format!("HTTP {status}")
                } else {
                    format!("HTTP {status}: {body}")
                }
            }
        };
        match status {
            401 => Error::Auth(format!(
                "Bugsnag rejected the token ({message}); run `bgsng auth login`"
            )),
            403 => Error::Api {
                status,
                message: format!("the token lacks permission for this operation ({message})"),
                operation: operation.map(String::from),
            },
            _ => Error::Api {
                status,
                message,
                operation: operation.map(String::from),
            },
        }
    }

    fn scrub(&self, text: &str) -> String {
        let token = self.token.expose();
        if token.is_empty() {
            text.to_string()
        } else {
            text.replace(token, "***")
        }
    }
}

fn reqwest_method(m: Method) -> reqwest::Method {
    match m {
        Method::Get => reqwest::Method::GET,
        Method::Post => reqwest::Method::POST,
        Method::Put => reqwest::Method::PUT,
        Method::Patch => reqwest::Method::PATCH,
        Method::Delete => reqwest::Method::DELETE,
    }
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

/// The URL in a `Link` header entry whose rel is "next".
fn next_link(header: &str) -> Option<String> {
    header.split(',').find_map(|part| {
        let (url, params) = part.split_once(';')?;
        params
            .split(';')
            .any(|p| p.trim().replace(' ', "") == "rel=\"next\"")
            .then(|| {
                url.trim()
                    .trim_start_matches('<')
                    .trim_end_matches('>')
                    .to_string()
            })
    })
}

/// What --dry-run prints: the request as it would be sent, token masked.
pub fn describe(req: &Prepared) -> String {
    let mut out = format!(
        "{} {}\nAuthorization: token ***\nX-Version: 2\nAccept: application/json\n",
        req.method.as_str(),
        req.url
    );
    if let Some(b) = &req.body {
        out.push('\n');
        out.push_str(&serde_json::to_string_pretty(b).unwrap_or_default());
        out.push('\n');
    }
    out
}

/// The first page's URL with `per_page` added, as sent and as --dry-run prints it.
pub fn page_url(url: &str, per_page: Option<u32>) -> String {
    match per_page {
        Some(n) => format!(
            "{url}{}per_page={n}",
            if url.contains('?') { '&' } else { '?' }
        ),
        None => url.to_string(),
    }
}

/// Pagination links are followed only to the scheme, host and port of the first
/// request, so a tampered Link header cannot collect the token.
fn same_origin(a: &str, b: &str) -> bool {
    match (reqwest::Url::parse(a), reqwest::Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::Method;
    use httpmock::Method::{DELETE, GET, PATCH};
    use httpmock::MockServer;
    use serde_json::json;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn client() -> Client {
        Client::new(Secret::new("t0k")).with_sleeper(|_| {})
    }

    fn get(url: String) -> Prepared {
        Prepared {
            method: Method::Get,
            url,
            body: None,
        }
    }

    #[test]
    fn sends_auth_and_version_headers() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(GET)
                .path("/user/organizations")
                .header("Authorization", "token t0k")
                .header("X-Version", "2")
                .header("Accept", "application/json");
            then.status(200).json_body(json!([{"id": "o1"}]));
        });
        let r = client()
            .send(
                &get(server.url("/user/organizations")),
                &PageOpts::default(),
                None,
            )
            .unwrap();
        m.assert_calls(1);
        assert_eq!(r.body, Some(json!([{"id": "o1"}])));
    }

    #[test]
    fn json_body_is_sent() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(PATCH)
                .path("/x")
                .json_body(json!({"operation": "fix"}));
            then.status(200).json_body(json!({"id": "e1"}));
        });
        let req = Prepared {
            method: Method::Patch,
            url: server.url("/x"),
            body: Some(json!({"operation": "fix"})),
        };
        client().send(&req, &PageOpts::default(), None).unwrap();
        m.assert_calls(1);
    }

    fn three_pages(server: &MockServer) -> [httpmock::Mock<'_>; 3] {
        let link = |n: u32| {
            format!(
                "<{}>; rel=\"next\"",
                server.url(format!("/items?offset={n}"))
            )
        };
        let p1 = server.mock(|when, then| {
            when.method(GET).path("/items").query_param("per_page", "2");
            then.status(200)
                .header("Link", link(2))
                .header("X-Total-Count", "6")
                .json_body(json!([1, 2]));
        });
        let p2 = server.mock(|when, then| {
            when.method(GET).path("/items").query_param("offset", "2");
            then.status(200)
                .header("Link", link(4))
                .json_body(json!([3, 4]));
        });
        let p3 = server.mock(|when, then| {
            when.method(GET).path("/items").query_param("offset", "4");
            then.status(200).json_body(json!([5, 6]));
        });
        [p1, p2, p3]
    }

    #[test]
    fn follows_link_with_all_and_limit() {
        let server = MockServer::start();
        let [p1, p2, p3] = three_pages(&server);
        let opts = PageOpts {
            all: false,
            limit: Some(5),
            per_page: Some(2),
        };
        let r = client()
            .send(&get(server.url("/items")), &opts, None)
            .unwrap();
        assert_eq!(r.body, Some(json!([1, 2, 3, 4, 5])));
        p1.assert_calls(1);
        p2.assert_calls(1);
        p3.assert_calls(1);

        let all = PageOpts {
            all: true,
            limit: None,
            per_page: Some(2),
        };
        let r = client()
            .send(&get(server.url("/items")), &all, None)
            .unwrap();
        assert_eq!(r.body, Some(json!([1, 2, 3, 4, 5, 6])));
        assert_eq!(r.next_url, None);
    }

    #[test]
    fn single_page_reports_next_url_and_total() {
        let server = MockServer::start();
        let _pages = three_pages(&server);
        let opts = PageOpts {
            per_page: Some(2),
            ..Default::default()
        };
        let r = client()
            .send(&get(server.url("/items")), &opts, None)
            .unwrap();
        assert_eq!(r.body, Some(json!([1, 2])));
        assert_eq!(r.total_count, Some(6));
        assert_eq!(r.next_url, Some(server.url("/items?offset=2")));
    }

    #[test]
    fn retries_429_then_succeeds() {
        let server: &'static MockServer = Box::leak(Box::new(MockServer::start()));
        let limited = Rc::new(RefCell::new(Some(server.mock(|when, then| {
            when.method(GET).path("/r");
            then.status(429).header("Retry-After", "2");
        }))));
        let ok = server.mock(|when, then| {
            when.method(GET).path("/r");
            then.status(200).json_body(json!({"ok": true}));
        });
        let slept = Rc::new(RefCell::new(Vec::new()));
        let (s, l) = (slept.clone(), limited.clone());
        let c = Client::new(Secret::new("t0k")).with_sleeper(move |d| {
            s.borrow_mut().push(d);
            if let Some(mut m) = l.borrow_mut().take() {
                m.delete();
            }
        });
        let r = c
            .send(&get(server.url("/r")), &PageOpts::default(), None)
            .unwrap();
        ok.assert_calls(1);
        assert_eq!(r.body, Some(json!({"ok": true})));
        assert_eq!(*slept.borrow(), vec![Duration::from_secs(2)]);
    }

    #[test]
    fn gives_up_after_three_429s() {
        let server = MockServer::start();
        let m = server.mock(|when, then| {
            when.method(GET).path("/r");
            then.status(429).header("Retry-After", "999");
        });
        let slept = Rc::new(RefCell::new(Vec::new()));
        let s = slept.clone();
        let c = Client::new(Secret::new("t0k")).with_sleeper(move |d| s.borrow_mut().push(d));
        let err = c
            .send(&get(server.url("/r")), &PageOpts::default(), None)
            .unwrap_err();
        assert_eq!(err.exit_code(), 4);
        m.assert_calls(4);
        assert_eq!(*slept.borrow(), vec![RETRY_CAP; 3]);
    }

    #[test]
    fn api_errors_use_the_errors_array() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path("/e");
            then.status(404)
                .json_body(json!({"errors": ["Error not found"]}));
        });
        let err = client()
            .send(
                &get(server.url("/e")),
                &PageOpts::default(),
                Some("viewErrorOnProject"),
            )
            .unwrap_err();
        match err {
            Error::Api {
                status,
                message,
                operation,
            } => {
                assert_eq!(status, 404);
                assert_eq!(message, "Error not found");
                assert_eq!(operation.as_deref(), Some("viewErrorOnProject"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn forbidden_says_permission() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path("/f");
            then.status(403).json_body(json!({"errors": ["Forbidden"]}));
        });
        let err = client()
            .send(&get(server.url("/f")), &PageOpts::default(), None)
            .unwrap_err();
        assert_eq!(err.exit_code(), 1);
        assert!(err.message().contains("permission"), "{err:?}");
    }

    #[test]
    fn html_502_body_is_truncated_not_panicking() {
        let server = MockServer::start();
        let html = format!("<html>{}</html>", "x".repeat(5000));
        server.mock(|when, then| {
            when.path("/h");
            then.status(502).body(html.clone());
        });
        let err = client()
            .send(&get(server.url("/h")), &PageOpts::default(), None)
            .unwrap_err();
        assert_eq!(err.exit_code(), 1);
        assert!(err.message().starts_with("HTTP 502: <html>"), "{err:?}");
        assert!(
            err.message().chars().count() <= 211,
            "{}",
            err.message().len()
        );
    }

    #[test]
    fn a_next_link_back_to_a_visited_page_stops_paging() {
        let server = MockServer::start();
        let url = server.url("/loop");
        let page = server.mock(|when, then| {
            when.path("/loop");
            then.status(200)
                .header("Link", format!("<{url}>; rel=\"next\""))
                .json_body(json!([{"id": 1}]));
        });
        let all = PageOpts {
            all: true,
            ..Default::default()
        };
        let resp = client()
            .send(&get(server.url("/loop")), &all, None)
            .unwrap();
        assert_eq!(resp.body.unwrap().as_array().unwrap().len(), 1);
        page.assert_calls(1);
    }

    #[test]
    fn next_link_to_another_host_is_not_followed() {
        let server = MockServer::start();
        let port = server.port();
        let elsewhere = server.mock(|when, then| {
            when.path("/other");
            then.status(200).json_body(json!([{"id": 2}]));
        });
        server.mock(|when, then| {
            when.path("/first");
            then.status(200)
                .header(
                    "Link",
                    format!("<http://localhost:{port}/other>; rel=\"next\""),
                )
                .json_body(json!([{"id": 1}]));
        });
        let all = PageOpts {
            all: true,
            ..Default::default()
        };
        let err = client()
            .send(&get(server.url("/first")), &all, None)
            .unwrap_err();
        assert!(err.message().contains("another host"), "{err:?}");
        elsewhere.assert_calls(0);
    }

    #[test]
    fn token_never_in_errors() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path("/u");
            then.status(401)
                .json_body(json!({"errors": ["token t0k is invalid"]}));
        });
        let err = client()
            .send(&get(server.url("/u")), &PageOpts::default(), None)
            .unwrap_err();
        assert_eq!(err.exit_code(), 3);
        assert!(!err.message().contains("t0k"), "{err:?}");
        assert!(err.message().contains("bgsng auth login"), "{err:?}");
    }

    #[test]
    fn unreachable_host_is_network_error() {
        let err = client()
            .send(
                &get("http://127.0.0.1:1/x".into()),
                &PageOpts::default(),
                None,
            )
            .unwrap_err();
        assert_eq!(err.exit_code(), 6);
    }

    #[test]
    fn no_content_has_no_body() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(DELETE).path("/d");
            then.status(204);
        });
        let req = Prepared {
            method: Method::Delete,
            url: server.url("/d"),
            body: None,
        };
        let r = client().send(&req, &PageOpts::default(), None).unwrap();
        assert_eq!((r.status, r.body), (204, None));
    }

    #[test]
    fn describe_redacts_token() {
        let req = Prepared {
            method: Method::Post,
            url: "http://x/y".into(),
            body: Some(json!({"a": 1})),
        };
        let text = describe(&req);
        assert!(text.starts_with("POST http://x/y\n"), "{text}");
        assert!(text.contains("Authorization: token ***"));
        assert!(text.contains("\"a\": 1"));
    }

    #[test]
    fn redirects_are_not_followed() {
        let server = MockServer::start();
        let elsewhere = server.mock(|when, then| {
            when.path("/elsewhere");
            then.status(200).json_body(json!({}));
        });
        server.mock(|when, then| {
            when.method(DELETE).path("/projects/p");
            then.status(307)
                .header("Location", server.url("/elsewhere"));
        });
        let req = Prepared {
            method: Method::Delete,
            url: server.url("/projects/p"),
            body: None,
        };
        let err = client().send(&req, &PageOpts::default(), None).unwrap_err();
        elsewhere.assert_calls(0);
        assert!(err.message().contains("redirect"), "{err:?}");
        assert_eq!(err.exit_code(), 1);
    }

    #[test]
    fn a_response_over_the_cap_is_refused() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path("/big");
            then.status(200).body(format!("\"{}\"", "x".repeat(1023)));
        });
        let err = client()
            .with_max_body(1024)
            .send(&get(server.url("/big")), &PageOpts::default(), None)
            .unwrap_err();
        assert!(err.message().contains("larger than"), "{err:?}");
    }

    #[test]
    fn a_response_at_the_cap_is_read() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path("/fits");
            then.status(200).body(format!("\"{}\"", "x".repeat(1022)));
        });
        let r = client()
            .with_max_body(1024)
            .send(&get(server.url("/fits")), &PageOpts::default(), None)
            .unwrap();
        assert_eq!(r.body, Some(json!("x".repeat(1022))));
    }
}
