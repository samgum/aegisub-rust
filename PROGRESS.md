# Aegisub-Rust Implementation Progress Tracker

> Master tracker for the full Rust rewrite of `samgum/Aegisub` (SGMY Fork v3.5.1) targeting **Windows, macOS, Linux, and Android**.
> Build & test verification runs exclusively on **GitHub Actions** (Linux, Windows, Android; macOS on manual dispatch/tags) to preserve local disk space.

## Status Legend
- `[ ]` Pending
- `[~]` In Progress
- `[x]` Implemented & CI-Verified

## Milestone Checklist

### Phase 0: Audit, Workspace & CI Infrastructure
- [x] Clone & audit `samgum/Aegisub` (4 parallel audit specs written in `docs/parity/`)
- [x] Copy static upstream assets (`assets/config`, `assets/po`, `assets/automation`, `assets/bitmaps`)
- [x] Create public GitHub repo `samgum/aegisub-rust`
- [~] Root `Cargo.toml`, `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `README.md`, `README_CN.md`
- [ ] Android Gradle/Kotlin/NDK project wrapper (`android/`)

### Phase 1: `aegisub-core` (Full `libaegisub` Port + Unit Tests)
- [ ] `time` + `smpte` + unit tests
- [ ] `color` + `string_codec` + `uuencode` + unit tests
- [ ] `dialogue_parser` (5-state lexer, `MarkDrawings`, `SplitWords`, `SyntaxHighlight`) + unit tests
- [ ] `karaoke` + `calltip_provider` + `character_count` + unit tests
- [ ] `charset` (detection + conversion + ISO-6937-2) + unit tests
- [ ] `vfr` (CFR/VFR v1/v2 + SMPTE drop-frame) + unit tests
- [ ] `ycbcr` + `ycbcr_conv` + unit tests
- [ ] `kana_table` + `karaoke_matcher` + unit tests
- [ ] `keyframe` (7 formats) + `line_wrap` (5 modes) + unit tests
- [ ] `hotkey` + `mru` + `option` + `path` + `thesaurus` + `ifind` + `unicode` + `log` + `signal` + `language_match` + `update_checker` + unit tests

### Phase 2: `aegisub-ass` & `aegisub-formats`
- [ ] `AssFile`, `AssInfo`, `AssStyle`, `AssStyleStorage`, `AssAttachment`, `AssDialogue`, `AssOverrideTag` (56 tags), `AssParser`, `AssKaraoke`
- [ ] `AssExporter`, `AssFixStylesFilter`, `AssTransformFramerateFilter`, `ResolutionResampler`
- [ ] `SubsController` (undo/redo), `SelectionController`, `SearchReplaceEngine`
- [ ] All 12 Subtitle Formats: ASS, SSA, SRT, LRC/Enhanced LRC, TTML/DFXP (Apple Music `x-bg`), Matroska (EBML parser), EBU3264 STL, MicroDVD, Encore, TranStation, TTXT, TXT + unit tests

### Phase 3: `aegisub-audio`, `aegisub-video`, `aegisub-render`
- [ ] `aegisub-audio`: Providers (Dummy, PCM/Wave64, Symphonia, Convert, MonoDownmix, RamCache, Lock), WSOLA 0.25x-4.0x tempo stretcher, `ApplyGainLimiter`, `cpal` cross-platform player, FFT, Waveform/Spectrum renderers, ColorSchemes (`Green`/`Icy Blue`), Dialogue & Karaoke timing controllers, Silence-Aware Chunker + unit tests
- [ ] `aegisub-video`: `HDRTonemap` (16-bit BT.2100 PQ/HLG, BT.2020->BT.709, Reinhard, 8x8 Bayer) + Dolby Vision handling + 4K cap, Dummy/YUV4MPEG/FFmpeg-bridge/Android-MediaCodec providers, LRU Cache, AsyncVideoProvider, VideoController, Vector2D/Spline/7 Visual Tools + unit tests
- [ ] `aegisub-render`: Pure-Rust ASS rasterizer + `GetRenderedBounds`, `SubtitleOverflow` (Mode 0 & Mode 1), `FontFileLister` & Fonts Collector + unit tests

### Phase 4: `aegisub-collab`, `aegisub-ai`, `aegisub-tools`, `aegisub-i18n`
- [ ] `aegisub-collab`: Crypto (SHA-256/HMAC/HKDF/AES-256-GCM/Invite Wrap), Permissions, Binary 0xA5 Framing + Zlib + Anti-Replay, 3-Way Merge Engine, UndoStack, HostFailoverMachine, WSS Relay + LAN TCP 36921 + UDP 36922 Discovery + unit tests
- [ ] `aegisub-ai`: `AiClient` (10 LLM + 8 Audio Timing presets, model migration, auto-compat fallback), Tag Placeholder Guard, Grammar Analysis, Batch Translate, Batch Review, AI Timing (Whisper + Multimodal + Local Aligner) + unit tests
- [ ] `aegisub-tools`: Fix Common Errors, Stitch Timings, Style Overlaps, Text Cleanup, Chinese S2T/T2S, Paired Punctuation Check, Japanese Furigana Annotation (+SudachiPy), Music Lyrics Scroll Generator, LRC/TTML Workbench, Timing Post-Processor, Kanji Timer, Spellchecker, Local Control Bridge HTTP REST API + unit tests
- [ ] `aegisub-i18n`: `.po` parser, `gettext`/`ngettext`, 31 bundled languages + unit tests

### Phase 5: `aegisub-automation` (Lua 4 Runtime)
- [ ] `mlua` embedded Lua runtime, `aegisub.*` API, `LuaAssFile`, 10 Config Dialog widgets, `LuaProgressSink`
- [ ] Preloaded modules (`aegisub.re`, `aegisub.unicode`, `aegisub.lfs`, `aegisub.clipboard`, `aegisub.util`) + bundled `include/` & `autoload/` + unit tests

### Phase 6: `aegisub-commands`, `aegisub-cli`, `aegisub-app` (Full Cross-Platform GUI)
- [ ] `aegisub-commands`: All 259 static + 80 MRU + dynamic Lua commands, Menu/Toolbar/Hotkey JSON loaders + migrations
- [ ] `aegisub-cli`: `mcp` stdio JSON-RPC 2.0 server (15 tools), offline `convert`/`inspect`, live CLI commands
- [ ] `aegisub-app`: `egui`/`eframe` Desktop + Android (`android_main`) GUI: FrameMain, responsive Mobile/Tablet layout, 12-col virtual BaseGrid, SubsEditBox + syntax-highlighted SubsTextEditCtrl, VideoBox (7 Visual Tools), AudioBox (Waveform/Spectrum/Karaoke), all 40+ Dialogs & 10-page Preferences

### Phase 7: End-to-End CI Verification & Packaging
- [ ] Green GitHub Actions CI across Linux (`x86_64`), Windows (`x86_64-msvc`), and Android (`aarch64`/`armv7`/`x86_64` APK)
- [ ] Full unit + integration + regression test pass
- [ ] Optional macOS workflow verified ready for manual dispatch / release tags
