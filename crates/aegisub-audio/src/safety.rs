//! Audio sample safety, peak limiting, playback speed presets, and cubic slider curve.
//!
//! Faithful port of `src/audio_sample_safety.h` and `src/audio_box.cpp` from
//! `samgum/Aegisub` (SGMY Fork v3.5.1).

/// Minimum representable 16-bit signed PCM sample value as `f64`.
pub const INT16_MIN: f64 = -32768.0;

/// Maximum representable 16-bit signed PCM sample value as `f64`.
pub const INT16_MAX: f64 = 32767.0;

/// Soft peak limiter ceiling (`32767.0 * 0.92 = 30145.64`) preventing digital clipping
/// during amplified preview playback.
pub const PREVIEW_CEILING: f64 = INT16_MAX * 0.92;

/// Input headroom applied before time-stretching (`0.98f32`) to avoid internal overshoots.
pub const SOUNDTOUCH_INPUT_HEADROOM: f32 = 0.98;

/// Maximum allowed preview volume multiplier (`8.0x`, matching cubic slider at 100%).
pub const MAX_PREVIEW_VOLUME: f64 = 8.0;

/// Minimum allowed playback speed multiplier (`0.25x`).
pub const MIN_PLAYBACK_SPEED: f64 = 0.25;

/// Maximum allowed playback speed multiplier (`4.0x`).
pub const MAX_PLAYBACK_SPEED: f64 = 4.0;

/// Supported playback speed presets in percent (`25%` to `400%`).
pub const PLAYBACK_SPEED_PRESETS: [u32; 11] = [25, 50, 75, 100, 125, 150, 175, 200, 250, 300, 400];

/// Return the preset index for `speed_percent`, falling back to index `3` (`100%`).
#[inline]
pub fn playback_speed_selection(speed_percent: u32) -> usize {
    PLAYBACK_SPEED_PRESETS
        .iter()
        .position(|&p| p == speed_percent)
        .unwrap_or(3)
}

/// Clamp playback speed into `[0.25, 4.0]`, replacing non-finite values with `1.0`.
#[inline]
pub fn clamp_playback_speed(speed: f64) -> f64 {
    if !speed.is_finite() {
        1.0
    } else {
        speed.clamp(MIN_PLAYBACK_SPEED, MAX_PLAYBACK_SPEED)
    }
}

/// Cubic volume / vertical zoom slider mapping: `(clamp(pos, 1, 100) / 50.0)^3`.
///
/// - `pos = 50` => `1.0`
/// - `pos = 100` => `8.0` (`MAX_PREVIEW_VOLUME`)
/// - `pos = 1` => `0.000008`
#[inline]
pub fn slider_to_volume_or_zoom(pos: i32) -> f64 {
    let clamped = pos.clamp(1, 100) as f64;
    (clamped / 50.0).powi(3)
}

/// Sanitize volume multiplier: non-finite values default to `1.0`, otherwise clamped to `[0.0, 8.0]`.
#[inline]
pub fn clean_volume(volume: f64) -> f64 {
    if !volume.is_finite() {
        1.0
    } else {
        volume.clamp(0.0, MAX_PREVIEW_VOLUME)
    }
}

/// Round and clamp a floating-point sample to signed 16-bit PCM (`[-32768, 32767]`).
#[inline]
pub fn to_int16(sample: f64) -> i16 {
    sample.clamp(INT16_MIN, INT16_MAX).round() as i16
}

/// Apply volume gain with block-level peak limiting at [`PREVIEW_CEILING`] in-place on `i16` samples.
pub fn apply_gain_limiter(samples: &mut [i16], volume: f64) {
    if samples.is_empty() {
        return;
    }

    let mut gain = clean_volume(volume);
    let mut peak = 0.0_f64;
    for &s in samples.iter() {
        peak = peak.max((s as f64 * gain).abs());
    }

    if peak > PREVIEW_CEILING {
        gain *= PREVIEW_CEILING / peak;
    }

    for s in samples.iter_mut() {
        *s = to_int16(*s as f64 * gain);
    }
}

/// Convert normalized `f32` samples (`[-1.0, 1.0]`) to `i16` with volume gain and block-level
/// peak limiting at [`PREVIEW_CEILING`].
pub fn convert_float_to_int16_limited(dst: &mut [i16], src: &[f32], volume: f64) {
    let count = dst.len().min(src.len());
    if count == 0 {
        return;
    }

    let mut gain = clean_volume(volume) * INT16_MAX;
    let mut peak = 0.0_f64;
    for &s in &src[..count] {
        peak = peak.max((s as f64 * gain).abs());
    }

    if peak > PREVIEW_CEILING {
        gain *= PREVIEW_CEILING / peak;
    }

    for i in 0..count {
        dst[i] = to_int16(src[i] as f64 * gain);
    }
}
