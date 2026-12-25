# api-response-profiler

[![CI](https://github.com/jahau/api-response-profiler/actions/workflows/ci.yml/badge.svg)](https://github.com/jahau/api-response-profiler/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/jahau/api-response-profiler)](https://github.com/jahau/api-response-profiler/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

A Rust CLI that compares HTTP API responses between two versions of an application: response size, timing and JSON structure (added, removed and type-changed fields), checked against configurable regression thresholds, with versioned baseline snapshots, terminal, JSON and Markdown reports, and CI-friendly exit codes.

It only sends the requests listed in a config file, only uses read-only methods unless you explicitly approve others, redacts credentials from every output, and never stores response bodies unless asked to. See [Relationship to existing tools](#relationship-to-existing-tools) for how it differs from other API diff tools.

## Example

The repository contains a runnable demo: two local mock "versions" of a small JSON API ([`examples/demo`](examples/demo)). Version 2 changes the users payload and answers the orders endpoint 40 ms more slowly.

[`examples/demo/profiler.toml`](examples/demo/profiler.toml):

```toml
[targets]
v1 = "http://127.0.0.1:8701"
v2 = "http://127.0.0.1:8702"

[settings]
samples = 15
warmup = 2
connect_timeout_ms = 2000
timeout_ms = 5000
max_response_bytes = 1048576

[headers]
Accept = "application/json"

[thresholds]
size_increase_percent = 10
timing_median_increase_percent = 50
timing_min_delta_ms = 10

[[endpoints]]
name = "health"
path = "/api/health"

[[endpoints]]
name = "users"
path = "/api/users"

[[endpoints]]
name = "order"
path = "/api/orders/42"
headers = { Authorization = "Bearer ${DEMO_API_TOKEN}" }
```

Start the demo servers in one terminal (they listen on 127.0.0.1:8701 and 127.0.0.1:8702 only):

```console
cargo run --example demo_server
```

In another terminal, set the demo token (a made-up value the demo's orders endpoint expects) and record a baseline of each version:

```console
$ export DEMO_API_TOKEN=demo-token-7f3a9c2e     # PowerShell: $env:DEMO_API_TOKEN = "demo-token-7f3a9c2e"
$ api-response-profiler snapshot --config examples/demo/profiler.toml --target v1 --output examples/demo/baseline-v1.json
Snapshot v1  http://127.0.0.1:8701/  15 sample(s) + 2 warmup per endpoint
ok      health  GET /api/health     200  37 B  median 0.8 ms  p95 0.9 ms  json, 3 path(s)
ok      users   GET /api/users      200  201 B  median 0.7 ms  p95 0.9 ms  json, 8 path(s)
ok      order   GET /api/orders/42  200  103 B  median 0.8 ms  p95 1.1 ms  json, 9 path(s)
3 endpoint(s), 0 with failed samples.
Snapshot written to examples/demo/baseline-v1.json (response bodies not stored).
$ api-response-profiler snapshot --config examples/demo/profiler.toml --target v2 --output examples/demo/baseline-v2.json
```

Your timings will differ. Both snapshots from that run are committed, so the comparison below is reproducible without starting the servers:

```console
$ api-response-profiler compare --baseline examples/demo/baseline-v1.json \
    --candidate examples/demo/baseline-v2.json --config examples/demo/profiler.toml
Baseline:  v1  http://127.0.0.1:8701/  2026-12-09T20:15:30Z  15 sample(s) + 2 warmup
Candidate: v2  http://127.0.0.1:8702/  2026-12-09T20:15:31Z  15 sample(s) + 2 warmup

OK  health  GET /api/health
  status     200
  size       37 B -> 37 B (+0 B, +0.0%)
  median     0.8 ms -> 0.7 ms (+0.0 ms, -3.8%)
  p95        0.9 ms -> 0.9 ms (+0.1 ms, +9.8%)
  structure  unchanged

REGRESSION  order  GET /api/orders/42
  status     200
  size       103 B -> 103 B (+0 B, +0.0%)
  median     0.8 ms -> 41.8 ms (+41.0 ms, +5227.7%)  <- regression
  p95        1.1 ms -> 42.8 ms (+41.7 ms, +3650.5%)
  structure  unchanged
  regressions:
    - median time +5227.7% (+41.0 ms) exceeds the +50% and +10 ms limits

REGRESSION  users  GET /api/users
  status     200
  size       201 B -> 290 B (+89 B, +44.3%)  <- regression
  median     0.7 ms -> 0.8 ms (+0.0 ms, +5.0%)
  p95        0.9 ms -> 1.0 ms (+0.2 ms, +21.4%)
  structure  4 added, 1 removed, 1 type change(s)
    + $.next_cursor         null
    - $.users[].active      boolean
    ~ $.users[].id          number -> string
    + $.users[].last_login  null|string
    + $.users[].roles       array
    + $.users[].roles[]     string
  regressions:
    - 1 field path(s) removed
    - 1 field type change(s)
    - median size +44.3% exceeds the +10% limit

Summary: 1 ok, 2 regression(s), 0 failed, 0 new, 0 missing
Exit status 1: at least one endpoint regressed beyond its thresholds.
Timing is wall-clock time measured by one client and is noisy; see "Timing limitations" in the README.
```

The exit status is `1`. This output is checked by the test suite against [`examples/demo/compare.txt`](examples/demo/compare.txt), and the Markdown version of the same report is in [`examples/demo/compare.md`](examples/demo/compare.md). Note that the token appears in no output or snapshot: request header values are never written, and the `Authorization` header is shown by name only.

To measure a version and compare it in one step, without writing a second snapshot first:

```console
api-response-profiler compare --baseline examples/demo/baseline-v1.json --config examples/demo/profiler.toml --target v2
```

## What it measures

For every configured endpoint, over `samples` measured requests (after `warmup` unmeasured ones):

- **Status codes** seen, and whether they changed.
- **Response size**: body bytes as received (min, median, max). Compression is not negotiated or decoded by the tool, so this is the size on the wire unless you send an `Accept-Encoding` header yourself (and then the body is not JSON to the tool).
- **Timing**: wall-clock time from sending the request until the whole body has arrived (min, median, nearest-rank p95, max) and the median time until the response headers arrived. See [Timing limitations](#timing-limitations).
- **JSON structure**: every path in the document with the set of JSON types seen there (`null`, `boolean`, `number`, `string`, `array`, `object`). Values are never kept. Array elements share one path (`$.users[]`), so element types and the fields of all object elements are merged. Keys that are not plain identifiers are written as JSON strings (`$["odd key"]`), so a key cannot be confused with path syntax or carry control characters into a report.
- **Body kind**: `json`, `invalid-json` (the server said JSON but it does not parse; the parser's line and column are reported, never the content), `non-json` or `empty`.

The comparison reports, per endpoint:

- **Added**, **removed** and **type-changed** paths, sorted by path. The diff is deterministic: it does not depend on key order or on which sample came first, and the same inputs always render byte-identically.
- Paths that **could not be compared** because an array was empty on one side (its element types were never observed); these are notes, not regressions.
- Size and timing changes with their percentages, checked against thresholds.

## Installation

### Prebuilt binaries

Each [release](https://github.com/jahau/api-response-profiler/releases) has binaries for three platforms and a `SHA256SUMS` file:

| Platform | Archive |
| --- | --- |
| Linux x86-64 (glibc) | `api-response-profiler-0.2.0-linux-x64.tar.gz` |
| macOS Apple silicon (arm64) | `api-response-profiler-0.2.0-macos-arm64.tar.gz` |
| Windows x86-64 | `api-response-profiler-0.2.0-windows-x64.zip` |

Each archive contains a folder `api-response-profiler-0.2.0/` with the binary, `LICENSE`, this README and `THIRD-PARTY-LICENSES.html`, the licences and copyright notices of the Rust crates and bundled C code (AWS-LC) compiled into the binary. Check the download against `SHA256SUMS`, unpack it and put the binary on your `PATH`.

In the directory that contains the archive and `SHA256SUMS`:

```console
sha256sum --check --ignore-missing SHA256SUMS        # Linux
shasum -a 256 --check --ignore-missing SHA256SUMS    # macOS
```

On Windows (PowerShell), compare the output of `(Get-FileHash api-response-profiler-0.2.0-windows-x64.zip -Algorithm SHA256).Hash` with the line for that file in `SHA256SUMS` (Get-FileHash prints upper case; the comparison is case-insensitive).

The binaries are built by this repository's CI from the release commit (`cargo build --locked --release`) and are **not code-signed**. Windows SmartScreen may warn on first start. macOS marks downloaded files as quarantined and Gatekeeper refuses to open an unsigned binary; after verifying the checksum, remove the attribute:

```console
xattr -d com.apple.quarantine api-response-profiler
```

The Linux binary needs a glibc-based distribution (not Alpine/musl). The Windows binary links the C runtime statically and needs no Visual C++ Redistributable.

### From source

With Rust 1.88 or newer:

```console
cargo install --locked --git https://github.com/jahau/api-response-profiler --tag v0.2.0
```

Leave out `--tag` to build the latest commit on `main`.

It is tested on Linux, Windows and macOS. TLS uses rustls with the operating system's certificate store (`rustls-platform-verifier`); no OpenSSL is needed.

## Usage

```console
api-response-profiler plan     --config profiler.toml --target staging
api-response-profiler snapshot --config profiler.toml --target staging --output baseline.json
api-response-profiler compare  --baseline baseline.json --config profiler.toml --target staging
api-response-profiler compare  --baseline old.json --candidate new.json --config profiler.toml
```

- `plan` validates the config, resolves environment variables and prints the requests that would be sent (method, redacted URL, header names), without sending any.
- `snapshot` measures every endpoint and writes a baseline snapshot.
- `compare` compares a candidate with a baseline. The candidate is measured now (`--config` with `--target` or `--base-url`; `--save-candidate PATH` also writes it as a snapshot), or read from a second snapshot with `--candidate` (no requests are sent; `--config` then only supplies thresholds).

Common options: `--target NAME` picks a base URL from `[targets]`; `--base-url URL` measures another base URL; `--label` names the run in reports; `--samples` and `--warmup` override the config. Reports: `--format terminal|json|markdown` for standard output, plus `--write-json PATH` and `--write-markdown PATH` to write more formats from the same run (for example a Markdown report for a pull request comment). `--ignore-timing` still reports timing but never counts it as a regression.

### Exit status

- `0`: every endpoint was measured and nothing regressed beyond its thresholds. New endpoints (not in the baseline) and missing endpoints (not in the candidate) are reported but do not fail.
- `1`: at least one endpoint regressed beyond a threshold.
- `2`: usage, configuration or file error, including an unapproved side-effect method, a missing environment variable, an unreadable or unsupported baseline, or an unwritable output path. Nothing is measured.
- `3`: at least one request failed (connection error, TLS error, timeout, response larger than `max_response_bytes`, too many redirects). This takes precedence over `1`, because the comparison is incomplete. `snapshot` also exits `3` when a sample failed; the snapshot is still written, with the errors recorded.

### Config file

TOML. Every setting has a default; only `[[endpoints]]` is required.

```toml
[targets]                       # named base URLs; endpoints are paths below them
staging = "https://staging.example.com/api"
local   = "http://127.0.0.1:8080"

[settings]
samples = 5                     # measured requests per endpoint (1-1000)
warmup = 1                      # unmeasured requests first (0-100)
connect_timeout_ms = 5000
timeout_ms = 10000              # whole request, including the body
max_response_bytes = 10485760   # enforced while streaming; larger responses are aborted
max_redirects = 0               # 0 = do not follow; up to 20, same origin only
use_env_proxy = false           # true = use HTTP_PROXY/HTTPS_PROXY/ALL_PROXY

[headers]                       # sent to every endpoint
Accept = "application/json"
Authorization = "Bearer ${API_TOKEN}"   # ${NAME} reads an environment variable

[redaction]
names = ["tenant"]              # extra sensitive name fragments (see Security model)

[comparison]
exclude = ["/meta/generated_at"]   # JSON Pointers skipped by every endpoint's structure diff

[thresholds]                    # defaults shown; per-endpoint overrides below
size_increase_percent = 10      # a number, or "off"
size_decrease_percent = "off"
size_min_delta_bytes = 0        # changes up to this many bytes never fail
timing_median_increase_percent = 50
timing_p95_increase_percent = "off"
timing_min_delta_ms = 10        # timing changes up to this never fail
fail_on_status_change = true
fail_on_removed_fields = true
fail_on_type_changes = true
fail_on_added_fields = false

[[endpoints]]
name = "list-users"             # unique; used to match baseline and candidate
path = "/users?page=1"
method = "GET"                  # GET, HEAD, OPTIONS; others need approval
exclude = ["/users/*/last_login"]  # added to [comparison] exclude for this endpoint

[[endpoints]]
name = "search"
path = "/search"
method = "POST"
allow_side_effects = true       # plus --allow-side-effects on the command line
body = '{"query": "ada"}'
headers = { "Content-Type" = "application/json" }
[endpoints.thresholds]
timing_median_increase_percent = 100
```

A threshold is exceeded only when the change is larger than both the percentage and the absolute floor (`size_min_delta_bytes`, `timing_min_delta_ms`); a change exactly at a limit passes. A zero-byte baseline fails on any increase above the floor. Unknown keys are errors, so typos do not silently fall back to defaults.

### Excluding volatile fields

Some fields are expected to differ between runs: a timestamp that is `null` until something happens, a cursor that only appears when there is another page, objects keyed by generated IDs. Their presence or type changes from run to run and would show up as added, removed or type-changed paths. Exclusion rules tell the comparison to skip them.

A rule is a [JSON Pointer](https://www.rfc-editor.org/rfc/rfc6901) with one extension:

| Rule | Excludes |
| --- | --- |
| `/meta/generated_at` | `$.meta.generated_at` and everything below it |
| `/users/*/last_login` | `last_login` in every element of the `users` array (`$.users[].last_login`) |
| `/sessions/*` | every member of the `sessions` object, whatever its key, and everything below them; `$.sessions` itself is still compared |
| `/a~1b/c~0d` | the member `c~d` of the member `a/b` (`~1` is `/`, `~0` is `~`) |

- `*` as a whole token matches exactly one segment: any array element or any object member. It never matches several levels, and there is no other pattern syntax. `a*` is the literal key `a*`.
- Array indexes (`/items/0`) are not supported, because the structure merges all elements of an array into one `[]` path. A rule with an index matches nothing and the report says so; use `*`.
- A rule matches whole keys only: `/item` does not exclude `$.items`.
- Rules in `[comparison] exclude` apply to every endpoint; an endpoint's `exclude` adds rules for that endpoint. Each list holds at most 100 rules of at most 512 bytes and 64 tokens. A malformed or duplicate rule is a configuration error (exit status `2`) that names the list, the position and the problem.

Rules are applied to the stored structures of both the baseline and the candidate, right before they are diffed. They change nothing else: snapshots keep every path (so rules can be changed later without measuring again), and response sizes, timings, status codes and stored bodies are reported exactly as without rules. Without rules the comparison and every report format are unchanged.

The report lists, per endpoint, how many baseline and candidate paths each rule excluded, and marks rules that matched nothing. The JSON report has an `excluded` array per endpoint with each rule, its counts and the excluded paths; the key is absent when no rules apply. The demo has an example: [`examples/demo/profiler-exclusions.toml`](examples/demo/profiler-exclusions.toml) excludes `last_login` and `next_cursor` from the users endpoint, and the real changes (the removed `active` field, the `id` type change, the new `roles` field) still fail the comparison ([output](examples/demo/compare-exclusions.txt)):

```console
$ api-response-profiler compare --baseline examples/demo/baseline-v1.json \
    --candidate examples/demo/baseline-v2.json --config examples/demo/profiler-exclusions.toml
...
  structure  2 added, 1 removed, 1 type change(s)
    - $.users[].active   boolean
    ~ $.users[].id       number -> string
    + $.users[].roles    array
    + $.users[].roles[]  string
  excluded:
    - /users/*/last_login: 0 baseline path(s), 1 candidate path(s)
    - /next_cursor: 0 baseline path(s), 1 candidate path(s)
```

Exclusions are a comparison setting, **not a redaction mechanism**: an excluded field is still requested, measured, counted in the response size, recorded in snapshots and, with `--store-bodies`, stored with its value. Use `[redaction] names` and environment variables for anything sensitive (see [Security model](#security-model)).

### In GitHub Actions

A least-privilege job that compares a staging deployment with a committed baseline and keeps a Markdown report as an artifact. Structure and size are checked; timing is reported but not enforced, because shared runners are noisy (see below):

```yaml
name: API response check
on:
  pull_request:
permissions:
  contents: read
jobs:
  api-profile:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          persist-credentials: false
      - name: Install api-response-profiler
        run: cargo install --locked --git https://github.com/jahau/api-response-profiler --rev <reviewed-commit>
      - name: Compare with the baseline
        env:
          API_TOKEN: ${{ secrets.STAGING_API_TOKEN }}
        run: >
          api-response-profiler compare --baseline api/baseline.json --config api/profiler.toml
          --target staging --ignore-timing --write-markdown api-report.md
```

## Security model

- **Only configured requests.** Endpoints come from the config file only. Responses are never crawled and links are never followed. An endpoint path must start with a single `/` and must stay on the target's scheme, host and port.
- **Read-only methods by default.** `GET`, `HEAD` and `OPTIONS` are sent without approval. `POST`, `PUT`, `PATCH` and `DELETE` require both `allow_side_effects = true` on the endpoint and `--allow-side-effects` on the command line; otherwise the run stops with exit status `2` before any request is sent. Each sample and warm-up is a separate request, so an approved endpoint is called `samples + warmup` times. `TRACE`, `CONNECT` and other methods are rejected. A "safe" method is only as safe as the server's implementation of it.
- **Bounded requests.** Connect timeout, a total timeout that covers the body, a maximum response size enforced while the body streams in (a larger `Content-Length` is refused before downloading), redirects off by default and, when enabled, followed only within the same origin, so credentials in custom headers never reach another host. Requests are sent one at a time. Proxies from the environment are ignored unless `use_env_proxy = true`.
- **TLS verification is always on**, using the operating system's trust store. `--insecure-skip-tls-verify` (command line only, not configurable in the file) disables it with a warning on every run, and the snapshot and reports record it.
- **Redaction.** Request header values and request bodies are never written anywhere. URLs are shown without user info and with the values of sensitive query parameters replaced by `[REDACTED]`. Header, query parameter and JSON key names are sensitive when they are `Authorization`, `Proxy-Authorization`, `Cookie` or `Set-Cookie`, or contain `auth`, `token`, `secret`, `password`, `passwd`, `key`, `session`, `cookie`, `credential`, `signature`, `private` or a fragment from `[redaction] names`. As a final safety net, every value of a sensitive header, every value substituted from an environment variable and every URL credential is registered as a secret and scrubbed from all standard output, standard error, reports and snapshots (secrets shorter than 4 characters are not scrubbed from free text, but are still never written directly). Config parse errors give a line and column but never quote the file. Literal credentials in the config file produce a warning recommending `${ENV_VAR}`.
- **No response bodies by default.** Snapshots hold structure (paths and types), sizes, status codes, content types and timing only. `--store-bodies` stores the first response body per endpoint, with values under sensitive keys replaced; bodies can still contain personal or confidential data, so a warning is printed.
- **Exclusions are not redaction.** Exclusion rules only skip paths in the structure comparison; excluded fields are still measured and stored as before.
- **Terminal safety.** Control characters from servers or config files are written as visible `\u{..}` escapes in terminal and Markdown output; Markdown output escapes table and markup characters.

The tests check that none of several planted secrets (bearer token from an environment variable, cookie, API key header, custom header matched by `[redaction] names`, query parameter) appears in any output, error message, report or snapshot, including when the server echoes them back in its response. See [SECURITY.md](SECURITY.md) to report a vulnerability.

## Timing limitations

Timing numbers are wall-clock measurements from one client, and many things other than the application change them:

- **Network noise**: latency and jitter between the client and the server, DNS, and other traffic. Prefer running the client close to the server.
- **Cold starts and caches**: the first request after a deploy can hit cold JIT, connection pools and caches. Use `warmup` so these are not measured; the first measured request may still reuse a kept-alive connection, so later samples usually skip connection and TLS setup.
- **Local versus CI**: a laptop, a shared CI runner and production hardware give different absolute numbers, and shared runners vary from run to run. Only compare snapshots taken from the same place under similar conditions; never compare a local baseline with a CI candidate.
- **Order and drift**: samples run sequentially, endpoint by endpoint. Background load that changes during a run affects later endpoints only.
- **Small samples**: the p95 is a nearest-rank percentile, so with fewer than 20 samples it equals the maximum. Medians of very few samples are fragile; the report adds a note below 5 samples.
- **Client overhead**: the time includes the tool's own processing of the body as it streams in, which is small but not zero.

Recommendations: use relative thresholds (percentages) together with an absolute floor (`timing_min_delta_ms`), use at least 5 samples, more (15-30) for p95, with a warm-up, and in noisy environments use `--ignore-timing` and keep timing as information rather than a gate. Timing regressions here are signals to investigate, not benchmarks.

## Known limitations

- **No schema inference beyond types.** Paths that are present in some array elements but not others, string formats, enums, and value ranges are not distinguished. Integers and floating-point numbers are both `number`.
- **Dynamic keys** (objects keyed by IDs or dates) produce one path per key and show up as added or removed paths. They can be left out of the comparison with an exclusion rule such as `/sessions/*` (see [Excluding volatile fields](#excluding-volatile-fields)), but not collapsed into one compared path.
- **Limits**: structures are cut at 64 levels of nesting and 10,000 distinct paths per endpoint (the report notes this); documents nested deeper than 128 levels are reported as invalid JSON by the parser.
- **Empty arrays** hide element structure; affected paths are listed as not comparable rather than removed.
- **One response per request.** No authentication flows (log-in, token refresh), cookie jars, request chaining, or variables taken from responses.
- **HTTP only, JSON only** for structure: no GraphQL-aware or XML comparison, no WebSockets or gRPC.
- **No concurrency or load.** This is not a load-testing tool; it sends one request at a time.
- **Content negotiation**: compressed responses are measured but not decoded, so their structure is not compared.

## Relationship to existing tools

Comparing API responses between versions is not a new idea, and several tools overlap with this one. Check each project for its current features; the descriptions below are from their own summaries.

- [apidiff](https://github.com/JSLEEKR/apidiff) (Go) is the closest: it snapshots API responses, diffs them structurally (JSON and XML), classifies breaking changes, monitors response time, manages baselines, and reports to the console, JSON, Markdown and JUnit with CI exit codes. It also diffs values, has ignore rules and a Go library API. If you want value-level diffs, XML or JUnit output, use it.
- [radarlabs api-diff](https://github.com/radarlabs/api-diff) (TypeScript) and the [http-diff](https://crates.io/crates/http-diff) crate (Rust) send the same requests to two servers or versions and diff the JSON responses, which suits refactors where responses should stay identical.
- [Ditto](https://github.com/Namchee/ditto) (Go) checks whether several HTTP endpoints return the same output, and Speedscale's [proxymock](https://docs.speedscale.com/guides/compare-rrpairs/) records, replays and compares real traffic; traffic recording covers far more realistic requests than a hand-written endpoint list.
- [integration-contract-tester](https://github.com/JSP-IT/integration-contract-tester) checks OpenAPI and JSON Schema contracts rather than live responses, and [fixture-forge-http](https://github.com/jahau/fixture-forge-http) turns HAR files into test fixtures.

This project's focus is narrower: response size, timing statistics over repeated samples (median and p95 with warm-up) and JSON structure together in one comparison, with relative-plus-absolute thresholds that decide the exit status. Its main difference is how it handles risk: only explicitly configured endpoints, read-only methods unless side effects are approved twice, bounded requests, credentials redacted from every output, and snapshots that store structure rather than response bodies, so they can be committed without leaking data. It deliberately does not diff values, record traffic, or generate load.

## Build and test

```console
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo deny check            # licences, advisories, sources (needs cargo-deny)
cargo about generate --locked --fail -o THIRD-PARTY-LICENSES.html about.hbs   # notices (needs cargo-about 0.9, feature cli)
```

Unit tests cover structure extraction and diffs, threshold arithmetic (including boundaries and zero baselines), statistics, redaction, config validation, exclusion rules (pointer parsing, escaping, wildcards, nested fields and arrays, unmatched rules) and rendering. End-to-end tests run the CLI against small in-process HTTP servers bound to 127.0.0.1 ([`tests/support`](tests/support/mod.rs)); no test uses the external network. They cover timeouts (slow headers and slow bodies), invalid and non-JSON bodies, responses over the size limit (with and without `Content-Length`) and large responses under it, schema changes, exclusion rules and malformed rule configs, redirects, side-effect approval, body storage, every exit status, byte-identical reports across runs, the README demo, and the absence of secrets from all output. CI runs fmt, clippy and the tests on Linux, Windows and macOS, checks the minimum supported Rust version (1.88) and runs `cargo deny`.

## License

MIT, see [LICENSE](LICENSE). Dependencies were reviewed for licence compatibility; see [docs/license-review.md](docs/license-review.md). Contributions: [CONTRIBUTING.md](CONTRIBUTING.md). Changes: [CHANGELOG.md](CHANGELOG.md).
