# Aegisub-Rust Parity Blueprint — Part 1: ASS Model, Subtitle Formats, Export, Resampler, Overflow, AI, LRC/TTML, Tools, Control Bridge & CLI

> Derived directly from upstream `samgum/Aegisub` (SGMY Fork v3.5.1).

## Core ASS Data Model
- `agi::Time`: internal ms clamped to `[0, 35_999_994]`; ASS format `H:MM:SS.cc` / `H:MM:SS.mmm`; SRT format `HH:MM:SS,mmm`.
- `agi::Color`: `{ r, g, b, a: u8 }`; `&HAABBGGRR` (style), `&HBBGGRR&` (override), decimal `(a<<24)+(b<<16)+(g<<8)+r` (SSA).
- ASS UUEncode: 3 bytes -> 4x 6-bit + 33 (`!`..`` ` ``), 80-col wrap.
- Inline String Codec: escapes `<=0x1F`, `#`, `,`, `:`, `|` as `#XX`.
- 56 ASS Override Tag prototypes (longest-prefix ordered), `AssDialogueBlock` (`Plain`, `Override`, `Comment`, `Drawing`), `AssStyle` (ASS v4+ & SSA v4), `AssStyleStorage`, `AssAttachment` (`.ttf` mangling `_0`), `AssExtradata` (`e` inline / `u` uuencode), `AssKaraoke`, `AssParser` state machine.

## Export Pipeline & Resampler
- `AssFixStylesFilter` (priority -5000), `AssTransformFramerateFilter` (priority 1000).
- `ResampleResolution`: `Stretch`, `AddBorder`, `RemoveBorder`, `Manual`; `LayoutResX/Y` scaling; style/dialogue/drawing/YCbCr matrix conversion.

## 12+ Subtitle Formats
1. ASS (`.ass`, `.ssa`)
2. SSA (`.ssa` write)
3. SRT (`.srt` read/write + HTML `<b>/<i>/<u>/<s>/<font>` tag parser)
4. LRC & Enhanced LRC (`.lrc` read/write + `<mm:ss.xx>` `\kf` + `[offset:]` + clear markers + bilingual equal-start)
5. TTML / DFXP (`.ttml`, `.dfxp`, `.xml` read/write + Apple Music `iTunesMetadata` + `ttm:role="x-bg"` + word-level `\kf`)
6. Matroska (`.mkv`, `.mka`, `.mks` read: `S_TEXT/ASS`, `S_TEXT/SSA`, `S_TEXT/UTF8`, 16 MiB frame / 64 MiB total safety cap)
7. EBU Tech 3264 STL (`.stl` binary GSI 1024B + TTI 128B blocks, ISO 6937-2 / 8859-5..8 / UTF-8)
8. MicroDVD (`.sub`)
9. Adobe Encore (`.encore.txt`)
10. TranStation (`.transtation.txt`)
11. MPEG-4 TTXT (`.ttxt`)
12. Plain Text (`.txt`)

## Subtitle Overflow Detection
- Mode 0 (Rendered video width): fast keystroke pass + exact rendered bounds (with `WrapStyle=2` comparison, auto-wrap detection, LRU cache of 512 entries).
- Mode 1 (Character limit): UTF-8 codepoint counting per `\N`/`\n` line ignoring `{...}`.

## SGMY Fork Tools & Services
- **AI Client**: 10 LLM presets (DeepSeek, DeepSeek Pro V4, Gemini, OpenRouter, Bailian Qwen 3.8, OpenAI, Grok, Ollama, LM Studio, Custom), 8 Audio Timing presets (Gemini Multimodal, OpenRouter, OpenAI Transcribe, Groq Whisper, Qwen Omni, SiliconFlow, Local Whisper, Local Forced Aligner), model ID sanitization, session-only in-memory API key resolution, 3-attempt auto-compat fallback, `<think>` stripping, tag placeholder guard (`⟦0⟧`).
- **AI Dialogs**: Grammar Analysis, Batch Translate (4 output modes + optional 2nd-pass auto-review), Batch Review, AI Timing (Speech-to-Subtitles, Forced Alignment, Word Karaoke `\kf` + silence-aware audio chunker).
- **LRC/TTML Workbench**: Diagnostics, syntax repair, untimed translation aligner, linear time transform, bilingual split, word-to-line, Genius tag cleaner, timestamp-safe case converter.
- **Timing & Text Tools**: Stitch Timings (with history), Subtitle Text Cleanup, Chinese Simplified/Traditional Conversion, Paired Punctuation Check (11 pairs + quotes + apostrophe-aware), Japanese Furigana Annotation (`{sgmy-furigana}` ruby layout + reading persistence + optional SudachiPy), Check Style Overlaps, Fix Common Subtitle Errors.
- **Control Bridge & CLI/MCP**: Local `127.0.0.1` Bearer-auth HTTP REST API (`/health`, 14 `/api/*` endpoints) + `aegisub-cli` (`mcp` stdio JSON-RPC 2.0 with 15 tools, offline `convert`/`inspect`, live CLI commands).
- **Update Checker & Locale Matching**: `sgmy::updates` GitHub Releases + compare API, `LanguagesMatch`.
