//! Redaction of credentials and other secrets in everything the tool writes.
//!
//! Two layers work together:
//!
//! 1. Values are never written in the first place: request header values,
//!    request bodies and response bodies (unless explicitly opted in) are not
//!    part of any report or baseline, and URLs are displayed without user
//!    info and with sensitive query parameter values replaced.
//! 2. Every secret value the tool knows about (sensitive header values and
//!    every value substituted from an environment variable) is registered
//!    with the [`Redactor`], and every string written to stdout, stderr or a
//!    file passes through [`Redactor::scrub`] as a final safety net.

use reqwest::Url;
use serde_json::Value;

pub const REDACTED: &str = "[REDACTED]";

/// Header names that always carry credentials.
const SENSITIVE_NAMES: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "cookie2",
    "set-cookie",
];

/// Case-insensitive substrings that mark a header, query parameter or JSON
/// key name as sensitive.
const SENSITIVE_PARTS: &[&str] = &[
    "auth",
    "token",
    "secret",
    "password",
    "passwd",
    "key",
    "session",
    "cookie",
    "credential",
    "signature",
    "private",
];

/// Secrets shorter than this are not scrubbed from free text, because doing
/// so would mangle unrelated output. They are still never written directly.
pub const MIN_SECRET_LEN: usize = 4;

#[derive(Clone, Debug, Default)]
pub struct Redactor {
    extra_parts: Vec<String>,
    secrets: Vec<String>,
}

impl Redactor {
    /// A redactor that also treats names containing any of `names`
    /// (case-insensitive) as sensitive.
    pub fn with_extra_names(names: &[String]) -> Self {
        let extra_parts = names
            .iter()
            .map(|name| name.trim().to_ascii_lowercase())
            .filter(|name| !name.is_empty())
            .collect();
        Self {
            extra_parts,
            secrets: Vec::new(),
        }
    }

    /// Whether a header, query parameter or JSON key name is sensitive.
    pub fn is_sensitive_name(&self, name: &str) -> bool {
        let lower = name.trim().to_ascii_lowercase();
        SENSITIVE_NAMES.contains(&lower.as_str())
            || SENSITIVE_PARTS.iter().any(|part| lower.contains(part))
            || self
                .extra_parts
                .iter()
                .any(|part| lower.contains(part.as_str()))
    }

    /// Register a secret value so that it is scrubbed from all output.
    ///
    /// Besides the whole value, the credential part of `Scheme credential`
    /// values and the values of `name=value` pairs (cookies) are registered,
    /// each also in its JSON-escaped form.
    pub fn add_secret(&mut self, value: &str) {
        let value = value.trim();
        let mut candidates = vec![value.to_owned()];
        if let Some((_, rest)) = value.split_once(char::is_whitespace) {
            candidates.push(rest.trim().to_owned());
        }
        for pair in value.split(';') {
            if let Some((_, pair_value)) = pair.split_once('=') {
                candidates.push(pair_value.trim().to_owned());
            }
        }
        for candidate in candidates {
            if candidate.chars().count() < MIN_SECRET_LEN {
                continue;
            }
            let escaped = serde_json::to_string(&candidate).unwrap_or_default();
            let escaped = escaped
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or_default()
                .to_owned();
            for form in [candidate, escaped] {
                if form.chars().count() >= MIN_SECRET_LEN && !self.secrets.contains(&form) {
                    self.secrets.push(form);
                }
            }
        }
        // Longest first, so a secret that contains another is replaced whole.
        self.secrets
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    }

    /// Register the user info and sensitive query parameter values of a URL.
    pub fn add_url_secrets(&mut self, url: &Url) {
        if !url.username().is_empty() {
            self.add_secret(&percent_decode(url.username()));
        }
        if let Some(password) = url.password() {
            self.add_secret(&percent_decode(password));
        }
        if let Some(query) = url.query() {
            for pair in query.split('&') {
                if let Some((name, value)) = pair.split_once('=')
                    && self.is_sensitive_name(&percent_decode(name))
                {
                    self.add_secret(value);
                    self.add_secret(&percent_decode(value));
                }
            }
        }
    }

    fn contains_secret(&self, text: &str) -> bool {
        self.secrets
            .iter()
            .any(|secret| text.contains(secret.as_str()))
    }

