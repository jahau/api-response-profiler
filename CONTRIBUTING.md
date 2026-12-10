# Contributing

Thanks for your interest. Issues and pull requests are welcome.

## Before you start

For anything larger than a small fix, please open an issue first to agree on the approach. The project is deliberately narrow (size, timing and JSON structure, with safe defaults); features that send unrequested traffic, store response values by default, or weaken redaction or request bounds are unlikely to be accepted.

## Development

Rust 1.88 or newer. Before opening a pull request, run:

```console
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

and, if you change dependencies, `cargo deny check` and update [docs/license-review.md](docs/license-review.md). CI also generates the third-party notices for the release binaries with `cargo about generate` (configured in `about.toml`); if a crate's licence file changes, it may need a new clarification there.

Guidelines:

- Tests must not use the external network. Use the in-process server in [`tests/support`](tests/support/mod.rs).
- Every new output path (message, report field, file) must go through the redaction helpers in `src/main.rs`; extend the secret-leak test in `tests/cli.rs` when you add one.
- Output must stay deterministic for the same input: sort anything derived from maps or sets.
- If the terminal or Markdown output of the demo changes, regenerate [`examples/demo/compare.txt`](examples/demo/compare.txt) and [`examples/demo/compare.md`](examples/demo/compare.md) with the commands in the README and update the README example; the tests check that they match.
- Changes to the snapshot format need a `schema_version` bump and a CHANGELOG entry.
- Keep commits focused, with a short imperative subject line.

## Security issues

Please do not open public issues for vulnerabilities; see [SECURITY.md](SECURITY.md).

## License

By contributing you agree that your contributions are licensed under the MIT License.
