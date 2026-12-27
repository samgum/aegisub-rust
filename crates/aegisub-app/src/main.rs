#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Desktop binary entry point for `aegisub-rust` (Windows, macOS, Linux).

use std::path::PathBuf;

fn main() -> eframe::Result {
    aegisub_app::init_tracing();

    let mut args = std::env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(std::ffi::OsStr::new("--screenshot-suite")) {
        let Some(dir) = args.next() else {
            eprintln!("Usage: aegisub-rust --screenshot-suite <directory>");
            std::process::exit(2);
        };
        return aegisub_app::run_screenshot_suite(dir.into());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--playback-check")) {
        let (Some(file), Some(report)) = (args.next(), args.next()) else {
            eprintln!("Usage: aegisub-rust --playback-check <6s-24fps-fixture> <report.json>");
            std::process::exit(2);
        };
        return aegisub_app::run_playback_check(file.into(), report.into());
    }
    let initial_file = first.map(PathBuf::from);
    aegisub_app::run_desktop(initial_file)
}
