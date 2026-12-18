//! Config file parsing and resolution into a request plan.
//!
//! Parsing ([`parse`]) only checks the file itself. Resolution ([`resolve`])
//! picks a target, substitutes environment variables, builds headers,
//! registers every secret with the [`Redactor`] and enforces the
//! side-effect rules. Nothing here sends a request.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url};
use serde::Deserialize;

use crate::exclude::{self, Rule};
use crate::redact::Redactor;
use crate::thresholds::{ThresholdOverrides, Thresholds};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile {
    #[serde(default)]
    pub settings: SettingsFile,
    /// Named base URLs, such as `v1 = "http://localhost:8080"`.
    #[serde(default)]
    pub targets: BTreeMap<String, String>,
    /// Headers sent to every endpoint; endpoint headers override them.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub thresholds: ThresholdOverrides,
    #[serde(default)]
    pub comparison: ComparisonFile,
    #[serde(default)]
    pub redaction: RedactionFile,
    #[serde(default)]
    pub endpoints: Vec<EndpointFile>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsFile {
    pub samples: Option<u32>,
    pub warmup: Option<u32>,
    pub connect_timeout_ms: Option<u64>,
    pub timeout_ms: Option<u64>,
    pub max_response_bytes: Option<u64>,
    pub max_redirects: Option<u32>,
    pub use_env_proxy: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComparisonFile {
    /// JSON Pointers of structure paths that every endpoint's comparison
    /// skips; see [`crate::exclude`].
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedactionFile {
    /// Extra case-insensitive name fragments treated as sensitive in header
    /// names, query parameter names and stored JSON keys.
    #[serde(default)]
    pub names: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointFile {
    pub name: String,
    pub path: String,
    #[serde(default = "default_method")]
    pub method: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    #[serde(default)]
    pub allow_side_effects: bool,
    #[serde(default)]
    pub thresholds: ThresholdOverrides,
    /// Exclusion rules for this endpoint, added to `[comparison] exclude`.
    #[serde(default)]
    pub exclude: Vec<String>,
}

fn default_method() -> String {
    "GET".to_owned()
}

pub const DEFAULT_SAMPLES: u32 = 5;
pub const DEFAULT_WARMUP: u32 = 1;
pub const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;
pub const DEFAULT_MAX_RESPONSE_BYTES: u64 = 10 * 1024 * 1024;

/// Methods sent without approval: they are defined as safe (read-only) by
/// RFC 9110. Servers can still misbehave; see the README.
pub const SAFE_METHODS: &[&str] = &["GET", "HEAD", "OPTIONS"];
const SIDE_EFFECT_METHODS: &[&str] = &["POST", "PUT", "PATCH", "DELETE"];

#[derive(Clone, Debug)]
pub struct Settings {
    pub samples: u32,
    pub warmup: u32,
    pub connect_timeout: Duration,
    pub timeout: Duration,
    pub max_response_bytes: u64,
    pub max_redirects: u32,
    pub use_env_proxy: bool,
    pub insecure_skip_tls_verify: bool,
}

#[derive(Debug)]
pub struct Endpoint {
    pub name: String,
    pub method: Method,
    pub url: Url,
    /// Redacted path and query, for reports.
    pub display_path: String,
    pub headers: HeaderMap,
    /// Header names (never values), for reports.
    pub header_names: Vec<String>,
    pub body: Option<String>,
    pub side_effects: bool,
}

#[derive(Debug)]
pub struct Plan {
    pub label: String,
    /// Redacted base URL, for reports.
    pub base_display: String,
    pub settings: Settings,
    pub endpoints: Vec<Endpoint>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Default)]
pub struct ResolveOptions<'a> {
    pub target: Option<&'a str>,
    pub base_url: Option<&'a str>,
    pub label: Option<&'a str>,
    pub samples: Option<u32>,
    pub warmup: Option<u32>,
    pub allow_side_effects: bool,
    pub insecure_skip_tls_verify: bool,
}

/// Read and validate a config file. Error messages give the line and
/// column but never quote the file, which may hold literal credentials.
pub fn parse(path: &Path) -> Result<ConfigFile, String> {
    let shown = path.display();
    let metadata =
        std::fs::metadata(path).map_err(|e| format!("cannot read config {shown}: {e}"))?;
    if metadata.len() > MAX_CONFIG_BYTES {
        return Err(format!(
            "config {shown} is larger than {MAX_CONFIG_BYTES} bytes"
        ));
    }
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read config {shown}: {e}"))?;
    parse_str(&text).map_err(|e| format!("invalid config {shown}: {e}"))
}

pub fn parse_str(text: &str) -> Result<ConfigFile, String> {
    let config: ConfigFile = toml::from_str(text).map_err(|e| {
        let position = e
            .span()
            .map(|span| {
                let before = &text[..span.start.min(text.len())];
                let line = before.matches('\n').count() + 1;
                let column = before.chars().rev().take_while(|c| *c != '\n').count() + 1;
                format!("line {line}, column {column}: ")
            })
            .unwrap_or_default();
        format!("{position}{}", e.message().trim())
    })?;
    validate(&config)?;
    Ok(config)
}

fn validate(config: &ConfigFile) -> Result<(), String> {
    let s = &config.settings;
    check_range("settings.samples", s.samples.map(u64::from), 1, 1000)?;
    check_range("settings.warmup", s.warmup.map(u64::from), 0, 100)?;
    check_range(
        "settings.connect_timeout_ms",
        s.connect_timeout_ms,
        1,
        600_000,
    )?;
    check_range("settings.timeout_ms", s.timeout_ms, 1, 3_600_000)?;
    check_range(
        "settings.max_response_bytes",
        s.max_response_bytes,
        1,
        1 << 30,
    )?;
    check_range(
        "settings.max_redirects",
        s.max_redirects.map(u64::from),
        0,
        20,
    )?;
    config
        .thresholds
        .validate()
        .map_err(|e| format!("thresholds: {e}"))?;
    exclude::parse_list(&config.comparison.exclude, "comparison.exclude")?;
    if config.endpoints.is_empty() {
        return Err("no endpoints configured; add at least one [[endpoints]] table".into());
    }
    if config.endpoints.len() > 1000 {
        return Err("more than 1000 endpoints configured".into());
    }
    let mut names = std::collections::BTreeSet::new();
    for endpoint in &config.endpoints {
        let name = &endpoint.name;
        if name.trim().is_empty()
            || name.chars().count() > 100
            || name.chars().any(char::is_control)
        {
            return Err(format!(
                "endpoint name {name:?} must be 1 to 100 characters without control characters"
            ));
        }
        if !names.insert(name.as_str()) {
            return Err(format!("duplicate endpoint name {name:?}"));
        }
        if !endpoint.path.starts_with('/') || endpoint.path.starts_with("//") {
            return Err(format!(
                "endpoint {name:?}: path must start with a single '/' and is joined to the target base URL"
            ));
        }
        if endpoint.path.contains("://") || endpoint.path.chars().any(char::is_whitespace) {
            return Err(format!(
                "endpoint {name:?}: path must be a relative path without whitespace, not a full URL"
            ));
        }
        let method = endpoint.method.to_ascii_uppercase();
        if !SAFE_METHODS.contains(&method.as_str())
            && !SIDE_EFFECT_METHODS.contains(&method.as_str())
        {
            return Err(format!(
                "endpoint {name:?}: unsupported method {:?}; use one of {}",
                endpoint.method,
                [SAFE_METHODS, SIDE_EFFECT_METHODS].concat().join(", ")
            ));
        }
        endpoint
            .thresholds
            .validate()
            .map_err(|e| format!("endpoint {name:?} thresholds: {e}"))?;
        exclude::parse_list(&endpoint.exclude, &format!("endpoint {name:?} exclude"))?;
    }
    for (target, url) in &config.targets {
        if !url.contains("${") {
            parse_base_url(url).map_err(|e| format!("target {target:?}: {e}"))?;
        }
    }
    Ok(())
}

fn check_range(name: &str, value: Option<u64>, min: u64, max: u64) -> Result<(), String> {
    match value {
        Some(v) if v < min || v > max => {
            Err(format!("{name} must be between {min} and {max}, got {v}"))
        }
        _ => Ok(()),
    }
}

fn parse_base_url(text: &str) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|e| format!("invalid base URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("base URL must use http or https".into());
    }
    if url.host_str().is_none() {
        return Err("base URL has no host".into());
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(
            "base URL must not have a query or fragment; put them in endpoint paths".into(),
        );
    }
    Ok(url)
}

/// Effective thresholds for an endpoint: built-in defaults, then the
/// config's `[thresholds]`, then the endpoint's own `thresholds`.
pub fn thresholds_for(config: Option<&ConfigFile>, endpoint: &str) -> Thresholds {
    let mut thresholds = Thresholds::default();
    if let Some(config) = config {
        thresholds.apply(&config.thresholds);
        if let Some(e) = config.endpoints.iter().find(|e| e.name == endpoint) {
            thresholds.apply(&e.thresholds);
        }
    }
    thresholds
}

/// Effective exclusion rules for an endpoint: `[comparison] exclude`, then
/// the endpoint's own rules that are not already listed. Empty without a
/// config.
pub fn exclusions_for(config: Option<&ConfigFile>, endpoint: &str) -> Vec<Rule> {
    let Some(config) = config else {
        return Vec::new();
    };
    // Both lists were checked by `validate`.
    let mut rules =
        exclude::parse_list(&config.comparison.exclude, "comparison.exclude").unwrap_or_default();
    if let Some(e) = config.endpoints.iter().find(|e| e.name == endpoint) {
        for rule in exclude::parse_list(&e.exclude, "exclude").unwrap_or_default() {
            if !rules.iter().any(|r| r.pointer == rule.pointer) {
                rules.push(rule);
            }
        }
    }
    rules
}

pub fn is_safe_method(method: &Method) -> bool {
    SAFE_METHODS.contains(&method.as_str())
}

/// Replace `${NAME}` with the value of environment variable `NAME`. Every
/// substituted value is registered as a secret.
fn substitute(
    text: &str,
    context: &str,
    env: &dyn Fn(&str) -> Option<String>,
    redactor: &mut Redactor,
) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after
            .find('}')
            .ok_or_else(|| format!("{context}: unterminated ${{ in value"))?;
        let name = &after[..end];
        let valid = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(format!(
                "{context}: invalid environment variable reference; use ${{NAME}} with letters, digits and '_'"
            ));
        }
        let value = env(name)
            .ok_or_else(|| format!("{context}: environment variable {name} is not set"))?;
        redactor.add_secret(&value);
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn resolve(
    config: &ConfigFile,
    options: &ResolveOptions<'_>,
    env: &dyn Fn(&str) -> Option<String>,
    redactor: &mut Redactor,
) -> Result<Plan, String> {
    let mut warnings = Vec::new();

    let (label, base_text) = match (options.base_url, options.target) {
        (Some(url), _) => (
            options.label.unwrap_or("candidate").to_owned(),
            url.to_owned(),
        ),
        (None, Some(target)) => {
            let url = config.targets.get(target).ok_or_else(|| {
                format!(
                    "unknown target {target:?}; configured targets: {}",
                    target_list(config)
                )
            })?;
            (options.label.unwrap_or(target).to_owned(), url.clone())
        }
        (None, None) if config.targets.len() == 1 => {
            let (name, url) = config.targets.iter().next().expect("one target");
            (options.label.unwrap_or(name).to_owned(), url.clone())
        }
        (None, None) => {
            return Err(format!(
                "choose a target with --target (configured: {}) or pass --base-url",
                target_list(config)
            ));
        }
    };
    let base_text = substitute(&base_text, "base URL", env, redactor)?;
    let base_url = parse_base_url(&base_text).map_err(|e| redactor.scrub(&e))?;
    redactor.add_url_secrets(&base_url);
    let base_display = redactor.url(&base_url);

    let s = &config.settings;
    let settings = Settings {
        samples: options.samples.or(s.samples).unwrap_or(DEFAULT_SAMPLES),
        warmup: options.warmup.or(s.warmup).unwrap_or(DEFAULT_WARMUP),
        connect_timeout: Duration::from_millis(
            s.connect_timeout_ms.unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS),
        ),
        timeout: Duration::from_millis(s.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)),
        max_response_bytes: s.max_response_bytes.unwrap_or(DEFAULT_MAX_RESPONSE_BYTES),
        max_redirects: s.max_redirects.unwrap_or(0),
        use_env_proxy: s.use_env_proxy.unwrap_or(false),
        insecure_skip_tls_verify: options.insecure_skip_tls_verify,
    };
    check_range("--samples", Some(u64::from(settings.samples)), 1, 1000)?;
    check_range("--warmup", Some(u64::from(settings.warmup)), 0, 100)?;

    let mut endpoints = Vec::new();
    let mut needs_approval = Vec::new();
    for file in &config.endpoints {
        let name = &file.name;
        let method = Method::from_bytes(file.method.to_ascii_uppercase().as_bytes())
            .map_err(|_| format!("endpoint {name:?}: invalid method"))?;
        let side_effects = !is_safe_method(&method);
        if side_effects && !file.allow_side_effects {
            return Err(format!(
                "endpoint {name:?} uses {method}, which can change server state; \
                 set allow_side_effects = true on the endpoint and pass --allow-side-effects to send it"
            ));
        }
        if side_effects && !options.allow_side_effects {
            needs_approval.push(format!("{name} ({method})"));
        }

        let path = substitute(
            &file.path,
            &format!("endpoint {name:?} path"),
            env,
            redactor,
        )?;
        let joined = format!("{}{}", base_text.trim_end_matches('/'), path);
        let url = Url::parse(&joined)
            .map_err(|e| redactor.scrub(&format!("endpoint {name:?}: invalid URL: {e}")))?;
        if url.scheme() != base_url.scheme()
            || url.host_str() != base_url.host_str()
            || url.port_or_known_default() != base_url.port_or_known_default()
        {
            return Err(format!(
                "endpoint {name:?}: path must stay on the target's scheme, host and port"
            ));
        }
        redactor.add_url_secrets(&url);

        let mut merged: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (header, value) in config.headers.iter().chain(file.headers.iter()) {
            merged.insert(header.to_ascii_lowercase(), (header.clone(), value.clone()));
        }
        let mut headers = HeaderMap::new();
        let mut header_names = Vec::new();
        for (header, value) in merged.into_values() {
            let header_name = HeaderName::from_bytes(header.as_bytes())
                .map_err(|_| format!("endpoint {name:?}: invalid header name {header:?}"))?;
            let sensitive = redactor.is_sensitive_name(&header);
            let resolved = substitute(
                &value,
                &format!("endpoint {name:?} header {header}"),
                env,
                redactor,
            )?;
            if sensitive {
                redactor.add_secret(&resolved);
                if !value.contains("${") && !resolved.trim().is_empty() {
                    warnings.push(format!(
                        "endpoint {name:?}: header {header} has a literal value in the config file; \
                         prefer an environment variable reference such as \"Bearer ${{API_TOKEN}}\""
                    ));
                }
            }
            let mut header_value = HeaderValue::from_str(&resolved).map_err(|_| {
                format!("endpoint {name:?}: header {header} has an invalid value (not shown)")
            })?;
            header_value.set_sensitive(sensitive);
            headers.insert(header_name, header_value);
            header_names.push(header);
        }

        let body = match &file.body {
            Some(body) => Some(substitute(
                body,
                &format!("endpoint {name:?} body"),
                env,
                redactor,
            )?),
            None => None,
        };

        endpoints.push(Endpoint {
            name: name.clone(),
            method,
            display_path: String::new(),
            url,
            headers,
            header_names,
            body,
            side_effects,
        });
    }
    if !needs_approval.is_empty() {
        return Err(format!(
            "endpoints with side effects need explicit approval: {}; \
             pass --allow-side-effects to send them",
            needs_approval.join(", ")
        ));
    }
    // Display paths are computed once every secret is known.
    for endpoint in &mut endpoints {
        endpoint.display_path = redactor.path_and_query(&endpoint.url);
    }
    if settings.insecure_skip_tls_verify {
        warnings.push(
            "TLS certificate and hostname verification is DISABLED (--insecure-skip-tls-verify). \
             Responses may come from an impostor, and credentials sent to it can be stolen."
                .into(),
        );
    }
    if settings.use_env_proxy {
        warnings.push(
            "use_env_proxy = true: requests, including credentials, go through the proxy from \
             HTTP_PROXY/HTTPS_PROXY/ALL_PROXY"
                .into(),
        );
    }

    Ok(Plan {
        label,
        base_display,
        settings,
        endpoints,
        warnings,
    })
}

