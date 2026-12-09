//! Sending the configured requests and measuring the responses.
//!
//! Requests are sent one at a time, endpoint by endpoint, in config order.
//! Every sample is bounded by the connect timeout, a total timeout that
//! covers the whole exchange including the body, and the maximum response
//! size, which is enforced while the body streams in.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use reqwest::header::CONTENT_TYPE;
use reqwest::{Client, Method, redirect};
use serde_json::Value;

use crate::baseline::{self, Baseline, BodyKind, EndpointResult, ErrorCount, RunSettings};
use crate::config::{Endpoint, Plan, Settings};
use crate::redact::Redactor;
use crate::stats;
use crate::structure::Structure;

pub fn build_client(settings: &Settings) -> Result<Client, String> {
    let max = settings.max_redirects as usize;
    let policy = if max == 0 {
        redirect::Policy::none()
    } else {
        redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > max {
                return attempt.error(format!("more than {max} redirect(s) (max_redirects)"));
            }
            // Only follow redirects to the same scheme, host and port, so
            // credentials in custom headers never reach another origin.
            let same_origin = attempt
                .previous()
                .first()
                .is_some_and(|first| first.origin() == attempt.url().origin());
            if same_origin {
                attempt.follow()
            } else {
                attempt.stop()
            }
        })
    };
    let mut builder = Client::builder()
        .connect_timeout(settings.connect_timeout)
        .timeout(settings.timeout)
        .redirect(policy)
        .user_agent(concat!("api-response-profiler/", env!("CARGO_PKG_VERSION")))
        .tls_danger_accept_invalid_certs(settings.insecure_skip_tls_verify)
        .tls_danger_accept_invalid_hostnames(settings.insecure_skip_tls_verify);
    if !settings.use_env_proxy {
        builder = builder.no_proxy();
    }
    builder
        .build()
        .map_err(|e| format!("cannot create HTTP client: {}", error_chain(&e)))
}

struct Sample {
    status: u16,
    content_type: Option<String>,
    bytes: u64,
    ttfb_ms: f64,
    total_ms: f64,
    body: Vec<u8>,
}

fn timeout_message(settings: &Settings) -> String {
    format!(
        "timed out after {} ms (timeout_ms)",
        settings.timeout.as_millis()
    )
}

fn error_chain(error: &dyn std::error::Error) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut source = error.source();
    while let Some(e) = source {
        let text = e.to_string();
        if !text.is_empty() && !parts.contains(&text) {
            parts.push(text);
        }
        source = e.source();
    }
    parts.join(": ")
}

/// Describe a request error without its URL (which reqwest would include);
/// the source chain carries the useful detail.
fn describe(error: &reqwest::Error, settings: &Settings) -> String {
    if error.is_timeout() {
        if error.is_connect() {
            return format!(
                "connect timed out after {} ms (connect_timeout_ms)",
                settings.connect_timeout.as_millis()
            );
        }
        return timeout_message(settings);
    }
    let kind = if error.is_connect() {
        "connection failed"
    } else if error.is_redirect() {
        "redirect failed"
    } else if error.is_body() || error.is_decode() {
        "reading the response failed"
    } else {
        "request failed"
    };
    let chain = error_chain(error);
    if chain.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind}: {chain}")
    }
}

async fn sample(
    client: &Client,
    endpoint: &Endpoint,
    settings: &Settings,
) -> Result<Sample, String> {
    let max = settings.max_response_bytes;
    let start = Instant::now();
    let work = async {
        let mut request = client
            .request(endpoint.method.clone(), endpoint.url.clone())
            .headers(endpoint.headers.clone());
        if let Some(body) = &endpoint.body {
            request = request.body(body.clone());
        }
        let mut response = request.send().await.map_err(|e| describe(&e, settings))?;
        let ttfb_ms = start.elapsed().as_secs_f64() * 1000.0;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.trim().to_ascii_lowercase());
        if endpoint.method != Method::HEAD
            && let Some(declared) = response.content_length()
            && declared > max
        {
            return Err(format!(
                "response declares {declared} bytes, more than max_response_bytes ({max}); not downloaded"
            ));
        }
        let mut body = Vec::new();
        let mut bytes: u64 = 0;
        while let Some(chunk) = response.chunk().await.map_err(|e| describe(&e, settings))? {
            bytes += chunk.len() as u64;
            if bytes > max {
                return Err(format!(
                    "response body exceeded max_response_bytes ({max}); download aborted"
                ));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Sample {
            status,
            content_type,
            bytes,
            ttfb_ms,
            total_ms: start.elapsed().as_secs_f64() * 1000.0,
            body,
        })
    };
    match tokio::time::timeout(settings.timeout, work).await {
        Ok(result) => result,
        Err(_) => Err(timeout_message(settings)),
    }
}

