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
- **`aws-lc-sys`** (the cryptography backend of rustls, through `aws-lc-rs`) bundles C code from AWS-LC, BoringSSL and OpenSSL under `ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)`. All parts are permissive; binary releases must include these notices. The alternative `ring` provider was considered, but rustls 0.23.48 deprecates it for lacking post-quantum key exchange.
- **CDLA-Permissive-2.0** is not an OSI software license but permits use and redistribution; it is wasm32-only here.
- Build-time only (not linked): `cc`, `cmake`, `find-msvc-tools`, `jobserver`, `shlex`, `fs_extra` (MIT / Apache-2.0).

## Enforcement

[`deny.toml`](../deny.toml) allows exactly the licenses above and denies unknown registries and git sources. CI runs `cargo deny check advisories bans licenses sources`, so a dependency with another license, a known advisory, or a non-crates.io source fails the build. On 2026-12-09 the check reported: `advisories ok, bans ok, licenses ok, sources ok`.

## CI-only tools (not distributed)

| Tool | License | Use |
| --- | --- | --- |
| `actions/checkout` | MIT | GitHub Actions step, pinned to a commit SHA. |
| `EmbarkStudios/cargo-deny-action` | MIT OR Apache-2.0 | Runs cargo-deny in CI, pinned to a commit SHA. |

## Repository content

- Source code, tests and documentation: original work under MIT.
- Demo fixtures (`examples/demo/**`): synthetic JSON written for this project. Names (Ada Lovelace, Alan Turing) are historical figures used as obviously fictional sample data; e-mail addresses use the reserved `example.com` domain. The demo token `demo-token-7f3a9c2e` is a made-up value.

This is a project-level review, not legal advice.
