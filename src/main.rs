use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};

mod baseline;
mod compare;
mod config;
mod exclude;
mod measure;
mod redact;
mod report;
mod stats;
mod structure;
mod thresholds;

use compare::{EXIT_OK, EXIT_REQUEST_FAILURE, EXIT_USAGE};
use redact::Redactor;

#[derive(Debug, Parser)]
#[command(
    name = "api-response-profiler",
    version,
    about = "Compare HTTP API response size, timing and JSON structure between application versions",
    after_help = "Exit status: 0 no regression, 1 regression beyond a threshold, \
                  2 usage, config or file error, 3 request failures."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Measure the configured endpoints and write a baseline snapshot.
    Snapshot(SnapshotArgs),
    /// Compare a candidate with a baseline snapshot. The candidate is measured
    /// now from the config, or read from a second snapshot with --candidate.
    Compare(CompareArgs),
    /// Validate a config and list the requests it would send, without sending any.
    Plan(PlanArgs),
}

#[derive(Debug, Args)]
struct TargetArgs {
    /// Named base URL from the config's [targets] table.
    #[arg(long, conflicts_with = "base_url")]
    target: Option<String>,
    /// Base URL to measure instead of a configured target.
    #[arg(long, value_name = "URL")]
    base_url: Option<String>,
    /// Label for this run in reports (defaults to the target name).
    #[arg(long)]
    label: Option<String>,
}

#[derive(Debug, Args)]
struct RequestArgs {
    #[command(flatten)]
    target: TargetArgs,
    /// Measured requests per endpoint (overrides settings.samples).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1000))]
    samples: Option<u32>,
    /// Unmeasured warm-up requests per endpoint (overrides settings.warmup).
    #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100))]
    warmup: Option<u32>,
    /// Send endpoints that use POST, PUT, PATCH or DELETE. Each such endpoint
    /// must also set allow_side_effects = true in the config.
    #[arg(long)]
    allow_side_effects: bool,
    /// Disable TLS certificate and hostname verification. Dangerous: only for
    /// throwaway test servers you control.
    #[arg(long)]
    insecure_skip_tls_verify: bool,
    /// Store the first response body of each endpoint in the snapshot
    /// (values of sensitive-looking keys are redacted). Off by default.
    #[arg(long)]
    store_bodies: bool,
}

#[derive(Debug, Args)]
struct SnapshotArgs {
    /// Config file (TOML) listing the endpoints to measure.
    #[arg(long, short)]
    config: PathBuf,
    #[command(flatten)]
    request: RequestArgs,
    /// Where to write the baseline snapshot (JSON).
    #[arg(long, short)]
    output: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
enum Format {
    #[default]
    Terminal,
    Json,
    Markdown,
}

#[derive(Debug, Args)]
struct CompareArgs {
    /// Baseline snapshot to compare against.
    #[arg(long)]
    baseline: PathBuf,
    /// Second snapshot to use as the candidate instead of measuring; no
    /// requests are sent.
    #[arg(
        long,
        conflicts_with_all = [
            "target", "base_url", "samples", "warmup", "allow_side_effects",
            "insecure_skip_tls_verify", "store_bodies", "save_candidate", "label"
        ]
    )]
    candidate: Option<PathBuf>,
    /// Config file: the endpoints to measure, and the thresholds. With
    /// --candidate only the thresholds are used.
    #[arg(long, short)]
    config: Option<PathBuf>,
    #[command(flatten)]
    request: RequestArgs,
    /// Also write the measured candidate as a snapshot.
    #[arg(long, value_name = "PATH")]
    save_candidate: Option<PathBuf>,
    /// Report format on standard output.
    #[arg(long, value_enum, default_value_t)]
    format: Format,
    /// Also write the JSON report to this file.
    #[arg(long, value_name = "PATH")]
    write_json: Option<PathBuf>,
    /// Also write the Markdown report to this file.
    #[arg(long, value_name = "PATH")]
    write_markdown: Option<PathBuf>,
    /// Report timing, but never count it as a regression.
    #[arg(long)]
    ignore_timing: bool,
}

#[derive(Debug, Args)]
struct PlanArgs {
    /// Config file (TOML) listing the endpoints.
    #[arg(long, short)]
    config: PathBuf,
    #[command(flatten)]
    target: TargetArgs,
    /// Measured requests per endpoint (overrides settings.samples).
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=1000))]
    samples: Option<u32>,
    /// Unmeasured warm-up requests per endpoint (overrides settings.warmup).
    #[arg(long, value_parser = clap::value_parser!(u32).range(0..=100))]
    warmup: Option<u32>,
    /// Check the plan as if --allow-side-effects were given.
    #[arg(long)]
    allow_side_effects: bool,
}

struct Failure {
    code: u8,
    message: String,
}