    /// Replace every registered secret in `text` with `[REDACTED]`.
    pub fn scrub(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for secret in &self.secrets {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), REDACTED);
            }
        }
        out
    }

    /// A URL for display: user info and the values of sensitive query
    /// parameters are replaced, the fragment is dropped and the path is
    /// percent-decoded so registered secrets in it can be scrubbed.
    pub fn url(&self, url: &Url) -> String {
        let mut out = format!("{}://", url.scheme());
        if !url.username().is_empty() || url.password().is_some() {
            out.push_str(REDACTED);
            out.push('@');
        }
        if let Some(host) = url.host_str() {
            out.push_str(host);
        }
        if let Some(port) = url.port() {
            out.push(':');
            out.push_str(&port.to_string());
        }
        out.push_str(&self.path_and_query(url));
        self.scrub(&out)
    }

    /// Path and query of a URL, redacted like [`Redactor::url`].
    pub fn path_and_query(&self, url: &Url) -> String {
        let mut out = percent_decode(url.path());
        if let Some(query) = url.query() {
            out.push('?');
            let pairs: Vec<String> = query
                .split('&')
                .map(|pair| match pair.split_once('=') {
                    Some((name, value))
                        if self.is_sensitive_name(&percent_decode(name))
                            || self.contains_secret(&percent_decode(value)) =>
                    {
                        format!("{name}={REDACTED}")
                    }
                    _ => pair.to_owned(),
                })
                .collect();
            out.push_str(&pairs.join("&"));
        }
        self.scrub(&out)
    }

    /// Replace the values of sensitive keys in a JSON document, recursively.
    pub fn redact_json(&self, value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, child) in map.iter_mut() {
                    if self.is_sensitive_name(key) {
                        *child = Value::String(REDACTED.to_owned());
                    } else {
                        self.redact_json(child);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.redact_json(item)),
            Value::String(text) if self.contains_secret(text) => *text = self.scrub(text),
            _ => {}
        }
    }
}

/// Decode `%XX` escapes; invalid escapes are kept as they are.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(high * 16 + low);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_and_configured_names_are_sensitive() {
        let redactor = Redactor::with_extra_names(&["X-Tenant".to_owned()]);
        for name in [
            "Authorization",
            "proxy-authorization",
            "Cookie",
            "Set-Cookie",
            "X-API-Key",
            "x_api_key",
            "X-Auth-Token",
            "client_secret",
            "password",
            "X-Tenant-Id",
        ] {
            assert!(redactor.is_sensitive_name(name), "{name}");
        }
        for name in ["Accept", "Content-Type", "page", "limit", "User-Agent"] {
            assert!(!redactor.is_sensitive_name(name), "{name}");
        }
    }

    #[test]
    fn scrub_replaces_whole_values_credential_parts_and_json_escapes() {
        let mut redactor = Redactor::default();
        redactor.add_secret("Bearer abc\"def123");
        redactor.add_secret("session=s3cr3t-cookie; theme=dark");
        redactor.add_secret("abc");
        let text = "h=Bearer abc\"def123 t=abc\"def123 j=abc\\\"def123 c=s3cr3t-cookie short=abc";
        let scrubbed = redactor.scrub(text);
        assert!(!scrubbed.contains("def123"), "{scrubbed}");
        assert!(!scrubbed.contains("s3cr3t"), "{scrubbed}");
        // Too short to scrub from free text.
        assert!(scrubbed.ends_with("short=abc"), "{scrubbed}");
    }

    #[test]
    fn urls_hide_user_info_and_sensitive_query_values() {
        let mut redactor = Redactor::default();
        let url = Url::parse(
            "https://user:pa%24%24word@api.example.test:8443/v1/items?page=2&api_key=k3y-value&Token=t0ken#frag",
        )
        .unwrap();
        redactor.add_url_secrets(&url);
        let shown = redactor.url(&url);
        assert_eq!(
            shown,
            "https://[REDACTED]@api.example.test:8443/v1/items?page=2&api_key=[REDACTED]&Token=[REDACTED]"
        );
        assert_eq!(
            redactor.scrub("pa$$word k3y-value"),
            "[REDACTED] [REDACTED]"
        );
    }

    #[test]
    fn registered_secrets_in_paths_and_unnamed_parameters_are_hidden() {
        let mut redactor = Redactor::default();
        redactor.add_secret("my secret/value");
        let url =
            Url::parse("http://localhost/a/my%20secret%2Fvalue/b?q=my%20secret%2Fvalue").unwrap();
        let shown = redactor.url(&url);
        assert_eq!(shown, "http://localhost/a/[REDACTED]/b?q=[REDACTED]");
    }

    #[test]
    fn json_values_under_sensitive_keys_are_redacted() {
        let mut redactor = Redactor::default();
        redactor.add_secret("known-secret-value");
        let mut value = serde_json::json!({
            "user": {"name": "Ada", "password": "hunter22", "api_token": {"nested": 1}},
            "items": [{"session_id": "abc"}, {"note": "has known-secret-value inside"}]
        });
        redactor.redact_json(&mut value);
        assert_eq!(
            value,
            serde_json::json!({
                "user": {"name": "Ada", "password": "[REDACTED]", "api_token": "[REDACTED]"},
                "items": [{"session_id": "[REDACTED]"}, {"note": "has [REDACTED] inside"}]
            })
        );
    }

    #[test]
    fn percent_decoding_keeps_invalid_escapes() {
        assert_eq!(percent_decode("a%20b%2"), "a b%2");
        assert_eq!(percent_decode("%zz%41"), "%zzA");
    }
}
