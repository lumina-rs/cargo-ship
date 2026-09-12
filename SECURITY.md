# Security Policy

## Reporting a Vulnerability

Report privately through [GitHub Security Advisories](https://github.com/lumina-rs/cargo-ship/security/advisories/new) — the **Report a vulnerability** button on the Security tab. Please don't open a public issue for a security problem.

Include what you'd want if you were fixing it: what happens, the smallest `Ship.toml` and command that trigger it, and what you think the impact is. A proof of concept helps and is never required.

This is a small project, so expect a person rather than a process: an acknowledgement within a few days, and an honest answer about severity and timing rather than a promised SLA. If a report turns out to be a plain bug, it moves to the public tracker with credit.

## Supported Versions

Pre-1.0 and unreleased. Fixes land on `main`; there are no maintained release branches to backport to.

## Known Security Considerations

### Pipeline hooks execute arbitrary commands

By design, `[hooks]` in `Ship.toml` run user-defined shell commands at each pipeline stage. This is equivalent to build scripts (`build.rs`). **Only build projects you trust**, just as you would with `cargo build`.

Hook scripts are validated to:
- Use relative paths only (no absolute paths)
- Resolve within the project directory (no `../` traversal)
- Exist and be readable before execution
- Respect a configurable timeout (default 300 seconds)

### Credential handling

Signing identities, Apple IDs, and certificate passwords should be provided via `SHIP_*` environment variables, not in `Ship.toml`. cargo-ship emits a warning if credentials are found in config files, to prevent accidental commits to version control.

Credential values are never logged. Error messages reference the environment variable name, not its value.

### External tool invocation

cargo-ship invokes external tools (`cargo`, `lipo`, `codesign`, `notarytool`, `signtool`, `trunk`, `wasm-opt`). These are:
- Discovered via `which` (PATH lookup), not hardcoded paths
- Invoked with `std::process::Command` (no shell string interpolation)
- Run with `stdin(Stdio::null())` to prevent interactive prompts
- Checked for non-zero exit codes

### Dependencies

cargo-ship depends on `cargo-packager` for platform-specific bundling, which handles signing and notarization workflows. It is the highest-risk dependency and should be kept up to date.

Run `cargo deny check` and `cargo audit` to scan for known vulnerabilities in the dependency tree.

### Image parsing

Icon generation uses the `image` crate to parse untrusted PNG files. Input validation enforces a maximum file size (50 MB) and maximum dimensions (4096x4096) before processing.

## Dependency Auditing

```bash
cargo deny check       # Advisory + license + ban checks
cargo audit            # RustSec CVE database check
cargo clippy --all-features -- -D warnings  # Lint check
```
