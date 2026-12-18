# Security Audit — TWiR Practices Review

**Date:** 2026-03-16
**Sources:** 23 issues of This Week in Rust (#620–#642, Oct 2025 – Mar 2026) and 6 linked security articles.
**Scope:** Supply chain, unsafe code hygiene, subprocess security, credential handling, input validation.
**Methodology:** Same framework as the Lumina compositor audit.
**Note:** cargo-ship is in early/pre-implementation stage. This audit covers both current code and security requirements for planned features.

---

## How to Use This File

Work through items top-to-bottom (critical first). For each fix:
1. Read the referenced files and understand context
2. Implement the fix described
3. Mark the item `[x]` when done

Items marked **[PLANNED]** are for features not yet implemented — implement the security measure alongside the feature.

---

## Current Strengths (No Action Needed)

These areas were audited and found to be in good shape:

| Area | Status | Notes |
|------|--------|-------|
| `#![deny(unsafe_code)]` | Enforced at `src/lib.rs:20` | Zero unsafe blocks in entire codebase |
| `#![warn(missing_docs)]` | Enforced at `src/lib.rs:21` | Good documentation discipline |
| Raw pointers | None found | No `*const`, `*mut`, `transmute`, `from_raw`, `as_ptr` |
| Dependency pinning | All deps use pinned minor versions | `Cargo.lock` committed |
| No git dependencies | Only crates.io deps | Clean supply chain |
| Error handling | `ShipError` enum via `thiserror` | 9 structured variants covering all failure modes |
| No unwrap/expect | Zero `.unwrap()` or `.expect()` in library code | Excellent |
| No panics | Single `todo!()` in unimplemented stub only | `src/pipeline.rs:104` |
| Serialization | Standard serde derives, no custom deserializers | Safe TOML parsing |
| Config defaults | All fields use `#[serde(default)]` | Missing values handled gracefully |
| Credential design | Env vars override config (CI-first) | Sound architecture |

---

## Critical — Supply chain has no automated scanning

### S1. Add `cargo-deny` with `deny.toml`

- [x] **Fix:** Create `deny.toml` at project root.

cargo-ship has 13 direct dependencies including `cargo-packager` (a bundling engine that handles signing/notarization) and `image` (untrusted image parsing). Both warrant supply chain monitoring.

**What to do:**

1. Install: `cargo install cargo-deny`
2. Create `deny.toml`:

```toml
[advisories]
db-path = "~/.cargo/advisory-db"
db-urls = ["https://github.com/rustsec/advisory-db"]
vulnerability = "deny"
unmaintained = "warn"
yanked = "warn"
notice = "warn"

[licenses]
unlicensed = "deny"
allow = [
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
    "Unicode-DFS-2016",
]

[bans]
multiple-versions = "warn"
wildcards = "deny"

[sources]
unknown-registry = "deny"
unknown-git = "deny"
allow-registry = ["https://github.com/rust-lang/crates.io-index"]
allow-git = []
```

3. Run: `cargo deny check`

### S2. Install and run `cargo-audit`

- [x] **Fix:** `cargo install cargo-audit && cargo audit` — clean, no vulnerabilities. One allowed warning: `paste` (transitive dep via `image` → `rav1e`) is unmaintained.

---

## High — Missing CI and automation

### CI1. Create a basic CI workflow

- [x] **Fix:** Create `.github/workflows/ci.yml`

```yaml
name: CI
on: [push, pull_request]

jobs:
  check:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo check --all-features
      - run: cargo test --all-features
      - run: cargo clippy --all-features -- -D warnings

  security:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - run: cargo install cargo-deny
      - run: cargo deny check
      - run: cargo install cargo-audit
      - run: cargo audit
```

### CI2. Enable security-relevant Clippy lints

- [x] **Fix:** Add to `Cargo.toml`:

```toml
[lints.clippy]
unwrap_used = "warn"
expect_used = "warn"
cast_possible_truncation = "warn"
cast_sign_loss = "warn"
cast_possible_wrap = "warn"
```

---

## High — Subprocess execution security [PLANNED]

Hook execution and tool invocation are the highest-risk features in cargo-ship. These items must be implemented alongside Phases 1.5 and 2.

### H1. Implement hook executor with `std::process::Command`, not shell string formatting

- [x] **Fix:** Implemented in `src/hooks.rs` + `src/process.rs` (`tool_command("sh").args(["-c", command])` with `.envs(&env.vars)` and `Stdio::null()`).

```rust
// CORRECT: Arguments passed safely, no shell injection
let status = std::process::Command::new("sh")
    .arg("-c")
    .arg(&hook_command)  // single argument, not interpolated
    .envs(&hook_env.to_env_map())
    .stdin(std::process::Stdio::null())  // prevent interactive prompts
    .current_dir(&project_root)
    .status()?;

// WRONG: Shell string formatting allows injection
// let cmd = format!("export VAR={}; {}", user_val, hook_command);
// std::process::Command::new("sh").arg("-c").arg(&cmd)...
```

### H2. Validate hook script paths

- [x] **Fix:** Implemented `validate_hook_path()` and `validate_all_hook_paths()` in `src/config.rs`.

Hook scripts referenced in `Ship.toml` are validated:
1. Path must be relative (reject absolute paths)
2. Path must resolve within the project directory (reject `../` traversal)
3. File must exist and be readable

### H3. Add hook timeout

- [x] **Fix:** Added `timeout` field to `HooksConfig` (default 300 seconds) in `src/config.rs`.

Hooks that hang will block the entire pipeline. Use `child.wait_timeout()` or spawn with a deadline when implementing the hook executor.

### H4. Safe tool invocation for external programs

- [x] **Fix:** Implemented across `src/compile.rs`, `src/icons.rs`, `src/web/`, `src/windows/`, and `src/process.rs` (`which` discovery via `tool_env`, `Command` args without shell formatting, `Stdio::null()`, streamed output capture, exit code checks).

External tools (`cargo`, `lipo`, `codesign`, `notarytool`, `signtool`, `trunk`, `wasm-opt`):
1. Discover with `which` crate (already a dependency) — return `ShipError::ToolNotFound` if missing
2. Invoke with `std::process::Command` — never shell string formatting
3. Set `stdin(Stdio::null())` to prevent interactive prompts
4. Capture stdout/stderr for logging and error reporting
5. Check exit codes — non-zero is always an error

---

## High — Credential handling security [PLANNED]

### C1. Never log credentials

- [ ] **Fix:** When implementing credential resolution.

Environment variables like `SHIP_APPLE_PASSWORD`, `SHIP_WINDOWS_CERTIFICATE_PASSWORD` contain secrets. Ensure:
1. `log::debug!` and `log::trace!` never print credential values
2. Error messages referencing credentials show the variable name, not the value
3. If credentials are passed to subprocesses via env vars, they don't appear in process listing (`/proc/PID/environ` is already restricted on most systems)

```rust
// CORRECT:
log::info!("Using signing identity from SHIP_MACOS_SIGNING_IDENTITY");

// WRONG:
log::debug!("Signing identity: {}", identity_value);
```

### C2. Warn when credentials are in config file

- [x] **Fix:** Implemented `validate_config()` in `src/config.rs`.

Returns `Vec<ConfigWarning>` when credentials are found in Ship.toml instead of environment variables. Covers macOS signing identity, Apple ID, team ID, and Windows certificate path/thumbprint.

---

## Medium — Input validation [PLANNED]

### V1. Validate image inputs before processing

- [x] **Fix:** Implemented in `src/icons.rs` (`validate_icon_source`: regular-file check, 50 MiB file-size cap, and pre-decode header dimension check `1..=4096` via `ImageReader::into_dimensions()` before allocating pixel buffers).

The `image` crate parses untrusted PNG files. Before passing to `image`:
1. Check file exists and is readable
2. Set a maximum file size (e.g., 50 MB)
3. After decoding, validate dimensions are reasonable (e.g., max 4096x4096 for an icon source)

```rust
let metadata = std::fs::metadata(&icon_path)?;
if metadata.len() > 50 * 1024 * 1024 {
    return Err(ShipError::Icon {
        message: format!("icon source file exceeds 50 MB: {}", icon_path.display()),
    });
}
```

### V2. Validate asset file paths

- [ ] **Fix:** When implementing Phase 4 (bundling).

Asset globs from `[assets].files` in config must resolve within the project:
1. Expand globs
2. Canonicalize each resolved path
3. Verify each path starts with project root (reject traversal)
4. Set a maximum total asset size (configurable, default 500 MB)

### V3. Validate template context for CI generation

- [x] **Fix:** Implemented in `src/ci/` using structured pure-Rust YAML rendering (no template engine), strict semver validation on `cargo_ship_version`, slug sanitization for archive/URL names, and automated YAML parser verification in `src/ci/tests.rs`.

`minijinja` templates generate CI workflow files. If template context includes user-supplied strings, ensure they're properly escaped for YAML output. `minijinja` has auto-escaping for HTML — verify it's configured for YAML as well, or manually escape values.

---

## Medium — Testing

### T1. Add unit tests for config parsing

- [x] **Fix:** Added `#[cfg(test)]` module to `src/config.rs` with 20 unit tests.

Test coverage:
- Round-trip TOML serialization/deserialization
- Default value handling (missing fields)
- Hook resolution (cross-platform vs platform-specific)
- Credential warning validation
- Hook path validation (absolute, traversal, valid)
- HookEnv construction and progressive variable addition
- Platform string conversion

### T2. Add integration tests for pipeline

- [x] **Fix:** Created `tests/pipeline_test.rs` with 8 integration tests.

Coverage:
- Dry-run mode (all stages returned, no side effects)
- Hook inclusion in dry-run output
- Platform-specific hook resolution in dry-run
- Config loading from TOML strings
- Hook path validation with real filesystem
- Error propagation (pipeline `run()` not yet implemented)

### T3. Add property-based testing for config parsing

- [x] **Fix:** Added `proptest` as a dev-dependency and 2 property-based tests.

```rust
proptest! {
    #[test]
    fn arbitrary_toml_doesnt_panic(s in "\\PC*") {
        // Parsing arbitrary strings should never panic
        let _ = toml::from_str::<ShipConfig>(&s);
    }

    #[test]
    fn valid_config_round_trips(name in "[a-z][a-z0-9-]{0,20}", version in "[0-9]{1,3}\\.[0-9]{1,3}\\.[0-9]{1,3}") {
        // Valid configs survive serialization round-trips
        // ...
    }
}
```

---

## Low — Future hardening

### L1. Add SBOM generation to release process

- [ ] **Fix:** Add `cargo install cargo-sbom && cargo sbom > sbom.json` to the release workflow.

### L2. Audit `cargo-packager` separately

- [ ] **Fix:** Document that `cargo-packager` handles platform-specific bundling, signing, and notarization. It should receive its own security review, as it's the highest-risk dependency.

### L3. Add `SECURITY.md`

- [x] **Fix:** Created `SECURITY.md` at project root with:
- Vulnerability reporting procedure
- Known limitations (e.g., hooks execute arbitrary commands by design)
- Secure credential handling guide
- Dependency security considerations

---

## Verification

After completing S1 and S2:

```bash
cargo deny check       # Advisory + license + ban checks
cargo audit            # RustSec CVE database check
cargo clippy --all-features -- -D warnings  # Lint check
```

After implementing hook execution (H1–H4):

```bash
cargo test -- hook     # Hook execution tests
```
