# Changelog

All notable changes are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/). Snapshots have their own `schema_version`.

## [Unreleased]

## [0.2.0] - 2026-12-25

### Added

- Exclusion rules for fields that are expected to vary between runs: `[comparison] exclude` for every endpoint and `exclude` per endpoint, written as JSON Pointers (RFC 6901) where `*` matches any single array element or object member. Rules are applied to the baseline and candidate structures right before they are diffed; snapshots, sizes, timings and stored bodies are unchanged. Each list is limited to 100 rules of at most 512 bytes and 64 tokens; malformed and duplicate rules are configuration errors.
- Reports show how many baseline and candidate paths each rule excluded and mark rules that matched nothing, with a hint when a rule uses an unsupported array index. The JSON report gains an `excluded` array per endpoint, with the excluded paths, only when rules apply; without rules every report is byte-identical to before.
- Demo config `examples/demo/profiler-exclusions.toml` and its output `examples/demo/compare-exclusions.txt`.

## [0.1.0] - 2026-12-10

First release.

### Measurement

- `snapshot` measures explicitly configured endpoints and writes a versioned baseline (`schema_version` 1): status codes, content types, body kind, response size (min, median, max), timing (min, median, nearest-rank p95, max, median time to headers) over `samples` requests after `warmup` requests, and the JSON structure as paths with type sets.
- Requests are bounded by a connect timeout, a total timeout that includes the body, and `max_response_bytes`, enforced while the body streams in. Redirects are off by default and, when enabled, followed within the same origin only. Environment proxies are ignored unless `use_env_proxy = true`.
- TLS verification is always on unless `--insecure-skip-tls-verify` is given, which prints a warning and is recorded in snapshots and reports.

### Comparison

- `compare` measures a candidate (or reads a second snapshot with `--candidate`) and reports added, removed and type-changed JSON paths, status changes, body-kind changes, size and timing changes, sorted and byte-identical across runs.
- Thresholds in `[thresholds]` and per endpoint: size increase and decrease percentages, timing median and p95 percentages, absolute floors, and switches for status changes and removed, added and type-changed fields. `"off"` disables a percentage check; `--ignore-timing` reports timing without failing on it.
- Terminal, JSON and Markdown reports; `--write-json` and `--write-markdown` write extra formats from the same run.
- Exit status `0` (no regression), `1` (regression beyond a threshold), `2` (usage, config or file error), `3` (request failures; takes precedence over `1`).
- `plan` validates a config and lists the requests it would send without sending any.

### Safety

- Only `GET`, `HEAD` and `OPTIONS` are sent by default; `POST`, `PUT`, `PATCH` and `DELETE` need `allow_side_effects = true` on the endpoint and `--allow-side-effects`.
- Header values can reference environment variables (`${NAME}`). Request header values and bodies are never written; sensitive header, query parameter and JSON key names are redacted, and every known secret value is scrubbed from all output, errors, reports and snapshots.
- Response bodies are not stored unless `--store-bodies` is given; stored bodies have sensitive keys redacted.

### Project

- Runnable demo with two local mock versions (`cargo run --example demo_server`), committed snapshots and reports.
- CI on Linux, Windows and macOS, MSRV 1.88 check, and `cargo deny` for licences and advisories.
- Prebuilt, unsigned binaries for Linux x86-64, macOS arm64 and Windows x86-64 (`api-response-profiler-0.1.0-linux-x64.tar.gz`, `-macos-arm64.tar.gz`, `-windows-x64.zip`), built by CI with `cargo build --locked --release` and packaged reproducibly by `scripts/package-release.sh`, with a `SHA256SUMS` file. Each archive includes `LICENSE`, `README.md` and `THIRD-PARTY-LICENSES.html`, generated with `cargo-about` and including the notices of the C code bundled by `aws-lc-sys`. The Windows binary links the C runtime statically.

[Unreleased]: https://github.com/jahau/api-response-profiler/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/jahau/api-response-profiler/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/jahau/api-response-profiler/releases/tag/v0.1.0
