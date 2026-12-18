//! Exclusion rules: JSON Pointers (RFC 6901) naming structure paths that the
//! comparison skips, for fields whose presence or type is expected to vary
//! between runs (timestamps, generated IDs, dynamic keys).
//!
//! Rules apply to the stored structures (paths and types) of both the
//! baseline and the candidate, right before they are diffed. Snapshots,
//! stored bodies, sizes and timings are never changed, and exclusions are
//! not a redaction mechanism: an excluded field is still measured and still
//! stored wherever it was stored before.
//!
//! Syntax: `/a/b` names the member `b` of the member `a` of the root object,
//! with `~1` for `/` and `~0` for `~` inside a key. One token is special:
//! `*` matches any single segment, either an array element (structures merge
//! all elements of an array into one `[]` path, so array indexes cannot be
//! addressed) or an object member with any key. A rule also excludes
//! everything below the paths it matches.

use serde::Serialize;

use crate::structure::Structure;

/// Longest accepted rule, in bytes.
pub const MAX_RULE_BYTES: usize = 512;
/// Most tokens in one rule; deeper paths are not recorded anyway.
pub const MAX_RULE_TOKENS: usize = crate::structure::MAX_DEPTH;
/// Most rules in one list (`[comparison] exclude` or an endpoint's `exclude`).
pub const MAX_RULES: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Key(String),
    Any,
}

/// One parsed exclusion rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// The rule as written, for reports.
    pub pointer: String,
    tokens: Vec<Token>,
}

impl Rule {
    pub fn parse(pointer: &str) -> Result<Self, String> {
        if pointer.is_empty() {
            return Err(
                "an empty pointer names the whole document, which cannot be excluded".into(),
            );
        }
        if pointer.len() > MAX_RULE_BYTES {
            return Err(format!("a rule is limited to {MAX_RULE_BYTES} bytes"));
        }
        let Some(rest) = pointer.strip_prefix('/') else {
            return Err("a JSON Pointer must start with '/'".into());
        };
        let mut tokens = Vec::new();
        for raw in rest.split('/') {
            if tokens.len() == MAX_RULE_TOKENS {
                return Err(format!("a rule is limited to {MAX_RULE_TOKENS} tokens"));
            }
            if raw == "*" {
                tokens.push(Token::Any);
                continue;
            }
            let mut key = String::with_capacity(raw.len());
            let mut chars = raw.chars();
            while let Some(c) = chars.next() {
                if c != '~' {
                    key.push(c);
                    continue;
                }
                match chars.next() {
                    Some('0') => key.push('~'),
                    Some('1') => key.push('/'),
                    _ => {
                        return Err("'~' must be followed by 0 (for '~') or 1 (for '/')".into());
                    }
                }
            }
            tokens.push(Token::Key(key));
        }
        Ok(Self {
            pointer: pointer.to_owned(),
            tokens,
        })
    }

    /// Whether the rule matches `segments` or one of its ancestors.
    fn matches(&self, segments: &[Segment]) -> bool {
        self.tokens.len() <= segments.len()
            && self
                .tokens
                .iter()
                .zip(segments)
                .all(|(token, segment)| match (token, segment) {
                    (Token::Any, _) => true,
                    (Token::Key(k), Segment::Key(s)) => k == s,
                    (Token::Key(_), Segment::Element) => false,
                })
    }

    /// Whether a token looks like an array index, which rules cannot address.
    fn has_index_token(&self) -> bool {
        self.tokens.iter().any(|t| match t {
            Token::Key(k) => k == "-" || (!k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())),
            Token::Any => false,
        })
    }
}

/// Parse a list of rules, rejecting duplicates and over-long lists.
/// `context` names the list in error messages.
pub fn parse_list(rules: &[String], context: &str) -> Result<Vec<Rule>, String> {
    if rules.len() > MAX_RULES {
        return Err(format!("{context}: at most {MAX_RULES} rules are allowed"));
    }
    let mut parsed: Vec<Rule> = Vec::with_capacity(rules.len());
    for (i, text) in rules.iter().enumerate() {
        let rule = Rule::parse(text).map_err(|e| format!("{context}[{i}] {text:?}: {e}"))?;
        if parsed.iter().any(|r| r.pointer == rule.pointer) {
            return Err(format!("{context}[{i}] {text:?}: duplicate rule"));
        }
        parsed.push(rule);
    }
    Ok(parsed)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Key(String),
    Element,
}

