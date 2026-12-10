//! The embedded Bugsnag Data Access API spec, parsed once into a registry of
//! operations. Nothing here knows about clap, so the phase-2 MCP can reuse it.

use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::error::{Error, Result};

const SPEC_JSON: &str = include_str!("../../../spec/data-access-api.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    pub fn parse(s: &str) -> Option<Method> {
        match s.to_ascii_lowercase().as_str() {
            "get" => Some(Method::Get),
            "post" => Some(Method::Post),
            "put" => Some(Method::Put),
            "patch" => Some(Method::Patch),
            "delete" => Some(Method::Delete),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamIn {
    Path,
    Query,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParamKind {
    String,
    Integer,
    Number,
    Boolean,
    Enum(Vec<String>),
    Array(Box<ParamKind>),
    Object,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub location: ParamIn,
    pub required: bool,
    pub kind: ParamKind,
    pub description: Option<String>,
    pub default: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct BodyField {
    pub name: String,
    pub required: bool,
    pub kind: ParamKind,
    pub description: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Operation {
    pub id: String,
    pub tags: Vec<String>,
    pub method: Method,
    pub path: String,
    pub summary: String,
    pub description: Option<String>,
    pub params: Vec<Param>,
    pub body: Option<Vec<BodyField>>,
    pub body_required: bool,
}

impl Operation {
    pub fn param(&self, name: &str) -> Option<&Param> {
        self.params.iter().find(|p| p.name == name)
    }
}

pub struct Registry {
    pub ops: Vec<Operation>,
}

impl Registry {
    pub fn load() -> &'static Registry {
        static REG: OnceLock<Registry> = OnceLock::new();
        REG.get_or_init(|| Registry::parse(SPEC_JSON).expect("embedded spec parses"))
    }

    pub fn parse(json: &str) -> Result<Registry> {
        let doc: Value = serde_json::from_str(json)
            .map_err(|e| Error::Usage(format!("the API spec is not valid JSON: {e}")))?;
        let schemas = doc
            .pointer("/components/schemas")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let paths = doc
            .get("paths")
            .and_then(Value::as_object)
            .ok_or_else(|| Error::Usage("the API spec has no paths".into()))?;
        let mut ops = Vec::new();
        for (path, item) in paths {
            let Some(item) = item.as_object() else {
                continue;
            };
            for (verb, raw) in item {
                let Some(method) = Method::parse(verb) else {
                    continue;
                };
                ops.push(parse_operation(path, method, raw, &schemas));
            }
        }
        Ok(Registry { ops })
    }

    pub fn get(&self, id: &str) -> Option<&Operation> {
        self.ops.iter().find(|o| o.id == id)
    }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Follows a `#/components/schemas/X` reference once; anything else is returned as is.
fn deref<'a>(schema: &'a Value, schemas: &'a Map<String, Value>) -> &'a Value {
    schema
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|r| r.rsplit('/').next())
        .and_then(|name| schemas.get(name))
        .unwrap_or(schema)
}

fn kind_of(schema: &Value, schemas: &Map<String, Value>) -> ParamKind {
    let s = deref(schema, schemas);
    if let Some(values) = s.get("enum").and_then(Value::as_array) {
        let values: Vec<String> = values
            .iter()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        if !values.is_empty() {
            return ParamKind::Enum(values);
        }
    }
    match s.get("type").and_then(Value::as_str) {
        Some("string") => ParamKind::String,
        Some("integer") => ParamKind::Integer,
        Some("number") => ParamKind::Number,
        Some("boolean") => ParamKind::Boolean,
        Some("array") => {
            let items = s.get("items").cloned().unwrap_or(Value::Null);
            ParamKind::Array(Box::new(kind_of(&items, schemas)))
        }
        _ => ParamKind::Object,
    }
}

/// Top-level properties of a body schema, merging `allOf` members.
fn body_fields(schema: &Value, schemas: &Map<String, Value>) -> Vec<BodyField> {
    let s = deref(schema, schemas);
    let mut parts: Vec<&Value> = vec![s];
    if let Some(all) = s.get("allOf").and_then(Value::as_array) {
        parts.extend(all.iter().map(|m| deref(m, schemas)));
    }
    let mut fields: Vec<BodyField> = Vec::new();
    for part in parts {
        let required: Vec<&str> = part
            .get("required")
            .and_then(Value::as_array)
            .map(|r| r.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let Some(props) = part.get("properties").and_then(Value::as_object) else {
            continue;
        };
        for (name, prop) in props {
            let field = BodyField {
                name: name.clone(),
                required: required.contains(&name.as_str()),
                kind: kind_of(prop, schemas),
                description: text(prop, "description")
                    .or_else(|| text(deref(prop, schemas), "description")),
            };
            match fields.iter_mut().find(|f| f.name == *name) {
                Some(existing) => *existing = field,
                None => fields.push(field),
            }
        }
    }
    fields
}

fn parse_operation(
    path: &str,
    method: Method,
    raw: &Value,
    schemas: &Map<String, Value>,
) -> Operation {
    let params = raw
        .get("parameters")
        .and_then(Value::as_array)
        .map(|ps| {
            ps.iter()
                .filter_map(|p| {
                    let location = match p.get("in").and_then(Value::as_str)? {
                        "path" => ParamIn::Path,
                        "query" => ParamIn::Query,
                        _ => return None,
                    };
                    let schema = p.get("schema").cloned().unwrap_or(Value::Null);
                    Some(Param {
                        name: p.get("name").and_then(Value::as_str)?.to_string(),
                        location,
                        required: location == ParamIn::Path
                            || p.get("required").and_then(Value::as_bool).unwrap_or(false),
                        kind: kind_of(&schema, schemas),
                        description: text(p, "description"),
                        default: schema.get("default").cloned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let request_body = raw.get("requestBody");
    let body = request_body
        .and_then(|b| b.pointer("/content/application~1json/schema"))
        .map(|s| body_fields(s, schemas));
    Operation {
        id: text(raw, "operationId").unwrap_or_else(|| format!("{} {path}", method.as_str())),
        tags: raw
            .get("tags")
            .and_then(Value::as_array)
            .map(|t| {
                t.iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        method,
        path: path.to_string(),
        summary: text(raw, "summary").unwrap_or_default(),
        description: text(raw, "description"),
        params,
        body,
        body_required: request_body
            .and_then(|b| b.get("required"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg() -> &'static Registry {
        Registry::load()
    }

    #[test]
    fn loads_all_141_operations() {
        let r = reg();
        assert_eq!(r.ops.len(), 141);
        let mut ids: Vec<&str> = r.ops.iter().map(|o| o.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 141, "operation ids are unique");
    }

    #[test]
    fn list_project_errors_params() {
        let op = reg().get("listProjectErrors").unwrap();
        assert_eq!(op.method, Method::Get);
        assert_eq!(op.path, "/projects/{project_id}/errors");
        let pid = op.param("project_id").unwrap();
        assert_eq!(pid.location, ParamIn::Path);
        assert!(pid.required);
        assert_eq!(
            op.param("sort").unwrap().kind,
            ParamKind::Enum(
                ["last_seen", "first_seen", "users", "events", "unsorted"]
                    .map(String::from)
                    .to_vec()
            )
        );
        assert_eq!(op.param("filters").unwrap().kind, ParamKind::Object);
        assert_eq!(op.summary, "List the Errors on a Project");
    }

    #[test]
    fn update_error_body_has_operation_enum() {
        let op = reg().get("updateErrorOnProject").unwrap();
        let body = op.body.as_ref().unwrap();
        let operation = body.iter().find(|f| f.name == "operation").unwrap();
        let ParamKind::Enum(values) = &operation.kind else {
            panic!("operation is {:?}", operation.kind)
        };
        for v in ["fix", "snooze", "delete"] {
            assert!(values.iter().any(|x| x == v), "{v}");
        }
        let reopen = body.iter().find(|f| f.name == "reopen_rules").unwrap();
        assert_eq!(reopen.kind, ParamKind::Object);
        assert!(op.body_required);
    }

    #[test]
    fn get_organization_projects_has_two_tags() {
        let op = reg().get("getOrganizationProjects").unwrap();
        assert_eq!(op.tags.len(), 2);
    }

    #[test]
    fn bad_json_is_an_error_not_a_panic() {
        assert!(Registry::parse("{").is_err());
    }
}