fn usage(message: impl Into<String>) -> Failure {
    Failure {
        code: EXIT_USAGE,
        message: message.into(),
    }
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// All output goes through these helpers, which scrub registered secrets.
fn print_stdout(redactor: &Redactor, text: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(redactor.scrub(text).as_bytes());
    let _ = stdout.flush();
}

fn warn(redactor: &Redactor, message: &str) {
    eprintln!("warning: {}", report::visible(&redactor.scrub(message)));
}

fn write_file(redactor: &Redactor, path: &Path, text: &str) -> Result<(), Failure> {
    std::fs::write(path, redactor.scrub(text))
        .map_err(|e| usage(format!("cannot write {}: {e}", path.display())))
}

fn load_config(path: &Path, redactor: &mut Redactor) -> Result<config::ConfigFile, Failure> {
    let config = config::parse(path).map_err(usage)?;
    *redactor = Redactor::with_extra_names(&config.redaction.names);
    Ok(config)
}

fn measure_plan(
    config: &config::ConfigFile,
    request: &RequestArgs,
    default_label: &str,
    redactor: &mut Redactor,
) -> Result<baseline::Baseline, Failure> {
    let target = &request.target;
    let options = config::ResolveOptions {
        target: target.target.as_deref(),
        base_url: target.base_url.as_deref(),
        // Without a target name to fall back on, label --base-url runs by role.
        label: target
            .label
            .as_deref()
            .or(target.base_url.as_ref().map(|_| default_label)),
        samples: request.samples,
        warmup: request.warmup,
        allow_side_effects: request.allow_side_effects,
        insecure_skip_tls_verify: request.insecure_skip_tls_verify,
    };
    let plan = config::resolve(config, &options, &env_var, redactor).map_err(usage)?;
    for warning in &plan.warnings {
        warn(redactor, warning);
    }
    if request.store_bodies {
        warn(
            redactor,
            "--store-bodies: response bodies are written to the snapshot. Values of \
             sensitive-looking keys are redacted, but bodies can still contain personal or \
             confidential data.",
        );
    }
    measure::run(&plan, redactor, request.store_bodies).map_err(|message| Failure {
        code: EXIT_REQUEST_FAILURE,
        message,
    })
}

fn has_failures(b: &baseline::Baseline) -> bool {
    b.endpoints.iter().any(|e| e.ok_samples < e.samples)
}

fn snapshot(args: SnapshotArgs, redactor: &mut Redactor) -> Result<u8, Failure> {
    let config = load_config(&args.config, redactor)?;
    let snapshot = measure_plan(&config, &args.request, "baseline", redactor)?;
    write_file(redactor, &args.output, &baseline::to_json(&snapshot))?;
    let mut text = report::snapshot(&snapshot);
    text.push_str(&format!(
        "Snapshot written to {} (response bodies {}).\n",
        args.output.display(),
        if args.request.store_bodies {
            "stored"
        } else {
            "not stored"
        }
    ));
    print_stdout(redactor, &text);
    Ok(if has_failures(&snapshot) {
        EXIT_REQUEST_FAILURE
    } else {
        EXIT_OK
    })
}

fn compare(args: CompareArgs, redactor: &mut Redactor) -> Result<u8, Failure> {
    let config = match &args.config {
        Some(path) => Some(load_config(path, redactor)?),
        None => None,
    };
    let base = baseline::load(&args.baseline).map_err(usage)?;
    let candidate = match &args.candidate {
        Some(path) => baseline::load(path).map_err(usage)?,
        None => {
            let config = config.as_ref().ok_or_else(|| {
                usage(
                    "compare needs --config to measure a candidate, \
                     or --candidate with a second snapshot",
                )
            })?;
            let candidate = measure_plan(config, &args.request, "candidate", redactor)?;
            if let Some(path) = &args.save_candidate {
                write_file(redactor, path, &baseline::to_json(&candidate))?;
            }
            candidate
        }
    };
    let comparison = compare::compare(
        &base,
        &candidate,
        &|name| config::thresholds_for(config.as_ref(), name),
        &|name| config::exclusions_for(config.as_ref(), name),
        args.ignore_timing,
    );
    if let Some(path) = &args.write_json {
        write_file(redactor, path, &report::json(&comparison))?;
    }
    if let Some(path) = &args.write_markdown {
        write_file(redactor, path, &report::markdown(&comparison))?;
    }
    let text = match args.format {
        Format::Terminal => report::terminal(&comparison),
        Format::Json => report::json(&comparison),
        Format::Markdown => report::markdown(&comparison),
    };
    print_stdout(redactor, &text);
    Ok(comparison.exit_code)
}

fn plan(args: PlanArgs, redactor: &mut Redactor) -> Result<u8, Failure> {
    let config = load_config(&args.config, redactor)?;
    let options = config::ResolveOptions {
        target: args.target.target.as_deref(),
        base_url: args.target.base_url.as_deref(),
        label: args.target.label.as_deref(),
        samples: args.samples,
        warmup: args.warmup,
        allow_side_effects: args.allow_side_effects,
        insecure_skip_tls_verify: false,
    };
    let plan = config::resolve(&config, &options, &env_var, redactor).map_err(usage)?;
    for warning in &plan.warnings {
        warn(redactor, warning);
    }
    print_stdout(redactor, &report::plan(&plan));
    Ok(EXIT_OK)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut redactor = Redactor::default();
    let result = match cli.command {
        Command::Snapshot(args) => snapshot(args, &mut redactor),
        Command::Compare(args) => compare(args, &mut redactor),
        Command::Plan(args) => plan(args, &mut redactor),
    };
    let code = match result {
        Ok(code) => code,
        Err(failure) => {
            eprintln!(
                "error: {}",
                report::visible(&redactor.scrub(&failure.message))
            );
            failure.code
        }
    };
    ExitCode::from(code)
}
