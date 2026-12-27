# Aegisub-Rust Parity Blueprint — Part 2: Audio, Video, HDR Tonemapping, Subtitle Rendering & Visual Tools

> Derived directly from upstream `samgum/Aegisub` (SGMY Fork v3.5.1).

## Audio Subsystem
- Playback speed presets: `{25, 50, 75, 100, 125, 150, 175, 200, 250, 300, 400}`% (`0.25x..4.0x`), pitch-preserving tempo stretching (SoundTouch-grade WSOLA), bypass when `|speed - 1.0| < 0.001`, headroom `0.98`, lock-free volume handoff.
- `ApplyGainLimiter` & `ConvertFloatToInt16Limited`: soft peak limiting at `kPreviewCeiling = 32767.0 * 0.92 = 30145.64`, volume clamped `[0.0, 8.0]`, cubic slider `pow(pos/50.0, 3)`.
- Horizontal zoom curve (`level` in `[-50, 30]`), `base_ms_per_pixel = 20.0`.
- Waveform renderer (65-entry HSL palette, Normal & MaxAvg modes) & Spectrum renderer (4097-entry HSL palette, 6 quality tiers, 5 FreqCurve modes, radix-2 FFT, `log10(mag * scale_factor + 1.0)`, 20 kHz ceiling).
- Dialogue & Karaoke timing controllers: Alt rigid shift, Ctrl multi-boundary, Shift snap toggle, snapping to keyframes/video frame/adjacent lines, lead-in/lead-out, karaoke syllable split/join bar (`\k`/`\kf`/`\ko`).
- Silence-aware audio chunker (50ms RMS valley search, 16 kHz mono WAV extraction).
- Built-in audio colorschemes: `Green` and `Icy Blue`.

## Video, HDR10/HLG/Dolby Vision & Subtitle Rendering
- 16-bit BT.2100 CPU tonemapper:
  - PQ EOTF (SMPTE ST 2084, 65536 LUT) & HLG inverse OETF + 1000-nit OOTF (`gamma=1.2`, 4097 LUT).
  - Limited/full range YUV444P16 -> BT.2020 NCL / BT.709 RGB + `rgb48le` fallback.
  - Linear BT.2020 -> BT.709 3x3 matrix.
  - Luminance-preserving extended Reinhard tonemap (`reference_white = 203 nits`, `MaxCLL` clamped `[203, 10000]` else `1000 nits`).
  - Luma-preserving gamut compression.
  - sRGB OETF + exact 8x8 Bayer ordered dithering -> BGRA8.
- 4K HDR downscale cap (`Width > 1920 -> 1920 x even_h`), Dolby Vision Profile 7/8 base-layer tonemap vs Profile 5 IPT-ICtCp warning.
- Dummy video (`?dummy:...` solid/checkerboard), YUV4MPEG2 (`.y4m` 4:2:0 indexed seek), LRU VideoProviderCache, AsyncVideoProvider (version-stamped queue + lazy subtitle loading + alpha extraction), embedded MKV track selection (`ScopedPreferredTrack`).
- Pure-Rust ASS subtitle rasterizer + tight pixel bounding box (`GetRenderedBounds`) + optional `libass` backend trait.

## 7 Visual Typesetting Tools
1. `Cross` (Crosshair + coordinate readout + double-click position shift)
2. `Drag` (`\pos`, `\move` start/end, `\org`, `\move <-> \pos` toggle)
3. `RotateZ` (origin + `\frz`, Ctrl 30° snap)
4. `RotateXY` (origin + 3D perspective grid + `\frx`/`\fry`, Shift axis lock, Ctrl 30° snap)
5. `Scale` (`\fscx`/`\fscy`, Shift axis lock, Alt aspect lock, Ctrl 25% snap)
6. `Clip` (4-corner rectangular `\clip`/`\iclip`)
7. `VectorClip` (8 subtools: Drag, Line, Bicubic, Convert, Insert, Remove, Freehand, Freehand Smooth; de Casteljau split, Anti-Grain Bezier smoothing, ASS vector encoding).