/// Split a structure path (`$.a["b c"][]`) into segments. `None` for text
/// that is not a path this tool writes, such as a hand-edited baseline; such
/// paths are never excluded.
fn segments(path: &str) -> Option<Vec<Segment>> {
    let mut rest = path.strip_prefix('$')?;
    let mut out = Vec::new();
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("[]") {
            out.push(Segment::Element);
            rest = after;
        } else if let Some(after) = rest.strip_prefix('.') {
            let end = after.find(['.', '[']).unwrap_or(after.len());
            if end == 0 {
                return None;
            }
            out.push(Segment::Key(after[..end].to_owned()));
            rest = &after[end..];
        } else {
            // `["key"]`: a JSON string, then ']'.
            let after = rest.strip_prefix("[\"").map(|_| &rest[1..])?;
            let bytes = after.as_bytes();
            let mut i = 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            if i >= bytes.len() || bytes.get(i + 1) != Some(&b']') {
                return None;
            }
            let key: String = serde_json::from_str(&after[..=i]).ok()?;
            out.push(Segment::Key(key));
            rest = &after[i + 2..];
        }
    }
    Some(out)
}

/// How one rule matched an endpoint's structures.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RuleMatch {
    pub rule: String,
    pub baseline_paths: usize,
    pub candidate_paths: usize,
    /// Every excluded path, from either side, sorted and without duplicates.
    pub paths: Vec<String>,
}

impl RuleMatch {
    pub fn matched(&self) -> bool {
        self.baseline_paths > 0 || self.candidate_paths > 0
    }

    /// A hint for an unmatched rule that uses an array index.
    pub fn hint(&self, rule: &Rule) -> Option<&'static str> {
        (!self.matched() && rule.has_index_token())
            .then_some("array indexes are not supported; use * for array elements")
    }
}

/// Remove the paths that any rule matches from `structure`, adding to each
/// rule's count. `side` 0 is the baseline, 1 the candidate.
fn apply(structure: &mut Structure, rules: &[Rule], matches: &mut [RuleMatch], side: usize) {
    structure.paths.retain(|path, _| {
        let Some(segments) = segments(path) else {
            return true;
        };
        let mut excluded = false;
        for (rule, m) in rules.iter().zip(matches.iter_mut()) {
            if rule.matches(&segments) {
                excluded = true;
                if side == 0 {
                    m.baseline_paths += 1;
                } else {
                    m.candidate_paths += 1;
                }
                m.paths.push(path.clone());
            }
        }
        !excluded
    });
}

