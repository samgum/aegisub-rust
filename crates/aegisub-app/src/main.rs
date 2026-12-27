//! Desktop binary entry point for `aegisub-rust` (Windows, macOS, Linux).

use std::path::PathBuf;

fn main() -> eframe::Result {
    aegisub_app::init_tracing();

    let initial_file = std::env::args_os().nth(1).map(PathBuf::from);
    aegisub_app::run_desktop(initial_file)
}
