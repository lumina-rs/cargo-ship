# Contributing to cargo-ship

We welcome contributions from humans, AI agents, and organizations alike. cargo-ship
takes a Rust binary from `cargo build` to an installable artifact on macOS, Windows,
Linux and the web. It works for any Rust binary — a Lumina app, egui, iced, Slint, or a
plain CLI tool — and it is deliberately not a framework.

## Reporting Bugs and Requesting Features

You don't need a patch to contribute. Broken bundles, config that doesn't map the way the
docs say, and gaps in the pipeline all belong in the
[issue tracker](https://github.com/lumina-rs/cargo-ship/issues). (Security
vulnerabilities are the one exception — see
[Reporting Vulnerabilities](#reporting-vulnerabilities).)

Packaging bugs are environment-shaped, so tell us about yours:

- **Host and target** — what you built on and what you built for, including whether it
  was a cross build or a macOS universal binary.
- **Your `Ship.toml`**, or the part that matters. Most bugs are in the mapping from that
  file to `cargo_packager::Config`, and the config alone often reproduces them.
- **The failing stage.** The pipeline is compile → icons → bundle → sign → package, and
  which one failed narrows it immediately.
- **The artifact**, if one was produced but is wrong — `.deb` contents, the `.app` layout,
  what the installer did.
- **Whether it reproduces without hooks.** User hooks run between stages and can change
  the tree underneath a later one.

## Design Constraints

These hold for every change. If a feature can't be built within them, raise it in an
issue before writing code.

- **Orchestrate, don't reinvent.** cargo-packager is the bundling engine, used as a
  library, never forked. `.app` structure, Info.plist, DMG, NSIS, MSI, `.deb` and
  AppImage are its job. A patch that starts reimplementing one of those is in the wrong
  repository — send it upstream.
- **One config file.** `Ship.toml` declares compilation, icons, bundling, signing, assets,
  hooks and web targets. A feature that needs a second config file, or an argument that
  only works on the command line, needs a better shape.
- **CI-first credentials.** Signing and notarization settings come from `SHIP_*`
  environment variables that override the config, because credentials must never be in a
  file that gets committed. Nothing secret is read from `Ship.toml` alone.
- **Framework-agnostic.** No dependency on any GUI toolkit, and no code path that assumes
  one. Lumina is a consumer, not a privileged one.
- **The library API is real.** `lumina-builder` and other tools depend on `cargo_ship` as
  a library, so the pipeline must be callable without the CLI, and errors must be values
  a caller can handle rather than messages printed on the way to `exit`.

## Code Standards

- **No unsafe code.** Nothing here needs it.
- **No panics in library paths.** A missing tool, an unreadable icon and a malformed
  config are all ordinary conditions on someone else's machine — return an error that
  names the stage and what it was doing. Panics belong in tests and in CLI startup.
- **Errors say what to do next.** This tool fails on other people's build machines, often
  in CI, where the message is all anyone gets.
- **Comments explain why, not what.** Platform quirks and ordering constraints in the
  pipeline are worth recording; narration is not.
- **Document public items.** The library API is consumed by tools whose authors will only
  see the rustdoc.

## Before You Open a PR

```bash
cargo test --all-features
cargo clippy --all-features -- -D warnings
cargo fmt --check
cargo run -- --help          # the CLI still starts and documents itself
```

The packaging tests build real artifacts and read them back — `tests/linux_package_test.rs`
unpacks a generated `.deb` and asserts its binary, desktop entry, icons and control
metadata. They are the ones that catch a mapping regression, so run them on a change to
config or bundling, and say in the PR which platform you ran on. A change to the MCP
server (`src/mcp/`, `src/bin/cargo_ship_mcp.rs`) should be exercised against a real
client, not just unit-tested.

If your change affects what the README documents about `Ship.toml`, note that
`tests/readme_config_test.rs` checks the documented config against the real types —
update both together.

You don't need to edit `CHANGELOG.md` in your PR (concurrent PRs conflict on it);
summarize any user-visible change in your PR description and a maintainer will update
`## [Unreleased]` on merge.

## Reporting Vulnerabilities

If you find a security issue, please report it privately via GitHub Security Advisories
on the repository. Do not open a public issue for security vulnerabilities. This tool
handles signing credentials and executes user-defined hooks, so anything that leaks the
former or widens the latter counts.

## AI-assisted contributions

Using AI to write a patch is welcome here, and needs no apology or disclaimer in
the pull request — it is how most of this codebase was written. What does not
change: you own what you submit, you can explain why it works, and it meets the
same bar as everything else in this repo. A patch nobody can explain is the
problem, whatever wrote it.

## License

By contributing, you agree that your contributions will be dual-licensed under MIT and Apache 2.0, at the user's option.
