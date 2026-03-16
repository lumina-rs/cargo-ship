# Security Policy

## Reporting Vulnerabilities

If you discover a security vulnerability in cargo-ship, please report it privately rather than opening a public issue.

**Email:** security@example.com

Please include:
- A description of the vulnerability
- Steps to reproduce
- Potential impact
- Suggested fix (if any)

We aim to acknowledge reports within 48 hours and provide a fix or mitigation within 7 days for critical issues.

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
