//! Turns an operation plus parsed arguments into a concrete request. No clap types,
//! so the phase-2 MCP can build the same CallInput from tool arguments.

use std::collections::BTreeMap;
use std::io::Read;

use serde_json::{Map, Value};

use crate::cli::generated::DEFAULTED;
use crate::error::{Error, Result};
use crate::names::{Origin, flag_name};
use crate::spec::{Method, Operation};

#[derive(Debug, Clone, PartialEq)]
pub enum QueryValue {
    Scalar(String),
    List(Vec<String>),
    Json(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilterSpec {
    pub field: String,
    pub kind: String,
    pub value: String,
}

#[derive(Debug, Clone, Default)]
pub struct CallInput {
    pub path: BTreeMap<String, String>,
    pub query: Vec<(String, QueryValue)>,
    pub filters: Vec<FilterSpec>,
    pub body: Option<Value>,
    pub body_fields: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub method: Method,
    pub url: String,
    pub body: Option<Value>,
}

/// "error.status:eq:open". The value may itself contain colons (timestamps).
pub fn parse_filter(s: &str) -> Result<FilterSpec> {
    let mut parts = s.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(field), Some(kind), Some(value)) if !field.is_empty() && !kind.is_empty() => {
            Ok(FilterSpec {
                field: field.into(),
                kind: kind.into(),
                value: value.into(),
            })
        }
        _ => Err(Error::Usage(format!(
            "--filter takes <field>:<type>:<value>, e.g. error.status:eq:open (got {s:?})"
        ))),
    }
}

/// Percent-encodes everything except unreserved characters. Keys additionally keep
/// `[`, `]` and `.` literal, the way Bugsnag documents its filter parameters.
fn encode(s: &str, is_key: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~')
            || (is_key && matches!(b, b'[' | b']'));
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Rack-style nesting: objects become `key[child]`, arrays `key[]`.
fn push_json(out: &mut Vec<(String, String)>, key: &str, v: &Value) {
    match v {
        Value::Object(map) => {
            for (k, child) in map {
                push_json(out, &format!("{key}[{k}]"), child);
            }
        }
        Value::Array(items) => {
            for item in items {
                push_json(out, &format!("{key}[]"), item);
            }
        }
        other => out.push((key.to_string(), scalar(other))),
    }
}

pub fn encode_query(pairs: &[(String, QueryValue)], filters: &[FilterSpec]) -> String {
    let mut flat: Vec<(String, String)> = Vec::new();
    for (k, v) in pairs {
        match v {
            QueryValue::Scalar(s) => flat.push((k.clone(), s.clone())),
            QueryValue::List(items) => {
                flat.extend(items.iter().map(|i| (format!("{k}[]"), i.clone())))
            }
            QueryValue::Json(j) => push_json(&mut flat, k, j),
        }
    }
    for f in filters {
        flat.push((format!("filters[{}][][type]", f.field), f.kind.clone()));
        flat.push((format!("filters[{}][][value]", f.field), f.value.clone()));
    }
    flat.iter()
        .map(|(k, v)| format!("{}={}", encode(k, true), encode(v, false)))
        .collect::<Vec<_>>()
        .join("&")
}

pub fn prepare(base_url: &str, op: &Operation, input: &CallInput) -> Result<Prepared> {
    let mut path = op.path.clone();
    for p in op
        .params
        .iter()
        .filter(|p| p.location == crate::spec::ParamIn::Path)
    {
        let value = input
            .path
            .get(&p.name)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| {
                Error::Usage(format!(
                    "missing --{}",
                    flag_name(op, &p.name, Origin::Path)
                ))
            })?;
        // URL parsers collapse "." and ".." even when percent-encoded, which would
        // turn DELETE /projects/P/errors/.. into DELETE /projects/P/.
        if value == "." || value == ".." {
            return Err(Error::Usage(format!(
                "--{} cannot be {value:?}",
                flag_name(op, &p.name, Origin::Path)
            )));
        }
        // A server or proxy that decodes %2F would route a write somewhere else, the
        // reason `bgsng api` refuses encoded slashes. Reads keep them: feature flag and
        // span names may hold one. So do projects and organizations, which are looked up
        // and replaced by their id before anything is sent.
        if op.method != Method::Get
            && !DEFAULTED.contains(&p.name.as_str())
            && value.contains(['/', '\\'])
        {
            return Err(Error::Usage(format!(
                "--{} may not contain slashes or backslashes (got {value:?})",
                flag_name(op, &p.name, Origin::Path)
            )));
        }
        path = path.replace(&format!("{{{}}}", p.name), &encode(value, false));
    }
    let mut url = format!("{}{}", base_url.trim_end_matches('/'), path);
    let query = encode_query(&input.query, &input.filters);
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query);
    }
    Ok(Prepared {
        method: op.method,
        url,
        body: build_body(op, input)?,
    })
}

