//! Output: readable tables and key/value blocks for people, the raw body for --json.

use serde_json::{Map, Value};

use crate::client::Response;

pub const AGENT_HINT: &str = "For agents and scripts: add --json.";
pub const EMPTY_HINT: &str = "No results. Try widening the filters, or check --project.";
pub const MORE_HINT: &str = "More results: rerun with --all or --limit <n>.";
pub const REDACTED: &str = "[redacted]";
/// Field names that hold a credential: project and organization API keys, regenerated
/// auth tokens, integration passwords, and the request headers apps send with events.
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
];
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
}

/// Replaces every credential in a response, at any depth, with `[redacted]`. A secret
/// field's text, number or list of those goes; `null`, `""`, booleans and nested
/// objects stay, and objects are searched further.
pub fn redact_secrets(v: &mut Value) {
    match v {
        Value::Object(map) => {
            for (name, value) in map.iter_mut() {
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
