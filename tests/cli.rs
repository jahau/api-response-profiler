//! End-to-end tests of the CLI against in-process mock HTTP servers on
//! loopback addresses. No test touches the external network.

mod support;

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::Value;
use support::{DEMO_TOKEN, Response, Server};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "api-response-profiler-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, contents: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, contents).unwrap();
        path.to_str().unwrap().to_owned()
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn run_with_env(args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_api-response-profiler"));
    command.args(args).current_dir(root());
    for var in [
        "DEMO_API_TOKEN",
        "TEST_TOKEN",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
    ] {
        command.env_remove(var);
    }
    for (name, value) in env {
        command.env(name, value);
    }
    command.output().unwrap()
}

fn run(args: &[&str]) -> Output {
    run_with_env(args, &[])
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .replace("\r\n", "\n")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone())
        .unwrap()
        .replace("\r\n", "\n")
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}

fn read_normalized(path: &str) -> String {
    fs::read_to_string(root().join(path))
        .unwrap()
        .replace("\r\n", "\n")
}

const QUICK: &str =
    "[settings]\nsamples = 2\nwarmup = 0\nconnect_timeout_ms = 2000\ntimeout_ms = 3000\n";

fn endpoint(name: &str, path: &str) -> String {
    format!("\n[[endpoints]]\nname = \"{name}\"\npath = \"{path}\"\n")
}

fn free_port_url() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    url
}

// ---------------------------------------------------------------- demo / README

const DEMO_COMPARE: [&str; 8] = [
    "compare",
    "--baseline",
    "examples/demo/baseline-v1.json",
    "--candidate",
    "examples/demo/baseline-v2.json",
    "--config",
    "examples/demo/profiler.toml",
    "--format",
];

#[test]
fn documented_demo_comparison_is_reproducible() {
    let output = run(&[&DEMO_COMPARE[..], &["terminal"]].concat());
    assert_eq!(code(&output), 1, "{}", stderr(&output));
    let expected = read_normalized("examples/demo/compare.txt");
    assert_eq!(stdout(&output), expected);
    let readme = read_normalized("README.md");
    let command = "$ api-response-profiler compare --baseline examples/demo/baseline-v1.json \\\n    --candidate examples/demo/baseline-v2.json --config examples/demo/profiler.toml\n";
    assert!(
        readme.contains(&format!("{command}{expected}```")),
        "README demo output is out of date"
    );

    let output = run(&[&DEMO_COMPARE[..], &["markdown"]].concat());
    assert_eq!(stdout(&output), read_normalized("examples/demo/compare.md"));
}

#[test]
fn committed_demo_outputs_hold_no_credentials_or_bodies() {
    for file in [
        "examples/demo/baseline-v1.json",
        "examples/demo/baseline-v2.json",
        "examples/demo/compare.txt",
        "examples/demo/compare.md",
    ] {
        let text = read_normalized(file);
        assert!(!text.contains(DEMO_TOKEN), "{file}");
        // Response values (as opposed to structure) are not stored.
        assert!(!text.contains("Ada Lovelace"), "{file}");
        assert!(!text.contains("ada@example.com"), "{file}");
    }
}

