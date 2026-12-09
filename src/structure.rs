//! JSON structure extraction and deterministic structural diffs.
//!
//! A structure maps every path in a document to the set of JSON types seen
//! at that path. Values are never kept. Array elements share one path
//! (`$.items[]`), so the element types of an array, and the fields of all
//! object elements, are merged. Paths are kept in a sorted map, which makes
//! every diff and every rendering independent of key order in the response.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Paths beyond this nesting depth are not descended into.
pub const MAX_DEPTH: usize = 64;
/// At most this many distinct paths are recorded per endpoint.
pub const MAX_PATHS: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonType {
    Null,
    Boolean,
    Number,
    String,
    Array,
    Object,
}

impl JsonType {
    fn of(value: &Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(_) => Self::Boolean,
            Value::Number(_) => Self::Number,
            Value::String(_) => Self::String,
            Value::Array(_) => Self::Array,
            Value::Object(_) => Self::Object,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Boolean => "boolean",
            Self::Number => "number",
            Self::String => "string",
            Self::Array => "array",
            Self::Object => "object",
        }
    }
}

/// A set of JSON types, displayed as `null|string`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TypeSet(pub BTreeSet<JsonType>);

impl fmt::Display for TypeSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.0.iter().map(|t| t.name()).collect();
        f.write_str(&names.join("|"))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Structure {
    pub paths: BTreeMap<String, TypeSet>,
    /// Set when [`MAX_DEPTH`] or [`MAX_PATHS`] cut the structure short.
    #[serde(default)]
    pub truncated: bool,
}

impl Structure {
    pub fn from_value(value: &Value) -> Self {
        let mut structure = Self::default();
        structure.walk(value, "$".to_owned(), 0);
        structure
    }

    fn walk(&mut self, value: &Value, path: String, depth: usize) {
        if !self.paths.contains_key(&path) && self.paths.len() >= MAX_PATHS {
            self.truncated = true;
            return;
        }
        self.paths
            .entry(path.clone())
            .or_default()
            .0
            .insert(JsonType::of(value));
        let has_children = match value {
            Value::Object(map) => !map.is_empty(),
            Value::Array(items) => !items.is_empty(),
            _ => false,
        };
        if has_children && depth >= MAX_DEPTH {
            self.truncated = true;
            return;
        }
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    self.walk(child, child_path(&path, key), depth + 1);
                }
            }
            Value::Array(items) => {
                let element_path = format!("{path}[]");
                for item in items {
                    self.walk(item, element_path.clone(), depth + 1);
                }
            }
            _ => {}
        }
    }

    /// Union of both structures, as if every document had been walked into
    /// one structure.
    pub fn merge(&mut self, other: &Structure) {
        for (path, types) in &other.paths {
            if !self.paths.contains_key(path) && self.paths.len() >= MAX_PATHS {
                self.truncated = true;
                continue;
            }
            self.paths
                .entry(path.clone())
                .or_default()
                .0
                .extend(types.0.iter().copied());
        }
        self.truncated |= other.truncated;
    }

    /// Whether `path` lies inside an array that was empty in every sample of
    /// this structure, so its element types were never observed.
    fn unobserved(&self, path: &str) -> bool {
        let mut search_from = 0;
        while let Some(offset) = path[search_from..].find("[]") {
            let end = search_from + offset;
            let array_path = &path[..end];
            let element_path = &path[..end + 2];
            let is_array = self
                .paths
                .get(array_path)
                .is_some_and(|types| types.0.contains(&JsonType::Array));
            if is_array && !self.paths.contains_key(element_path) {
                return true;
            }
            search_from = end + 2;
        }
        false
    }
}

