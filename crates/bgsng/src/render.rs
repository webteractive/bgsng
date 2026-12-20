//! Output: readable tables and key/value blocks for people, the raw body for --json.

use serde_json::{Map, Value};

use crate::client::Response;

pub const AGENT_HINT: &str = "For agents and scripts: add --json.";
pub const EMPTY_HINT: &str = "No results. Try widening the filters, or check --project.";
pub const MORE_HINT: &str = "More results: rerun with --all or --limit <n>.";
pub const REDACTED: &str = "[redacted]";
/// Field names that hold a credential: project and organization API keys, regenerated
/// auth tokens, integration passwords, and the request headers apps send with events
/// (`PHP-AUTH-PW` is PHP's copy of a Basic-auth password).
/// Matched at the end of the name, ignoring case, with `-` read as `_`, so
/// `upload_api_key`, `auth_token` and `X-Api-Key` match while `integration_key` and
/// `password_updated_on` do not.
const SECRET_NAME_ENDINGS: &[&str] = &[
    "api_key",
    "apikey",
    "token",
    "secret",
    "password",
    "passwd",
    "private_key",
    "privatekey",
    "authorization",
    "cookie",
    "auth",
    "credential",
    "credentials",
    "secret_key",
    "signature",
    "session_id",
    "sessionid",
    "auth_pw",
];
/// Field names that start with these hold a credential too: Laravel keeps the signed-in
/// user's password hash in the session as `password_hash_<guard>`.
const SECRET_NAME_STARTS: &[&str] = &["password_hash_"];
/// Integration settings: free-form, per service, and full of webhook URLs, passwords
/// and keys under names no list can know, so every value in them is hidden.
const SETTINGS_NAMES: &[&str] = &["configuration"];
const MAX_COLUMNS: usize = 7;
const MAX_CELL: usize = 60;

/// Aligned columns with one rule under the header: easy to scan, no grid noise.
const TABLE_STYLE: comfy_table::TableStyle = comfy_table::TableStyle::new()
    .header_separator(comfy_table::LineStyle::none().fill('─').junction('─'));

/// Columns for the operations people list most; others use a heuristic.
const COLUMN_TABLE: &[(&str, &[&str])] = &[
    (
        "listProjectErrors",
        &[
            "id",
            "error_class",
            "message",
            "status",
            "events",
            "users",
            "last_seen",
        ],
    ),
    (
        "listEventsOnError",
        &["id", "received_at", "context", "severity"],
    ),
    (
        "listEventsOnProject",
        &["id", "received_at", "context", "severity"],
    ),
    (
        "getOrganizationProjects",
        &["id", "name", "slug", "open_error_count"],
    ),
    ("listUserOrganizations", &["id", "name", "slug"]),
    ("ops", &["group", "command", "method", "path", "summary"]),
];

pub fn columns_for(op_id: Option<&str>, sample: &Map<String, Value>) -> Vec<String> {
    if let Some((_, cols)) = COLUMN_TABLE.iter().find(|(id, _)| Some(*id) == op_id) {
        return cols.iter().map(|c| c.to_string()).collect();
    }
    let mut cols: Vec<String> = Vec::new();
    let mut take = |name: &str| {
        if sample.contains_key(name) && !cols.iter().any(|c| c == name) {
            cols.push(name.to_string());
            true
        } else {
            false
        }
    };
    take("id");
    let _ = ["name", "error_class", "title", "email"]
        .iter()
        .any(|n| take(n));
    for n in ["status", "events", "users"] {
        take(n);
    }
    let _ = ["last_seen", "created_at"].iter().any(|n| take(n));
    if cols.is_empty() {
        cols = sample.keys().take(MAX_COLUMNS).cloned().collect();
    }
    cols.truncate(MAX_COLUMNS);
    cols
}

