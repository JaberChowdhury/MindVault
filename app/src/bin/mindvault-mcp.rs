//! `mindvault-mcp` — the MCP server binary (see `docs/mcp.md`).
//!
//! A separate binary from the GUI app on purpose: the app CLI owns
//! `mindvault …` subcommands, and an MCP client launching this
//! process gets a stdout that carries the protocol and nothing else.
//! All logic lives in `markdown_editor::mcp`.

fn main() {
    std::process::exit(markdown_editor::mcp::run_cli(std::env::args().skip(1)));
}
