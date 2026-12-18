//! Terminal, Markdown and JSON rendering. Renderers are pure functions of
//! their input, so the same comparison always renders byte-identically.

use std::fmt::Write as _;

use crate::baseline::Baseline;
use crate::compare::{
    Comparison, EndpointComparison, Metric, Verdict, signed_one_decimal, signed_percent,
};
use crate::config::Plan;
use crate::exclude::RuleMatch;
use crate::structure::StructureDiff;

/// Structure entries listed per endpoint in terminal and Markdown reports;
/// the JSON report always has all of them.
pub const MAX_LISTED_PATHS: usize = 50;

pub const TIMING_NOTE: &str = "Timing is wall-clock time measured by one client and is noisy; see \"Timing limitations\" in the README.";

/// Make control characters (other than newlines) visible, so text from a
/// server or config file cannot drive the terminal.
pub fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() && c != '\n' {
            let _ = write!(out, "\\u{{{:x}}}", c as u32);
        } else {
            out.push(c);
        }
    }
    out
}

fn ms(value: f64) -> String {
    format!("{value:.1} ms")
}

fn exit_explanation(code: u8) -> &'static str {
    match code {
        0 => "Exit status 0: no regression beyond the thresholds.",
        1 => "Exit status 1: at least one endpoint regressed beyond its thresholds.",
        3 => "Exit status 3: requests failed, so the comparison is incomplete.",
        _ => "Exit status 2: usage or configuration error.",
    }
}

fn verdict_label(verdict: Verdict) -> String {
    verdict.name().to_ascii_uppercase()
}

fn bytes_line(metric: &Metric) -> String {
    format!(
        "{} B -> {} B ({:+} B, {})",
        metric.baseline as u64,
        metric.candidate as u64,
        metric.delta as i64,
        signed_percent(metric.percent)
    )
}

fn ms_line(metric: &Metric) -> String {
    format!(
        "{} -> {} ({} ms, {})",
        ms(metric.baseline),
        ms(metric.candidate),
        signed_one_decimal(metric.delta),
        signed_percent(metric.percent)
    )
}

fn flag(metric: &Metric) -> &'static str {
    if metric.regression {
        "  <- regression"
    } else {
        ""
    }
}

fn structure_counts(diff: &StructureDiff) -> String {
    if diff.is_empty() {
        return "unchanged".to_owned();
    }
    format!(
        "{} added, {} removed, {} type change(s)",
        diff.added.len(),
        diff.removed.len(),
        diff.changed.len()
    )
}

/// One line per structural change: `+` added, `-` removed, `~` type changed.
fn structure_lines(diff: &StructureDiff) -> Vec<(char, String, String)> {
    let mut lines: Vec<(char, String, String)> = Vec::new();
    for p in &diff.added {
        lines.push(('+', p.path.clone(), p.types.clone()));
    }
    for p in &diff.removed {
        lines.push(('-', p.path.clone(), p.types.clone()));
    }
    for c in &diff.changed {
        lines.push((
            '~',
            c.path.clone(),
            format!("{} -> {}", c.baseline, c.candidate),
        ));
    }
    lines.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    lines
}

/// `2 baseline path(s), 1 candidate path(s)`, or `no matching path`.
fn exclusion_counts(m: &RuleMatch) -> String {
    if m.matched() {
        format!(
            "{} baseline path(s), {} candidate path(s)",
            m.baseline_paths, m.candidate_paths
        )
    } else {
        "no matching path".to_owned()
    }
}

