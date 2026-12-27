# Aegisub (SGMY Fork v3.5.1) -> Aegisub-Rust Full Parity Matrix

This matrix audits 1-to-1 feature, protocol, file-format, command, dialog, and test parity between upstream C++ [samgum/Aegisub](https://github.com/samgum/Aegisub) (`v3.5.1`) and [samgum/aegisub-rust](https://github.com/samgum/aegisub-rust).

| Domain | Upstream C++ Source | Rust Crate / Module | Status | Enhancement over Original |
| :--- | :--- | :--- | :---: | :--- |
| **Time & SMPTE** | `libaegisub/ass/time.cpp`, `smpte.h` | `aegisub-core/src/time.rs` | ✅ Complete | Pure-Rust, zero UB, exact `[0, 35_999_994]` clamp |
| **Color & HSL/HSV** | `libaegisub/common/color.cpp`, `src/colorspace.cpp` | `aegisub-core/src/color.rs` | ✅ Complete | Unified ASS/SSA/Hex/RGB/RGBA + 0..255 HSL/HSV |
| **String Codec & UUEncode** | `libaegisub/ass/string_codec.cpp`, `uuencode.cpp` | `aegisub-core/src/{string_codec,uuencode}.rs` | ✅ Complete | UTF-8 safe, 80-col wrap |
| **ASS Dialogue Lexer & Highlight** | `libaegisub/ass/dialogue_parser.cpp`, `common/parser.cpp` | `aegisub-core/src/dialogue_parser.rs` | ✅ Complete | 5-state lexer, drawings, words, 15 syntax styles |
| **Calltips & Grapheme Count** | `calltip_provider.cpp`, `character_count.cpp` | `aegisub-core/src/{calltip,character_count}.rs` | ✅ Complete | Pure-Rust grapheme clusters (no ICU binary dep) |
| **Charset & ISO-6937-2** | `charset.cpp`, `charset_conv.cpp`, `charset_6937.cpp` | `aegisub-core/src/charset.rs` | ✅ Complete | Built-in BOM/binary/UTF-8/chardetng/UTF-32/ISO-6937-2 |
| **VFR v1/v2 & Drop-Frame** | `libaegisub/common/vfr.cpp` | `aegisub-core/src/vfr.rs` | ✅ Complete | Verified against all 36 upstream `tests/vfr/*` fixtures |
| **H.273 YCbCr Conversion** | `libaegisub/common/ycbcr*.cpp` | `aegisub-core/src/ycbcr.rs` | ✅ Complete | Exact BT.601/709/FCC/240M + MPEG/JPEG matrices |
| **Kana & Karaoke Matcher** | `kana_table.cpp`, `karaoke_matcher.cpp` | `aegisub-core/src/kana.rs` | ✅ Complete | 3-char lookahead, fullwidth/case/は/へ/っ rules |
| **Keyframes (7 Formats)** | `libaegisub/common/keyframe.cpp` | `aegisub-core/src/keyframe.rs` | ✅ Complete | Verified against all 5 upstream `tests/keyframe/*` fixtures |
| **Line Wrap (5 Modes)** | `libaegisub/include/libaegisub/line_wrap.h` | `aegisub-core/src/line_wrap.rs` | ✅ Complete | Exact DP balanced/first-longer/last-longer/greedy |
| **Hotkeys, MRU, Options, Paths, Thesaurus** | `hotkey.cpp`, `mru.cpp`, `option*.cpp`, `path.cpp`, `thesaurus.cpp` | `aegisub-core/src/{hotkey,mru,options,path,thesaurus}.rs` | ✅ Complete | Legacy 3.1 hotkey migration + `?token` paths + MyThes |
| **ASS Model & 56 Override Tags** | `src/ass_*.cpp` | `aegisub-ass/src/*` | ✅ Complete | All 56 prototypes, `.ttf` mangling, extradata dedup |
| **Export Filters & Resampler** | `export_*.cpp`, `resolution_resampler.cpp` | `aegisub-ass/src/{exporter,resampler}.rs` | ✅ Complete | Exact AR modes + `LayoutResX/Y` + rounded framerate interp |
| **12 Subtitle Formats** | `src/subtitle_format_*.cpp`, `mkv_wrap.cpp` | `aegisub-formats/src/*` | ✅ Complete | Pure-Rust Matroska EBML parser + EBU 3264 STL + 23 LRC/TTML tests |
| **Audio Engine & DSP** | `libaegisub/audio/*`, `src/audio_*.cpp`, `fft.cpp` | `aegisub-audio/src/*` | ✅ Complete | Pure-Rust Symphonia + WSOLA 0.25×–4.0× + `cpal`/Android + 24 upstream tests |
| **HDR10/HLG/Dolby Vision & Video** | `src/hdr_tonemap.h`, `video_*.cpp` | `aegisub-video/src/*` | ✅ Complete | 16-bit BT.2100 LUTs + 8×8 Bayer + 10 upstream tests + FFmpeg/Android hook |
| **7 Visual Typesetting Tools** | `src/visual_tool*.cpp`, `spline*.cpp`, `vector2d.cpp` | `aegisub-video/src/{vector2d,spline,visual_tools}.rs` | ✅ Complete | Cross, Drag, RotateZ, RotateXY 3D, Scale, Clip, VectorClip (8 subtools) |
| **Subtitle Renderer & Overflow** | `subtitles_provider*.cpp`, `subtitle_overflow.cpp`, `font_file_lister.cpp` | `aegisub-render/src/*` | ✅ Complete | Pure-Rust ASS rasterizer (works on Android!) + Mode 0/1 overflow + Zip collector |
| **Real-Time E2EE Collaboration** | `libaegisub/collab/*`, `src/collab_*.cpp` | `aegisub-collab/src/*` | ✅ Complete | 100% wire-compatible AES-256-GCM/HKDF/0xA5/3-way merge/failover/WSS/LAN |
| **SGMY AI Suite** | `src/ai_client.cpp`, `dialog_ai_*.cpp` | `aegisub-ai/src/*` | ✅ Complete | 10 LLM + 8 audio presets, `⟦0⟧` tag guard, bug fixes over C++ |
| **SGMY CJK, Furigana & Lyric Tools** | `dialog_timing_tools.cpp`, `dialog_lrc_ttml_editor.cpp`, `tool.cpp` | `aegisub-tools/src/*` | ✅ Complete | Pure-Rust offline Chinese S2T/T2S (Android-ready!) + Furigana + Lyric Scroll |
| **Local Control Bridge & CLI/MCP** | `src/control_bridge.cpp`, `src/cli_main.cpp` | `aegisub-tools`, `aegisub-cli` | ✅ Complete | Loopback Bearer REST API + 15-tool JSON-RPC 2.0 MCP stdio server |
| **Localization (35 Languages)** | `po/*.po`, `src/aegisublocale.cpp` | `aegisub-i18n/src/*` | ✅ Complete | All 34 `.po` catalogs embedded in binary + GNU plural AST + Android locale |
| **Lua Automation 4 & MoonScript** | `src/auto4_*.cpp`, `libaegisub/lua/*`, `automation/*` | `aegisub-automation/src/*` | ✅ Complete | Embedded Lua 5.4 + 5.1/5.2 compat + `.moon` transpiler + all 7 autoload scripts |
| **339 Commands & Config Resources** | `src/command/*.cpp`, `src/libresrc/*.json` | `aegisub-commands/src/*` | ✅ Complete | All 259 static + 80 MRU commands + dynamic Lua macros + 6 hotkey migrations |
| **Desktop & Android GUI (46+ Dialogs)** | `src/frame_main.cpp`, `base_grid.cpp`, `dialog_*.cpp`, `preferences.cpp` | `aegisub-app/src/*`, `android/` | ✅ Complete | Adaptive Desktop 4-quadrant + Android touch tabs + multi-viewport Detached Video + APK |