#[test]
fn offline_comparison_is_deterministic_in_every_format() {
    for format in ["terminal", "json", "markdown"] {
        let first = run(&[&DEMO_COMPARE[..], &[format]].concat());
        for _ in 0..2 {
            let again = run(&[&DEMO_COMPARE[..], &[format]].concat());
            assert_eq!(first.stdout, again.stdout, "{format}");
        }
    }
    let json: Value =
        serde_json::from_slice(&run(&[&DEMO_COMPARE[..], &["json"]].concat()).stdout).unwrap();
    assert_eq!(json["exit_code"], 1);
    let users = json["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "users")
        .unwrap();
    let added: Vec<&str> = users["structure"]["added"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        added,
        vec![
            "$.next_cursor",
            "$.users[].last_login",
            "$.users[].roles",
            "$.users[].roles[]"
        ]
    );
}

fn demo_servers() -> (Server, Server) {
    let v1 = Server::start(support::demo_handler(
        support::demo_dir(root(), "v1"),
        Duration::ZERO,
    ));
    let v2 = Server::start(support::demo_handler(
        support::demo_dir(root(), "v2"),
        support::DEMO_V2_ORDERS_DELAY,
    ));
    (v1, v2)
}

#[test]
fn live_demo_snapshot_and_compare() {
    let (v1, v2) = demo_servers();
    let dir = TempDir::new("live-demo");
    let baseline = dir.path("v1.json");
    let env = [("DEMO_API_TOKEN", DEMO_TOKEN)];
    let config = "examples/demo/profiler.toml";
    let output = run_with_env(
        &[
            "snapshot",
            "--config",
            config,
            "--base-url",
            &v1.url(),
            "--label",
            "v1",
            "--samples",
            "5",
            "--warmup",
            "1",
            "--output",
            &baseline,
        ],
        &env,
    );
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    assert!(stdout(&output).contains("3 endpoint(s), 0 with failed samples."));
    let snapshot: Value = serde_json::from_str(&dir.read("v1.json")).unwrap();
    assert_eq!(snapshot["schema_version"], 1);
    assert_eq!(snapshot["settings"]["samples"], 5);
    assert_eq!(
        snapshot["endpoints"][2]["statuses"],
        serde_json::json!([200])
    );

    let output = run_with_env(
        &[
            "compare",
            "--baseline",
            &baseline,
            "--config",
            config,
            "--base-url",
            &v2.url(),
            "--label",
            "v2",
            "--samples",
            "5",
            "--warmup",
            "1",
            "--write-json",
            &dir.path("report.json"),
            "--write-markdown",
            &dir.path("report.md"),
            "--save-candidate",
            &dir.path("v2.json"),
        ],
        &env,
    );
    assert_eq!(code(&output), 1, "{}", stderr(&output));
    let out = stdout(&output);
    for line in [
        "REGRESSION  users  GET /api/users",
        "  structure  4 added, 1 removed, 1 type change(s)",
        "    - $.users[].active      boolean",
        "    ~ $.users[].id          number -> string",
        "    + $.users[].roles[]     string",
    ] {
        assert!(out.contains(line), "missing {line:?} in\n{out}");
    }
    // The 40 ms delay is far above the 10 ms floor and 50 % limit.
    assert!(
        out.contains("REGRESSION  order  GET /api/orders/42"),
        "{out}"
    );
    let report: Value = serde_json::from_str(&dir.read("report.json")).unwrap();
    let order = &report["endpoints"][1];
    assert_eq!(order["name"], "order");
    assert_eq!(order["timing_median_ms"]["regression"], true);

    // Every request to the orders endpoint carried the token ...
    assert!(
        v2.requests()
            .iter()
            .filter(|r| r.path == "/api/orders/42")
            .all(|r| {
                r.header("authorization") == Some(format!("Bearer {DEMO_TOKEN}").as_str())
            })
    );
    // ... and it appears in no output.
    for text in [
        out,
        stderr(&output),
        dir.read("v1.json"),
        dir.read("v2.json"),
        dir.read("report.json"),
        dir.read("report.md"),
    ] {
        assert!(!text.contains(DEMO_TOKEN));
    }
}

// ---------------------------------------------------------------- failure modes

#[test]
fn timeouts_are_bounded_and_reported_as_request_failures() {
    let server = Server::start(|_| Response::json("{}").delay(Duration::from_secs(5)));
    let dir = TempDir::new("timeout");
    let config = dir.write(
        "c.toml",
        &format!(
            "[settings]\nsamples = 2\nwarmup = 0\ntimeout_ms = 300\n{}",
            endpoint("slow", "/slow")
        ),
    );
    let started = Instant::now();
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &server.url(),
        "-o",
        &dir.path("b.json"),
    ]);
    let elapsed = started.elapsed();
    assert_eq!(code(&output), 3, "{}", stderr(&output));
    assert!(elapsed < Duration::from_secs(4), "took {elapsed:?}");
    let out = stdout(&output);
    assert!(out.contains("failed  slow"), "{out}");
    assert!(out.contains("2 of 2 sample(s) failed:"), "{out}");
    assert!(
        out.contains("2x timed out after 300 ms (timeout_ms)"),
        "{out}"
    );
    let snapshot: Value = serde_json::from_str(&dir.read("b.json")).unwrap();
    assert_eq!(snapshot["endpoints"][0]["ok_samples"], 0);
}

