# Aegisub-Rust Implementation Progress Tracker

> Master tracker for the full Rust rewrite of `samgum/Aegisub` (SGMY Fork v3.5.1) targeting **Windows, macOS, Linux, and Android**.
> All compilation & testing runs exclusively on **GitHub Actions** (`samgum/aegisub-rust`) to preserve local disk space.

## Cycle 1 — Complete 14-Crate Foundation & All-Green Multi-Platform CI ✅

**CI Run `52161688687` (commit `ad883d4`) — 100% GREEN:**
- ✅ **Linux (`x86_64`)**: 332/332 unit & integration tests passed + `aegisub-rust` & `aegisub-cli` Release binaries built & uploaded
- ✅ **Windows (`x86_64-msvc`)**: 332/332 unit & integration tests passed + `aegisub-rust.exe` & `aegisub-cli.exe` Release binaries built & uploaded
- ✅ **Android (`arm64-v8a`)**: All 12 portable crates checked + Release `libaegisub_app.so` built & uploaded
- ⏸ **macOS (`arm64`)**: Configured as optional `workflow_dispatch` / tag-release job

### Completed Crates (14 / 14 — 148 `.rs` files, ~85,800 LOC, 332 passing tests)
- [x] `crates/aegisub-core` (24 modules, 63 tests)
- [x] `crates/aegisub-i18n` (35 languages / 34 embedded `.po` files, 19 tests)
- [x] `crates/aegisub-collab` (Wire-compatible E2EE crypto, permissions, 0xA5 framing, 3-way merge, failover, WSS/LAN, 37 tests)
- [x] `crates/aegisub-ai` (10 LLM + 8 Audio Timing presets, tag guard, grammar/translate/review/timing, 14 tests)
- [x] `crates/aegisub-ass` (ASS model, 56 override tags, parser, exporter, resampler, undo/search/selection, 38 tests)
- [x] `crates/aegisub-audio` (Symphonia, WAV/Wave64, WSOLA 0.25x-4.0x, limiter, cpal/Android player, FFT, waveform/spectrum, timing, chunker, 34 tests)
- [x] `crates/aegisub-video` (HDR10/HLG 16-bit tonemap + Bayer 8x8, Dolby Vision, Dummy/Y4M/FFmpeg/Android providers, cache, async, 7 visual tools, 27 tests)
- [x] `crates/aegisub-render` (Pure-Rust ASS rasterizer, `GetRenderedBounds`, dual-mode overflow checker, font collector, 12 tests)
- [x] `crates/aegisub-formats` (All 12 formats + pure-Rust Matroska EBML + EBU3264 STL + all 23 upstream `lyric_readers.cpp` tests, 41 tests)
- [x] `crates/aegisub-automation` (Lua 5.4 + 5.1/5.2 compat, `LuaAssFile`, 10 config widgets, preloaded modules, all 6 bundled autoload + 10 include scripts, 7 tests)
- [x] `crates/aegisub-tools` (Fix Errors, Stitch, Overlaps, Cleanup, Pair Check, Pure-Rust S2T/T2S, Furigana + SudachiPy, Lyric Scroll, LRC/TTML Workbench, Timing Post-Processor, Spellchecker, Control Bridge HTTP server, 13 tests)
- [x] `crates/aegisub-commands` (All 339 builtin commands + menu/toolbar/hotkey JSON + 6 hotkey migrations, 8 tests)
- [x] `crates/aegisub-cli` (15-tool JSON-RPC 2.0 MCP stdio server + offline convert/inspect + live Control Bridge CLI, 7 tests)
- [x] `crates/aegisub-app` (`egui`/`eframe` 0.29 Desktop + Android `GameActivity` GUI, 4-quadrant & adaptive touch layout, 12-col virtual grid, syntax-highlighted edit box, video/7 visual tools, audio waveform/spectrum/karaoke, 46 dialogs, 11-page Preferences, 6 tests)

---

## Cycle 2+ — Deep Parity Polish, Real Upstream Fixture Verification & Installable Android APK Backlog

Scheduled automatically every **5 hours 10 minutes** until every item below is 100% green:

- [ ] **Installable Android APK in CI**: Add Gradle wrapper + Android resources/icons + build installable `.apk` artifact directly in `.github/workflows/ci.yml` (covering `arm64-v8a` in CI and `arm64-v8a`/`armeabi-v7a`/`x86_64` in release)
- [ ] **Zero-Warning & Clippy Hardening**: Eliminate all unused workspace/crate dependencies & compiler warnings across all 14 crates, and add `cargo clippy --workspace --all-targets` check to CI
- [ ] **Upstream Test Fixture Suite Port**: Copy & wire upstream `tests/vfr/*`, `tests/keyframe/*`, `tests/charset/*`, `tests/options/*`, and `automation/tests/*` fixtures into Rust integration tests for 100% edge-case fidelity
- [ ] **MoonScript Automation Support**: Load bundled `assets/automation/include/moonscript.lua` & `lpeg` fallback so `.moon` scripts including `select-overlaps.moon` run natively
- [ ] **Live Async GUI Wiring & Desktop/Android Polish**:
  - [ ] Start `ControlBridgeServer` automatically inside `AegisubApp` when `Tool/Control Bridge/Enabled` is true (with live UI thread mutation sync!)
  - [ ] Wire non-blocking Tokio background workers for AI Analysis/Translate/Review/Timing, real-time Collab WSS/LAN sessions, and SGMY Update Checker inside `AegisubApp`
  - [ ] Wire live `CpalAudioPlayer` playback & synced `VideoController` playback timer inside `AudioBox` & `VideoBox`
  - [ ] Multi-viewport Detached Video (`egui::ViewportId`) for `video/detach`
  - [ ] Embedded MKV subtitle track selector dialog (`PromptLoadVideoSubtitles`) when opening `.mkv` videos
  - [ ] Load & render crisp bundled icons from `assets/bitmaps/` onto the main, audio, video, and visual toolbars
  - [ ] Android Kotlin SAF file picker & MediaCodec / AudioTrack JNI helpers in `android/app/src/main/java/org/sgmy/aegisub/`
- [ ] **Final Full Parity Audit & Bilingual Documentation Update** (`README.md`, `README_CN.md`, `docs/parity/PARITY_MATRIX.md`)