fn terminal_endpoint(out: &mut String, e: &EndpointComparison) {
    let _ = writeln!(
        out,
        "{}  {}  {} {}",
        verdict_label(e.verdict),
        e.name,
        e.method,
        e.path
    );
    if let Some(status) = &e.status {
        let codes = |c: &[u16]| c.iter().map(u16::to_string).collect::<Vec<_>>().join(", ");
        if status.changed {
            let _ = writeln!(
                out,
                "  status     {} -> {}",
                codes(&status.baseline),
                codes(&status.candidate)
            );
        } else {
            let _ = writeln!(out, "  status     {}", codes(&status.candidate));
        }
    }
    if let Some(m) = &e.size_bytes {
        let _ = writeln!(out, "  size       {}{}", bytes_line(m), flag(m));
    }
    if let Some(m) = &e.timing_median_ms {
        let _ = writeln!(out, "  median     {}{}", ms_line(m), flag(m));
    }
    if let Some(m) = &e.timing_p95_ms {
        let _ = writeln!(out, "  p95        {}{}", ms_line(m), flag(m));
    }
    if let Some(diff) = &e.structure {
        let _ = writeln!(out, "  structure  {}", structure_counts(diff));
        let lines = structure_lines(diff);
        let width = lines
            .iter()
            .take(MAX_LISTED_PATHS)
            .map(|l| l.1.chars().count())
            .max()
            .unwrap_or(0);
        for (sign, path, types) in lines.iter().take(MAX_LISTED_PATHS) {
            let _ = writeln!(out, "    {sign} {path:<width$}  {types}");
        }
        if lines.len() > MAX_LISTED_PATHS {
            let _ = writeln!(
                out,
                "    ... {} more (see the JSON report)",
                lines.len() - MAX_LISTED_PATHS
            );
        }
    }
    if !e.excluded.is_empty() {
        let _ = writeln!(out, "  excluded:");
        for m in &e.excluded {
            let _ = writeln!(out, "    - {}: {}", m.rule, exclusion_counts(m));
        }
    }
    for (title, items) in [
        ("errors", &e.errors),
        ("regressions", &e.regressions),
        ("notes", &e.notes),
    ] {
        if !items.is_empty() {
            let _ = writeln!(out, "  {title}:");
            for item in items {
                let _ = writeln!(out, "    - {item}");
            }
        }
    }
}

fn run_line(role: &str, run: &crate::compare::RunInfo) -> String {
    format!(
        "{role} {}  {}  {}  {} sample(s) + {} warmup{}",
        run.label,
        run.base_url,
        run.created_at,
        run.samples,
        run.warmup,
        if run.tls_verification {
            ""
        } else {
            "  TLS VERIFICATION DISABLED"
        }
    )
}

pub fn terminal(c: &Comparison) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{}", run_line("Baseline: ", &c.baseline));
    let _ = writeln!(out, "{}", run_line("Candidate:", &c.candidate));
    if c.timing_ignored {
        let _ = writeln!(out, "Timing thresholds: off (--ignore-timing)");
    }
    for note in &c.notes {
        let _ = writeln!(out, "Note: {note}");
    }
    for e in &c.endpoints {
        out.push('\n');
        terminal_endpoint(&mut out, e);
    }
    let s = &c.summary;
    let _ = writeln!(
        out,
        "\nSummary: {} ok, {} regression(s), {} failed, {} new, {} missing",
        s.ok, s.regression, s.failed, s.new, s.missing
    );
    let _ = writeln!(out, "{}", exit_explanation(c.exit_code));
    let _ = writeln!(out, "{TIMING_NOTE}");
    visible(&out)
}

fn html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
}

fn code(text: &str) -> String {
    format!("<code>{}</code>", html(text))
}

