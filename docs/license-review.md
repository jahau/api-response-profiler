# License review

Reviewed: 2026-12-09, for the initial implementation, from `Cargo.lock` with `cargo deny list` and `cargo tree --target all` (cargo-deny 0.22.2).

## Proposed project license

MIT (see `LICENSE`), matching the other repositories under the same owner. All dependencies below are compatible with distributing an MIT-licensed binary, provided their notices are included with binary releases.

## Direct dependencies

| Crate | Version | License | Use |
| --- | --- | --- | --- |
| `clap` | 4.6 | MIT OR Apache-2.0 | Command-line parsing. |
| `reqwest` | 0.13 | MIT OR Apache-2.0 | HTTP client (features `http2`, `rustls`; default features off). |
| `serde`, `serde_json` | 1 | MIT OR Apache-2.0 | Snapshots, reports, JSON parsing. |
| `tokio` | 1 | MIT | Async runtime for reqwest (current-thread). |
| `toml` | 1 | MIT OR Apache-2.0 | Config file parsing. |

There are no dev-dependencies: the test HTTP server is written with the standard library.

## Transitive dependencies

146 crates in the locked graph across all targets. By license expression (a crate with a dual or multi license is counted under each option):

| License | Notable crates | Notes |
| --- | --- | --- |
| MIT, Apache-2.0 | most of the graph (`hyper`, `h2`, `rustls`, `url`, `http`, ...) | Permissive. |
| ISC | `rustls`, `rustls-webpki`, `aws-lc-rs`, `aws-lc-sys`, `untrusted`, `hyper-rustls` | Permissive, MIT-like. |
| BSD-3-Clause | `aws-lc-sys`, `subtle` | Permissive; requires the notice in binary distributions. |
| Unicode-3.0 | `icu_*`, `zerovec`, `unicode-ident`, ... (via `url`/`idna`) | Permissive. |
| Unlicense OR MIT | `memchr`, `walkdir`, `same-file`, `winapi-util` | Permissive; MIT chosen. |
| MIT-0, CC0-1.0 | `aws-lc-sys`, `dunce` | Public-domain-like. |
| Apache-2.0 WITH LLVM-exception | `wasi` | Only on WASI targets. |
| CDLA-Permissive-2.0 | `webpki-root-certs` | Data license for the Mozilla root certificate bundle. Only on `wasm32` targets (via `rustls-platform-verifier`); not built for Linux, Windows or macOS. |
| MIT OR Apache-2.0 OR LGPL-2.1-or-later | `r-efi` | Only on UEFI targets; MIT or Apache-2.0 chosen. |

### Items flagged for attention

- **No copyleft obligation.** The only copyleft option (`r-efi`'s LGPL-2.1-or-later) is one of three alternatives, and the crate is not built for supported platforms.
- **`aws-lc-sys`** (the cryptography backend of rustls, through `aws-lc-rs`) bundles C code from AWS-LC, BoringSSL and OpenSSL under `ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)`. All parts are permissive; binary releases must include these notices (see [Binary releases](#binary-releases)). The alternative `ring` provider was considered, but rustls 0.23.48 deprecates it for lacking post-quantum key exchange.
- **CDLA-Permissive-2.0** is not an OSI software license but permits use and redistribution; it is wasm32-only here.
- Build-time only (not linked): `cc`, `cmake`, `find-msvc-tools`, `jobserver`, `shlex`, `fs_extra` (MIT / Apache-2.0).

## Enforcement

[`deny.toml`](../deny.toml) allows exactly the licenses above and denies unknown registries and git sources. CI runs `cargo deny check advisories bans licenses sources`, so a dependency with another license, a known advisory, or a non-crates.io source fails the build. On 2026-12-09 the check reported: `advisories ok, bans ok, licenses ok, sources ok`.

## Binary releases

Updated 2026-12-10 for v0.1.0, which ships prebuilt binaries for Linux x86-64, macOS arm64 and Windows x86-64.

- **Notices file.** Each release archive contains `THIRD-PARTY-LICENSES.html` next to the binary, together with the project's `LICENSE` and `README.md`. CI generates it with [cargo-about](https://github.com/EmbarkStudios/cargo-about) 0.9.3 from `Cargo.lock`, [`about.toml`](../about.toml) and the template [`about.hbs`](../about.hbs). It covers the crates built for the three release targets (`x86_64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-pc-windows-msvc`), without dev-dependencies and build-script-only dependencies, and reproduces each crate's own licence files, so copyright lines are kept. On 2026-12-10 that was 124 crates, including this project's own MIT licence.
- **Accepted licences.** `about.toml` accepts the same list as `deny.toml`; generation runs with `--fail`, so a crate whose licence cannot be resolved stops the build.
- **AWS-LC notices.** `aws-lc-sys` and `aws-lc-rs` each ship one `LICENSE` file that combines several licences; for `aws-lc-sys` it also holds the copyright notices of the bundled C code (AWS-LC, BoringSSL, OpenSSL and SSLeay, fiat-crypto, s2n-bignum, mlkem-native, mldsa-native, Jitter Entropy under BSD-3-Clause, and others). cargo-about cannot identify such a file and would fall back to generic licence texts without these notices, so `about.toml` has a clarification that attaches the whole file, pinned by its SHA-256 checksum, to each licence of the crate. The file therefore appears once per licence (Apache-2.0, BSD-3-Clause, ISC and MIT). If a dependency update changes the file, cargo-about only warns; CI fails on any cargo-about warning and checks that the generated file contains the AWS-LC notices, so the clarification has to be reviewed and its checksum updated.
- **Packaging.** [`scripts/package-release.sh`](../scripts/package-release.sh) builds the archives from the CI artifacts and refuses a notices file without the AWS-LC text. CI runs it on every push and pull request.
- **Windows C runtime.** The Windows binary links the Microsoft C runtime statically ([`.cargo/config.toml`](../.cargo/config.toml)); the static runtime libraries are part of the Visual Studio build tools on the CI runner and may be redistributed in compiled programs.

## CI-only tools (not distributed)

| Tool | License | Use |
| --- | --- | --- |
| `actions/checkout` | MIT | GitHub Actions step, pinned to a commit SHA. |
| `actions/upload-artifact`, `actions/download-artifact` | MIT | Pass release binaries and notices between CI jobs, pinned to commit SHAs. |
| `EmbarkStudios/cargo-deny-action` | MIT OR Apache-2.0 | Runs cargo-deny in CI, pinned to a commit SHA. |
| `cargo-about` 0.9.3 | MIT OR Apache-2.0 | Generates `THIRD-PARTY-LICENSES.html`; installed in CI with `cargo install --locked`. Its output contains only the dependencies' licence texts. |

## Repository content

- Source code, tests and documentation: original work under MIT.
- Demo fixtures (`examples/demo/**`): synthetic JSON written for this project. Names (Ada Lovelace, Alan Turing) are historical figures used as obviously fictional sample data; e-mail addresses use the reserved `example.com` domain. The demo token `demo-token-7f3a9c2e` is a made-up value.

This is a project-level review, not legal advice.
