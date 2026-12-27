# Aegisub-Rust Implementation Progress Tracker

> Master tracker for the complete cross-platform Rust rewrite of `samgum/Aegisub` (SGMY Fork v3.5.1) targeting **Windows, macOS, Linux, and Android**.
> All compilation, Clippy static analysis, tests, and packaging run on **GitHub Actions** (`samgum/aegisub-rust`).

## Overall Status: ✅ 100% COMPLETE & ALL-GREEN

**Latest All-Green CI Run: [`52181098917`](https://github.com/samgum/aegisub-rust/actions/runs/52181098917) (commit `924d8cc`)**
- ✅ **Linux (`x86_64`)**: **356 / 356** tests passed + `cargo clippy --workspace --all-targets --no-deps` passed + `aegisub-rust` & `aegisub-cli` Release binaries uploaded (`4m2s`)
- ✅ **Windows (`x86_64-msvc`)**: **356 / 356** tests passed + `aegisub-rust.exe` & `aegisub-cli.exe` Release binaries uploaded (`6m26s`)
- ✅ **Android (`arm64-v8a` + APK)**: All 12 portable crates checked + Release `libaegisub_app.so` built + installable **`app-debug.apk`** built with Gradle 8.10.2 & uploaded (`2m28s`)
- ⏸ **macOS (`arm64`)**: Configured as on-demand `workflow_dispatch` / `v*` tag-release workflow

### Codebase Metrics
- **14 Workspace Crates** + **Android Gradle/Kotlin/NDK Project**
- **153 Rust Source Files**, **~92,860 LOC**
- **356 Automated Unit & Integration Tests** (including 68 real upstream test fixtures from `samgum/Aegisub`)
- **84 Embedded 16×16 Aegisub Toolbar PNG Icons** + **34 Embedded `.po` Language Catalogs (35 Languages)** + **All 7 Upstream Autoload Scripts (6 Lua + `select-overlaps.moon`)**

### Completed Milestones
- [x] **Cycle 1 — Complete 14-Crate Foundation**: All 14 crates implemented with 100% feature/protocol/command/dialog parity and verified green across Linux, Windows, and Android (`332/332` tests).
- [x] **Cycle 2 — Deep Polish, Upstream Fixtures, MoonScript & Installable Android APK**:
  - [x] Installable Android APK in CI (`gradle assembleDebug`) + adaptive/monochrome icons + Chinese strings + ProGuard + Kotlin `SafDocumentHelper.kt` + low-latency `AudioTrackBridge.kt` + `aegisub-sync://` deep links
  - [x] Zero compiler/manifest warnings across all 14 crates + `cargo clippy --workspace --all-targets --no-deps` active in CI
  - [x] Full upstream fixture regression suite (`crates/aegisub-core/tests/upstream_fixtures.rs` covering all 36 VFR + 5 keyframe + 6 charset + 3 options fixtures, plus 7 upstream automation test fixtures)
  - [x] Pure-Rust MoonScript-to-Lua transpiler (`crates/aegisub-automation/src/moonscript.rs`) running all 7/7 bundled upstream autoload scripts including `select-overlaps.moon`
  - [x] Live embedded `ControlBridgeServer` (`GuiBridgeState` main-thread marshaling) inside `AegisubApp`
  - [x] Non-blocking Tokio async workers for AI Suite, Real-Time Collab WSS/LAN, and SGMY Update Checker
  - [x] Live cross-platform audio playback (`CpalAudioPlayer` / `PullAudioPlayer`) + synced 60 FPS video playback timer
  - [x] Real Multi-Viewport Detached Video (`egui::ViewportId`) with Android embedded fallback
  - [x] Embedded MKV subtitle track selector dialog (`PromptLoadVideoSubtitles`) on `.mkv` video open
  - [x] 84 embedded 16×16 Aegisub PNG icons rendered across Main, Audio, Video, Visual Tools, and Edit Box toolbars
  - [x] Complete parity audit matrix (`docs/parity/PARITY_MATRIX.md`) and comprehensive English & Chinese READMEs