/// Escape text so Markdown renders it literally, including inside tables.
fn md(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' | '\r' => out.push(' '),
            '\\' | '`' | '*' | '_' | '[' | ']' | '|' | '~' | '#' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn md_metric_bytes(m: &Option<Metric>) -> String {
    match m {
        Some(m) => format!(
            "{} → {} B ({}){}",
            m.baseline as u64,
            m.candidate as u64,
            signed_percent(m.percent),
            if m.regression { " **over limit**" } else { "" }
        ),
        None => "–".to_owned(),
    }
}

fn md_metric_ms(m: &Option<Metric>) -> String {
    match m {
        Some(m) => format!(
            "{:.1} → {:.1} ms ({}){}",
            m.baseline,
            m.candidate,
            signed_percent(m.percent),
            if m.regression { " **over limit**" } else { "" }
        ),
        None => "–".to_owned(),
    }
}

pub fn markdown(c: &Comparison) -> String {
    let mut out = String::new();
    let s = &c.summary;
    let _ = writeln!(
        out,
        "## API response comparison: {} → {}\n",
        md(&c.baseline.label),
        md(&c.candidate.label)
    );
    let _ = writeln!(
        out,
        "**{} ok, {} regression(s), {} failed, {} new, {} missing.** {}\n",
        s.ok,
        s.regression,
        s.failed,
        s.new,
        s.missing,
        exit_explanation(c.exit_code)
    );
    let _ = writeln!(
        out,
        "| Endpoint | Request | Verdict | Status | Size (median) | Time (median) | Time (p95) | Structure |"
    );
    let _ = writeln!(out, "| --- | --- | --- | --- | --- | --- | --- | --- |");
    for e in &c.endpoints {
        let status = match &e.status {
            Some(st) if st.changed => format!(
                "{} → {}",
                st.baseline
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
                st.candidate
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(st) => st
                .candidate
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", "),
            None => "–".to_owned(),
        };
        let structure = e
            .structure
            .as_ref()
            .map(structure_counts)
            .unwrap_or_else(|| "–".to_owned());
        let verdict = match e.verdict {
            Verdict::Ok => "ok".to_owned(),
            other => format!("**{}**", other.name()),
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {} | {} | {} |",
            md(&e.name),
            code(&format!("{} {}", e.method, e.path)),
            verdict,
            status,
            md_metric_bytes(&e.size_bytes),
            md_metric_ms(&e.timing_median_ms),
            md_metric_ms(&e.timing_p95_ms),
            structure
        );
    }
    for e in &c.endpoints {
        let lines = e
            .structure
            .as_ref()
            .map(structure_lines)
            .unwrap_or_default();
        if e.errors.is_empty()
            && e.regressions.is_empty()
            && e.notes.is_empty()
            && lines.is_empty()
            && e.excluded.is_empty()
        {
            continue;
        }
        let _ = writeln!(out, "\n### {}: {}\n", md(&e.name), e.verdict.name());
        for (title, items) in [
            ("Error", &e.errors),
            ("Regression", &e.regressions),
            ("Note", &e.notes),
        ] {
            for item in items {
                let _ = writeln!(out, "- {title}: {}", md(item));
            }
        }
        if !lines.is_empty() {
            let _ = writeln!(out, "\n| Change | Path | Type |\n| --- | --- | --- |");
            for (sign, path, types) in lines.iter().take(MAX_LISTED_PATHS) {
                let kind = match sign {
                    '+' => "added",
                    '-' => "removed",
                    _ => "type changed",
                };
                let _ = writeln!(
                    out,
                    "| {kind} | {} | {} |",
                    code(path),
                    md(&types.replace("->", "→"))
                );
            }
            if lines.len() > MAX_LISTED_PATHS {
                let _ = writeln!(
                    out,
                    "\n{} more change(s) are listed in the JSON report.",
                    lines.len() - MAX_LISTED_PATHS
                );
            }
        }
        if !e.excluded.is_empty() {
            let _ = writeln!(out, "\n| Exclusion rule | Excluded paths |\n| --- | --- |");
            for m in &e.excluded {
                let _ = writeln!(out, "| {} | {} |", code(&m.rule), exclusion_counts(m));
            }
        }
    }
    let _ = writeln!(out);
    for (role, run) in [("Baseline", &c.baseline), ("Candidate", &c.candidate)] {
        let _ = writeln!(
            out,
            "- {role}: {} ({}), {}, {} sample(s) + {} warmup{}",
            md(&run.label),
            code(&run.base_url),
            md(&run.created_at),
            run.samples,
            run.warmup,
            if run.tls_verification {
                ""
            } else {
                ", **TLS verification disabled**"
            }
        );
    }
    if c.timing_ignored {
        let _ = writeln!(out, "- Timing thresholds: off (\\-\\-ignore\\-timing)");
    }
    for note in &c.notes {
        let _ = writeln!(out, "- Note: {}", md(note));
    }
    let _ = writeln!(out, "\n{}", md(TIMING_NOTE));
    visible(&out)
}

pub fn json(c: &Comparison) -> String {
    let mut text = serde_json::to_string_pretty(c).expect("comparison serializes");
    text.push('\n');
    text
}

fn pad(text: &str, width: usize) -> String {
    let len = text.chars().count();
    format!("{text}{}", " ".repeat(width.saturating_sub(len)))
}

/// Summary of a snapshot run.
pub fn snapshot(b: &Baseline) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Snapshot {}  {}  {} sample(s) + {} warmup per endpoint{}",
        b.label,
        b.base_url,
        b.settings.samples,
        b.settings.warmup,
        if b.settings.tls_verification {
            ""
        } else {
            "  TLS VERIFICATION DISABLED"
        }
    );
    let name_width = b
        .endpoints
        .iter()
        .map(|e| e.name.chars().count())
        .max()
        .unwrap_or(0);
    let request_width = b
        .endpoints
        .iter()
        .map(|e| e.method.len() + 1 + e.path.chars().count())
        .max()
        .unwrap_or(0);
    let mut failed = 0;
    for e in &b.endpoints {
        let request = format!("{} {}", e.method, e.path);
        let verdict = if e.ok_samples < e.samples {
            failed += 1;
            "failed"
        } else {
            "ok"
        };
        let mut line = format!(
            "{}  {}  {}",
            pad(verdict, 6),
            pad(&e.name, name_width),
            pad(&request, request_width)
        );
        if e.ok_samples > 0 {
            let statuses = e
                .statuses
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let _ = write!(line, "  {statuses}");
            if let Some(size) = &e.size_bytes {
                let _ = write!(line, "  {} B", size.median);
            }
            if let Some(t) = &e.timing_ms {
                let _ = write!(line, "  median {}  p95 {}", ms(t.median), ms(t.p95));
            }
            let kinds: Vec<&str> = e.body_kinds.iter().map(|k| k.name()).collect();
            let _ = write!(line, "  {}", kinds.join(","));
            if let Some(s) = &e.structure {
                let _ = write!(line, ", {} path(s)", s.paths.len());
            }
        }
        let _ = writeln!(out, "{}", line.trim_end());
        if e.ok_samples < e.samples {
            let _ = writeln!(
                out,
                "        {} of {} sample(s) failed:",
                e.failed_samples(),
                e.samples
            );
        }
        for error in &e.errors {
            let _ = writeln!(out, "        {}x {}", error.count, error.message);
        }
        if let Some(error) = &e.json_error {
            let _ = writeln!(out, "        invalid JSON: {error}");
        }
    }
    let _ = writeln!(
        out,
        "{} endpoint(s), {} with failed samples.",
        b.endpoints.len(),
        failed
    );
    visible(&out)
}

