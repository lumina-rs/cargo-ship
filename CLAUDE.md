# Claude Code Context for lumina-package

lumina-package builds, bundles, signs, and distributes Lumina applications (and any Rust GUI app) for macOS, Windows, Linux, and WASM.

## Key Design Decision

**cargo-packager is the bundling engine.** We use it as a library dependency for all platform-specific bundling logic (.app, .dmg, NSIS, MSI, .deb, AppImage). We do NOT reimplement that code. lumina-package is an orchestration layer that adds the full pipeline around it.

## What We Build vs What cargo-packager Handles

**cargo-packager handles:** .app bundle structure, Info.plist, DMG creation, NSIS script generation, WiX MSI, .deb archives, AppImage — all the tedious platform-specific bundling.

**We handle:**
- `Lumina.toml` config → `cargo_packager::Config` mapping
- Compilation orchestration (`cargo build` with correct targets)
- macOS universal binaries (`lipo -create`)
- Icon generation from single PNG (image crate)
- WASM/PWA pipeline (Trunk, wasm-opt, manifest.json, service worker)
- CI workflow template generation
- Full pipeline orchestration (compile → icons → bundle → sign → package)
- Library API for lumina-builder integration

## Architecture

- **CLI** (`src/main.rs`): clap-based subcommands
- **Library** (`src/lib.rs`): Programmatic API for lumina-builder
- **Config** (`src/config.rs`): Lumina.toml types + mapping to cargo-packager Config

## Principles

1. **Orchestrate, don't reinvent.** cargo-packager solved bundling. We solve the pipeline around it.
2. **One config file.** Lumina.toml declares everything — compilation, icons, bundling, signing, assets, web targets.
3. **CI-first credentials.** Environment variables override config for signing/notarization.
4. **Framework-agnostic core.** Works for any Rust binary; Lumina-specific features are additive.

## Development

```bash
cargo check                # Type check
cargo test                 # Unit tests
cargo run -- --help        # CLI help
```

## Related Crates

| Crate | Path | Relationship |
|-------|------|-------------|
| lumina | `<workspace>/lumina` | Rendering engine |
| lumina-ui | `<workspace>/lumina-ui` | Widget toolkit |
| lumina-builder | `<workspace>/lumina-builder` | Visual UI builder (calls lumina-package as library) |
| cargo-packager | crates.io dependency | Bundling engine |

## Implementation Plan

See `docs/IMPLEMENTATION_PLAN.md` for the full roadmap.