fn target_list(config: &ConfigFile) -> String {
    if config.targets.is_empty() {
        "none".to_owned()
    } else {
        config
            .targets
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASIC: &str = r#"
[targets]
v1 = "http://127.0.0.1:8701"
v2 = "http://127.0.0.1:8702/prefix/"

[headers]
Accept = "application/json"
Authorization = "Bearer ${TOKEN}"

[[endpoints]]
name = "users"
path = "/api/users?page=1&api_key=${KEY}"

[[endpoints]]
name = "create"
path = "/api/users"
method = "post"
allow_side_effects = true
body = '{"name": "x"}'
headers = { "Content-Type" = "application/json", "X-Session" = "literal-session-value" }
"#;

    fn env(name: &str) -> Option<String> {
        match name {
            "TOKEN" => Some("tok-123456".into()),
            "KEY" => Some("key-abcdef".into()),
            _ => None,
        }
    }

    fn options(target: &str) -> ResolveOptions<'_> {
        ResolveOptions {
            target: Some(target),
            allow_side_effects: true,
            ..ResolveOptions::default()
        }
    }

    #[test]
    fn resolves_targets_headers_and_secrets() {
        let config = parse_str(BASIC).unwrap();
        let mut redactor = Redactor::default();
        let plan = resolve(&config, &options("v2"), &env, &mut redactor).unwrap();
        assert_eq!(plan.label, "v2");
        assert_eq!(plan.base_display, "http://127.0.0.1:8702/prefix/");
        let users = &plan.endpoints[0];
        assert_eq!(
            users.url.as_str(),
            "http://127.0.0.1:8702/prefix/api/users?page=1&api_key=key-abcdef"
        );
        assert_eq!(
            users.display_path,
            "/prefix/api/users?page=1&api_key=[REDACTED]"
        );
        assert_eq!(users.header_names, vec!["Accept", "Authorization"]);
        assert_eq!(users.headers["authorization"], "Bearer tok-123456");
        assert!(users.headers["authorization"].is_sensitive());
        assert!(!users.side_effects);
        let create = &plan.endpoints[1];
        assert_eq!(create.method, Method::POST);
        assert!(create.side_effects);
        assert_eq!(
            create.header_names,
            vec!["Accept", "Authorization", "Content-Type", "X-Session"]
        );
        assert_eq!(plan.warnings.len(), 1, "{:?}", plan.warnings);
        assert!(plan.warnings[0].contains("X-Session"));
        let scrubbed = redactor.scrub("tok-123456 key-abcdef literal-session-value");
        assert_eq!(scrubbed, "[REDACTED] [REDACTED] [REDACTED]");
        assert_eq!(plan.settings.samples, DEFAULT_SAMPLES);
        assert_eq!(plan.settings.max_redirects, 0);
        assert!(!plan.settings.use_env_proxy);
    }

    #[test]
    fn side_effects_need_config_and_flag() {
        let config = parse_str(BASIC).unwrap();
        let mut redactor = Redactor::default();
        let mut opts = options("v1");
        opts.allow_side_effects = false;
        let err = resolve(&config, &opts, &env, &mut redactor).unwrap_err();
        assert!(
            err.contains("create (POST)") && err.contains("--allow-side-effects"),
            "{err}"
        );

        let without_config = BASIC.replace("allow_side_effects = true\n", "");
        let config = parse_str(&without_config).unwrap();
        let err = resolve(&config, &options("v1"), &env, &mut redactor).unwrap_err();
        assert!(err.contains("allow_side_effects = true"), "{err}");
    }

    #[test]
    fn missing_environment_variables_are_named_not_guessed() {
        let config = parse_str(BASIC).unwrap();
        let mut redactor = Redactor::default();
        let err = resolve(&config, &options("v1"), &|_| None, &mut redactor).unwrap_err();
        assert!(err.contains("environment variable KEY is not set"), "{err}");
    }

    #[test]
    fn target_selection() {
        let config = parse_str(BASIC).unwrap();
        let mut redactor = Redactor::default();
        let err = resolve(&config, &ResolveOptions::default(), &env, &mut redactor).unwrap_err();
        assert!(err.contains("v1, v2"), "{err}");
        let err = resolve(&config, &options("v3"), &env, &mut redactor).unwrap_err();
        assert!(err.contains("unknown target"), "{err}");
        let opts = ResolveOptions {
            base_url: Some("https://user:pw-secret@example.test"),
            allow_side_effects: true,
            ..ResolveOptions::default()
        };
        let plan = resolve(&config, &opts, &env, &mut redactor).unwrap();
        assert_eq!(plan.label, "candidate");
        assert_eq!(plan.base_display, "https://[REDACTED]@example.test/");
    }

    #[test]
    fn parse_errors_give_positions_without_quoting_the_file() {
        let text = "[headers]\nAuthorization = \"Bearer literal-secret-token\"\n[[endpoints]]\nname = \"a\"\npath = \"/x\"\nbogus = 1\n";
        let err = parse_str(text).unwrap_err();
        assert!(err.starts_with("line 6, column 1:"), "{err}");
        assert!(!err.contains("literal-secret-token"), "{err}");
        let err = parse_str("headers = { Authorization = \"Bearer abcdefgh\" \n").unwrap_err();
        assert!(!err.contains("abcdefgh"), "{err}");
    }

    #[test]
    fn invalid_configs_are_rejected() {
        let endpoint = "[[endpoints]]\nname = \"a\"\npath = \"/x\"\n";
        let cases: Vec<(String, &str)> = vec![
            (String::new(), "no endpoints"),
            (format!("{endpoint}{endpoint}"), "duplicate endpoint name"),
            (
                "[[endpoints]]\nname = \"a\"\npath = \"http://evil.test/x\"\n".into(),
                "single '/'",
            ),
            (
                "[[endpoints]]\nname = \"a\"\npath = \"//evil.test/x\"\n".into(),
                "single '/'",
            ),
            (
                "[[endpoints]]\nname = \"a\"\npath = \"/x\"\nmethod = \"TRACE\"\n".into(),
                "unsupported method",
            ),
            (
                format!("[settings]\nsamples = 0\n{endpoint}"),
                "settings.samples",
            ),
            (
                format!("[settings]\nmax_redirects = 50\n{endpoint}"),
                "settings.max_redirects",
            ),
            (
                format!("[targets]\nv1 = \"ftp://x\"\n{endpoint}"),
                "http or https",
            ),
            (
                format!("[targets]\nv1 = \"http://x/?a=1\"\n{endpoint}"),
                "query",
            ),
            (
                format!("[thresholds]\nsize_increase_percent = \"x\"\n{endpoint}"),
                "number or \"off\"",
            ),
        ];
        for (text, expected) in &cases {
            let err = parse_str(text).unwrap_err();
            assert!(err.contains(expected), "{text:?}: {err}");
        }
    }

    #[test]
    fn exclusions_combine_global_and_endpoint_rules() {
        let config = parse_str(
            "[comparison]\nexclude = [\"/meta/generated_at\", \"/users/*/last_login\"]\n\
             [[endpoints]]\nname = \"a\"\npath = \"/a\"\nexclude = [\"/sessions/*\", \"/meta/generated_at\"]\n\
             [[endpoints]]\nname = \"b\"\npath = \"/b\"\n",
        )
        .unwrap();
        let pointers = |name: &str| -> Vec<String> {
            exclusions_for(Some(&config), name)
                .into_iter()
                .map(|r| r.pointer)
                .collect()
        };
        assert_eq!(
            pointers("a"),
            vec!["/meta/generated_at", "/users/*/last_login", "/sessions/*"]
        );
        assert_eq!(
            pointers("b"),
            vec!["/meta/generated_at", "/users/*/last_login"]
        );
        assert!(exclusions_for(None, "a").is_empty());
        // No [comparison] table: no rules, as before this option existed.
        let plain = parse_str("[[endpoints]]\nname = \"a\"\npath = \"/a\"\n").unwrap();
        assert!(exclusions_for(Some(&plain), "a").is_empty());
    }

    #[test]
    fn malformed_exclusions_are_rejected() {
        let endpoint = "[[endpoints]]\nname = \"a\"\npath = \"/x\"\n";
        for (text, expected) in [
            (
                format!("[comparison]\nexclude = [\"meta\"]\n{endpoint}"),
                "comparison.exclude[0] \"meta\": a JSON Pointer must start with '/'",
            ),
            (
                format!("[comparison]\nexclude = [\"/a\", \"/b~\"]\n{endpoint}"),
                "comparison.exclude[1]",
            ),
            (
                format!("[comparison]\nexclude = \"/a\"\n{endpoint}"),
                "invalid type",
            ),
            (
                format!("[comparison]\nexclude = [1]\n{endpoint}"),
                "invalid type",
            ),
            (
                format!("[comparison]\nignore = [\"/a\"]\n{endpoint}"),
                "unknown field",
            ),
            (
                format!("{endpoint}exclude = [\"\"]\n"),
                "endpoint \"a\" exclude[0] \"\": an empty pointer",
            ),
            (
                format!("{endpoint}exclude = [\"/a\", \"/a\"]\n"),
                "duplicate rule",
            ),
        ] {
            let err = parse_str(&text).unwrap_err();
            assert!(err.contains(expected), "{text:?}: {err}");
        }
    }

    #[test]
    fn endpoint_thresholds_override_global_ones() {
        let config = parse_str(
            "[thresholds]\nsize_increase_percent = 5\n[[endpoints]]\nname = \"a\"\npath = \"/a\"\n[endpoints.thresholds]\nsize_increase_percent = \"off\"\n[[endpoints]]\nname = \"b\"\npath = \"/b\"\n",
        )
        .unwrap();
        assert_eq!(
            thresholds_for(Some(&config), "a").size_increase_percent,
            None
        );
        assert_eq!(
            thresholds_for(Some(&config), "b").size_increase_percent,
            Some(5.0)
        );
        assert_eq!(thresholds_for(None, "a"), Thresholds::default());
    }
}
