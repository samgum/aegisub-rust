# Aegisub-Rust (SGMY Edition)

**[English](README.md)** | **[简体中文](README_CN.md)**

[![CI](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml/badge.svg)](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml)

**Aegisub-Rust** (`v3.5.1`) is a complete, faithful, cross-platform **Rust** rewrite of [Aegisub (SGMY Fork)](https://github.com/samgum/Aegisub) targeting **Windows**, **macOS**, **Linux**, and **Android**.

Designed from the ground up with memory safety, pure-Rust portable core crates, modern audio/video pipelines, and full protocol/format parity with the C++ SGMY fork—delivering equal or strictly better performance, cross-platform consistency, and mobile/tablet usability without sacrificing a single Aegisub feature.

---

## Feature Parity & Enhancements

### 1. Core Subtitle Engine (`aegisub-core`, `aegisub-ass`, `aegisub-formats`)
- **Complete `libaegisub` Core**: Centisecond-accurate `Time` (`[0, 35_999_994]` ms), `SmpteFormatter`, `Color` (ASS/SSA/Hex/RGB/RGBA), ASS UUEncode, inline string codec, 5-state ASS dialogue lexer (`TokenizeDialogueBody`, `MarkDrawings`, `SplitWords`, `SyntaxHighlight`), `CalltipProvider`, Unicode grapheme `CharacterCount`, encoding detector & converter (including built-in ISO-6937-2), VFR v1/v2 timecodes + SMPTE drop-frame, H.273 YCbCr color conversion, Kana/Romaji karaoke matcher, 7 keyframe formats, 5 balanced line-wrapping algorithms, MyThes thesaurus, hotkeys, MRU, typed JSON options, and `?token` path resolution.
- **Complete ASS Data Model**: `AssFile`, `AssStyle`, `AssStyleStorage`, `AssAttachment` (`.ttf` SSA mangling), `AssExtradata`, 56 longest-prefix ASS override tag prototypes, `AssParser` state machine, `AssKaraoke`, `AssExporter` (`AssFixStylesFilter`, `AssTransformFramerateFilter`), and `ResolutionResampler` (`Stretch`, `AddBorder`, `RemoveBorder`, `Manual` + `LayoutResX/Y` + YCbCr matrix conversion).
- **12 Subtitle Formats**:
  - **ASS / SSA** (full round-trip + project garbage + extradata + attachments)
  - **SRT** (bidirectional HTML `<b>/<i>/<u>/<s>/<font>` tag conversion)
  - **LRC & Enhanced LRC** (`<mm:ss.xx>` word karaoke -> `\kf`, `[offset:]`, clear markers, bilingual equal-start)
  - **TTML / DFXP** (word-level `<span>` -> `\kf`, Apple Music `iTunesMetadata` translations/transliterations, `ttm:role="x-bg"` background vocal splitting, untimed fallback)
  - **Matroska (`.mkv`, `.mka`, `.mks`)** (pure-Rust EBML parser extracting `S_TEXT/ASS`, `S_TEXT/SSA`, `S_TEXT/UTF8` with 16 MiB frame / 64 MiB total safety limits & embedded track selector)
  - **EBU Tech 3264 STL** (binary GSI + TTI blocks, ISO 6937-2 / 8859-5..8 / UTF-8)
  - **MicroDVD (`.sub`)**, **Adobe Encore**, **TranStation**, **MPEG-4 TTXT**, and **Plain Text (`.txt`)**.

### 2. Audio, Video, HDR10/HLG & Visual Typesetting (`aegisub-audio`, `aegisub-video`, `aegisub-render`)
- **Modern Cross-Platform Audio**:
  - Pure-Rust multi-codec decoding via `symphonia` (WAV, Wave64, FLAC, MP3, AAC, OGG/Vorbis, Opus, MP4, MKV) + Dummy blank/noise + RAM/HD caching + mono downmix + sample rate doubling.
  - Pitch-preserving **0.25×–4.0×** WSOLA tempo stretching (all 11 presets: `25%` to `400%`) with `ApplyGainLimiter` soft peak limiting (`32767 * 0.92`) and lock-free volume handoff.
  - Native audio output on Windows (WASAPI), macOS (CoreAudio), Linux (ALSA/Pulse/PipeWire), and Android (AAudio/Oboe) via `cpal`.
  - Exact **Waveform** (Normal & MaxAvg) and **FFT Spectrum** (6 quality tiers, 5 frequency curves, `Green` and `Icy Blue` HSL colorschemes) renderers.
  - Full **Dialogue Timing** & **Karaoke Syllable Timing** controllers (snapping to keyframes, video frames, adjacent lines; lead-in/lead-out; syllable split/join bar).
- **HDR10 / HLG & Dolby Vision Video Pipeline**:
  - Exact 16-bit BT.2100 CPU tonemapper: SMPTE ST 2084 PQ EOTF (65536-entry LUT), ARIB STD-B67 HLG inverse OETF + 1000-nit OOTF, linear BT.2020 -> BT.709 gamut matrix, luminance-preserving extended Reinhard tonemap (`203 nits` reference white), gamut compression, sRGB OETF, and **8×8 Bayer ordered dithering**.
  - Automatic 4K HDR preview downscale cap (`1920 px`) and Dolby Vision Profile 7/8 base-layer tonemap vs. Profile 5 IPT-ICtCp warning.
  - Dummy Video (`?dummy:...` solid/checkerboard), YUV4MPEG2 (`.y4m`), FFmpeg frame bridge on Desktop, Android MediaCodec bridge hook, LRU frame cache, and version-stamped `AsyncVideoProvider`.
- **Pure-Rust ASS Subtitle Renderer & Overflow Highlighting**:
  - Cross-platform pure-Rust ASS rasterizer (works identically on Android & Desktop with zero native C dependencies) + tight pixel bounding-box calculation (`GetRenderedBounds`).
  - Dual-mode **Subtitle Overflow Highlighting** (Mode 0: rendered video width with `WrapStyle=2` auto-wrap detection + 512-entry cache; Mode 1: UTF-8 plain-text character limit).
- **All 7 Visual Typesetting Tools**: Crosshair, Drag (`\pos`/`\move`/`\org`), Rotate Z (`\frz`), Rotate X/Y (`\frx`/`\fry` + 3D perspective grid), Scale (`\fscx`/`\fscy`), Rectangular Clip, and Vector Clip (8 subtools, de Casteljau splitting, Anti-Grain Bezier smoothing).

### 3. Real-Time Encrypted Collaboration (`aegisub-collab`)
- **100% Wire-Compatible** with `samgum/Aegisub` C++ clients & Relay servers!
- **End-to-End Encryption**: AES-256-GCM payload sealing (`nonce12 || ct || tag16`), HKDF-SHA256 Zero-Knowledge Invite Key Wrapping (`SGMY-XXXX-XXXX`), 8192-entry anti-replay nonce FIFO, `0xA5` 16-byte big-endian binary framing with zlib compression (`>512 B`, 32 MiB decompression guard).
- **Permissions & Sync Engine**: 11 permission bits, 7 role presets (`Host`, `CoHost`, `Editor`, `Timer`, `Translator`, `Typesetter`, `Viewer`), 3-way field-level merge (500-revision history), per-user `CollabUndoStack` (depth 100), epoch-fenced `HostFailoverMachine`, WSS Relay + LAN Host (TCP `36921`) + UDP LAN Discovery (`36922`), chat & RAM-only image sharing.

### 4. AI Suite, CJK Tools, Control Bridge & MCP (`aegisub-ai`, `aegisub-tools`, `aegisub-cli`)
- **AI Suite**: 10 LLM presets (DeepSeek, DeepSeek Pro V4, Gemini, OpenRouter, Bailian Qwen 3.8, OpenAI, xAI Grok, Ollama, LM Studio, Custom) + 8 Audio Timing presets (Gemini Multimodal, OpenRouter, OpenAI Transcribe, Groq Whisper, Qwen Omni, SiliconFlow, Local Whisper, Local Forced Aligner). Session-only in-memory API keys, 3-attempt auto-compat fallback, tag placeholder guard (`⟦0⟧`), **AI Grammar Analysis**, **AI Batch Translate** (4 output modes + 2-pass auto-review), **AI Review**, and **AI Timing** (with silence-aware 50ms RMS audio chunker).
- **SGMY CJK, Japanese & Lyric Tools**: Fix Common Subtitle Errors, Stitch Timings (with history), Check Style Overlaps, Subtitle Text Cleanup, Pure-Rust Chinese Simplified/Traditional Conversion, Paired Punctuation Checker (11 pairs + apostrophe-aware), Japanese Furigana Annotation (`{sgmy-furigana}` + optional SudachiPy), Music Lyrics Scroll Generator (`\move` + cubic-out easing), LRC/TTML Workbench, Timing Post-Processor, Kanji Timer, and Spellchecker.
- **Local Control Bridge & MCP Server**: Loopback `127.0.0.1` Bearer-authenticated HTTP REST API (`/health` + 14 `/api/*` endpoints) and `aegisub-cli mcp` JSON-RPC 2.0 stdio MCP server exposing 15 tools plus offline `convert`/`inspect`.

### 5. Automation 4 (Lua + MoonScript), Localization & Adaptive Cross-Platform GUI (`aegisub-automation`, `aegisub-i18n`, `aegisub-commands`, `aegisub-app`)
- **Lua & MoonScript Automation 4**: Embedded vendored Lua 5.4 runtime with Lua 5.1/5.2 compatibility shims **plus a pure-Rust MoonScript (`.moon`) transpiler**, exposing the full `aegisub.*` API, 1-based `LuaAssFile`, 10 config dialog widget classes, `aegisub.re`, `aegisub.unicode`, `aegisub.lfs`, `aegisub.clipboard`, `aegisub.util`, `karaskel`, and all **7** bundled upstream autoload scripts (including `select-overlaps.moon`).
- **35 Languages**: Pure-Rust `.po` parser and GNU plural AST evaluator bundling all 34 upstream `.po` catalogs + `en_US` (including complete Simplified Chinese `zh_CN` and Traditional Chinese `zh_TW`).
- **339 Built-in Commands & Adaptive Desktop/Android GUI**: Built with `egui`/`eframe` featuring the classic 4-quadrant desktop layout + multi-viewport **Detached Video** on Windows/macOS/Linux, an adaptive touch-friendly multi-pane layout + Kotlin SAF (`SafDocumentHelper`) & low-latency `AudioTrackBridge` on Android, 84 embedded Aegisub 16×16 toolbar PNG icons, live embedded `ControlBridgeServer`, non-blocking Tokio workers for AI/Collab/Updates, synced 60 FPS audio-video playback, automatic embedded MKV subtitle track picker, virtualized 12-column subtitle grid, syntax-highlighted edit box, all 46+ dialogs, and 11-page Preferences.

See [docs/parity/PARITY_MATRIX.md](docs/parity/PARITY_MATRIX.md) for the full 1-to-1 parity audit against `samgum/Aegisub` v3.5.1.

---

## Verification & Test Coverage

- **356 automated unit & integration tests** passing on both **Linux (`x86_64`)** and **Windows (`x86_64-msvc`)**, including **68 real upstream fixture files** (`tests/fixtures/{vfr,keyframe,charset,options,automation}`) ported directly from `samgum/Aegisub`.
- **`cargo clippy --workspace --all-targets --no-deps`** clean in CI.
- **Installable Android APK** (`app-debug.apk` + `libaegisub_app.so`) built & uploaded automatically on every CI run.

---

## CLI & MCP Quickstart

```bash
# Start JSON-RPC 2.0 stdio MCP server (15 tools for AI coding agents)
aegisub-cli mcp

# Offline subtitle format conversion (ASS, SSA, SRT, LRC, TTML/DFXP, MKV, EBU STL, MicroDVD, TTXT, TXT)
aegisub-cli convert input.lrc output.ass
aegisub-cli convert input.ttml output.ass
aegisub-cli inspect movie.ass --from 1 --to 20

# Live control of a running Aegisub-Rust GUI (auto-discovers control_bridge.json)
aegisub-cli status
aegisub-cli qa
aegisub-cli lines shift --ms -200
```

---

## Workspace Architecture

| Crate | Responsibility |
| :--- | :--- |
| `crates/aegisub-core` | Full `libaegisub` port (time, color, lexer, VFR, YCbCr, charset, kana, hotkeys, options, paths, etc.) |
| `crates/aegisub-ass` | ASS data model, 56 override tags, parser, exporter, resampler, undo/selection/search controllers |
| `crates/aegisub-formats` | All 12 subtitle format readers/writers + pure-Rust Matroska EBML subtitle extractor |
| `crates/aegisub-audio` | Multi-codec audio providers, WSOLA 0.25×–4.0× tempo, limiter, FFT, waveform/spectrum, timing controllers, chunker |
| `crates/aegisub-video` | HDR10/HLG 16-bit tonemapper, Dolby Vision handling, video providers, cache, async pipeline, 7 visual tools |
| `crates/aegisub-render` | Pure-Rust ASS subtitle rasterizer, tight bounding boxes, dual-mode overflow checker, font collector |
| `crates/aegisub-collab` | Wire-compatible E2EE crypto, permissions, 0xA5 binary protocol, 3-way merge, failover, WSS/LAN transports |
| `crates/aegisub-ai` | OpenAI/Gemini/Whisper/LocalAligner AI client, grammar analysis, translate, review, and audio timing |
| `crates/aegisub-tools` | SGMY batch timing, CJK cleanup/S2T/pair check, furigana, lyric scroll, LRC/TTML workbench, Control Bridge |
| `crates/aegisub-i18n` | 31-language `.po` parser & gettext runtime |
| `crates/aegisub-automation` | Lua Automation 4 engine, `LuaAssFile`, config dialogs, preloaded modules, script managers |
| `crates/aegisub-commands` | All 339 built-in commands, menu/toolbar/hotkey JSON loaders, and hotkey migrations |
| `crates/aegisub-cli` | `aegisub-cli` binary (MCP stdio server, offline converter/inspector, live Control Bridge CLI) |
| `crates/aegisub-app` | Cross-platform GUI application (`aegisub-rust` desktop binary + `libaegisub_app.so` Android library) |
| `android/` | Android Gradle/Kotlin/NDK wrapper project (`arm64-v8a`, `armeabi-v7a`, `x86_64`) |

---

## Building & CI

### GitHub Actions CI (Recommended)
Every push runs automated builds and full workspace unit/integration tests on **Linux (`x86_64`)**, **Windows (`x86_64-msvc`)**, and **Android (`aarch64-linux-android`)**. macOS builds can be triggered on demand via `workflow_dispatch` or version tags (`v*`).

### Local Commands (Linux / Windows / macOS)
```bash
# Run full workspace unit & integration tests
cargo test --workspace

# Build GUI + CLI/MCP binaries in release mode
cargo build --release -p aegisub-app -p aegisub-cli

# Run CLI / MCP server
cargo run -p aegisub-cli -- mcp
cargo run -p aegisub-cli -- convert input.lrc output.ass
```

### Building for Android
Requires Rust Android targets (`aarch64-linux-android`), `cargo-ndk`, Android SDK, and NDK:
```bash
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk
cargo ndk -t arm64-v8a -o android/app/src/main/jniLibs build --release -p aegisub-app --lib --no-default-features --features android
cd android && ./gradlew assembleRelease
```

---

## License

Licensed under **BSD-3-Clause** — see [LICENSE](LICENSE) for details.