fn build_body(op: &Operation, input: &CallInput) -> Result<Option<Value>> {
    if input.body.is_none() && input.body_fields.is_empty() {
        if op.body_required {
            return Err(Error::Usage(
                "this operation needs a request body: pass the field flags or --body".into(),
            ));
        }
        return Ok(None);
    }
    let mut body = match input.body.clone() {
        None => Value::Object(Map::new()),
        Some(v) => v,
    };
    if !input.body_fields.is_empty() {
        let Value::Object(map) = &mut body else {
            return Err(Error::Usage(
                "--body must be a JSON object when field flags are also given".into(),
            ));
        };
        for (k, v) in &input.body_fields {
            map.insert(k.clone(), v.clone());
        }
    }
    if let (Value::Object(map), Some(fields)) = (&body, &op.body)
        && let Some(missing) = fields
            .iter()
            .find(|f| f.required && !map.contains_key(&f.name))
    {
        return Err(Error::Usage(format!(
            "missing --{}",
            flag_name(op, &missing.name, Origin::Body)
        )));
    }
    Ok(Some(body))
}

/// The largest --body read from a file or stdin.
pub const MAX_BODY_ARG: u64 = 10 * 1024 * 1024;

fn read_capped(r: &mut dyn Read, what: &str) -> Result<String> {
    let mut buf = Vec::new();
    r.take(MAX_BODY_ARG + 1)
        .read_to_end(&mut buf)
        .map_err(|e| Error::Usage(format!("could not read --body {what}: {e}")))?;
    if buf.len() as u64 > MAX_BODY_ARG {
        return Err(Error::Usage(format!(
            "--body {what} is larger than {} MiB",
            MAX_BODY_ARG / 1024 / 1024
        )));
    }
    String::from_utf8(buf).map_err(|_| Error::Usage(format!("--body {what} is not UTF-8")))
}

