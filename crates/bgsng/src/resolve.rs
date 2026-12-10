//! Project and organization names to ids. A 24-character hex value is already an id
//! and is used without a request.

use serde_json::Value;

use crate::client::{Client, PageOpts};
use crate::error::{Error, Result};
use crate::request::Prepared;
use crate::spec::Method;

pub fn looks_like_id(v: &str) -> bool {
    v.len() == 24
        && v.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn list(client: &Client, base_url: &str, path: &str) -> Result<Vec<Value>> {
    let req = Prepared {
        method: Method::Get,
        url: format!("{}{path}", base_url.trim_end_matches('/')),
        body: None,
    };
    let page = PageOpts {
        all: true,
        limit: None,
        per_page: Some(100),
    };
    match client.send(&req, &page, None)?.body {
        Some(Value::Array(items)) => Ok(items),
        _ => Ok(Vec::new()),
    }
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn matches(v: &Value, wanted: &str) -> bool {
    field(v, "name").eq_ignore_ascii_case(wanted) || field(v, "slug").eq_ignore_ascii_case(wanted)
}

pub fn resolve_org(client: &Client, base_url: &str, value: &str) -> Result<String> {
    if looks_like_id(value) {
        return Ok(value.to_string());
    }
    let orgs = list(client, base_url, "/user/organizations")?;
    let found: Vec<&Value> = orgs.iter().filter(|o| matches(o, value)).collect();
    match found.as_slice() {
        [one] => Ok(field(one, "id").to_string()),
        [] => Err(Error::Usage(format!(
            "no organization named {value:?}; run `bgsng orgs` to list them"
        ))),
        many => Err(Error::Usage(format!(
            "{value:?} matches several organizations, pass an id instead: {}",
            many.iter()
                .map(|o| format!("{} ({})", field(o, "name"), field(o, "id")))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// The organization to use when none was given: the token's only one, if it has
/// exactly one.
pub fn only_org(client: &Client, base_url: &str) -> Result<String> {
    let orgs = list(client, base_url, "/user/organizations")?;
    match orgs.as_slice() {
        [one] => Ok(field(one, "id").to_string()),
        _ => Err(Error::Usage(format!(
            "this token sees {} organizations; pass --org <name> (or --organization-id), or set a default with `bgsng config set org <name>`",
            orgs.len()
        ))),
    }
}

pub fn resolve_project(client: &Client, base_url: &str, value: &str) -> Result<String> {
    if looks_like_id(value) {
        return Ok(value.to_string());
    }
    let mut found: Vec<(String, Value)> = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    for org in list(client, base_url, "/user/organizations")? {
        // An organization whose projects this token may not list is skipped rather
        // than failing the lookup in every other one.
        let projects = match list(
            client,
            base_url,
            &format!("/organizations/{}/projects", field(&org, "id")),
        ) {
            Ok(p) => p,
            Err(Error::Api {
                status: 403 | 404, ..
            }) => {
                unreadable.push(field(&org, "name").to_string());
                continue;
            }
            Err(e) => return Err(e),
        };
        for p in projects.into_iter().filter(|p| matches(p, value)) {
            found.push((field(&org, "name").to_string(), p));
        }
    }
    match found.as_slice() {
        [(_, one)] => Ok(field(one, "id").to_string()),
        [] => {
            let skipped = if unreadable.is_empty() {
                String::new()
            } else {
                format!(
                    " (could not read the projects of: {})",
                    unreadable.join(", ")
                )
            };
            Err(Error::Usage(format!(
                "no project named {value:?}{skipped}; run `bgsng projects` to list them"
            )))
        }
        many => Err(Error::Usage(format!(
            "{value:?} matches several projects, pass an id instead: {}",
            many.iter()
                .map(|(org, p)| format!("{} ({}) in {org}", field(p, "name"), field(p, "id")))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_ids_are_recognized() {
        assert!(looks_like_id("0123456789abcdef01234567"));
        assert!(!looks_like_id("0123456789ABCDEF01234567"));
        assert!(!looks_like_id("shop"));
    }
}