async fn measure_endpoint(
    client: &Client,
    endpoint: &Endpoint,
    settings: &Settings,
    redactor: &Redactor,
    store_bodies: bool,
) -> EndpointResult {
    for _ in 0..settings.warmup {
        let _ = sample(client, endpoint, settings).await;
    }
    let mut errors: BTreeMap<String, u32> = BTreeMap::new();
    let mut statuses = BTreeSet::new();
    let mut content_types = BTreeSet::new();
    let mut body_kinds = BTreeSet::new();
    let mut json_error = None;
    let mut sizes = Vec::new();
    let mut totals = Vec::new();
    let mut ttfbs = Vec::new();
    let mut structure: Option<Structure> = None;
    let mut stored_body = None;

    for _ in 0..settings.samples {
        let sample = match sample(client, endpoint, settings).await {
            Ok(sample) => sample,
            Err(message) => {
                *errors.entry(redactor.scrub(&message)).or_default() += 1;
                continue;
            }
        };
        statuses.insert(sample.status);
        if let Some(ct) = &sample.content_type {
            content_types.insert(redactor.scrub(ct));
        }
        sizes.push(sample.bytes);
        totals.push(sample.total_ms);
        ttfbs.push(sample.ttfb_ms);
        let declared_json = sample
            .content_type
            .as_deref()
            .is_some_and(|ct| ct.contains("json"));
        let kind = if sample.body.is_empty() {
            BodyKind::Empty
        } else {
            match serde_json::from_slice::<Value>(&sample.body) {
                Ok(value) => {
                    let current = Structure::from_value(&value);
                    match &mut structure {
                        Some(existing) => existing.merge(&current),
                        None => structure = Some(current),
                    }
                    if store_bodies && stored_body.is_none() {
                        let mut value = value;
                        redactor.redact_json(&mut value);
                        stored_body = Some(value);
                    }
                    BodyKind::Json
                }
                Err(error) => {
                    if store_bodies && stored_body.is_none() {
                        let text = String::from_utf8_lossy(&sample.body);
                        stored_body = Some(Value::String(redactor.scrub(&text)));
                    }
                    if declared_json {
                        // serde_json messages give a position, never content.
                        json_error.get_or_insert_with(|| error.to_string());
                        BodyKind::InvalidJson
                    } else {
                        BodyKind::NonJson
                    }
                }
            }
        };
        body_kinds.insert(kind);
    }

    let ok_samples = totals.len() as u32;
    EndpointResult {
        name: endpoint.name.clone(),
        method: endpoint.method.to_string(),
        path: endpoint.display_path.clone(),
        request_headers: endpoint.header_names.clone(),
        samples: settings.samples,
        ok_samples,
        errors: errors
            .into_iter()
            .map(|(message, count)| ErrorCount { message, count })
            .collect(),
        statuses: statuses.into_iter().collect(),
        content_types: content_types.into_iter().collect(),
        body_kinds: body_kinds.into_iter().collect(),
        json_error,
        size_bytes: stats::sizes(&sizes),
        timing_ms: stats::timing(&totals, &ttfbs),
        structure,
        body: stored_body,
    }
}

/// Measure every endpoint of the plan.
pub fn run(plan: &Plan, redactor: &Redactor, store_bodies: bool) -> Result<Baseline, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start async runtime: {e}"))?;
    let client = build_client(&plan.settings)?;
    let settings = &plan.settings;
    let endpoints = runtime.block_on(async {
        let mut results = Vec::with_capacity(plan.endpoints.len());
        for endpoint in &plan.endpoints {
            results
                .push(measure_endpoint(&client, endpoint, settings, redactor, store_bodies).await);
        }
        results
    });
    Ok(Baseline {
        schema_version: baseline::SCHEMA_VERSION,
        tool: baseline::TOOL.to_owned(),
        tool_version: env!("CARGO_PKG_VERSION").to_owned(),
        label: plan.label.clone(),
        base_url: plan.base_display.clone(),
        created_at: baseline::now_rfc3339(),
        settings: RunSettings {
            samples: settings.samples,
            warmup: settings.warmup,
            connect_timeout_ms: settings.connect_timeout.as_millis() as u64,
            timeout_ms: settings.timeout.as_millis() as u64,
            max_response_bytes: settings.max_response_bytes,
            max_redirects: settings.max_redirects,
            tls_verification: !settings.insecure_skip_tls_verify,
            bodies_stored: store_bodies,
        },
        endpoints,
    })
}
