# Agent Context for cargo-ship

cargo-ship builds, bundles, signs, and distributes Rust applications (GUI or CLI) for macOS, Windows, Linux, and WASM. It works for any Rust binary — Lumina apps, egui, iced, Slint, or plain CLI tools.

## Key Design Decision

**cargo-packager is the bundling engine.** We use it as a library dependency for all platform-specific bundling logic (.app, .dmg, NSIS, MSI, .deb, AppImage). We do NOT reimplement that code. cargo-ship is an orchestration layer that adds the full pipeline around it.

## What We Build vs What cargo-packager Handles

**cargo-packager handles:** .app bundle structure, Info.plist, DMG creation, NSIS script generation, WiX MSI, .deb archives, AppImage — all the tedious platform-specific bundling.

**We handle:**
- `Ship.toml` config → `cargo_packager::Config` mapping
- Compilation orchestration (`cargo build` with correct targets)
- macOS universal binaries (`lipo -create`)
- Icon generation from single PNG (image crate)
- Pipeline hooks — user-defined scripts at each stage transition (`[hooks]` in Ship.toml)
- WASM/PWA pipeline (Trunk, wasm-opt, manifest.json, service worker)
- CI workflow template generation
- Full pipeline orchestration (compile → icons → bundle → sign → package)
- Library API (lumina-builder and other tools can depend on `cargo_ship` as a library)

## Architecture

- **CLI** (`src/main.rs`): clap-based subcommands, invoked as `cargo ship`
- **Library** (`src/lib.rs`): Programmatic API for build tools
- **Config** (`src/config.rs`): Ship.toml types + mapping to cargo-packager Config

## Principles

1. **Orchestrate, don't reinvent.** cargo-packager solved bundling. We solve the pipeline around it.
2. **One config file.** Ship.toml declares everything — compilation, icons, bundling, signing, assets, hooks, web targets.
3. **CI-first credentials.** Environment variables (`SHIP_*`) override config for signing/notarization.
4. **Framework-agnostic.** Works for any Rust binary. No framework lock-in.

## Development

```bash
cargo check                # Type check
cargo test                 # Unit tests
cargo run -- --help        # CLI help
```

## Related Crates

| Crate | Path | Relationship |
|-------|------|-------------|
| lumina | `<workspace>/lumina` | Rendering engine (one consumer of cargo-ship) |
| lumina-ui | `<workspace>/lumina-ui` | Widget toolkit |
| lumina-builder | `<workspace>/lumina-builder` | Visual UI builder (calls cargo_ship as library) |
| cargo-packager | crates.io dependency | Bundling engine |

## Implementation Plan

See `docs/IMPLEMENTATION_PLAN.md` for the full roadmap.

## Commits

No `Co-Authored-By:` or `Claude-Session:` trailers on commits in this repo. That
the code is AI-written is stated deliberately and in one place — the "AI built,
human stewarded" section of the README, and the site's `/ai.html` — rather than
scattered through commit metadata, and a session URL is account-scoped metadata
that does not belong in a public history. Write the message as the author of the
change.

Keep `CHANGELOG.md` `## [Unreleased]` current: every user-visible feature, fix,
or breaking change gets a bullet under `## [Unreleased]` (`### Breaking`,
`### Added`, `### Changed`, or `### Fixed`) in the same commit. Skip purely
internal chores, CI tweaks, and refactors.

Keep documentation in sync as part of the same task (never wait to be asked):
- **Rustdoc & README:** update rustdoc, CLI `--help` text, and `README.md`
  whenever commands, config fields, `doctor` checks, or platform targets
  change.
- **Website (`../lumina-website`):** when user-facing packaging/signing/publish
  workflows change, update `docs-src/builder/distribute.md` in
  `../lumina-website` and run `./build.sh docs`. Skip internal refactors and
  narrow bugfixes.