pub fn render_human(op_id: Option<&str>, resp: &Response, width: usize) -> String {
    let mut out = String::new();
    match &resp.body {
        None => out.push_str(&format!("Done (HTTP {}).\n", resp.status)),
        Some(Value::Array(items)) if items.is_empty() => {
            out.push_str(EMPTY_HINT);
            out.push('\n');
        }
        Some(Value::Array(items)) => {
            out.push_str(&table(op_id, items, width));
            if let Some(total) = resp.total_count {
                out.push_str(&format!("Showing {} of {total}.\n", items.len()));
            }
        }
        Some(Value::Object(map)) => out.push_str(&key_values(map, width)),
        Some(other) => {
            out.push_str(&cell(other));
            out.push('\n');
        }
    }
    if resp.next_url.is_some() {
        out.push_str(MORE_HINT);
        out.push('\n');
    }
    out.push_str(AGENT_HINT);
    out.push('\n');
    out
}

pub fn render_json(resp: &Response) -> String {
    match &resp.body {
        None => String::new(),
        Some(v) => format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default()),
    }
}

/// True when a field with this name holds a credential.
pub fn is_secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace('-', "_");
    SECRET_NAME_ENDINGS.iter().any(|end| name.ends_with(end))
        || SECRET_NAME_STARTS
            .iter()
            .any(|start| name.starts_with(start))
}

/// Replaces every credential in a response, at any depth, with `[redacted]`. A secret
/// field's text, number or list of those goes; `null`, `""`, booleans and nested
/// objects stay, and objects are searched further. Every value in integration settings
/// goes, keeping their keys. Text holding JSON is searched as JSON, and any other text
/// loses the credentials `scrub` finds in it by shape.
pub fn redact_secrets(v: &mut Value) {
    match v {
        Value::Object(map) => {
            for (name, value) in map.iter_mut() {
                if SETTINGS_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
                    hide_values(value);
                    continue;
                }
                let scalar = |x: &Value| matches!(x, Value::String(_) | Value::Number(_));
                let hide = is_secret_name(name)
                    && match value {
                        Value::String(s) => !s.is_empty(),
                        Value::Number(_) => true,
                        Value::Array(items) => !items.is_empty() && items.iter().all(scalar),
                        _ => false,
                    };
                if hide {
                    *value = Value::String(REDACTED.into());
                } else {
                    redact_secrets(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact_secrets),
        Value::String(text) => {
            if let Some(clean) = redact_json_text(text).or_else(|| crate::scrub::scrub(text)) {
                *text = clean;
            }
        }
        _ => {}
    }
}

/// Text that holds a JSON object or list, such as a Livewire component's state, with
/// the credentials inside redacted as in any response, re-encoded; `None` when it holds
/// none, so text without them is kept exactly as written.
fn redact_json_text(text: &str) -> Option<String> {
    if !text.trim_start().starts_with(['{', '[']) {
        return None;
    }
    let original: Value = serde_json::from_str(text).ok()?;
    let mut clean = original.clone();
    redact_secrets(&mut clean);
    (clean != original).then(|| clean.to_string())
}

/// Hides every text and number at any depth, keeping keys, booleans, `null` and `""`.
fn hide_values(v: &mut Value) {
    match v {
        Value::Object(map) => map.values_mut().for_each(hide_values),
        Value::Array(items) => items.iter_mut().for_each(hide_values),
        Value::String(s) if s.is_empty() => {}
        Value::String(_) | Value::Number(_) => *v = Value::String(REDACTED.into()),
        _ => {}
    }
}

/// At most `max` characters, never splitting one, with an ellipsis when cut.
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
    t.push('…');
    t
}

/// Text from Bugsnag made safe for a terminal. Error messages and metadata come from
/// the apps that report to Bugsnag, so an escape sequence in one could rewrite the
/// screen or the clipboard; control, bidi-override and directional-mark characters are shown as
/// visible escapes, and line breaks and tabs become spaces.
pub fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' | '\r' | '\t' => out.push(' '),
            c if c.is_control()
                || matches!(
                    c,
                    '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{200e}'
                        | '\u{200f}'
                        | '\u{061c}'
                ) =>
            {
                out.push_str(&format!("\\u{{{:x}}}", c as u32));
            }
            c => out.push(c),
        }
    }
    out
}

