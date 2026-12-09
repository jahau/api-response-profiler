//! Baseline snapshots: the versioned file format written by `snapshot` and
//! read by `compare`.
//!
//! A baseline holds response structure (paths and JSON types), sizes,
//! status codes and timing statistics. It never holds request header
//! values, request bodies or response bodies, unless bodies are explicitly
//! requested with `--store-bodies`.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::stats::{SizeStats, TimingStats};
use crate::structure::Structure;

pub const SCHEMA_VERSION: u32 = 1;
pub const TOOL: &str = "api-response-profiler";
const MAX_BASELINE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Baseline {
    pub schema_version: u32,
    pub tool: String,
    pub tool_version: String,
    pub label: String,
    pub base_url: String,
    pub created_at: String,
    pub settings: RunSettings,
    pub endpoints: Vec<EndpointResult>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunSettings {
    pub samples: u32,
    pub warmup: u32,
    pub connect_timeout_ms: u64,
    pub timeout_ms: u64,
    pub max_response_bytes: u64,
    pub max_redirects: u32,
    pub tls_verification: bool,
    pub bodies_stored: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BodyKind {
    Json,
    InvalidJson,
    NonJson,
    Empty,
}

impl BodyKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::InvalidJson => "invalid-json",
            Self::NonJson => "non-json",
            Self::Empty => "empty",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ErrorCount {
    pub message: String,
    pub count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EndpointResult {
    pub name: String,
    pub method: String,
    /// Redacted path and query.
    pub path: String,
    /// Request header names; values are never stored.
    #[serde(default)]
    pub request_headers: Vec<String>,
    pub samples: u32,
    pub ok_samples: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<ErrorCount>,
    #[serde(default)]
    pub statuses: Vec<u16>,
    #[serde(default)]
    pub content_types: Vec<String>,
    #[serde(default)]
    pub body_kinds: Vec<BodyKind>,
    /// Parser message (position only, never content) for invalid JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_error: Option<String>,
    pub size_bytes: Option<SizeStats>,
    pub timing_ms: Option<TimingStats>,
    pub structure: Option<Structure>,
    /// First response body, only with `--store-bodies`; sensitive keys redacted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

impl EndpointResult {
    pub fn failed_samples(&self) -> u32 {
        self.samples.saturating_sub(self.ok_samples)
    }
}

pub fn load(path: &Path) -> Result<Baseline, String> {
    let shown = path.display();
    let metadata =
        std::fs::metadata(path).map_err(|e| format!("cannot read baseline {shown}: {e}"))?;
    if metadata.len() > MAX_BASELINE_BYTES {
        return Err(format!(
            "baseline {shown} is larger than {MAX_BASELINE_BYTES} bytes"
        ));
    }
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("cannot read baseline {shown}: {e}"))?;
    from_str(&text).map_err(|e| format!("invalid baseline {shown}: {e}"))
}

pub fn from_str(text: &str) -> Result<Baseline, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if value.get("tool").and_then(Value::as_str) != Some(TOOL) {
        return Err(format!(
            "not an {TOOL} baseline (missing \"tool\": \"{TOOL}\")"
        ));
    }
    match value.get("schema_version").and_then(Value::as_u64) {
        Some(v) if v == u64::from(SCHEMA_VERSION) => {}
        Some(v) => {
            return Err(format!(
                "unsupported schema_version {v}; this build reads version {SCHEMA_VERSION}"
            ));
        }
        None => return Err("missing schema_version".into()),
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

pub fn to_json(baseline: &Baseline) -> String {
    let mut text = serde_json::to_string_pretty(baseline).expect("baseline serializes");
    text.push('\n');
    text
}

pub fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    rfc3339_utc(secs)
}

/// Format seconds since the Unix epoch as `YYYY-MM-DDThh:mm:ssZ`.
pub fn rfc3339_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3600, rem % 3600 / 60, rem % 60);
    // Civil-from-days, after Howard Hinnant's date algorithms.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_timestamps() {
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339_utc(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339_utc(1_798_761_599), "2026-12-31T23:59:59Z");
    }

    #[test]
    fn rejects_foreign_and_future_files() {
        assert!(
            from_str("{}")
                .unwrap_err()
                .contains("not an api-response-profiler baseline")
        );
        let future = r#"{"tool": "api-response-profiler", "schema_version": 2}"#;
        assert!(
            from_str(future)
                .unwrap_err()
                .contains("unsupported schema_version 2")
        );
        let missing = r#"{"tool": "api-response-profiler"}"#;
        assert!(
            from_str(missing)
                .unwrap_err()
                .contains("missing schema_version")
        );
        assert!(from_str("not json").is_err());
    }
}
