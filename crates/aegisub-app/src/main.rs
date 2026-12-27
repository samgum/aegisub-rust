//! Desktop binary entry point for `aegisub-rust` (Windows, macOS, Linux).

use std::path::PathBuf;

fn main() -> eframe::Result {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .try_init();

    let initial_file = std::env::args_os().nth(1).map(PathBuf::from);
    aegisub_app::run_desktop(initial_file)
}