/// One line of text for a value: strings bare, everything else compact JSON.
fn cell(v: &Value) -> String {
    let text = match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    sanitize(&text)
}

fn table(op_id: Option<&str>, items: &[Value], width: usize) -> String {
    let Some(sample) = items.iter().find_map(Value::as_object) else {
        return items.iter().map(|v| format!("{}\n", cell(v))).collect();
    };
    let cols: Vec<String> = columns_for(op_id, sample)
        .iter()
        .map(|c| sanitize(c))
        .collect();
    let mut t = comfy_table::Table::new();
    t.load_style(TABLE_STYLE)
        .set_content_arrangement(comfy_table::ContentArrangement::Dynamic)
        .set_width(width.clamp(40, u16::MAX as usize) as u16)
        .set_header(cols.clone());
    for item in items {
        t.add_row(
            cols.iter()
                .map(|c| truncate(&item.get(c).map(cell).unwrap_or_default(), MAX_CELL)),
        );
    }
    format!("{t}\n")
}

pub fn key_values(map: &Map<String, Value>, width: usize) -> String {
    let keys: Vec<String> = map.keys().map(|k| sanitize(k)).collect();
    let key_w = keys.iter().map(|k| k.chars().count()).max().unwrap_or(0);
    let value_w = width.saturating_sub(key_w + 2).max(20);
    keys.iter()
        .zip(map.values())
        .map(|(k, v)| format!("{k:<key_w$}  {}\n", truncate(&cell(v), value_w)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn resp(body: Value) -> Response {
        Response {
            status: 200,
            body: Some(body),
            total_count: None,
            next_url: None,
        }
    }

    #[test]
    fn error_list_table_has_design_columns() {
        let body = json!([{
            "id": "e1", "error_class": "TypeError", "message": "x is undefined", "status": "open",
            "events": 12, "users": 3, "last_seen": "2026-12-09T10:00:00.000Z", "context": "ignored"
        }]);
        let out = render_human(Some("listProjectErrors"), &resp(body), 160);
        let header = out.lines().find(|l| l.contains("error_class")).expect(&out);
        let order: Vec<usize> = [
            "id",
            "error_class",
            "message",
            "status",
            "events",
            "users",
            "last_seen",
        ]
        .iter()
        .map(|c| {
            header
                .find(c)
                .unwrap_or_else(|| panic!("{c} missing in {header}"))
        })
        .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{header}");
        assert!(!out.contains("context"));
        assert!(out.contains("TypeError") && out.contains("x is undefined"));
        assert!(out.trim_end().ends_with(AGENT_HINT));
    }

    #[test]
    fn heuristic_columns_pick_id_name_and_dates() {
        let sample =
            json!({"zzz": 1, "email": "a@b", "id": "c1", "created_at": "t", "status": "x"});
        assert_eq!(
            columns_for(None, sample.as_object().unwrap()),
            ["id", "email", "status", "created_at"]
        );
    }

    #[test]
    fn object_renders_key_value() {
        let out = render_human(
            None,
            &resp(json!({"id": "p1", "name": "Shop", "nested": {"a": [1, 2]}})),
            100,
        );
        let lines: Vec<&str> = out.lines().collect();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("id") && l.ends_with("p1")),
            "{out}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("nested") && l.contains(r#"{"a":[1,2]}"#)),
            "{out}"
        );
    }

    #[test]
    fn empty_list_hint() {
        let out = render_human(Some("listProjectErrors"), &resp(json!([])), 100);
        assert!(out.starts_with(EMPTY_HINT), "{out}");
    }

    #[test]
    fn more_pages_footer() {
        let mut r = resp(json!([{"id": "a"}]));
        r.next_url = Some("http://x?offset=1".into());
        r.total_count = Some(40);
        let out = render_human(None, &r, 100);
        assert!(out.contains(MORE_HINT), "{out}");
        assert!(out.contains("Showing 1 of 40"), "{out}");
    }

    #[test]
    fn no_content_says_done() {
        let r = Response {
            status: 204,
            body: None,
            total_count: None,
            next_url: None,
        };
        assert_eq!(
            render_human(None, &r, 80).lines().next(),
            Some("Done (HTTP 204).")
        );
        assert_eq!(render_json(&r), "");
    }

    #[test]
    fn multibyte_truncation_does_not_panic() {
        let long = "🐛错".repeat(300);
        let body = json!([{"id": "e1", "error_class": "E", "message": long}]);
        let out = render_human(Some("listProjectErrors"), &resp(body), 80);
        assert!(out.contains('…'), "{out}");
        assert_eq!(truncate("héllo", 3), "hé…");
        assert_eq!(truncate("héllo", 5), "héllo");
    }

    #[test]
    fn control_and_bidi_characters_are_made_visible() {
        let evil = "a\u{1b}[2Jb\u{7}c\u{9b}d\u{202e}e\u{2066}f\ng";
        assert_eq!(
            sanitize(evil),
            "a\\u{1b}[2Jb\\u{7}c\\u{9b}d\\u{202e}e\\u{2066}f g"
        );
        let out = render_human(None, &resp(json!({"k\u{1b}]0;x\u{7}": evil})), 200);
        assert!(!out.chars().any(|c| c.is_control() && c != '\n'), "{out:?}");
        assert!(!out.contains('\u{202e}'));
        let table = render_human(
            Some("listProjectErrors"),
            &resp(json!([{"id": "e", "message": evil}])),
            200,
        );
        assert!(!table.contains('\u{1b}'), "{table:?}");
    }

    #[test]
    fn tables_rule_only_under_the_header() {
        let body =
            json!([{"id": "a", "name": "x"}, {"id": "b", "name": "y"}, {"id": "c", "name": "z"}]);
        let out = render_human(None, &resp(body), 80);
        let rules = out.lines().filter(|l| l.contains('─')).count();
        assert_eq!(rules, 1, "{out}");
    }

    #[test]
    fn directional_marks_are_made_visible() {
        let out = sanitize("a\u{200e}b\u{200f}c\u{61c}d");
        assert!(
            !out.contains('\u{200e}') && !out.contains('\u{200f}') && !out.contains('\u{61c}'),
            "{out}"
        );
        assert!(out.contains("\\u{200e}"), "{out}");
    }

    #[test]
    fn secret_names() {
        for yes in [
            "api_key",
            "upload_api_key",
            "basic_auth",
            "aws_secret_key",
            "credentials",
            "x_hub_signature",
            "session_id",
            "auth_token",
            "token",
            "Authorization",
            "Cookie",
            "set-cookie",
            "X-Api-Key",
            "stripe_secret",
            "Password",
            "apiKey",
            "private_key",
            "PHP-AUTH-PW",
            "password_hash_web",
            "password_hash_sanctum",
        ] {
            assert!(is_secret_name(yes), "{yes}");
        }
        for no in [
            "id",
            "key",
            "integration_key",
            "project_key",
            "metadata_key",
            "password_updated_on",
            "password_hashing_rounds",
            "tokens_count",
            "slug",
        ] {
            assert!(!is_secret_name(no), "{no}");
        }
    }

    #[test]
    fn redaction_reaches_every_depth_and_keeps_shape() {
        let mut v = json!([{
            "api_key": "k1", "port": 1, "must_use_upload_api_key": true, "token": null,
            "password": "", "headers": {"Authorization": "Bearer x", "Cookie": ["a", "b"]},
            "auth": {"token": 42}, "events": [{"meta": {"client_secret": "s"}}]
        }]);
        redact_secrets(&mut v);
        assert_eq!(
            v,
            json!([{
                "api_key": REDACTED, "port": 1, "must_use_upload_api_key": true, "token": null,
                "password": "", "headers": {"Authorization": REDACTED, "Cookie": REDACTED},
                "auth": {"token": REDACTED}, "events": [{"meta": {"client_secret": REDACTED}}]
            }])
        );
    }

    #[test]
    fn integration_settings_hide_every_value_but_keep_their_keys() {
        let mut v = json!({
            "id": "ci1", "integration_key": "slack",
            "configuration": {
                "webhook_url": "https://example.test/hook/abc", "channel": "#errors",
                "advanced": {"retries": 3, "enabled": true, "note": null, "ids": ["a", "b"]}
            }
        });
        redact_secrets(&mut v);
        assert_eq!(
            v,
            json!({
                "id": "ci1", "integration_key": "slack",
                "configuration": {
                    "webhook_url": REDACTED, "channel": REDACTED,
                    "advanced": {"retries": REDACTED, "enabled": true, "note": null,
                                 "ids": [REDACTED, REDACTED]}
                }
            })
        );
    }

    #[test]
    fn credential_shapes_are_hidden_in_any_field() {
        let jwt = [
            fake("eyJ", "hbGciOiJub25lIn0"),
            fake("eyJ", "zdWIiOiJ4In0"),
            "c2lnbmF0dXJl".to_string(),
        ]
        .join(".");
        let pem = |body: &str| {
            format!(
                "{}{body}-----END RSA PRIVATE KEY-----",
                fake("-----BEGIN RSA ", "PRIVATE KEY-----")
            )
        };
        let cases: Vec<(String, String)> = vec![
            (
                format!(
                    "posting to {} failed",
                    fake(
                        "https://hooks.slack.com/services/",
                        "T000/B000/XXXXXXXXXXXX"
                    )
                ),
                "posting to https://hooks.slack.com/services/[redacted] failed".into(),
            ),
            (
                fake("https://discord.com/api/webhooks/", "123/abcDEF?wait=true"),
                "https://discord.com/api/webhooks/[redacted]?wait=true".into(),
            ),
            (
                fake(
                    "https://acme.webhook.office.com/",
                    "webhookb2/abc@def/IncomingWebhook/123/456",
                ),
                "https://acme.webhook.office.com/[redacted]".into(),
            ),
            (
                format!(
                    "db at {} down",
                    fake("postgres://app:", "made-up-pw@db.internal:5432/app")
                ),
                "db at postgres://app:[redacted]@db.internal:5432/app down".into(),
            ),
            (
                "GET https://api.example.test/v1?user=7&access_token=abc123&page=2".into(),
                "GET https://api.example.test/v1?user=7&access_token=[redacted]&page=2".into(),
            ),
            (
                format!(
                    "https://maps.example.test/js?key={}&v=3",
                    fake("AIza", "SyA1234567890abcdefghijklmnopqrstu")
                ),
                "https://maps.example.test/js?key=[redacted]&v=3".into(),
            ),
            (
                "https://bucket.s3.example.test/f?X-Amz-Signature=deadbeef&X-Amz-Expires=60".into(),
                "https://bucket.s3.example.test/f?X-Amz-Signature=[redacted]&X-Amz-Expires=60"
                    .into(),
            ),
            (
                "https://app.example.test/cb#access_token=abc123&state=x".into(),
                "https://app.example.test/cb#access_token=[redacted]&state=x".into(),
            ),
            (
                format!("slack said {}", fake("xoxb-", "1234567890-abcdefghij")),
                "slack said xoxb-[redacted]".into(),
            ),
            (
                format!(
                    "{} leaked",
                    fake("ghp_", "abcdefghijklmnopqrstuvwxyz0123456789")
                ),
                "ghp_[redacted] leaked".into(),
            ),
            (
                format!("charge with {}", fake("sk_live_", "abcdefghijklmnop1234")),
                "charge with sk_live_[redacted]".into(),
            ),
            (
                format!("key {}.", fake("AKIA", "ABCDEFGHIJKLMNOP")),
                "key AKIA[redacted].".into(),
            ),
            (
                "Authorization: Bearer abc.DEF123-xyz_789".into(),
                "Authorization: Bearer [redacted]".into(),
            ),
            ("basic dXNlcjpwYXNz=".into(), "basic [redacted]".into()),
            (
                format!("jwt {jwt} expired"),
                "jwt [redacted] expired".into(),
            ),
            (pem("\nMIIEowIBAAKCAQEA\n"), pem("[redacted]")),
        ];
        for (text, want) in cases {
            let mut v = json!({"message": text, "deep": [{"note": text}]});
            redact_secrets(&mut v);
            assert_eq!(
                v,
                json!({"message": want, "deep": [{"note": want}]}),
                "{text}"
            );
        }
    }

    /// A made-up credential joined from its prefix and body, so no whole token sits in
    /// the source for secret scanners to flag.
    fn fake(prefix: &str, body: &str) -> String {
        format!("{prefix}{body}")
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for text in [
            "https://app.bugsnag.com/acme/web/errors/5f1?filters[event.since]=30d&page=2",
            "https://github.com/acme/web/commit/3bb81491d1eb2a6e0c9f5e7a4b3c2d1e0f9a8b7c",
            "git@github.com:acme/web.git",
            "ssh://git@example.test/acme/web.git",
            "https://user@example.test/path",
            "basic authentication failed for this user",
            "bearer token missing from the request",
            "Undefined index: token",
            "5f9b1c2e3a4b5c6d7e8f9a0b",
            concat!("the AKIA prefix and TAKIA", "ABCDEFGHIJKLMNOP"),
            "see https://hooks.slack.com/ for setup",
            "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
        ] {
            let mut v = json!({"message": text});
            redact_secrets(&mut v);
            assert_eq!(v, json!({"message": text}), "{text}");
        }
    }

    #[test]
    fn json_held_in_text_is_redacted_by_name_inside() {
        // A Livewire request carries each component's whole state as one JSON string.
        let snapshot = json!({
            "data": {"email": "a@example.test", "password": "made-up-pw",
                     "form": [{"api_key": "made-up-key", "name": "Acme"}, {"s": "form"}]},
            "memo": {"name": "login"}
        })
        .to_string();
        let mut v = json!({"request": {"params": {"components": [{"snapshot": snapshot}]}}});
        redact_secrets(&mut v);
        let text = v["request"]["params"]["components"][0]["snapshot"]
            .as_str()
            .expect("still text");
        assert_eq!(
            serde_json::from_str::<Value>(text).unwrap(),
            json!({
                "data": {"email": "a@example.test", "password": REDACTED,
                         "form": [{"api_key": REDACTED, "name": "Acme"}, {"s": "form"}]},
                "memo": {"name": "login"}
            })
        );
    }

    #[test]
    fn json_held_in_text_without_secrets_keeps_its_exact_text() {
        for text in [
            r#"{"scheme":"https"}"#,
            "{ \"a\": 1,  \"b\": [true] }",
            "[1, 2]",
            "{}",
            "{not json",
            "[warning] disk {almost} full",
        ] {
            let mut v = json!({"cf-visitor": text});
            redact_secrets(&mut v);
            assert_eq!(v, json!({"cf-visitor": text}), "{text}");
        }
    }

    #[test]
    fn json_is_raw_body() {
        let r = resp(json!({"b": 1, "a": [1]}));
        let out = render_json(&r);
        assert!(out.ends_with('\n'));
        assert_eq!(
            serde_json::from_str::<Value>(&out).unwrap(),
            json!({"b": 1, "a": [1]})
        );
        assert!(
            out.find("\"b\"").unwrap() < out.find("\"a\"").unwrap(),
            "keeps Bugsnag's key order"
        );
    }
}
