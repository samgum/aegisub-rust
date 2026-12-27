//! `aegisub-cli` binary entry point.
//!
//! Supports:
//! 1. MCP JSON-RPC 2.0 stdio server (`aegisub-cli mcp`)
//! 2. Offline headless subtitle conversion & inspection (`convert`, `inspect`)
//! 3. Live GUI control via Aegisub's local loopback Control Bridge (`health`, `status`,
//!    `lines`, `styles`, `open`, `save`, `undo`, `redo`, `seek`, `capture`, `qa`,
//!    `translate`, `raw`)

use clap::Parser;

#[tokio::main]
async fn main() {
    let cli = aegisub_cli::cli::Cli::parse();
    match aegisub_cli::cli::execute_cli(cli).await {
        Ok(output) => {
            if !output.stdout.is_empty() {
                println!("{}", output.stdout);
            }
            if output.exit_code != 0 {
                std::process::exit(output.exit_code);
            }
        }
        Err(err) => {
            eprintln!("Error: {err}");
            std::process::exit(1);
        }
    }
}
