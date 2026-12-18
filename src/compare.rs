//! Comparing a candidate run with a baseline and applying thresholds.

use serde::Serialize;

use crate::baseline::{Baseline, BodyKind, EndpointResult};
use crate::exclude::{self, Rule, RuleMatch};
use crate::structure::{self, StructureDiff};
use crate::thresholds::{self, Thresholds};

pub const EXIT_OK: u8 = 0;
pub const EXIT_REGRESSION: u8 = 1;
pub const EXIT_USAGE: u8 = 2;
pub const EXIT_REQUEST_FAILURE: u8 = 3;

/// Samples below which timing comparisons get a reliability note.
pub const RECOMMENDED_SAMPLES: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Ok,
    New,
    Missing,
    Regression,
    Failed,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::New => "new",
            Self::Missing => "missing",
            Self::Regression => "regression",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RunInfo {
    pub label: String,
    pub base_url: String,
    pub created_at: String,
    pub samples: u32,
    pub warmup: u32,
    pub tls_verification: bool,
}

impl RunInfo {
    fn of(baseline: &Baseline) -> Self {
        Self {
            label: baseline.label.clone(),
            base_url: baseline.base_url.clone(),
            created_at: baseline.created_at.clone(),
            samples: baseline.settings.samples,
            warmup: baseline.settings.warmup,
            tls_verification: baseline.settings.tls_verification,
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Summary {
    pub ok: usize,
    pub regression: usize,
    pub failed: usize,
    pub new: usize,
    pub missing: usize,
}

#[derive(Debug, Serialize)]
pub struct StatusChange {
    pub baseline: Vec<u16>,
    pub candidate: Vec<u16>,
    pub changed: bool,
}

#[derive(Debug, Serialize)]
pub struct Metric {
    pub baseline: f64,
    pub candidate: f64,
    pub delta: f64,
    /// `None` when the baseline is zero.
    pub percent: Option<f64>,
    /// The percentage limit applied, `None` when the check is off.
    pub limit_percent: Option<f64>,
    pub min_delta: f64,
    pub regression: bool,
}

#[derive(Debug, Serialize)]
pub struct EndpointComparison {
    pub name: String,
    pub method: String,
    pub path: String,
    pub verdict: Verdict,
    pub status: Option<StatusChange>,
    pub size_bytes: Option<Metric>,
    pub timing_median_ms: Option<Metric>,
    pub timing_p95_ms: Option<Metric>,
    pub structure: Option<StructureDiff>,
    /// How each configured exclusion rule matched; absent when no rules
    /// apply or there was no structure to compare.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<RuleMatch>,
    pub regressions: Vec<String>,
    pub errors: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub baseline: RunInfo,
    pub candidate: RunInfo,
    pub timing_ignored: bool,
    pub summary: Summary,
    pub exit_code: u8,
    pub notes: Vec<String>,
    pub endpoints: Vec<EndpointComparison>,
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn increase_metric(baseline: f64, candidate: f64, limit: Option<f64>, min_delta: f64) -> Metric {
    Metric {
        baseline,
        candidate,
        delta: round2(candidate - baseline),
        percent: thresholds::percent_change(baseline, candidate).map(round2),
        limit_percent: limit,
        min_delta,
        regression: thresholds::increase_exceeds(baseline, candidate, limit, min_delta),
    }
}

fn kinds(kinds: &[BodyKind]) -> String {
    kinds
        .iter()
        .map(|k| k.name())
        .collect::<Vec<_>>()
        .join(", ")
}

fn statuses(codes: &[u16]) -> String {
    codes
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn compare_endpoint(
    base: &EndpointResult,
    cand: &EndpointResult,
    thresholds: &Thresholds,
    rules: &[Rule],
    ignore_timing: bool,
) -> EndpointComparison {
    let mut out = EndpointComparison {
        name: cand.name.clone(),
        method: cand.method.clone(),
        path: cand.path.clone(),
        verdict: Verdict::Ok,
        status: None,
        size_bytes: None,
        timing_median_ms: None,
        timing_p95_ms: None,
        structure: None,
        excluded: Vec::new(),
        regressions: Vec::new(),
        errors: cand
            .errors
            .iter()
            .map(|e| format!("{} of {} sample(s): {}", e.count, cand.samples, e.message))
            .collect(),
        notes: Vec::new(),
    };
    if base.method != cand.method || base.path != cand.path {
        out.notes.push(format!(
            "request differs from the baseline ({} {})",
            base.method, base.path
        ));
    }
    if base.ok_samples == 0 {
        out.verdict = Verdict::New;
        out.notes
            .push("the baseline has no successful samples; nothing to compare".into());
        if cand.ok_samples < cand.samples {
            out.verdict = Verdict::Failed;
        }
        return out;
    }
    if cand.ok_samples == 0 {
        out.verdict = Verdict::Failed;
        return out;
    }

    let changed = base.statuses != cand.statuses;
    if changed && thresholds.fail_on_status_change {
        out.regressions.push(format!(
            "status changed from {} to {}",
            statuses(&base.statuses),
            statuses(&cand.statuses)
        ));
    }
    out.status = Some(StatusChange {
        baseline: base.statuses.clone(),
        candidate: cand.statuses.clone(),
        changed,
    });

    if base.body_kinds != cand.body_kinds {
        let was_json = base.body_kinds.contains(&BodyKind::Json);
        let lost_json = cand.body_kinds.iter().any(|k| *k != BodyKind::Json);
        if was_json && lost_json {
            out.regressions.push(format!(
                "response body is no longer only JSON: {} (was {})",
                kinds(&cand.body_kinds),
                kinds(&base.body_kinds)
            ));
        } else {
            out.notes.push(format!(
                "body kind changed from {} to {}",
                kinds(&base.body_kinds),
                kinds(&cand.body_kinds)
            ));
        }
    }
    if let Some(error) = &cand.json_error {
        out.notes.push(format!("JSON parse error: {error}"));
    }

    if let (Some(b), Some(c)) = (&base.structure, &cand.structure) {
        // Exclusions touch only the structures diffed here; sizes, timings
        // and the snapshots themselves keep every path.
        let (b, c, excluded) = exclude::exclude(b, c, rules);
        for (rule, m) in rules.iter().zip(&excluded) {
            if let Some(hint) = m.hint(rule) {
                out.notes
                    .push(format!("exclusion rule {} matched nothing: {hint}", m.rule));
            }
        }
        out.excluded = excluded;
        let (b, c) = (&b, &c);
        let diff = structure::diff(b, c);
        if !diff.removed.is_empty() && thresholds.fail_on_removed_fields {
            out.regressions
                .push(format!("{} field path(s) removed", diff.removed.len()));
        }
        if !diff.changed.is_empty() && thresholds.fail_on_type_changes {
            out.regressions
                .push(format!("{} field type change(s)", diff.changed.len()));
        }
        if !diff.added.is_empty() && thresholds.fail_on_added_fields {
            out.regressions
                .push(format!("{} field path(s) added", diff.added.len()));
        }
        if !diff.unobserved.is_empty() {
            out.notes.push(format!(
                "{} path(s) could not be compared because an array was empty on one side",
                diff.unobserved.len()
            ));
        }
        if b.truncated || c.truncated {
            out.notes.push(
                "structure was truncated by the depth or path limit; the diff is partial".into(),
            );
        }
        out.structure = Some(diff);
    }

    if let (Some(b), Some(c)) = (&base.size_bytes, &cand.size_bytes) {
        let min_delta = thresholds.size_min_delta_bytes as f64;
        let mut metric = increase_metric(
            b.median as f64,
            c.median as f64,
            thresholds.size_increase_percent,
            min_delta,
        );
        if metric.regression {
            out.regressions.push(format!(
                "median size {} exceeds the +{}% limit",
                signed_percent(metric.percent),
                thresholds.size_increase_percent.unwrap_or_default()
            ));
        } else if thresholds::decrease_exceeds(
            metric.baseline,
            metric.candidate,
            thresholds.size_decrease_percent,
            min_delta,
        ) {
            metric.regression = true;
            metric.limit_percent = thresholds.size_decrease_percent;
            out.regressions.push(format!(
                "median size {} exceeds the -{}% limit",
                signed_percent(metric.percent),
                thresholds.size_decrease_percent.unwrap_or_default()
            ));
        }
        out.size_bytes = Some(metric);
    }

    if let (Some(b), Some(c)) = (&base.timing_ms, &cand.timing_ms) {
        let off = |limit: Option<f64>| if ignore_timing { None } else { limit };
        let min_delta = thresholds.timing_min_delta_ms;
        let median = increase_metric(
            b.median,
            c.median,
            off(thresholds.timing_median_increase_percent),
            min_delta,
        );
        let p95 = increase_metric(
            b.p95,
            c.p95,
            off(thresholds.timing_p95_increase_percent),
            min_delta,
        );
        for (label, metric) in [("median", &median), ("p95", &p95)] {
            if metric.regression {
                out.regressions.push(format!(
                    "{label} time {} (+{:.1} ms) exceeds the +{}% and +{} ms limits",
                    signed_percent(metric.percent),
                    metric.delta,
                    metric.limit_percent.unwrap_or_default(),
                    min_delta
                ));
            }
        }
        out.timing_median_ms = Some(median);
        out.timing_p95_ms = Some(p95);
        let fewest = base.ok_samples.min(cand.ok_samples);
        if !ignore_timing && fewest < RECOMMENDED_SAMPLES {
            out.notes.push(format!(
                "timing is based on only {fewest} successful sample(s); use at least {RECOMMENDED_SAMPLES}"
            ));
        }
    }

    out.verdict = if !out.errors.is_empty() {
        Verdict::Failed
    } else if !out.regressions.is_empty() {
        Verdict::Regression
    } else {
        Verdict::Ok
    };
    out
}

/// `+1.2` / `-1.2` with one decimal; values that round to zero are `+0.0`.
pub fn signed_one_decimal(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded == 0.0 {
        "+0.0".to_owned()
    } else {
        format!("{rounded:+.1}")
    }
}

pub fn signed_percent(percent: Option<f64>) -> String {
    match percent {
        Some(p) => format!("{}%", signed_one_decimal(p)),
        None => "+inf%".to_owned(),
    }
}

fn only_one_side(result: &EndpointResult, verdict: Verdict, note: &str) -> EndpointComparison {
    EndpointComparison {
        name: result.name.clone(),
        method: result.method.clone(),
        path: result.path.clone(),
        verdict,
        status: None,
        size_bytes: None,
        timing_median_ms: None,
        timing_p95_ms: None,
        structure: None,
        excluded: Vec::new(),
        regressions: Vec::new(),
        errors: Vec::new(),
        notes: vec![note.to_owned()],
    }
}

pub fn compare(
    baseline: &Baseline,
    candidate: &Baseline,
    thresholds_for: &dyn Fn(&str) -> Thresholds,
    exclusions_for: &dyn Fn(&str) -> Vec<Rule>,
    ignore_timing: bool,
) -> Comparison {
    let mut endpoints = Vec::new();
    for cand in &candidate.endpoints {
        match baseline.endpoints.iter().find(|b| b.name == cand.name) {
            Some(base) => endpoints.push(compare_endpoint(
                base,
                cand,
                &thresholds_for(&cand.name),
                &exclusions_for(&cand.name),
                ignore_timing,
            )),
            None => {
                let mut entry = only_one_side(cand, Verdict::New, "not in the baseline");
                if cand.ok_samples < cand.samples {
                    entry.verdict = Verdict::Failed;
                    entry.errors = cand
                        .errors
                        .iter()
                        .map(|e| {
                            format!("{} of {} sample(s): {}", e.count, cand.samples, e.message)
                        })
                        .collect();
                }
                endpoints.push(entry);
            }
        }
    }
    for base in &baseline.endpoints {
        if !candidate.endpoints.iter().any(|c| c.name == base.name) {
            endpoints.push(only_one_side(
                base,
                Verdict::Missing,
                "not measured in the candidate",
            ));
        }
    }
    endpoints.sort_by(|a, b| a.name.cmp(&b.name));

    let mut summary = Summary::default();
    for e in &endpoints {
        match e.verdict {
            Verdict::Ok => summary.ok += 1,
            Verdict::New => summary.new += 1,
            Verdict::Missing => summary.missing += 1,
            Verdict::Regression => summary.regression += 1,
            Verdict::Failed => summary.failed += 1,
        }
    }
    let exit_code = if summary.failed > 0 {
        EXIT_REQUEST_FAILURE
    } else if summary.regression > 0 {
        EXIT_REGRESSION
    } else {
        EXIT_OK
    };

    let mut notes = Vec::new();
    if baseline.settings.samples != candidate.settings.samples
        || baseline.settings.warmup != candidate.settings.warmup
    {
        notes.push(format!(
            "sample counts differ: baseline {} sample(s) + {} warmup, candidate {} + {}",
            baseline.settings.samples,
            baseline.settings.warmup,
            candidate.settings.samples,
            candidate.settings.warmup
        ));
    }
    for (side, run) in [("baseline", baseline), ("candidate", candidate)] {
        if !run.settings.tls_verification {
            notes.push(format!(
                "the {side} was measured with TLS verification disabled"
            ));
        }
    }

    Comparison {
        baseline: RunInfo::of(baseline),
        candidate: RunInfo::of(candidate),
        timing_ignored: ignore_timing,
        summary,
        exit_code,
        notes,
        endpoints,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::baseline::{ErrorCount, RunSettings};
    use crate::stats::{SizeStats, TimingStats};
    use crate::structure::Structure;
    use serde_json::json;

    fn endpoint(name: &str, size: u64, median_ms: f64, body: serde_json::Value) -> EndpointResult {
        EndpointResult {
            name: name.into(),
            method: "GET".into(),
            path: format!("/{name}"),
            request_headers: vec![],
            samples: 5,
            ok_samples: 5,
            errors: vec![],
            statuses: vec![200],
            content_types: vec!["application/json".into()],
            body_kinds: vec![BodyKind::Json],
            json_error: None,
            size_bytes: Some(SizeStats {
                min: size,
                median: size,
                max: size,
            }),
            timing_ms: Some(TimingStats {
                min: median_ms,
                median: median_ms,
                p95: median_ms,
                max: median_ms,
                ttfb_median: median_ms,
            }),
            structure: Some(Structure::from_value(&body)),
            body: None,
        }
    }

    fn run(endpoints: Vec<EndpointResult>) -> Baseline {
        Baseline {
            schema_version: 1,
            tool: "api-response-profiler".into(),
            tool_version: "0".into(),
            label: "x".into(),
            base_url: "http://localhost".into(),
            created_at: "2026-01-01T00:00:00Z".into(),
            settings: RunSettings {
                samples: 5,
                warmup: 1,
                connect_timeout_ms: 1,
                timeout_ms: 1,
                max_response_bytes: 1,
                max_redirects: 0,
                tls_verification: true,
                bodies_stored: false,
            },
            endpoints,
        }
    }

    fn defaults(_: &str) -> Thresholds {
        Thresholds::default()
    }

    fn none(_: &str) -> Vec<Rule> {
        Vec::new()
    }

    #[test]
    fn identical_runs_are_ok() {
        let a = run(vec![endpoint("a", 100, 5.0, json!({"x": 1}))]);
        let c = compare(&a, &a, &defaults, &none, false);
        assert_eq!(c.exit_code, EXIT_OK);
        assert_eq!(c.endpoints[0].verdict, Verdict::Ok);
    }

    #[test]
    fn size_timing_and_structure_regressions() {
        let base = run(vec![endpoint("a", 100, 5.0, json!({"x": 1, "y": "s"}))]);
        let cand = run(vec![endpoint("a", 111, 20.0, json!({"x": "1", "z": true}))]);
        let c = compare(&base, &cand, &defaults, &none, false);
        let e = &c.endpoints[0];
        assert_eq!(e.verdict, Verdict::Regression);
        assert_eq!(
            e.regressions,
            vec![
                "1 field path(s) removed",
                "1 field type change(s)",
                "median size +11.0% exceeds the +10% limit",
                "median time +300.0% (+15.0 ms) exceeds the +50% and +10 ms limits",
            ]
        );
        assert_eq!(c.exit_code, EXIT_REGRESSION);

        // Ignoring timing drops only the timing regression.
        let c = compare(&base, &cand, &defaults, &none, true);
        assert_eq!(c.endpoints[0].regressions.len(), 3);
        assert!(c.timing_ignored);
    }

    #[test]
    fn exclusions_apply_to_both_sides_and_leave_size_and_timing_alone() {
        let base = run(vec![endpoint(
            "a",
            100,
            5.0,
            json!({"id": 1, "meta": {"generated_at": "t", "request_id": "r"}}),
        )]);
        let cand = run(vec![endpoint(
            "a",
            150,
            5.0,
            json!({"id": 1, "meta": {"generated_at": null, "trace": "x"}}),
        )]);
        let rules = |_: &str| {
            crate::exclude::parse_list(
                &[
                    "/meta/generated_at".to_owned(),
                    "/meta/request_id".to_owned(),
                    "/meta/trace".to_owned(),
                    "/items/0".to_owned(),
                ],
                "exclude",
            )
            .unwrap()
        };
        // Without rules: a removed field and a type change.
        let plain = compare(&base, &cand, &defaults, &none, true);
        assert_eq!(
            plain.endpoints[0].regressions,
            vec![
                "1 field path(s) removed",
                "1 field type change(s)",
                "median size +50.0% exceeds the +10% limit"
            ]
        );
        assert!(plain.endpoints[0].excluded.is_empty());

        let c = compare(&base, &cand, &defaults, &rules, true);
        let e = &c.endpoints[0];
        assert!(e.structure.as_ref().unwrap().is_empty());
        // The size regression is untouched: exclusions never change sizes.
        assert_eq!(
            e.regressions,
            vec!["median size +50.0% exceeds the +10% limit"]
        );
        assert_eq!(e.size_bytes.as_ref().unwrap().candidate, 150.0);
        let counts: Vec<(&str, usize, usize)> = e
            .excluded
            .iter()
            .map(|m| (m.rule.as_str(), m.baseline_paths, m.candidate_paths))
            .collect();
        assert_eq!(
            counts,
            vec![
                ("/meta/generated_at", 1, 1),
                ("/meta/request_id", 1, 0),
                ("/meta/trace", 0, 1),
                ("/items/0", 0, 0)
            ]
        );
        assert_eq!(
            e.notes,
            vec![
                "exclusion rule /items/0 matched nothing: array indexes are not supported; use * for array elements"
            ]
        );
        // The inputs are not modified.
        assert_eq!(base.endpoints[0].structure.as_ref().unwrap().paths.len(), 5);
    }

    #[test]
    fn thresholds_decide() {
        let base = run(vec![endpoint("a", 100, 5.0, json!({"x": 1}))]);
        let cand = run(vec![endpoint("a", 110, 14.0, json!({"x": 1, "new": 1}))]);
        // +10% size is at the limit, +9 ms is under the 10 ms floor, added fields allowed.
        assert_eq!(
            compare(&base, &cand, &defaults, &none, false).exit_code,
            EXIT_OK
        );
        let strict = |_: &str| Thresholds {
            size_increase_percent: Some(5.0),
            timing_min_delta_ms: 1.0,
            fail_on_added_fields: true,
            ..Thresholds::default()
        };
        let c = compare(&base, &cand, &strict, &none, false);
        assert_eq!(
            c.endpoints[0].regressions.len(),
            3,
            "{:?}",
            c.endpoints[0].regressions
        );
        let shrink = |_: &str| Thresholds {
            size_decrease_percent: Some(20.0),
            ..Thresholds::default()
        };
        let small = run(vec![endpoint("a", 50, 5.0, json!({"x": 1}))]);
        let c = compare(&base, &small, &shrink, &none, false);
        assert_eq!(
            c.endpoints[0].regressions,
            vec!["median size -50.0% exceeds the -20% limit"]
        );
    }

    #[test]
    fn failures_take_precedence_and_missing_or_new_do_not_fail() {
        let base = run(vec![
            endpoint("a", 100, 5.0, json!(1)),
            endpoint("gone", 1, 1.0, json!(1)),
        ]);
        let mut failing = endpoint("a", 500, 5.0, json!("changed"));
        failing.ok_samples = 3;
        failing.errors = vec![ErrorCount {
            message: "timed out".into(),
            count: 2,
        }];
        let cand = run(vec![failing, endpoint("added", 1, 1.0, json!(1))]);
        let c = compare(&base, &cand, &defaults, &none, false);
        let verdicts: Vec<(&str, Verdict)> = c
            .endpoints
            .iter()
            .map(|e| (e.name.as_str(), e.verdict))
            .collect();
        assert_eq!(
            verdicts,
            vec![
                ("a", Verdict::Failed),
                ("added", Verdict::New),
                ("gone", Verdict::Missing)
            ]
        );
        assert_eq!(c.endpoints[0].errors, vec!["2 of 5 sample(s): timed out"]);
        assert!(!c.endpoints[0].regressions.is_empty());
        assert_eq!(c.exit_code, EXIT_REQUEST_FAILURE);
    }

    #[test]
    fn status_and_body_kind_changes() {
        let base = run(vec![endpoint("a", 100, 5.0, json!({"x": 1}))]);
        let mut cand_e = endpoint("a", 100, 5.0, json!({"x": 1}));
        cand_e.statuses = vec![500];
        cand_e.body_kinds = vec![BodyKind::InvalidJson];
        cand_e.json_error = Some("expected value at line 1 column 1".into());
        cand_e.structure = None;
        let c = compare(&base, &run(vec![cand_e]), &defaults, &none, false);
        let e = &c.endpoints[0];
        assert_eq!(
            e.regressions,
            vec![
                "status changed from 200 to 500",
                "response body is no longer only JSON: invalid-json (was json)"
            ]
        );
        assert!(e.notes.iter().any(|n| n.contains("line 1 column 1")));
    }
}