/// The requests a config would send, without sending them.
pub fn plan(plan: &Plan) -> String {
    let s = &plan.settings;
    let mut out = String::new();
    let _ = writeln!(out, "Target: {}  {}", plan.label, plan.base_display);
    let _ = writeln!(
        out,
        "Settings: {} sample(s) + {} warmup per endpoint; connect timeout {} ms; total timeout {} ms; \
         max response {} bytes; redirects {}; proxy {}; TLS verification {}",
        s.samples,
        s.warmup,
        s.connect_timeout.as_millis(),
        s.timeout.as_millis(),
        s.max_response_bytes,
        if s.max_redirects == 0 {
            "off".to_owned()
        } else {
            format!("up to {} (same origin only)", s.max_redirects)
        },
        if s.use_env_proxy {
            "from environment"
        } else {
            "off"
        },
        if s.insecure_skip_tls_verify {
            "DISABLED"
        } else {
            "on"
        }
    );
    let per_endpoint = u64::from(s.samples) + u64::from(s.warmup);
    let _ = writeln!(
        out,
        "{} endpoint(s), {} request(s):",
        plan.endpoints.len(),
        per_endpoint * plan.endpoints.len() as u64
    );
    let name_width = plan
        .endpoints
        .iter()
        .map(|e| e.name.chars().count())
        .max()
        .unwrap_or(0);
    let request_width = plan
        .endpoints
        .iter()
        .map(|e| e.method.as_str().len() + 1 + e.display_path.chars().count())
        .max()
        .unwrap_or(0);
    for e in &plan.endpoints {
        let request = format!("{} {}", e.method, e.display_path);
        let mut line = format!(
            "  {}  {}",
            pad(&e.name, name_width),
            pad(&request, request_width)
        );
        if !e.header_names.is_empty() {
            let _ = write!(line, "  headers: {}", e.header_names.join(", "));
        }
        if e.body.is_some() {
            line.push_str("  body: yes");
        }
        if e.side_effects {
            line.push_str("  [side effects approved]");
        }
        let _ = writeln!(out, "{}", line.trim_end());
    }
    let _ = writeln!(out, "No requests were sent.");
    visible(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_become_visible() {
        assert_eq!(
            visible("a\u{1b}[31mb\r\n\tc"),
            "a\\u{1b}[31mb\\u{d}\n\\u{9}c"
        );
    }

    #[test]
    fn markdown_escaping() {
        assert_eq!(
            md("a|b *c* <x> `d` [e](f)"),
            "a\\|b \\*c\\* &lt;x&gt; \\`d\\` \\[e\\](f)"
        );
        assert_eq!(
            code("$[\"a|b\"]<x>"),
            "<code>$[\"a&#124;b\"]&lt;x&gt;</code>"
        );
    }
}
