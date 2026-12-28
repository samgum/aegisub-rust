# SGMY parity evidence

The comparison uses [samgum/Aegisub 17f9fbf](https://github.com/samgum/Aegisub/tree/17f9fbf). A supported path can still differ from wxWidgets, libass or a platform-specific backend. See [the audit](../AUDIT_GAPS.md) for the tested revisions.

| Domain | Reproducible evidence | Remaining work |
|---|---|---|
| Source inventory | [All upstream objects](../audit/files.tsv) and [wx construction sites](../audit/dialogs.tsv) | Crosswalk every dynamic control, event and side effect |
| Menus and keyboard | [Upstream bindings](../audit/bindings.tsv), [isolated dispatch](../audit/dispatch-aa046fe.tsv) | Physical keypads, menu mnemonics, modal focus and per-command UI outcomes |
| Desktop UI | [Real workspace](../screenshots/01-zh-CN.png), [compact layout](../screenshots/29-laptop.png), preferences and dialog screenshots | Remaining dialogs, Windows and macOS scale factors, platform-specific widgets |
| ASS, fonts, layout | [Font coverage and actual native backend](../audit-render.md) | Full libass image differential suite and complex script shaping |
| Video | [Windows](../audit/playback-windows-d8338d4.json) and [Linux](../audit/playback-linux-d8338d4.json) texture changes and seeks, FFmpeg reference-frame comparisons and keyframe scans | Long files, nonuniform timestamps, rotation, HDR/HLG and Dolby Vision reference displays |
| Audio | Device and cache tests, spectrum and karaoke UI, Android playback head | Acoustic pitch and sync measurements across rates, long-form and Bluetooth latency |
| Formats | [Independent readers and round trips](../audit-formats.md) | Apple Music importer, broadcast hardware and unusual TTML structures |
| SGMY text tools | [ICU comparison](../audit-chinese.md), diagnostics and lyrics workbench | External SudachiPy dictionary versions, full corpus of language and layout cases |
| AI tools | [Local mock through MCP](../../tests/gui_mcp.py), [timing edits and undo](../../crates/aegisub-app/src/ui/timing_result.rs) | Real model responses, provider limits, mixed-language ASR and long audio |
| Collaboration | [C++/Rust data exchange](../audit-collab.md) and editor state tests | Complete desktop-to-desktop sessions, reconnects and host migration |
| Automation | [Seven bundled and two community scripts](../audit-automation.md) | Full MoonScript language and third-party modules |
| CLI and MCP | [Exercise all advertised tools](../../tests/gui_mcp.py) | Multiple GUI instances and target-client interoperability |
| Android | [API 35 test setup](../audit-android.md) | Physical device matrix, file providers, real keyboards and gesture conflicts |
| Packaging | [Windows, Linux, Android and macOS checks](../audit-packaging.md) | Production signing, notarization and upgrade testing |

The previous [baseline matrix](https://github.com/samgum/aegisub-rust/blob/1d650fa/docs/parity/PARITY_MATRIX.md) is retained in history.