#[test]
fn a_slow_body_counts_against_the_total_timeout() {
    // Headers arrive at once; the body does not finish within the timeout.
    let slow_body =
        Server::start(|_| Response::json(vec![b'1'; 64]).body_delay(Duration::from_secs(3)));
    let dir = TempDir::new("slow-body");
    let config = dir.write(
        "c.toml",
        &format!(
            "[settings]\nsamples = 1\nwarmup = 0\ntimeout_ms = 500\n{}",
            endpoint("a", "/a")
        ),
    );
    let started = Instant::now();
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &slow_body.url(),
        "-o",
        &dir.path("b.json"),
    ]);
    assert!(
        started.elapsed() < Duration::from_millis(2500),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(code(&output), 3);
    assert!(
        stdout(&output).contains("1x timed out after 500 ms"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn invalid_json_is_classified_and_compared() {
    let good = Server::start(|_| Response::json(r#"{"a": 1}"#));
    let bad = Server::start(|_| Response::json(r#"{"a": 1,,"secret-ish": "value-123"}"#));
    let text = Server::start(|_| Response::new(200, "text/plain", "hello"));
    let dir = TempDir::new("invalid-json");
    let config = dir.write("c.toml", &format!("{QUICK}{}", endpoint("a", "/a")));
    let base = dir.path("good.json");
    assert_eq!(
        code(&run(&[
            "snapshot",
            "-c",
            &config,
            "--base-url",
            &good.url(),
            "-o",
            &base
        ])),
        0
    );

    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &bad.url(),
        "-o",
        &dir.path("bad.json"),
    ]);
    assert_eq!(
        code(&output),
        0,
        "invalid JSON is a finding, not a request failure"
    );
    assert!(
        stdout(&output).contains("invalid JSON: ")
            && stdout(&output).contains("at line 1 column 9"),
        "{}",
        stdout(&output)
    );
    let snapshot = dir.read("bad.json");
    assert!(
        !snapshot.contains("value-123"),
        "parse errors never quote the body"
    );
    let snapshot: Value = serde_json::from_str(&snapshot).unwrap();
    assert_eq!(
        snapshot["endpoints"][0]["body_kinds"],
        serde_json::json!(["invalid-json"])
    );
    assert_eq!(snapshot["endpoints"][0]["structure"], Value::Null);

    let output = run(&[
        "compare",
        "--baseline",
        &base,
        "-c",
        &config,
        "--base-url",
        &bad.url(),
    ]);
    assert_eq!(code(&output), 1);
    assert!(
        stdout(&output).contains("response body is no longer only JSON: invalid-json (was json)")
    );

    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &text.url(),
        "-o",
        &dir.path("text.json"),
    ]);
    assert_eq!(code(&output), 0);
    assert!(stdout(&output).contains("non-json"), "{}", stdout(&output));
}

#[test]
fn large_responses_are_aborted_at_the_size_limit() {
    let big = vec![b'x'; 3 * 1024 * 1024];
    let declared_body = big.clone();
    let declared = Server::start(move |_| Response::json(declared_body.clone()));
    let streamed = Server::start(move |_| Response::json(big.clone()).without_content_length());
    let dir = TempDir::new("large");
    let config = dir.write(
        "c.toml",
        &format!(
            "[settings]\nsamples = 1\nwarmup = 0\nmax_response_bytes = 1048576\n{}",
            endpoint("big", "/big")
        ),
    );
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &declared.url(),
        "-o",
        &dir.path("a.json"),
    ]);
    assert_eq!(code(&output), 3);
    assert!(
        stdout(&output).contains("response declares 3145728 bytes, more than max_response_bytes (1048576); not downloaded"),
        "{}",
        stdout(&output)
    );
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &streamed.url(),
        "-o",
        &dir.path("b.json"),
    ]);
    assert_eq!(code(&output), 3);
    assert!(
        stdout(&output)
            .contains("response body exceeded max_response_bytes (1048576); download aborted"),
        "{}",
        stdout(&output)
    );
}

#[test]
fn large_responses_under_the_limit_are_measured() {
    let items: Vec<String> = (0..20_000)
        .map(|i| format!(r#"{{"id":{i},"name":"item {i}"}}"#))
        .collect();
    let body = format!("[{}]", items.join(","));
    let size = body.len();
    let server = Server::start(move |_| Response::json(body.clone()).without_content_length());
    let dir = TempDir::new("large-ok");
    let config = dir.write("c.toml", &format!("{QUICK}{}", endpoint("list", "/list")));
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &server.url(),
        "-o",
        &dir.path("b.json"),
    ]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let snapshot: Value = serde_json::from_str(&dir.read("b.json")).unwrap();
    assert_eq!(snapshot["endpoints"][0]["size_bytes"]["median"], size);
    assert_eq!(
        snapshot["endpoints"][0]["structure"]["paths"],
        serde_json::json!({"$": ["array"], "$[]": ["object"], "$[].id": ["number"], "$[].name": ["string"]})
    );
}

#[test]
fn connection_failures_exit_3() {
    let dir = TempDir::new("refused");
    let config = dir.write("c.toml", &format!("{QUICK}{}", endpoint("a", "/a")));
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &free_port_url(),
        "-o",
        &dir.path("b.json"),
    ]);
    assert_eq!(code(&output), 3);
    // Windows may retry a refused loopback connection until the connect
    // timeout, so a sample fails either way; other platforms refuse at once.
    let out = stdout(&output);
    assert!(out.contains("2 of 2 sample(s) failed:"), "{out}");
    let errors: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("        ") && l.contains("x "))
        .collect();
    assert!(!errors.is_empty(), "{out}");
    assert!(
        errors
            .iter()
            .all(|l| l.contains("connection failed")
                || l.contains("connect timed out after 2000 ms")),
        "{out}"
    );
}

