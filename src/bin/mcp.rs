//! renkin-mcp — MCP server for retrosynthesis via the Model Context Protocol.
//!
//! Transport: JSON-RPC 2.0 over stdio (one JSON object per line). Supports
//! the `initialize` handshake (2024-11-05 through 2025-11-25) and the modern
//! 2026-07-28 `server/discover` / per-request `_meta` negotiation — see
//! `docs/guides/mcp.md` for the full protocol support matrix.
//!
//! Register in Claude Desktop's `claude_desktop_config.json`:
//!
//! ```json
//! {
//!   "mcpServers": {
//!     "renkin": { "command": "/path/to/renkin-mcp" }
//!   }
//! }
//! ```
#![forbid(unsafe_code)]

const HELP: &str = "\
renkin-mcp: local RENKIN retrosynthesis MCP server (JSON-RPC 2.0 over stdio)

USAGE:
    renkin-mcp              Serve MCP on stdin/stdout until stdin closes
    renkin-mcp --version    Print the version and supported protocol revisions
    renkin-mcp --help       Print this help

The server makes no network calls. stdout carries protocol frames only;
diagnostics go to stderr. See docs/guides/mcp.md.
";

// The `mimalloc` feature: see Cargo.toml.
#[cfg(all(feature = "mimalloc", not(target_arch = "wasm32")))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => renkin::mcp::stdio::run(),
        Some("--version" | "-V") => {
            let mut versions: Vec<&str> =
                renkin::mcp::protocol::INITIALIZE_PROTOCOL_VERSIONS.to_vec();
            versions.push(renkin::mcp::protocol::MODERN_PROTOCOL_VERSION);
            println!("renkin-mcp {}", env!("CARGO_PKG_VERSION"));
            println!("protocols: {}", versions.join(", "));
        }
        Some("--help" | "-h") => print!("{HELP}"),
        Some(other) => {
            eprintln!("renkin-mcp: unknown argument {other:?}\n\n{HELP}");
            std::process::exit(2);
        }
    }
}
