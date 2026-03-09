# Claude Code Context for lumina-package

lumina-package builds, bundles, signs, and distributes Lumina applications (and any Rust GUI app) for macOS, Windows, Linux, and WASM.

## What This Crate Does

It's the bridge between `cargo build` and a real distributable application — .app bundles, DMGs, NSIS/MSI installers, .deb/.rpm packages, AppImages, and WASM bundles.

## Architecture

- **CLI** (`src/main.rs`): clap-based with subcommands (`init`, `build`, `compile`, `bundle`, `sign`, `notarize`, `package`)
- **Library** (`src/lib.rs`): Programmatic API for lumina-builder integration
- **Config** (`src/config.rs`): Reads `Lumina.toml` or `[package.metadata.lumina]` from Cargo.toml
- **Templates**: Minijinja templates for Info.plist, .desktop files, NSIS scripts, etc.

## Key Principles

1. **Orchestrate, don't reinvent.** Call platform tools (`codesign`, `notarytool`, `hdiutil`, `signtool`, `dpkg-deb`, `rpmbuild`, `appimagetool`, `trunk`) rather than reimplementing their logic. Fall back to pure-Rust alternatives when platform tools aren't available (cross-compilation).
2. **One config file.** `Lumina.toml` declares everything. No separate scripts for signing, notarization, or icon generation.
3. **CI-first credentials.** Signing identities and passwords come from environment variables in CI. Config file values are for local development convenience.
4. **Framework-agnostic core.** The packaging pipeline works for any Rust binary. Lumina-specific features (theme bundling) are additive.

## Development

```bash
cargo test                # Unit tests
cargo run -- init         # Test init command
cargo run -- build        # Test full pipeline
```

## Related Crates

| Crate | Path | Relationship |
|-------|------|-------------|
| lumina | `<workspace>/lumina` | Rendering engine |
| lumina-ui | `<workspace>/lumina-ui` | Widget toolkit |
| lumina-builder | `<workspace>/lumina-builder` | Visual UI builder (calls lumina-package as library) |

## Implementation Plan

See `docs/IMPLEMENTATION_PLAN.md` for the full roadmap.
