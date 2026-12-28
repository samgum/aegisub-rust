# Aegisub-Rust · SGMY 3.5.1

[简体中文](README_CN.md) · [GitHub Actions](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml) · [Audit and acceptance evidence](docs/AUDIT_GAPS.md) · [Acceptance results](docs/ACCEPTANCE.md)

A cross-platform subtitle editor built in Rust against [samgum/Aegisub](https://github.com/samgum/Aegisub/tree/17f9fbf). The reference is the SGMY fork. The goal is to preserve the editing workflow, command names, file semantics, rendering and collaboration behavior. Compatibility remains under active verification. The workspace version follows the reference version and does not certify complete parity.

![English workspace showing a subtitle preview, waveform, karaoke timing, ASS editing and a twelve-column grid](docs/screenshots/03-en.png)

The screenshots are native framebuffer captures of the release executable. They use [a multilingual ASS sample](assets/samples/harbour.ass), a virtual checkerboard video and generated test audio. [Simplified Chinese](docs/screenshots/01-zh-CN.png), [Traditional Chinese](docs/screenshots/02-zh-TW.png), [style editor](docs/screenshots/04-style.png), [200% preview](docs/screenshots/23-zoom.png) and [narrow layout](docs/screenshots/25-mobile-edit.png) show the same project.

## Download and install

Open a completed [CI run](https://github.com/samgum/aegisub-rust/actions/workflows/ci.yml) for the desired commit. Select the platform under **Artifacts** and extract GitHub's outer ZIP. A GitHub account may be required. The [Release workflow](https://github.com/samgum/aegisub-rust/actions/workflows/release.yml) builds additional packages on demand. Neither workflow publishes a GitHub Release.

| System | Files in the artifact | Installation |
|---|---|---|
| Windows x64 | `Aegisub-Rust-3.5.1-x64-Setup.exe` | Run the per-user installer in English, Simplified Chinese or Traditional Chinese. The desktop shortcut and Open With registration for ASS, SSA, SRT, LRC and TTML are optional. Remove through Installed apps. |
| Windows portable | `Aegisub-Rust-3.5.1-windows-x64-portable.zip` | Extract the entire archive. Run `aegisub-rust.exe`. Keep `assets` with the two executables. User preferences still use the application profile. |
| Linux x86_64 | `Aegisub-Rust-3.5.1-linux-x86_64.deb` | Use `sudo apt install ./Aegisub-Rust-3.5.1-linux-x86_64.deb` on a compatible Debian-family distribution. Launch from the application menu or run `aegisub-rust`. |
| Linux archive | `Aegisub-Rust-3.5.1-linux-x86_64.tar.gz` | Extract with `tar -xzf`, enter the extracted directory and run `./aegisub-rust`. The host supplies glibc, OpenGL, window system and audio libraries. |
| Android | `Aegisub-Rust-3.5.1-android-arm64-v8a.apk` | Open the APK on an ARM64 device or run `adb install -r Aegisub-Rust-3.5.1-android-arm64-v8a.apk`. The Release job also builds `-android-universal.apk` for arm64-v8a, armeabi-v7a and x86_64. |
| macOS Intel / Apple Silicon | `Aegisub-Rust-3.5.1-macos-universal.dmg` | Open the [verified disk image](https://github.com/samgum/aegisub-rust/actions/runs/52194035299) and drag `Aegisub-Rust.app` to Applications. The [universal workflow](.github/workflows/macos-universal.yml) builds both slices. The ARM64-only job uses the suffix `-macos-arm64.dmg`. The bundle uses an ad hoc signature. Developer ID signing and notarization are outstanding. |

**Android CI builds are for testing.** The isolated package `org.sgmy.aegisub.test` uses the public Android test identity. Use disposable documents and install updates from a verified run. A private distribution identity uses the separate package `org.sgmy.aegisub`. See [packaging and signature checks](docs/audit-packaging.md).

### Desktop media and fonts

Install **FFmpeg and FFprobe** and make both executables available to the application on `PATH` for MP4, MKV, HEVC and other compressed media. On Debian-family systems use `sudo apt install ffmpeg libass9`. On macOS with Homebrew use `brew install ffmpeg libass`. On Windows check `where.exe ffmpeg` and `where.exe ffprobe` and reopen the editor after changing PATH. The desktop packages do not embed FFmpeg. A desktop launcher can inherit a different PATH from a terminal.

The GUI and renderer share [Noto Sans CJK SC Regular](assets/fonts/README.md) under the SIL OFL. System CJK faces retain their TTC index. The renderer can also use embedded ASS font attachments. On desktop the Video preferences expose libass when its ABI is available. Linux looks for `libass.so.9`, Windows uses `libass-9.dll` with its dependencies beside the executable, and macOS checks the application Frameworks directory and common Homebrew prefixes. Android uses the Rust renderer and system video decoding. [Renderer notes](docs/audit-render.md) cover font coverage, effects and outstanding comparisons.

## Editing workflow

1. Open a subtitle document or drop it on the window. Use the style editor to change font, outline, shadow, alignment, spacing and margins. Check the live preview before applying.
2. Open a video. The desktop decoder keeps a running FFmpeg pipe and a bounded frame cache. Background tasks index keyframes and prepare the soundtrack. A manual keyframe list takes priority. The MKV picker lists supported text tracks. An embedded subtitle track opens as a separate document.
3. Use the wheel over the image to zoom around the pointer. Select a fixed percentage, **Fit**, or **Pan**. Drag with the middle mouse button to move a magnified frame. Drag either pane divider to enlarge the preview or the editor. Double-click a divider to restore the default proportions.
4. Use the waveform or spectrum with the timing markers, step by frame, and split, join or audition karaoke syllables. The speed control spans 0.25×–4×. For detailed work use the seven visual tools for position, movement, rotation, scaling and clipping. Check rendered-width or character-count overflow highlighting.
5. Save an editable ASS master before converting. The editor prompts for pending changes. The Backup preferences control recovery copies. On Android use the system document picker. An imported file may require a local mirror and additional storage for decoded audio.

### Interchange and tools

| Area | Behavior and limitations |
|---|---|
| Read and write | ASS, SSA, SRT, LRC including word timing, TTML/DFXP including selected Apple Music metadata and background vocals, MicroDVD, TTXT and plain text. Format conversion can lose styling or timing precision. |
| Import or export | Import Matroska text tracks. Export EBU Tech 3264 STL, Encore and TranStation. Legacy encodings cannot represent every character. See [interchange tests](docs/audit-formats.md). |
| SGMY tools | Timing repair, stitching, overlap checks, text cleanup, paired punctuation, [Chinese conversion](docs/audit-chinese.md), Japanese furigana, scrolling lyrics and the LRC/TTML workbench. Automatic Japanese readings require desktop Python with SudachiPy and a dictionary. |
| AI | Grammar analysis, translation, proofreading and audio timing use configured endpoints. A request may transmit text or audio to the chosen provider. Review the selected range and output mode. Timing can replace lines by midpoint inside a range, append, replace all or update mapped lines. |
| Automation 4 | Bundled Lua and MoonScript macros, script management, interactive parameters and export filters. Only run trusted scripts. See [tested macros and compatibility limits](docs/audit-automation.md). |
| Collaboration | Host or join from the Collaboration menu. LAN and relay transports exchange encrypted snapshots, edit operations, presence and chat. Invitations can contain room credentials. Keep them private. [C++ interoperability](docs/audit-collab.md) describes which exchanges have been exercised. |

## CLI and MCP

The command below inspects the first five rows. Conversion and inspection work without the GUI. Both executables are in the same release bundle.

```sh
aegisub-cli inspect assets/samples/harbour.ass --from 1 --to 5
aegisub-cli convert assets/samples/harbour.ass harbour.srt
```

For live commands launch the editor and check **Control Bridge & MCP**. The bridge listens on loopback. The CLI discovers its connection through the application profile. Use `--control-file` or `AEGISUB_CONTROL_FILE` to select a separate instance. Keep the discovery file private.

```sh
aegisub-cli health
aegisub-cli status
aegisub-cli qa --max-cps 18
aegisub-cli seek --frame 24
aegisub-cli capture --frame 24 --output frame.png
aegisub-cli mcp
```

MCP uses JSON-RPC over stdio. Configure an absolute executable path in your client.

```json
{"mcpServers":{"aegisub":{"command":"/usr/bin/aegisub-cli","args":["mcp"]}}}
```

The 15 tools cover status, line listing, batch edits, selection, style listing and updates, script information, open, save, undo/redo, seek, capture, QA, translation and conversion. [The integration test](tests/gui_mcp.py) drives the release GUI in an isolated profile and uses a local translation fixture. It does not verify an external model's output.

## Building and verifying

This project uses a 14-crate Cargo workspace. The [CI definition](.github/workflows/ci.yml) lists native dependencies, stable Rust, workspace tests, Clippy, release builds and packaging. For a remote build use GitHub Actions or the following commands in a checkout with workflow access.

```sh
gh workflow run ci.yml --ref main
gh workflow run android-smoke.yml --ref main
gh workflow run macos-universal.yml --ref main
gh workflow run release.yml --ref main -f include_macos=true
```

Regular pushes run Linux, Windows and Android. macOS is opt-in or tag-triggered. Android uses JDK 21, Gradle 8.10.2, cargo-ndk and Android NDK. The [emulator job](.github/workflows/android-smoke.yml) runs separately with a test input method that is excluded from distributable builds. [Android details](docs/audit-android.md) and a [native video capture](docs/screenshots/android-video.png) distinguish emulator results from physical device coverage.

With an existing desktop executable, run `aegisub-rust --screenshot-suite screenshots` on a sufficiently large display. The Linux runner uses Xvfb at 1920×1200 and software OpenGL. The **gui-screenshots** artifact includes PNGs and a playback report. **command-dispatch** records observed effects for isolated command fixtures. Registration, dispatch and visual inspection provide different evidence. See [the audit](docs/AUDIT_GAPS.md) before relying on a particular workflow.

## License

See [LICENSE](LICENSE), [font terms](assets/fonts/OFL.txt), [ICU data terms](assets/icu/LICENSE) and [upstream icon provenance](assets/icons/README.md). Third-party tools and optional libraries retain their own licenses.
