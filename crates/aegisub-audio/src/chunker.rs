//! Silence-aware audio chunker and 16 kHz mono WAV extractor (for ASR / AI transcription).
//!
//! Exact port of `src/audio_chunker.h` and `src/audio_chunker.cpp`.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::provider::AudioProvider;

/// Target sample rate for extracted ASR WAV buffers (16 kHz mono 16-bit PCM).
pub const TARGET_SAMPLE_RATE: i32 = 16_000;

/// Planned audio chunk boundary in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioChunk {
    pub index: usize,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// Alias matching upstream `agi::audio_chunk::ChunkPlan`.
pub type ChunkPlan = AudioChunk;

/// Build a valid 44-byte header RIFF/WAVE 16-bit mono PCM buffer from `pcm` samples.
pub fn build_wav_from_mono_pcm(pcm: &[i16], sample_rate: i32) -> Vec<u8> {
    let sr = sample_rate.max(1) as u32;
    let data_bytes = (pcm.len() * std::mem::size_of::<i16>()) as u32;
    let riff_size = 36u32.wrapping_add(data_bytes);
    let byte_rate = sr.wrapping_mul(2);

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // AudioFormat = PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // NumChannels = 1 (mono)
    out.extend_from_slice(&sr.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // BlockAlign
    out.extend_from_slice(&16u16.to_le_bytes()); // BitsPerSample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for &sample in pcm {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// Decode a block of interleaved samples from any [`AudioProvider`] format into normalized mono `f32` `[-1.0, 1.0]`.
fn decode_block_to_mono_float(
    provider: &dyn AudioProvider,
    start_sample: i64,
    count: i64,
    raw_buf: &mut Vec<u8>,
    mono_out: &mut Vec<f32>,
) {
    let n = count.max(0) as usize;
    mono_out.clear();
    mono_out.resize(n, 0.0);
    if n == 0 {
        return;
    }

    let ch = provider.channels().max(1) as usize;
    let bps = provider.bytes_per_sample().max(1) as usize;
    let is_float = provider.float_samples();

    let bytes_needed = n * ch * bps;
    if raw_buf.len() < bytes_needed {
        raw_buf.resize(bytes_needed, 0);
    }

    provider.get_audio(&mut raw_buf[..bytes_needed], start_sample, count);
    let inv_ch = 1.0_f32 / (ch as f32);

    if is_float && bps == 4 {
        for i in 0..n {
            let mut sum = 0.0_f32;
            for c in 0..ch {
                let off = (i * ch + c) * 4;
                sum += f32::from_ne_bytes([
                    raw_buf[off],
                    raw_buf[off + 1],
                    raw_buf[off + 2],
                    raw_buf[off + 3],
                ]);
            }
            mono_out[i] = (sum * inv_ch).clamp(-1.0, 1.0);
        }
    } else if is_float && bps == 8 {
        let inv_ch_d = 1.0_f64 / (ch as f64);
        for i in 0..n {
            let mut sum = 0.0_f64;
            for c in 0..ch {
                let off = (i * ch + c) * 8;
                sum += f64::from_ne_bytes([
                    raw_buf[off],
                    raw_buf[off + 1],
                    raw_buf[off + 2],
                    raw_buf[off + 3],
                    raw_buf[off + 4],
                    raw_buf[off + 5],
                    raw_buf[off + 6],
                    raw_buf[off + 7],
                ]);
            }
            mono_out[i] = (sum * inv_ch_d).clamp(-1.0, 1.0) as f32;
        }
    } else if !is_float && bps == 2 {
        const SCALE: f32 = 1.0_f32 / 32768.0_f32;
        for i in 0..n {
            let mut sum = 0.0_f32;
            for c in 0..ch {
                let off = (i * ch + c) * 2;
                let s = i16::from_ne_bytes([raw_buf[off], raw_buf[off + 1]]);
                sum += (s as f32) * SCALE;
            }
            mono_out[i] = (sum * inv_ch).clamp(-1.0, 1.0);
        }
    } else if !is_float && bps == 4 {
        const SCALE: f64 = 1.0_f64 / 2_147_483_648.0_f64;
        let inv_ch_d = 1.0_f64 / (ch as f64);
        for i in 0..n {
            let mut sum = 0.0_f64;
            for c in 0..ch {
                let off = (i * ch + c) * 4;
                let s = i32::from_ne_bytes([
                    raw_buf[off],
                    raw_buf[off + 1],
                    raw_buf[off + 2],
                    raw_buf[off + 3],
                ]);
                sum += (s as f64) * SCALE;
            }
            mono_out[i] = (sum * inv_ch_d).clamp(-1.0, 1.0) as f32;
        }
    } else if !is_float && bps == 1 {
        for i in 0..n {
            let mut sum = 0.0_f32;
            for c in 0..ch {
                sum += (raw_buf[i * ch + c] as f32 - 128.0_f32) / 128.0_f32;
            }
            mono_out[i] = (sum * inv_ch).clamp(-1.0, 1.0);
        }
    } else if !is_float && bps == 3 {
        const SCALE: f64 = 1.0_f64 / 8_388_608.0_f64;
        let inv_ch_d = 1.0_f64 / (ch as f64);
        for i in 0..n {
            let mut sum = 0.0_f64;
            for c in 0..ch {
                let off = (i * ch + c) * 3;
                let mut v = (raw_buf[off] as i32)
                    | ((raw_buf[off + 1] as i32) << 8)
                    | ((raw_buf[off + 2] as i32) << 16);
                if (v & 0x80_0000) != 0 {
                    v |= !0xFF_FFFF;
                }
                sum += (v as f64) * SCALE;
            }
            mono_out[i] = (sum * inv_ch_d).clamp(-1.0, 1.0) as f32;
        }
    }
}

fn find_quietest_split_ms(
    provider: &dyn AudioProvider,
    target_ms: i64,
    min_ms: i64,
    max_ms: i64,
    cancel_flag: Option<&AtomicBool>,
) -> i64 {
    let sr = provider.sample_rate() as i64;
    if sr <= 0 || max_ms <= min_ms {
        return target_ms;
    }

    let win_ms: i64 = 50;
    let win_samples = ((sr * win_ms) / 1000).max(1);
    let total_samples = provider.num_sample_frames();

    let mut raw_buf = Vec::new();
    let mut mono_buf = Vec::new();

    let mut best_score = 1e30_f64;
    let mut best_ms = target_ms;
    let span = ((max_ms - min_ms) as f64).max(1.0);

    let mut ms = min_ms;
    while ms <= max_ms {
        if let Some(flag) = cancel_flag {
            if flag.load(Ordering::Relaxed) {
                break;
            }
        }
        let s = (ms * sr) / 1000;
        if s >= 0 && s < total_samples {
            let cnt = win_samples.min(total_samples - s);
            if cnt > 0 {
                decode_block_to_mono_float(provider, s, cnt, &mut raw_buf, &mut mono_buf);
                let mut energy = 0.0_f64;
                for &v in &mono_buf {
                    energy += (v as f64) * (v as f64);
                }
                let rms = (energy / (cnt as f64)).sqrt();
                let dist_ratio = ((ms - target_ms).abs() as f64) / span;
                let score = rms + dist_ratio * 0.002;
                if score < best_score {
                    best_score = score;
                    best_ms = ms + win_ms / 2;
                }
            }
        }
        ms += win_ms;
    }

    best_ms.clamp(min_ms, max_ms)
}

/// Plan silence-aware chunks across `[range_start_ms, range_end_ms]`.
///
/// - `chunk_seconds` is clamped to `[30, 900]` (default 300s).
/// - `search_window_seconds` is clamped to `[0, 60]` (default 20s).
/// - Searches 50 ms mono RMS windows minimizing `rms + 0.002 * |ms - target| / span`.
pub fn plan_silence_aware_chunks(
    provider: &dyn AudioProvider,
    range_start_ms: i64,
    range_end_ms: i64,
    chunk_seconds: i32,
    search_window_seconds: i32,
    cancel_flag: Option<&AtomicBool>,
) -> Vec<AudioChunk> {
    let mut plans = Vec::new();
    let sr = provider.sample_rate() as i64;
    let total_ms = if sr > 0 {
        (provider.num_sample_frames() * 1000) / sr
    } else {
        0
    };
    if total_ms <= 0 {
        return plans;
    }

    let start_ms = range_start_ms.clamp(0, total_ms);
    let end_ms = if range_end_ms <= 0 || range_end_ms > total_ms {
        total_ms
    } else {
        range_end_ms
    };
    if end_ms <= start_ms {
        return plans;
    }

    let chunk_ms = (chunk_seconds.clamp(30, 900) as i64) * 1000;
    let window_ms = (search_window_seconds.clamp(0, 60) as i64) * 1000;
    let min_tail_ms = 20_000_i64.min(chunk_ms / 4);

    let mut cursor = start_ms;
    let mut index = 0usize;

    while cursor < end_ms {
        if let Some(flag) = cancel_flag {
            if flag.load(Ordering::Relaxed) {
                break;
            }
        }

        let remaining = end_ms - cursor;
        if remaining <= chunk_ms + min_tail_ms {
            plans.push(AudioChunk {
                index,
                start_ms: cursor,
                end_ms,
            });
            break;
        }

        let target = cursor + chunk_ms;
        let search_min = (cursor + 15_000).max(target - window_ms);
        let search_max = (end_ms - 15_000).min(target + window_ms);
        let mut cut = target;
        if window_ms > 0 && search_max > search_min {
            cut = find_quietest_split_ms(provider, target, search_min, search_max, cancel_flag);
        }

        if cut <= cursor {
            cut = end_ms.min(cursor + chunk_ms);
        }

        plans.push(AudioChunk {
            index,
            start_ms: cursor,
            end_ms: cut,
        });
        index += 1;
        cursor = cut;
    }

    plans
}

/// Stream-read `[start_ms, end_ms]` from `provider` in 65536-sample blocks, downmix to mono,
/// linearly resample to 16 kHz 16-bit signed PCM, and return a complete 44-byte RIFF/WAVE buffer.
pub fn extract_mono_16k_wav(
    provider: &dyn AudioProvider,
    start_ms: i64,
    end_ms: i64,
    cancel_flag: Option<&AtomicBool>,
) -> Vec<u8> {
    let sr = provider.sample_rate() as i64;
    let total_samples = provider.num_sample_frames();
    if sr <= 0 || total_samples <= 0 || end_ms <= start_ms {
        return Vec::new();
    }

    let start_sample = ((start_ms * sr) / 1000).clamp(0, total_samples);
    let end_sample = ((end_ms * sr) / 1000).clamp(start_sample, total_samples);
    let src_count = end_sample - start_sample;
    if src_count <= 0 {
        return Vec::new();
    }

    let dst_count = ((src_count * (TARGET_SAMPLE_RATE as i64) + sr / 2) / sr).max(1);
    let mut out_pcm: Vec<i16> = Vec::with_capacity(dst_count as usize);

    const BLOCK_SAMPLES: i64 = 65536;
    let mut raw_buf = Vec::new();
    let mut mono_buf = Vec::new();

    let ratio = (sr as f64) / (TARGET_SAMPLE_RATE as f64);
    let mut dst_idx: i64 = 0;

    let mut block_offset: i64 = 0;
    while block_offset < src_count {
        if let Some(flag) = cancel_flag {
            if flag.load(Ordering::Relaxed) {
                return Vec::new();
            }
        }

        let avail = (BLOCK_SAMPLES + 1).min(src_count - block_offset);
        decode_block_to_mono_float(
            provider,
            start_sample + block_offset,
            avail,
            &mut raw_buf,
            &mut mono_buf,
        );

        let block_limit = (block_offset + BLOCK_SAMPLES).min(src_count);
        while dst_idx < dst_count {
            let src_pos = (dst_idx as f64) * ratio;
            if src_pos >= (block_limit as f64) && block_limit < src_count {
                break;
            }

            let rel = (src_pos - (block_offset as f64)).max(0.0);
            let i0 = (rel as i64).min(avail - 1) as usize;
            let i1 = (i0 + 1).min((avail - 1) as usize);
            let frac = (rel - (i0 as f64)) as f32;
            let sample = mono_buf[i0] * (1.0 - frac) + mono_buf[i1] * frac;

            let scaled = (sample.clamp(-1.0, 1.0) * 32767.0_f32).round() as i32;
            out_pcm.push(scaled.clamp(-32768, 32767) as i16);
            dst_idx += 1;
        }

        block_offset += BLOCK_SAMPLES;
    }

    build_wav_from_mono_pcm(&out_pcm, TARGET_SAMPLE_RATE)
}
