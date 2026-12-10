//! How spec operations and their parameters are named on the command line.

use crate::spec::{Operation, Registry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Path,
    Query,
    Body,
}

/// Flags bgsng defines itself; a spec parameter never takes one of these names.
pub const RESERVED_FLAGS: &[&str] = &[
    "json", "all", "limit", "per-page", "dry-run", "yes", "verbose", "base-url", "query", "body",
    "filter", "help", "version",
];

/// Shorter names for common operations. Every other operation is its operationId in
/// kebab-case.
const OVERRIDES: &[(&str, &str)] = &[
    ("listProjectErrors", "list"),
    ("viewErrorOnProject", "show"),
    ("updateErrorOnProject", "update"),
    ("deleteErrorOnProject", "delete"),
    ("listEventsOnError", "events"),
    ("viewEventById", "event"),
    ("listCommentsOnError", "comments"),
    ("createCommentOnError", "comment"),
    ("getProject", "show"),
    ("updateProject", "update"),
    ("getOrganizationProjects", "list"),
    ("listUserOrganizations", "organizations"),
    ("getOrganizationById", "show"),
];

pub fn kebab(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    let mut prev_lower = false;
    for c in s.chars() {
        if c == '_' || c == ' ' || c == '-' {
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
            prev_lower = false;
        } else if c.is_ascii_uppercase() {
            if prev_lower && !out.ends_with('-') {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
            prev_lower = false;
        } else {
            out.push(c);
            prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        }
    }
    out
}

const CURRENT_USER: &str = "Current User";

/// The group an operation lives in: its first tag that is not Current User, so an
/// operation filed under both lands with the resource it acts on.
pub fn group_of(op: &Operation) -> String {
    let tag = op
        .tags
        .iter()
        .find(|t| t.as_str() != CURRENT_USER)
        .or(op.tags.first())
        .map(String::as_str)
        .unwrap_or("other");
    kebab(tag)
}

/// The other groups an operation is also listed under.
pub fn alias_groups(op: &Operation) -> Vec<String> {
    let home = group_of(op);
    let mut out: Vec<String> = op
        .tags
        .iter()
        .map(|t| kebab(t))
        .filter(|g| *g != home)
        .collect();
    out.dedup();
    out
}

pub fn command_name(op: &Operation) -> String {
    OVERRIDES
        .iter()
        .find(|(id, _)| *id == op.id)
        .map(|(_, name)| name.to_string())
        .unwrap_or_else(|| kebab(&op.id))
}

/// The flag for a path or query parameter or a body field of `op`. Reserved names and
/// a body field that repeats a parameter's name get a prefix saying where they go;
/// a spec per_page is the global --per-page.
pub fn flag_name(op: &Operation, name: &str, origin: Origin) -> String {
    let k = kebab(name);
    match origin {
        Origin::Path => k,
        Origin::Query if name == "per_page" => "per-page".into(),
        Origin::Query if RESERVED_FLAGS.contains(&k.as_str()) => format!("query-{k}"),
        Origin::Query => k,
        Origin::Body => {
            let clashes_with_param = op.params.iter().any(|p| {
                let origin = match p.location {
                    crate::spec::ParamIn::Path => Origin::Path,
                    crate::spec::ParamIn::Query => Origin::Query,
                };
                flag_name(op, &p.name, origin) == k
            });
            if clashes_with_param || RESERVED_FLAGS.contains(&k.as_str()) {
                format!("body-{k}")
            } else {
                k
            }
        }
    }
}

/// Every group name, in display order.
pub fn groups(reg: &Registry) -> Vec<String> {
    let mut gs: Vec<String> = reg.ops.iter().map(group_of).collect();
    gs.sort();
    gs.dedup();
    gs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::Registry;
    use std::collections::{HashMap, HashSet};

    fn op(id: &str) -> &'static Operation {
        Registry::load().get(id).unwrap()
    }

    #[test]
    fn kebab_handles_camel_and_snake() {
        assert_eq!(kebab("startIndex"), "start-index");
        assert_eq!(kebab("project_id"), "project-id");
        assert_eq!(kebab("Current User"), "current-user");
        assert_eq!(
            kebab("getBucketedAndUnbucketedTrendsOnError"),
            "get-bucketed-and-unbucketed-trends-on-error"
        );
        assert_eq!(kebab("event.since"), "event.since");
    }

    #[test]
    fn groups_are_the_six_tags() {
        assert_eq!(
            groups(Registry::load()),
            [
                "current-user",
                "errors",
                "integrations",
                "organizations",
                "projects",
                "scim"
            ]
        );
        assert_eq!(group_of(op("getOrganizationProjects")), "projects");
        assert_eq!(
            alias_groups(op("getOrganizationProjects")),
            ["current-user"]
        );
    }

    #[test]
    fn every_operation_reachable_without_collisions() {
        let reg = Registry::load();
        let mut seen: HashMap<(String, String), &str> = HashMap::new();
        for o in &reg.ops {
            let mut groups = vec![group_of(o)];
            groups.extend(alias_groups(o));
            for g in groups {
                let key = (g, command_name(o));
                if let Some(prev) = seen.insert(key.clone(), &o.id) {
                    panic!("{key:?} is both {prev} and {}", o.id);
                }
            }
        }
        assert!(seen.len() >= 141);
    }

    #[test]
    fn overrides_apply() {
        assert_eq!(command_name(op("listProjectErrors")), "list");
        assert_eq!(group_of(op("listProjectErrors")), "errors");
        assert_eq!(
            command_name(op("getBucketedAndUnbucketedTrendsOnError")),
            "get-bucketed-and-unbucketed-trends-on-error"
        );
    }

    #[test]
    fn flag_rules() {
        let scim = op("listScimCollaborators");
        assert_eq!(flag_name(scim, "filter", Origin::Query), "query-filter");
        assert_eq!(flag_name(scim, "startIndex", Origin::Query), "start-index");
        assert_eq!(
            flag_name(scim, "organization_id", Origin::Path),
            "organization-id"
        );
        assert_eq!(
            flag_name(op("updateScimCollaborator"), "id", Origin::Body),
            "body-id"
        );
        assert_eq!(
            flag_name(op("listProjectErrors"), "per_page", Origin::Query),
            "per-page"
        );
        assert_eq!(
            flag_name(op("updateErrorOnProject"), "operation", Origin::Body),
            "operation"
        );
    }

    #[test]
    fn no_operation_has_two_flags_with_one_name() {
        for o in &Registry::load().ops {
            let mut names = HashSet::new();
            for p in &o.params {
                let origin = match p.location {
                    crate::spec::ParamIn::Path => Origin::Path,
                    crate::spec::ParamIn::Query => Origin::Query,
                };
                let n = flag_name(o, &p.name, origin);
                if n != "per-page" {
                    assert!(!RESERVED_FLAGS.contains(&n.as_str()), "{} {n}", o.id);
                }
                assert!(names.insert(n.clone()), "{} repeats {n}", o.id);
            }
            for f in o.body.iter().flatten() {
                let n = flag_name(o, &f.name, Origin::Body);
                assert!(!RESERVED_FLAGS.contains(&n.as_str()), "{} {n}", o.id);
                assert!(names.insert(n.clone()), "{} repeats {n}", o.id);
            }
        }
    }
}
