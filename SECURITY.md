# Security policy

## Supported versions

Only the latest commit on `main` (and, once releases exist, the latest release) receives security fixes.

## Reporting a vulnerability

Please report vulnerabilities privately through [GitHub private vulnerability reporting](https://github.com/jahau/api-response-profiler/security/advisories/new) rather than in a public issue. Include the version or commit, the command and a minimal config (with credentials replaced), and what you expected. You should get a first answer within a week.

Of particular interest:

- Any way a credential (header value, environment variable value, URL user info or sensitive query parameter) reaches standard output, standard error, a report or a snapshot.
- Requests sent that the config and command line did not ask for: side-effect methods without both approvals, requests to another origin, redirects that were not allowed.
- Bounds that do not hold: timeouts, maximum response size, maximum redirects, structure limits.
- Response content that can drive a terminal or inject markup into Markdown reports.
- TLS verification being weaker than documented.

## Scope and threat model

The tool trusts the config file and the command line: whoever writes them chooses which hosts are contacted and which credentials are sent. It does not trust the servers it measures: response bodies, headers, keys and errors are treated as untrusted input. Snapshots written by the tool are read back as data only.

Out of scope: the behaviour of the servers being measured (a server can do anything with a `GET`), secrets shorter than 4 characters appearing in free text (they are never written directly, but are not scrubbed from unrelated text), and data inside response bodies stored with the explicit `--store-bodies` flag beyond the documented key-based redaction.
