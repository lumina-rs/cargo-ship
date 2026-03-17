//! MCP server for cargo-ship.
//!
//! Exposes cargo-ship's pipeline as MCP tools: `init`, `build`, `dry_run`, `validate`.

mod server;

pub use server::CargoShipMcpServer;