#[test]
fn tls_is_verified_and_disabling_it_is_loud() {
    // A plain HTTP server cannot complete a TLS handshake.
    let server = Server::start(|_| Response::json("{}"));
    let https = format!("https://{}", server.addr);
    let dir = TempDir::new("tls");
    let config = dir.write("c.toml", &format!("{QUICK}{}", endpoint("a", "/a")));
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &https,
        "-o",
        &dir.path("b.json"),
    ]);
    assert_eq!(code(&output), 3, "{}", stdout(&output));
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &https,
        "--insecure-skip-tls-verify",
        "-o",
        &dir.path("b.json"),
    ]);
    assert!(stderr(&output).contains("TLS certificate and hostname verification is DISABLED"));
    assert!(stdout(&output).contains("TLS VERIFICATION DISABLED"));
    let snapshot: Value = serde_json::from_str(&dir.read("b.json")).unwrap();
    assert_eq!(snapshot["settings"]["tls_verification"], false);
}

// ---------------------------------------------------------------- exit codes

#[test]
fn exit_codes() {
    let server = Server::start(|_| Response::json(r#"{"a": 1}"#));
    let dir = TempDir::new("exit");
    let config = dir.write("c.toml", &format!("{QUICK}{}", endpoint("a", "/a")));
    let base = dir.path("b.json");
    assert_eq!(
        code(&run(&[
            "snapshot",
            "-c",
            &config,
            "--base-url",
            &server.url(),
            "-o",
            &base
        ])),
        0
    );
    // 0: unchanged (timing on loopback stays under the 10 ms floor).
    let output = run(&[
        "compare",
        "--baseline",
        &base,
        "-c",
        &config,
        "--base-url",
        &server.url(),
        "--ignore-timing",
    ]);
    assert_eq!(code(&output), 0, "{}", stdout(&output));
    assert!(stdout(&output).contains("Exit status 0"));
    // 3: the candidate cannot be reached.
    let output = run(&[
        "compare",
        "--baseline",
        &base,
        "-c",
        &config,
        "--base-url",
        &free_port_url(),
    ]);
    assert_eq!(code(&output), 3);
    assert!(stdout(&output).contains("FAILED  a"), "{}", stdout(&output));

    // 2: usage, config and file errors.
    let bad_schema = dir.write(
        "future.json",
        r#"{"tool": "api-response-profiler", "schema_version": 99}"#,
    );
    let unknown_field = dir.write(
        "unknown.toml",
        &format!("{QUICK}{}bogus = 1\n", endpoint("a", "/a")),
    );
    let missing_env = dir.write(
        "env.toml",
        &format!(
            "{QUICK}{}headers = {{ Authorization = \"Bearer ${{TEST_TOKEN}}\" }}\n",
            endpoint("a", "/a")
        ),
    );
    for (args, expected) in [
        (
            vec![
                "compare",
                "--baseline",
                "missing.json",
                "--candidate",
                &base,
            ],
            "cannot read baseline",
        ),
        (
            vec!["compare", "--baseline", &bad_schema, "--candidate", &base],
            "unsupported schema_version 99",
        ),
        (
            vec!["compare", "--baseline", &base],
            "compare needs --config",
        ),
        (
            vec![
                "snapshot",
                "-c",
                &unknown_field,
                "--base-url",
                &server.url(),
                "-o",
                &base,
            ],
            "unknown field `bogus`",
        ),
        (
            vec![
                "snapshot",
                "-c",
                &missing_env,
                "--base-url",
                &server.url(),
                "-o",
                &base,
            ],
            "environment variable TEST_TOKEN is not set",
        ),
        (
            vec!["snapshot", "-c", &config, "-o", &base],
            "choose a target with --target",
        ),
        (
            vec![
                "snapshot",
                "-c",
                &config,
                "--base-url",
                "ftp://x",
                "-o",
                &base,
            ],
            "http or https",
        ),
        (
            vec![
                "snapshot",
                "-c",
                &config,
                "--base-url",
                &server.url(),
                "--samples",
                "0",
                "-o",
                &base,
            ],
            "--samples",
        ),
        (
            vec![
                "compare",
                "--baseline",
                &base,
                "--candidate",
                &base,
                "--target",
                "x",
            ],
            "cannot be used with",
        ),
        (vec!["bogus-command"], "unrecognized subcommand"),
    ] {
        let output = run(&args);
        assert_eq!(code(&output), 2, "{args:?}: {}", stderr(&output));
        assert!(
            stderr(&output).contains(expected),
            "{args:?}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn regressions_follow_configured_thresholds() {
    let small = Server::start(|_| Response::json(r#"{"a": 1, "b": "x"}"#));
    let large =
        Server::start(|_| Response::json(r#"{"a": 1, "b": "xxxxxxxxxxxxxxxxxxxx", "c": true}"#));
    let dir = TempDir::new("thresholds");
    let strict = dir.write("strict.toml", &format!("{QUICK}{}", endpoint("a", "/a")));
    let lenient = dir.write(
        "lenient.toml",
        &format!(
            "{QUICK}{}[endpoints.thresholds]\nsize_increase_percent = \"off\"\n",
            endpoint("a", "/a")
        ),
    );
    let strict_added = dir.write(
        "added.toml",
        &format!(
            "{QUICK}[thresholds]\nsize_increase_percent = 500\nfail_on_added_fields = true\n{}",
            endpoint("a", "/a")
        ),
    );
    let base = dir.path("b.json");
    assert_eq!(
        code(&run(&[
            "snapshot",
            "-c",
            &strict,
            "--base-url",
            &small.url(),
            "-o",
            &base
        ])),
        0
    );
    let cand = dir.path("c.json");
    assert_eq!(
        code(&run(&[
            "snapshot",
            "-c",
            &strict,
            "--base-url",
            &large.url(),
            "-o",
            &cand
        ])),
        0
    );

    let output = run(&[
        "compare",
        "--baseline",
        &base,
        "--candidate",
        &cand,
        "-c",
        &strict,
        "--ignore-timing",
    ]);
    assert_eq!(code(&output), 1);
    assert!(
        stdout(&output).contains("median size +166.7% exceeds the +10% limit"),
        "{}",
        stdout(&output)
    );
    let output = run(&[
        "compare",
        "--baseline",
        &base,
        "--candidate",
        &cand,
        "-c",
        &lenient,
        "--ignore-timing",
    ]);
    assert_eq!(code(&output), 0, "{}", stdout(&output));
    let output = run(&[
        "compare",
        "--baseline",
        &base,
        "--candidate",
        &cand,
        "-c",
        &strict_added,
        "--ignore-timing",
    ]);
    assert_eq!(code(&output), 1);
    assert!(
        stdout(&output).contains("1 field path(s) added"),
        "{}",
        stdout(&output)
    );
    // Without a config the built-in defaults apply.
    assert_eq!(
        code(&run(&[
            "compare",
            "--baseline",
            &base,
            "--candidate",
            &cand
        ])),
        1
    );
}

// ---------------------------------------------------------------- exclusions

#[test]
fn demo_with_exclusions_matches_the_committed_output() {
    let args = [
        "compare",
        "--baseline",
        "examples/demo/baseline-v1.json",
        "--candidate",
        "examples/demo/baseline-v2.json",
        "--config",
        "examples/demo/profiler-exclusions.toml",
    ];
    let output = run(&args);
    assert_eq!(code(&output), 1, "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        read_normalized("examples/demo/compare-exclusions.txt")
    );
    // Without rules the JSON report has no "excluded" key at all, so
    // existing consumers see exactly the output they saw before.
    let plain = stdout(&run(&[&DEMO_COMPARE[..], &["json"]].concat()));
    assert!(!plain.contains("\"excluded\""), "{plain}");
    let json: Value =
        serde_json::from_slice(&run(&[&args[..], &["--format", "json"]].concat()).stdout).unwrap();
    let users = json["endpoints"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "users")
        .unwrap();
    assert_eq!(users["excluded"][0]["rule"], "/users/*/last_login");
    assert_eq!(users["excluded"][0]["paths"][0], "$.users[].last_login");
    assert!(json["endpoints"][0].get("excluded").is_none());
}

#[test]
fn exclusions_remove_volatile_fields_from_both_sides_only() {
    let base = Server::start(|_| {
        Response::json(
            r#"{"generated_at": "2026-12-01T00:00:00Z", "items": [{"id": 1, "created": "2026-11-30", "tags": {"k1": 1}}]}"#,
        )
    });
    // Same size, so only structure can fail.
    let cand = Server::start(|_| {
        Response::json(
            r#"{"generated_at": null                  , "items": [{"id": 1, "created": 1764460800  , "tags": {"k2": 1}}]}"#,
        )
    });
    let dir = TempDir::new("exclusions");
    let plain = dir.write("plain.toml", &format!("{QUICK}{}", endpoint("a", "/a")));
    let rules = dir.write(
        "rules.toml",
        &format!(
            "{QUICK}[comparison]\nexclude = [\"/generated_at\"]\n{}exclude = [\"/items/*/created\", \"/items/*/tags/*\", \"/items/0/id\"]\n",
            endpoint("a", "/a")
        ),
    );
    let (b, c) = (dir.path("b.json"), dir.path("c.json"));
    for (url, out) in [(base.url(), &b), (cand.url(), &c)] {
        let output = run(&["snapshot", "-c", &plain, "--base-url", &url, "-o", out]);
        assert_eq!(code(&output), 0, "{}", stderr(&output));
    }
    let compare = |config: &str, format: &str| {
        run(&[
            "compare",
            "--baseline",
            &b,
            "--candidate",
            &c,
            "-c",
            config,
            "--ignore-timing",
            "--format",
            format,
        ])
    };

    let output = compare(&plain, "terminal");
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert!(stdout(&output).contains("2 field type change(s)"));
    assert!(stdout(&output).contains("1 field path(s) removed"));

    let output = compare(&rules, "terminal");
    assert_eq!(code(&output), 0, "{}", stdout(&output));
    let text = stdout(&output);
    for expected in [
        "structure  unchanged",
        "    - /generated_at: 1 baseline path(s), 1 candidate path(s)",
        "    - /items/*/created: 1 baseline path(s), 1 candidate path(s)",
        "    - /items/*/tags/*: 1 baseline path(s), 1 candidate path(s)",
        "    - /items/0/id: no matching path",
        "exclusion rule /items/0/id matched nothing: array indexes are not supported",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    // Deterministic in every format, and the snapshots are not modified.
    let before = (dir.read("b.json"), dir.read("c.json"));
    for format in ["terminal", "json", "markdown"] {
        assert_eq!(
            compare(&rules, format).stdout,
            compare(&rules, format).stdout,
            "{format}"
        );
    }
    assert_eq!((dir.read("b.json"), dir.read("c.json")), before);
    let json: Value = serde_json::from_slice(&compare(&rules, "json").stdout).unwrap();
    let e = &json["endpoints"][0];
    assert_eq!(e["size_bytes"]["baseline"], e["size_bytes"]["candidate"]);
    assert_eq!(
        e["excluded"][2]["paths"],
        serde_json::json!(["$.items[].tags.k1", "$.items[].tags.k2"])
    );
    let md = stdout(&compare(&rules, "markdown"));
    assert!(
        md.contains("| <code>/items/*/tags/*</code> | 1 baseline path(s), 1 candidate path(s) |"),
        "{md}"
    );
}

#[test]
fn malformed_exclusion_rules_are_usage_errors() {
    let dir = TempDir::new("bad-exclusions");
    let base = "examples/demo/baseline-v1.json";
    for (body, expected) in [
        (
            "[comparison]\nexclude = [\"users\"]\n".to_owned(),
            "comparison.exclude[0] \"users\": a JSON Pointer must start with '/'",
        ),
        (
            format!("{}exclude = [\"/a~2\"]\n", endpoint("a", "/a")),
            "endpoint \"a\" exclude[0] \"/a~2\": '~' must be followed by 0",
        ),
        (
            "[comparison]\nexclude = [\"/a\", \"/a\"]\n".to_owned(),
            "duplicate rule",
        ),
    ] {
        let mut text = body;
        if !text.contains("[[endpoints]]") {
            text.push_str(&endpoint("a", "/a"));
        }
        let config = dir.write("bad.toml", &text);
        let output = run(&[
            "compare",
            "--baseline",
            base,
            "--candidate",
            base,
            "-c",
            &config,
        ]);
        assert_eq!(code(&output), 2, "{text}");
        assert!(stderr(&output).contains(expected), "{}", stderr(&output));
        assert!(stdout(&output).is_empty());
    }
}

// ---------------------------------------------------------------- safety

#[test]
fn side_effect_methods_need_config_and_flag_and_send_nothing_otherwise() {
    let server = Server::start(|_| Response::json(r#"{"ok": true}"#));
    let dir = TempDir::new("side-effects");
    let post = "\n[[endpoints]]\nname = \"create\"\npath = \"/items\"\nmethod = \"POST\"\nbody = '{\"name\": \"x\"}'\n";
    let without_config = dir.write("a.toml", &format!("{QUICK}{post}"));
    let with_config = dir.write(
        "b.toml",
        &format!("{QUICK}{post}allow_side_effects = true\n"),
    );
    let out = dir.path("s.json");

    let output = run(&[
        "snapshot",
        "-c",
        &without_config,
        "--base-url",
        &server.url(),
        "--allow-side-effects",
        "-o",
        &out,
    ]);
    assert_eq!(code(&output), 2);
    assert!(
        stderr(&output).contains("set allow_side_effects = true"),
        "{}",
        stderr(&output)
    );
    let output = run(&[
        "snapshot",
        "-c",
        &with_config,
        "--base-url",
        &server.url(),
        "-o",
        &out,
    ]);
    assert_eq!(code(&output), 2);
    assert!(
        stderr(&output).contains("pass --allow-side-effects"),
        "{}",
        stderr(&output)
    );
    let output = run(&["plan", "-c", &with_config, "--base-url", &server.url()]);
    assert_eq!(code(&output), 2);
    assert!(
        server.requests().is_empty(),
        "nothing may be sent without approval"
    );

    let output = run(&[
        "snapshot",
        "-c",
        &with_config,
        "--base-url",
        &server.url(),
        "--allow-side-effects",
        "-o",
        &out,
    ]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(
        requests
            .iter()
            .all(|r| r.method == "POST" && r.body == br#"{"name": "x"}"#)
    );
}

#[test]
fn safe_methods_are_sent_without_approval() {
    let server = Server::start(|r| match r.method.as_str() {
        "HEAD" => Response::json("{\"x\": 1}"),
        "OPTIONS" => Response::new(204, "text/plain", "")
            .header("Allow", "GET, HEAD")
            .without_content_length(),
        _ => Response::json("{}"),
    });
    let dir = TempDir::new("safe-methods");
    let config = dir.write(
        "c.toml",
        &format!(
            "{QUICK}{}{}method = \"head\"\n{}method = \"OPTIONS\"\n",
            endpoint("get", "/x"),
            endpoint("head", "/x"),
            endpoint("options", "/x")
        ),
    );
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &server.url(),
        "-o",
        &dir.path("s.json"),
    ]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let methods: Vec<String> = server.requests().iter().map(|r| r.method.clone()).collect();
    assert_eq!(
        methods,
        vec!["GET", "GET", "HEAD", "HEAD", "OPTIONS", "OPTIONS"]
    );
    let snapshot: Value = serde_json::from_str(&dir.read("s.json")).unwrap();
    assert_eq!(
        snapshot["endpoints"][1]["body_kinds"],
        serde_json::json!(["empty"])
    );
    assert_eq!(
        snapshot["endpoints"][2]["statuses"],
        serde_json::json!([204])
    );
}

#[test]
fn redirects_are_off_by_default_and_never_cross_origins() {
    let other = Server::start(|_| Response::json(r#"{"elsewhere": true}"#));
    let other_url = other.url();
    let server = Server::start(move |r| match r.path.as_str() {
        "/old" => Response::new(302, "text/plain", "").header("Location", "/new"),
        "/away" => {
            Response::new(302, "text/plain", "").header("Location", &format!("{other_url}/steal"))
        }
        _ => Response::json(r#"{"here": true}"#),
    });
    let dir = TempDir::new("redirects");
    let endpoints = format!("{}{}", endpoint("old", "/old"), endpoint("away", "/away"));
    let off = dir.write("off.toml", &format!("{QUICK}{endpoints}"));
    let on = dir.write(
        "on.toml",
        &format!(
            "{QUICK}max_redirects = 3\n{endpoints}headers = {{ X-Api-Key = \"${{TEST_TOKEN}}\" }}\n"
        ),
    );

    let output = run(&[
        "snapshot",
        "-c",
        &off,
        "--base-url",
        &server.url(),
        "-o",
        &dir.path("off.json"),
    ]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let snapshot: Value = serde_json::from_str(&dir.read("off.json")).unwrap();
    assert_eq!(
        snapshot["endpoints"][0]["statuses"],
        serde_json::json!([302])
    );

    let output = run_with_env(
        &[
            "snapshot",
            "-c",
            &on,
            "--base-url",
            &server.url(),
            "-o",
            &dir.path("on.json"),
        ],
        &[("TEST_TOKEN", "redirect-api-key-123")],
    );
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let snapshot: Value = serde_json::from_str(&dir.read("on.json")).unwrap();
    assert_eq!(
        snapshot["endpoints"][0]["statuses"],
        serde_json::json!([200])
    );
    assert_eq!(
        snapshot["endpoints"][1]["statuses"],
        serde_json::json!([302])
    );
    assert!(
        other.requests().is_empty(),
        "cross-origin redirect was followed"
    );
}

#[test]
fn bodies_are_stored_only_on_request_and_with_sensitive_keys_redacted() {
    let server = Server::start(|_| {
        Response::json(
            r#"{"name": "visible-value", "access_token": "tok-should-not-be-stored", "nested": {"password": "pw-123456"}}"#,
        )
    });
    let dir = TempDir::new("bodies");
    let config = dir.write("c.toml", &format!("{QUICK}{}", endpoint("a", "/a")));
    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &server.url(),
        "-o",
        &dir.path("plain.json"),
    ]);
    assert_eq!(code(&output), 0);
    let plain = dir.read("plain.json");
    assert!(
        !plain.contains("visible-value") && !plain.contains("\"body\""),
        "{plain}"
    );
    assert!(stdout(&output).contains("(response bodies not stored)"));

    let output = run(&[
        "snapshot",
        "-c",
        &config,
        "--base-url",
        &server.url(),
        "--store-bodies",
        "-o",
        &dir.path("bodies.json"),
    ]);
    assert_eq!(code(&output), 0);
    assert!(stderr(&output).contains("--store-bodies"));
    let stored: Value = serde_json::from_str(&dir.read("bodies.json")).unwrap();
    assert_eq!(
        stored["endpoints"][0]["body"],
        serde_json::json!({"name": "visible-value", "access_token": "[REDACTED]", "nested": {"password": "[REDACTED]"}})
    );
    assert_eq!(stored["settings"]["bodies_stored"], true);
}

#[test]
fn no_secret_appears_in_any_output() {
    const BEARER: &str = "bearer-secret-0123456789";
    const COOKIE: &str = "cookie-secret-abcdef";
    const API_KEY: &str = "api-key-secret-xyz987";
    const CUSTOM: &str = "tenant-secret-555666";
    const QUERY: &str = "query-secret-246810";
    let secrets = [BEARER, COOKIE, API_KEY, CUSTOM, QUERY];

    let server = Server::start(|r| {
        // Echo request headers back in the body to tempt every code path.
        let echoed: Vec<String> = r.headers.iter().map(|(n, v)| format!("{n}={v}")).collect();
        Response::json(
            serde_json::json!({"echo": echoed, "auth": r.header("authorization")}).to_string(),
        )
        .header("Set-Cookie", &format!("session={COOKIE}"))
    });
    let dir = TempDir::new("redaction");
    let config = dir.write(
        "c.toml",
        &format!(
            "{QUICK}\n[redaction]\nnames = [\"tenant\"]\n\n[headers]\nAuthorization = \"Bearer ${{TEST_TOKEN}}\"\n\
             Cookie = \"session={COOKIE}\"\nX-API-Key = \"{API_KEY}\"\nX-Tenant = \"{CUSTOM}\"\n\
             {}",
            endpoint("a", &format!("/a?api_key={QUERY}&page=1"))
        ),
    );
    let env = [("TEST_TOKEN", BEARER)];
    let base = dir.path("base.json");
    let mut outputs = Vec::new();

    outputs.push(run_with_env(
        &["plan", "-c", &config, "--base-url", &server.url()],
        &env,
    ));
    outputs.push(run_with_env(
        &[
            "snapshot",
            "-c",
            &config,
            "--base-url",
            &server.url(),
            "--store-bodies",
            "-o",
            &base,
        ],
        &env,
    ));
    for format in ["terminal", "json", "markdown"] {
        outputs.push(run_with_env(
            &[
                "compare",
                "--baseline",
                &base,
                "-c",
                &config,
                "--base-url",
                &server.url(),
                "--format",
                format,
                "--write-json",
                &dir.path("r.json"),
                "--write-markdown",
                &dir.path("r.md"),
                "--save-candidate",
                &dir.path("cand.json"),
            ],
            &env,
        ));
    }
    // Errors: an unreachable server, a timeout, and a bad URL containing a secret.
    outputs.push(run_with_env(
        &[
            "snapshot",
            "-c",
            &config,
            "--base-url",
            &free_port_url(),
            "-o",
            &dir.path("x.json"),
        ],
        &env,
    ));
    let slow = Server::start(|_| Response::json("{}").delay(Duration::from_secs(3)));
    let slow_config = dir.write(
        "slow.toml",
        &fs::read_to_string(&config)
            .unwrap()
            .replace("timeout_ms = 3000", "timeout_ms = 200"),
    );
    outputs.push(run_with_env(
        &[
            "snapshot",
            "-c",
            &slow_config,
            "--base-url",
            &slow.url(),
            "-o",
            &dir.path("y.json"),
        ],
        &env,
    ));
    outputs.push(run_with_env(
        &[
            "snapshot",
            "-c",
            &config,
            "--base-url",
            &format!("http://user:{BEARER}@[::1"),
            "-o",
            &dir.path("z.json"),
        ],
        &env,
    ));

    // The secrets were really sent, so the checks below are meaningful.
    let sent = server.requests();
    assert!(!sent.is_empty());
    assert!(sent.iter().all(|r| r.header("authorization")
        == Some(format!("Bearer {BEARER}").as_str())
        && r.header("x-tenant") == Some(CUSTOM)
        && r.path.contains(QUERY)));

    let mut texts: Vec<String> = outputs
        .iter()
        .flat_map(|o| [stdout(o), stderr(o)])
        .collect();
    for file in ["base.json", "r.json", "r.md", "cand.json"] {
        texts.push(dir.read(file));
    }
    for text in &texts {
        for secret in secrets {
            assert!(!text.contains(secret), "secret {secret} leaked in:\n{text}");
        }
    }
    let all = texts.join("\n");
    assert!(all.contains("api_key=[REDACTED]&page=1"), "{all}");
    assert!(
        all.contains("headers: Accept") || all.contains("headers: Authorization"),
        "{all}"
    );
    assert!(all.contains("X-Tenant"), "header names are shown");
}