/// Copies of both structures without the excluded paths, and how each rule
/// matched, in rule order.
pub fn exclude(
    baseline: &Structure,
    candidate: &Structure,
    rules: &[Rule],
) -> (Structure, Structure, Vec<RuleMatch>) {
    let mut b = baseline.clone();
    let mut c = candidate.clone();
    let mut matches: Vec<RuleMatch> = rules
        .iter()
        .map(|r| RuleMatch {
            rule: r.pointer.clone(),
            baseline_paths: 0,
            candidate_paths: 0,
            paths: Vec::new(),
        })
        .collect();
    if !rules.is_empty() {
        apply(&mut b, rules, &mut matches, 0);
        apply(&mut c, rules, &mut matches, 1);
        for m in &mut matches {
            m.paths.sort();
            m.paths.dedup();
        }
    }
    (b, c, matches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn structure(value: serde_json::Value) -> Structure {
        Structure::from_value(&value)
    }

    fn rules(texts: &[&str]) -> Vec<Rule> {
        let owned: Vec<String> = texts.iter().map(|t| (*t).to_owned()).collect();
        parse_list(&owned, "exclude").unwrap()
    }

    fn keys(s: &Structure) -> Vec<&str> {
        s.paths.keys().map(String::as_str).collect()
    }

    #[test]
    fn parses_pointers_with_escapes_and_wildcards() {
        let rule = Rule::parse("/a~1b/*/c~0d/").unwrap();
        assert_eq!(
            rule.tokens,
            vec![
                Token::Key("a/b".into()),
                Token::Any,
                Token::Key("c~d".into()),
                Token::Key(String::new()),
            ]
        );
        assert_eq!(rule.pointer, "/a~1b/*/c~0d/");
        // ~01 is "~1" literally, not "/": unescaping is left to right once.
        assert_eq!(
            Rule::parse("/~01").unwrap().tokens,
            vec![Token::Key("~1".into())]
        );
        // "*" only as a whole token is a wildcard.
        assert_eq!(
            Rule::parse("/a*").unwrap().tokens,
            vec![Token::Key("a*".into())]
        );
    }

    #[test]
    fn rejects_malformed_rules() {
        for (text, expected) in [
            ("", "whole document"),
            ("a/b", "start with '/'"),
            ("/a~2", "'~' must be followed"),
            ("/a~", "'~' must be followed"),
        ] {
            let err = Rule::parse(text).unwrap_err();
            assert!(err.contains(expected), "{text:?}: {err}");
        }
        let long = format!("/{}", "a".repeat(MAX_RULE_BYTES));
        assert!(Rule::parse(&long).unwrap_err().contains("bytes"));
        let deep = "/a".repeat(MAX_RULE_TOKENS + 1);
        assert!(Rule::parse(&deep).unwrap_err().contains("tokens"));
        assert!(Rule::parse(&"/a".repeat(MAX_RULE_TOKENS)).is_ok());

        let dup = vec!["/a".to_owned(), "/b".to_owned(), "/a".to_owned()];
        let err = parse_list(&dup, "comparison.exclude").unwrap_err();
        assert_eq!(err, "comparison.exclude[2] \"/a\": duplicate rule");
        let many: Vec<String> = (0..=MAX_RULES).map(|i| format!("/k{i}")).collect();
        assert!(parse_list(&many, "x").unwrap_err().contains("at most"));
    }

    #[test]
    fn splits_structure_paths() {
        assert_eq!(segments("$"), Some(vec![]));
        assert_eq!(
            segments(r#"$.a[]["b.c"][]._x-1["q\"]\\"]"#),
            Some(vec![
                Segment::Key("a".into()),
                Segment::Element,
                Segment::Key("b.c".into()),
                Segment::Element,
                Segment::Key("_x-1".into()),
                Segment::Key("q\"]\\".into()),
            ])
        );
        for bad in ["a", "$.", "$..a", "$[x]", "$[\"open", "$[\"a\"", "$x"] {
            assert_eq!(segments(bad), None, "{bad}");
        }
        // Every path the structure writes splits back into its keys.
        let s = structure(json!({"a.b": {"x y": [{"\u{1b}": 1, "": 2}]}, "9": 3}));
        for path in s.paths.keys() {
            assert!(segments(path).is_some(), "{path}");
        }
    }

    #[test]
    fn excludes_nested_fields_and_their_descendants() {
        let base = structure(
            json!({"meta": {"generated_at": "t", "request_id": "r"}, "items": [{"id": 1}]}),
        );
        let cand = structure(json!({"meta": {"generated_at": null}, "items": [{"id": 1}]}));
        let r = rules(&["/meta/generated_at", "/meta/request_id", "/item"]);
        let (b, c, matches) = exclude(&base, &cand, &r);
        assert_eq!(
            keys(&b),
            vec!["$", "$.items", "$.items[]", "$.items[].id", "$.meta"]
        );
        assert_eq!(keys(&b), keys(&c));
        assert_eq!(
            matches[0],
            RuleMatch {
                rule: "/meta/generated_at".into(),
                baseline_paths: 1,
                candidate_paths: 1,
                paths: vec!["$.meta.generated_at".into()],
            }
        );
        assert_eq!(
            (matches[1].baseline_paths, matches[1].candidate_paths),
            (1, 0)
        );
        // A rule matches whole segments only: /item is not a prefix of $.items.
        assert!(!matches[2].matched());

        let (b, _, matches) = exclude(&base, &cand, &rules(&["/meta"]));
        assert_eq!(keys(&b), vec!["$", "$.items", "$.items[]", "$.items[].id"]);
        assert_eq!(matches[0].baseline_paths, 3);
    }

    #[test]
    fn wildcard_matches_array_elements_and_dynamic_keys() {
        let base = structure(json!({
            "users": [{"id": 1, "last_login": "t", "tags": [{"at": "t"}]}],
            "sessions": {"a1": {"user": 1}, "b2": {"user": 2}}
        }));
        let cand = structure(json!({
            "users": [{"id": 1, "last_login": null, "tags": [{"at": 5}]}],
            "sessions": {"c3": {"user": 3}}
        }));
        let r = rules(&["/users/*/last_login", "/users/*/tags/*/at", "/sessions/*"]);
        let (b, c, matches) = exclude(&base, &cand, &r);
        assert_eq!(keys(&b), keys(&c));
        assert_eq!(
            keys(&b),
            vec![
                "$",
                "$.sessions",
                "$.users",
                "$.users[]",
                "$.users[].id",
                "$.users[].tags",
                "$.users[].tags[]"
            ]
        );
        assert_eq!(matches[2].baseline_paths, 4);
        assert_eq!(matches[2].candidate_paths, 2);
        assert_eq!(
            matches[2].paths,
            vec![
                "$.sessions.a1",
                "$.sessions.a1.user",
                "$.sessions.b2",
                "$.sessions.b2.user",
                "$.sessions.c3",
                "$.sessions.c3.user"
            ]
        );
        assert!(crate::structure::diff(&b, &c).is_empty());
    }

    #[test]
    fn keys_that_need_quoting_and_escaped_pointer_tokens() {
        let s = structure(json!({"a/b": 1, "c~d": 2, "x y": {"*": 3}, "0": 4}));
        let r = rules(&["/a~1b", "/c~0d", "/x y/*", "/0"]);
        let (b, _, matches) = exclude(&s, &s, &r);
        assert_eq!(keys(&b), vec!["$", "$[\"x y\"]"]);
        assert!(matches.iter().all(RuleMatch::matched));
    }

    #[test]
    fn array_indexes_do_not_match_and_get_a_hint() {
        let s = structure(json!({"items": [{"id": 1}]}));
        let r = rules(&["/items/0/id", "/items/-", "/nothing"]);
        let (b, _, matches) = exclude(&s, &s, &r);
        assert_eq!(b, s);
        assert_eq!(
            matches[0].hint(&r[0]),
            Some("array indexes are not supported; use * for array elements")
        );
        assert!(matches[1].hint(&r[1]).is_some());
        assert_eq!(matches[2].hint(&r[2]), None);
        assert!(!matches.iter().any(RuleMatch::matched));
    }

    #[test]
    fn no_rules_change_nothing_and_results_are_deterministic() {
        let s = structure(json!({"a": [1, "x"], "b": {"c": null}}));
        let (b, c, matches) = exclude(&s, &s, &[]);
        assert_eq!((b.clone(), c), (s.clone(), s.clone()));
        assert!(matches.is_empty());
        let r = rules(&["/b/*", "/a/*", "/b"]);
        let first = exclude(&s, &s, &r);
        for _ in 0..3 {
            assert_eq!(exclude(&s, &s, &r).2, first.2);
        }
        // Overlapping rules each count the paths they match.
        assert_eq!(first.2[0].baseline_paths, 1);
        assert_eq!(first.2[2].baseline_paths, 2);
    }

    #[test]
    fn unparseable_paths_are_kept() {
        let mut s = structure(json!({"a": 1}));
        s.paths.insert("not a path".into(), s.paths["$.a"].clone());
        let (b, _, _) = exclude(&s, &s, &rules(&["/*"]));
        assert_eq!(keys(&b), vec!["$", "not a path"]);
    }
}