/// A --body argument: inline JSON, `@path` to read a file, or `-` for stdin.
pub fn read_body_arg(arg: &str, stdin: &mut dyn Read) -> Result<Value> {
    let text = if arg == "-" {
        read_capped(stdin, "stdin")?
    } else if let Some(path) = arg.strip_prefix('@') {
        let what = format!("file {path}");
        let unreadable =
            |e: std::io::Error| Error::Usage(format!("could not read --body {what}: {e}"));
        // Only a regular file: a device or FIFO could block or never end.
        if !std::fs::metadata(path).map_err(unreadable)?.is_file() {
            return Err(Error::Usage(format!("--body {what} is not a regular file")));
        }
        read_capped(&mut std::fs::File::open(path).map_err(unreadable)?, &what)?
    } else {
        arg.to_string()
    };
    serde_json::from_str(&text).map_err(|e| Error::Usage(format!("--body is not valid JSON: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::Registry;
    use serde_json::json;

    fn op(id: &str) -> &'static Operation {
        Registry::load().get(id).unwrap()
    }

    fn path(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn dot_segments_in_path_values_are_rejected() {
        for bad in [".", ".."] {
            let input = CallInput {
                path: path(&[("project_id", "abc"), ("error_id", bad)]),
                ..Default::default()
            };
            let err = prepare("http://x", op("deleteErrorOnProject"), &input).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{bad}");
        }
        let input = CallInput {
            path: path(&[("project_id", "abc"), ("error_id", "a.b")]),
            ..Default::default()
        };
        assert!(prepare("http://x", op("deleteErrorOnProject"), &input).is_ok());
    }

    #[test]
    fn prepares_list_project_errors() {
        let input = CallInput {
            path: path(&[("project_id", "abc")]),
            query: vec![("sort".into(), QueryValue::Scalar("first_seen".into()))],
            filters: vec![parse_filter("error.status:eq:open").unwrap()],
            ..Default::default()
        };
        let p = prepare("http://x/", op("listProjectErrors"), &input).unwrap();
        assert_eq!(p.method, Method::Get);
        assert_eq!(
            p.url,
            "http://x/projects/abc/errors?sort=first_seen&filters[error.status][][type]=eq&filters[error.status][][value]=open"
        );
        assert_eq!(p.body, None);
    }

    #[test]
    fn filter_value_with_colons() {
        let f = parse_filter("event.since:eq:2026-12-01T00:00:00Z").unwrap();
        assert_eq!(f.field, "event.since");
        assert_eq!(f.kind, "eq");
        assert_eq!(f.value, "2026-12-01T00:00:00Z");
        assert_eq!(
            encode_query(&[], &[f]),
            "filters[event.since][][type]=eq&filters[event.since][][value]=2026-12-01T00%3A00%3A00Z"
        );
        assert!(matches!(parse_filter("error.status"), Err(Error::Usage(_))));
    }

    #[test]
    fn values_are_percent_encoded_and_lists_repeat() {
        let q = vec![
            ("q".to_string(), QueryValue::Scalar("a b&c=d".into())),
            (
                "ids".to_string(),
                QueryValue::List(vec!["1".into(), "2".into()]),
            ),
        ];
        assert_eq!(encode_query(&q, &[]), "q=a%20b%26c%3Dd&ids[]=1&ids[]=2");
    }

    #[test]
    fn json_query_objects_use_bracket_encoding() {
        let filters = json!({"error.status": [{"type": "eq", "value": "open"}]});
        let q = vec![("filters".to_string(), QueryValue::Json(filters))];
        assert_eq!(
            encode_query(&q, &[]),
            "filters[error.status][][type]=eq&filters[error.status][][value]=open"
        );
    }

    #[test]
    fn body_fields_override_body() {
        let mut fields = Map::new();
        fields.insert("operation".into(), json!("fix"));
        let input = CallInput {
            path: path(&[("project_id", "p"), ("error_id", "e")]),
            body: Some(json!({"operation": "open", "x": 1})),
            body_fields: fields,
            ..Default::default()
        };
        let p = prepare("http://x", op("updateErrorOnProject"), &input).unwrap();
        assert_eq!(p.method, Method::Patch);
        assert_eq!(p.url, "http://x/projects/p/errors/e");
        assert_eq!(p.body, Some(json!({"operation": "fix", "x": 1})));
    }

    #[test]
    fn missing_required_path_param_is_usage() {
        let err = prepare("http://x", op("listProjectErrors"), &CallInput::default()).unwrap_err();
        assert!(
            matches!(&err, Error::Usage(m) if m.contains("--project-id")),
            "{err:?}"
        );
    }

    #[test]
    fn slashes_in_a_write_path_value_are_rejected() {
        // A server or proxy that decodes %2F would route the write somewhere else.
        for bad in ["e/../../x", "a/b", "a\\b"] {
            let input = CallInput {
                path: path(&[("project_id", "abc"), ("error_id", bad)]),
                body: Some(json!({"operation": "fix"})),
                ..Default::default()
            };
            let err = prepare("http://x", op("updateErrorOnProject"), &input).unwrap_err();
            assert_eq!(err.exit_code(), 2, "{bad}");
            assert!(err.message().contains("--error-id"), "{err:?}");
        }
    }

    #[test]
    fn path_values_are_encoded() {
        let input = CallInput {
            path: path(&[("project_id", "a/b")]),
            ..Default::default()
        };
        let p = prepare("http://x", op("getProject"), &input).unwrap();
        assert_eq!(p.url, "http://x/projects/a%2Fb");
    }

    #[test]
    fn read_body_from_inline_file_and_stdin() {
        let mut empty = std::io::empty();
        assert_eq!(
            read_body_arg(r#"{"a":1}"#, &mut empty).unwrap(),
            json!({"a": 1})
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("b.json");
        std::fs::write(&file, r#"{"b":2}"#).unwrap();
        assert_eq!(
            read_body_arg(&format!("@{}", file.display()), &mut empty).unwrap(),
            json!({"b": 2})
        );
        let mut stdin = std::io::Cursor::new(br#"{"c":3}"#.to_vec());
        assert_eq!(read_body_arg("-", &mut stdin).unwrap(), json!({"c": 3}));
        assert!(matches!(
            read_body_arg("{nope", &mut empty),
            Err(Error::Usage(_))
        ));
    }

    #[test]
    fn a_body_file_must_be_a_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        for path in [dir.path().display().to_string(), "/dev/null".to_string()] {
            let err = read_body_arg(&format!("@{path}"), &mut std::io::empty()).unwrap_err();
            assert!(err.message().contains("regular file"), "{path}: {err:?}");
        }
    }

    #[test]
    fn a_body_over_the_cap_is_refused() {
        let big = format!("\"{}\"", "x".repeat(MAX_BODY_ARG as usize - 1));
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.json");
        std::fs::write(&file, &big).unwrap();
        let err =
            read_body_arg(&format!("@{}", file.display()), &mut std::io::empty()).unwrap_err();
        assert!(err.message().contains("larger than"), "{err:?}");
        let err = read_body_arg("-", &mut std::io::Cursor::new(big.into_bytes())).unwrap_err();
        assert!(err.message().contains("larger than"), "{err:?}");
    }
}