/// `$.name` for plain keys, `$["odd key"]` (JSON string escaping) otherwise,
/// so keys can never be confused with path syntax or carry control
/// characters into a report.
pub fn child_path(parent: &str, key: &str) -> String {
    let plain = key
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if plain {
        format!("{parent}.{key}")
    } else {
        let quoted = serde_json::to_string(key).unwrap_or_else(|_| "\"?\"".to_owned());
        format!("{parent}[{quoted}]")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PathTypes {
    pub path: String,
    pub types: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct TypeChange {
    pub path: String,
    pub baseline: String,
    pub candidate: String,
}

/// Structural differences, each list sorted by path.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct StructureDiff {
    pub added: Vec<PathTypes>,
    pub removed: Vec<PathTypes>,
    pub changed: Vec<TypeChange>,
    /// Paths present on one side only because the enclosing array was empty
    /// on the other side; their presence cannot be compared.
    pub unobserved: Vec<PathTypes>,
}

impl StructureDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

pub fn diff(baseline: &Structure, candidate: &Structure) -> StructureDiff {
    let mut result = StructureDiff::default();
    for (path, types) in &baseline.paths {
        match candidate.paths.get(path) {
            None if candidate.unobserved(path) => result.unobserved.push(PathTypes {
                path: path.clone(),
                types: types.to_string(),
            }),
            None => result.removed.push(PathTypes {
                path: path.clone(),
                types: types.to_string(),
            }),
            Some(other) if other != types => result.changed.push(TypeChange {
                path: path.clone(),
                baseline: types.to_string(),
                candidate: other.to_string(),
            }),
            Some(_) => {}
        }
    }
    for (path, types) in &candidate.paths {
        if baseline.paths.contains_key(path) {
            continue;
        }
        let entry = PathTypes {
            path: path.clone(),
            types: types.to_string(),
        };
        if baseline.unobserved(path) {
            result.unobserved.push(entry);
        } else {
            result.added.push(entry);
        }
    }
    result.unobserved.sort_by(|a, b| a.path.cmp(&b.path));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn structure(value: Value) -> Structure {
        Structure::from_value(&value)
    }

    fn paths(s: &Structure) -> Vec<String> {
        s.paths.iter().map(|(p, t)| format!("{p}: {t}")).collect()
    }

    #[test]
    fn paths_are_sorted_and_array_elements_merged() {
        let s = structure(json!({
            "users": [
                {"id": 1, "name": "Ada", "tags": ["a"]},
                {"id": "2", "name": null, "email": "x@example.test"}
            ],
            "total": 2
        }));
        assert_eq!(
            paths(&s),
            vec![
                "$: object",
                "$.total: number",
                "$.users: array",
                "$.users[]: object",
                "$.users[].email: string",
                "$.users[].id: number|string",
                "$.users[].name: null|string",
                "$.users[].tags: array",
                "$.users[].tags[]: string",
            ]
        );
        assert!(!s.truncated);
    }

    #[test]
    fn unusual_keys_are_quoted_and_escaped() {
        let s = structure(
            json!({"a.b": 1, "x y": 2, "\u{1b}[31m": 3, "": 4, "_ok-key9": 5, "9lives": 6}),
        );
        let keys: Vec<&String> = s.paths.keys().collect();
        assert_eq!(
            keys,
            vec![
                "$",
                "$._ok-key9",
                "$[\"\"]",
                "$[\"9lives\"]",
                "$[\"\\u001b[31m\"]",
                "$[\"a.b\"]",
                "$[\"x y\"]",
            ]
        );
        assert!(s.paths.keys().all(|k| !k.chars().any(char::is_control)));
    }

    #[test]
    fn key_order_does_not_matter() {
        let a: Value = serde_json::from_str(r#"{"b": {"y": 1, "x": [true]}, "a": null}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"a": null, "b": {"x": [false], "y": 2}}"#).unwrap();
        assert_eq!(Structure::from_value(&a), Structure::from_value(&b));
    }

    #[test]
    fn diff_reports_added_removed_and_changed_in_path_order() {
        let base =
            structure(json!({"users": [{"id": 1, "active": true, "name": "a"}], "total": 1}));
        let cand = structure(
            json!({"users": [{"id": "u1", "name": null, "roles": ["admin"]}], "total": 1, "next": null}),
        );
        let d = diff(&base, &cand);
        assert_eq!(
            d.added,
            vec![
                PathTypes {
                    path: "$.next".into(),
                    types: "null".into()
                },
                PathTypes {
                    path: "$.users[].roles".into(),
                    types: "array".into()
                },
                PathTypes {
                    path: "$.users[].roles[]".into(),
                    types: "string".into()
                },
            ]
        );
        assert_eq!(
            d.removed,
            vec![PathTypes {
                path: "$.users[].active".into(),
                types: "boolean".into()
            }]
        );
        assert_eq!(
            d.changed,
            vec![
                TypeChange {
                    path: "$.users[].id".into(),
                    baseline: "number".into(),
                    candidate: "string".into()
                },
                TypeChange {
                    path: "$.users[].name".into(),
                    baseline: "string".into(),
                    candidate: "null".into()
                },
            ]
        );
        assert!(d.unobserved.is_empty());
        assert!(!d.is_empty());
        assert!(diff(&base, &base).is_empty());
    }

    #[test]
    fn root_type_change() {
        let d = diff(&structure(json!({"a": 1})), &structure(json!([1])));
        assert_eq!(d.changed[0].path, "$");
        assert_eq!(d.removed[0].path, "$.a");
        assert_eq!(d.added[0].path, "$[]");
    }

    #[test]
    fn empty_arrays_make_element_paths_unobserved_not_removed() {
        let base = structure(json!({"items": [{"id": 1, "tags": ["x"]}]}));
        let cand = structure(json!({"items": []}));
        let d = diff(&base, &cand);
        assert!(d.removed.is_empty(), "{d:?}");
        let unobserved: Vec<&str> = d.unobserved.iter().map(|p| p.path.as_str()).collect();
        assert_eq!(
            unobserved,
            vec![
                "$.items[]",
                "$.items[].id",
                "$.items[].tags",
                "$.items[].tags[]"
            ]
        );
        // And the other way round.
        let d = diff(&cand, &base);
        assert!(d.added.is_empty(), "{d:?}");
        assert_eq!(d.unobserved.len(), 4);
    }

    #[test]
    fn merge_is_a_union() {
        let mut a = structure(json!({"x": 1}));
        a.merge(&structure(json!({"x": "s", "y": true})));
        assert_eq!(
            paths(&a),
            vec!["$: object", "$.x: number|string", "$.y: boolean"]
        );
    }

    #[test]
    fn depth_and_path_limits_truncate() {
        let mut deep = json!(1);
        for _ in 0..(MAX_DEPTH + 5) {
            deep = json!({ "a": deep });
        }
        let s = Structure::from_value(&deep);
        assert!(s.truncated);
        assert_eq!(s.paths.len(), MAX_DEPTH + 1);

        let wide: serde_json::Map<String, Value> = (0..MAX_PATHS + 10)
            .map(|i| (format!("k{i}"), json!(i)))
            .collect();
        let s = Structure::from_value(&Value::Object(wide));
        assert!(s.truncated);
        assert_eq!(s.paths.len(), MAX_PATHS);
    }

    #[test]
    fn structure_round_trips_through_json() {
        let s = structure(json!({"a": [1, null]}));
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(
            text,
            r#"{"paths":{"$":["object"],"$.a":["array"],"$.a[]":["null","number"]},"truncated":false}"#
        );
        assert_eq!(serde_json::from_str::<Structure>(&text).unwrap(), s);
    }
}
