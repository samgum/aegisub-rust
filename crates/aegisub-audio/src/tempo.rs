//! Pitch-preserving WSOLA (Waveform Similarity Overlap-Add) time-scale modifier
//! and real-time audio processor with lock-free atomic volume handoff.
//!
//! Pure-Rust equivalent of `src/audio_player_soundtouch.cpp` supporting `0.25x..4.0x`.

use std::collections::VecDeque;
use std::f32::consts::PI;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::provider::{get_audio_i16, AudioProvider};
use crate::safety::{
    apply_gain_limiter, clamp_playback_speed, convert_float_to_int16_limited,
    SOUNDTOUCH_INPUT_HEADROOM,
};

/// Pure-Rust WSOLA (Waveform Similarity Overlap-Add) pitch-preserving time-scale engine.
pub struct WsolaStretcher {
    sample_rate: usize,
    channels: usize,
    tempo: f64,
    seq_len: usize,
    overlap_len: usize,
    seek_len: usize,
    out_hop: usize,
    fade_in: Vec<f32>,
    fade_out: Vec<f32>,
    input_buf: Vec<f32>,
    input_head: usize, // in frames
    output_buf: VecDeque<f32>,
    prev_tail: Vec<f32>,
    has_prev: bool,
    skip_fract: f64,
}

impl WsolaStretcher {
    /// Create a new WSOLA stretcher for the given sample rate and channel count.
    pub fn new(sample_rate: usize, channels: usize) -> Self {
        let sr = sample_rate.max(8000);
        let ch = channels.max(1);
        let seq_len = (sr * 40 / 1000).clamp(256, 4096);
        let overlap_len = (sr * 12 / 1000).clamp(64, seq_len / 2);
        let seek_len = (sr * 15 / 1000).clamp(64, 2048);
        let out_hop = seq_len - overlap_len;

        let mut fade_in = Vec::with_capacity(overlap_len);
        let mut fade_out = Vec::with_capacity(overlap_len);
        for i in 0..overlap_len {
            let w = 0.5 * (1.0 - (PI * (i as f32 + 0.5) / overlap_len as f32).cos());
            fade_in.push(w);
            fade_out.push(1.0 - w);
        }

        Self {
            sample_rate: sr,
            channels: ch,
            tempo: 1.0,
            seq_len,
            overlap_len,
            seek_len,
            out_hop,
            fade_in,
            fade_out,
            input_buf: Vec::with_capacity(sr * ch),
            input_head: 0,
            output_buf: VecDeque::with_capacity(sr * ch),
            prev_tail: vec![0.0; overlap_len * ch],
            has_prev: false,
            skip_fract: 0.0,
        }
    }

    /// Reconfigure sample rate and channels, clearing internal state.
    pub fn configure(&mut self, sample_rate: usize, channels: usize) {
        let tempo = self.tempo;
        *self = Self::new(sample_rate, channels);
        self.tempo = tempo;
    }

    /// Clear all queued input/output buffers and reset overlap state.
    pub fn clear(&mut self) {
        self.input_buf.clear();
        self.input_head = 0;
        self.output_buf.clear();
        self.prev_tail.fill(0.0);
        self.has_prev = false;
        self.skip_fract = 0.0;
    }

    /// Set playback tempo multiplier (clamped to `[0.25, 4.0]`).
    pub fn set_tempo(&mut self, tempo: f64) {
        self.tempo = clamp_playback_speed(tempo);
    }

    /// Return current tempo multiplier.
    pub fn tempo(&self) -> f64 {
        self.tempo
    }

    /// Return configured sample rate.
    pub fn sample_rate(&self) -> usize {
        self.sample_rate
    }

    /// Return configured channel count.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Number of queued input frames currently available for processing.
    #[inline]
    fn input_frames(&self) -> usize {
        let total = self.input_buf.len() / self.channels;
        total.saturating_sub(self.input_head)
    }

    /// Number of output frames ready to be read via [`Self::receive_samples`].
    #[inline]
    pub fn available_output_frames(&self) -> usize {
        self.output_buf.len() / self.channels
    }

    /// Feed interleaved `f32` samples (`frames * channels` elements) into the stretcher.
    pub fn put_samples(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        self.input_buf.extend_from_slice(samples);
        self.process();
        self.compact_input();
    }

    /// Flush remaining buffered input frames at end-of-stream.
    pub fn flush(&mut self) {
        let remaining_in = self.input_frames();
        if remaining_in > 0 {
            let expected_extra_out = ((remaining_in as f64) / self.tempo).ceil() as usize;
            let pad_frames = self.seek_len + self.seq_len + self.out_hop;
            let before_out = self.available_output_frames();
            self.input_buf
                .resize(self.input_buf.len() + pad_frames * self.channels, 0.0);
            self.process();
            // If input was shorter than one window and never produced output, emit tail directly.
            let produced = self.available_output_frames().saturating_sub(before_out);
            if produced < expected_extra_out && !self.has_prev {
                let to_emit = remaining_in.min(expected_extra_out);
                let start = self.input_head * self.channels;
                let end = (start + to_emit * self.channels).min(self.input_buf.len());
                self.output_buf.extend(&self.input_buf[start..end]);
            }
        }
        self.input_buf.clear();
        self.input_head = 0;
        self.has_prev = false;
        self.skip_fract = 0.0;
    }

    /// Pop up to `max_frames` interleaved `f32` frames into `dst`.
    /// Returns the number of frames actually written.
    pub fn receive_samples(&mut self, dst: &mut [f32], max_frames: usize) -> usize {
        let ch = self.channels;
        let max_by_buf = dst.len() / ch;
        let to_read = max_frames
            .min(max_by_buf)
            .min(self.available_output_frames());
        let sample_count = to_read * ch;
        for out in dst.iter_mut().take(sample_count) {
            *out = self.output_buf.pop_front().unwrap_or(0.0);
        }
        to_read
    }

    fn compact_input(&mut self) {
        if self.input_head >= 4096 {
            let drop_samples = self.input_head * self.channels;
            if drop_samples >= self.input_buf.len() {
                self.input_buf.clear();
            } else {
                self.input_buf.drain(..drop_samples);
            }
            self.input_head = 0;
        }
    }

    fn find_best_lag(&self) -> usize {
        let ch = self.channels;
        let head = self.input_head;
        let ovl = self.overlap_len;
        let max_lag = self.seek_len;

        // Precompute template energy once
        let mut energy_prev = 0.0_f64;
        for &v in &self.prev_tail {
            energy_prev += (v as f64) * (v as f64);
        }
        if energy_prev < 1e-12 {
            return 0;
        }

        let eval_lag = |lag: usize| -> f64 {
            let base = (head + lag) * ch;
            let len = ovl * ch;
            let cand = &self.input_buf[base..base + len];
            let mut dot = 0.0_f64;
            let mut energy_cand = 0.0_f64;
            // Stride by 2 samples on large overlaps for fast real-time execution
            let step = if len >= 512 { 2 } else { 1 };
            let mut idx = 0;
            while idx < len {
                let a = self.prev_tail[idx] as f64;
                let b = cand[idx] as f64;
                dot += a * b;
                energy_cand += b * b;
                idx += step;
            }
            let denom = (energy_prev * energy_cand).sqrt();
            if denom < 1e-12 {
                0.0
            } else {
                dot / denom
            }
        };

        let coarse_step = if max_lag > 128 { 2 } else { 1 };
        let mut best_lag = 0usize;
        let mut best_score = f64::NEG_INFINITY;

        let mut lag = 0usize;
        while lag <= max_lag {
            let score = eval_lag(lag);
            if score > best_score {
                best_score = score;
                best_lag = lag;
            }
            lag += coarse_step;
        }

        if coarse_step > 1 {
            let lo = best_lag.saturating_sub(coarse_step);
            let hi = (best_lag + coarse_step).min(max_lag);
            for fine_lag in lo..=hi {
                let score = eval_lag(fine_lag);
                if score > best_score {
                    best_score = score;
                    best_lag = fine_lag;
                }
            }
        }

        best_lag
    }

    fn process(&mut self) {
        let ch = self.channels;
        let out_hop = self.out_hop;
        let ovl = self.overlap_len;
        let seq_len = self.seq_len;

        loop {
            let in_hop_f = (out_hop as f64) * self.tempo;
            let advance = (self.skip_fract + in_hop_f).floor() as usize;
            let needed = if !self.has_prev {
                seq_len.max(advance)
            } else {
                (self.seek_len + seq_len).max(advance)
            };

            if self.input_frames() < needed {
                break;
            }

            if !self.has_prev {
                let base = self.input_head * ch;
                let emit_end = base + out_hop * ch;
                self.output_buf.extend(&self.input_buf[base..emit_end]);

                let tail_start = emit_end;
                let tail_end = base + seq_len * ch;
                self.prev_tail.copy_from_slice(&self.input_buf[tail_start..tail_end]);
                self.has_prev = true;
            } else {
                let best_lag = self.find_best_lag();
                let cand_base = (self.input_head + best_lag) * ch;

                // Crossfade overlap region using constant-sum Hann window
                for k in 0..ovl {
                    let fi = self.fade_in[k];
                    let fo = self.fade_out[k];
                    let p_off = k * ch;
                    let c_off = cand_base + p_off;
                    for c in 0..ch {
                        let mixed = self.prev_tail[p_off + c] * fo + self.input_buf[c_off + c] * fi;
                        self.output_buf.push_back(mixed);
                    }
                }

                // Copy non-overlapped middle body
                if out_hop > ovl {
                    let mid_start = cand_base + ovl * ch;
                    let mid_end = cand_base + out_hop * ch;
                    self.output_buf.extend(&self.input_buf[mid_start..mid_end]);
                }

                // Store next overlap tail
                let tail_start = cand_base + out_hop * ch;
                let tail_end = cand_base + seq_len * ch;
                self.prev_tail.copy_from_slice(&self.input_buf[tail_start..tail_end]);
            }

            self.skip_fract = (self.skip_fract + in_hop_f) - (advance as f64);
            self.input_head += advance;
        }
    }
}

/// Real-time playback audio processor combining bypass at `1.0x`, WSOLA pitch-preserving
/// time-stretching across `0.25x..4.0x`, soft peak limiting, and wait-free atomic volume handoff.
///
/// Faithful port of `SoundTouchAudioProcessor`.
pub struct TempoProcessor {
    provider: Arc<dyn AudioProvider>,
    stretcher: WsolaStretcher,
    source_buffer: Vec<i16>,
    process_buffer: Vec<f32>,
    output_buffer: Vec<f32>,
    input_frame: i64,
    output_frame: f64,
    end_frame: i64,
    playback_speed: f64,
    volume_bits: Arc<AtomicU64>,
    input_finished: bool,
    flushed: bool,
    output_finished: bool,
}

impl TempoProcessor {
    /// Construct a new `TempoProcessor` reading from `provider`.
    pub fn new(provider: Arc<dyn AudioProvider>) -> Self {
        let sr = provider.sample_rate().max(8000) as usize;
        let ch = provider.channels().max(1) as usize;

        Self {
            provider,
            stretcher: WsolaStretcher::new(sr, ch),
            source_buffer: vec![0i16; 4096 * ch],
            process_buffer: vec![0.0f32; 4096 * ch],
            output_buffer: vec![0.0f32; 8192 * ch],
            input_frame: 0,
            output_frame: 0.0,
            end_frame: 0,
            playback_speed: 1.0,
            volume_bits: Arc::new(AtomicU64::new(1.0_f64.to_bits())),
            input_finished: true,
            flushed: true,
            output_finished: true,
        }
    }

    #[inline]
    fn channels(&self) -> usize {
        self.provider.channels().max(1) as usize
    }

    /// Lock-free atomic volume handle so UI threads can update volume without locking the processor.
    pub fn volume_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.volume_bits)
    }

    /// Update playback volume atomically (wait-free).
    #[inline]
    pub fn set_volume(&self, volume: f64) {
        self.volume_bits
            .store(volume.to_bits(), Ordering::Release);
    }

    #[inline]
    fn current_volume(&self) -> f64 {
        f64::from_bits(self.volume_bits.load(Ordering::Acquire))
    }

    /// Reset playback cursor, end boundary, speed (`[0.25, 4.0]`), and volume.
    pub fn reset(&mut self, start: i64, end: i64, speed: f64, volume: f64) {
        self.input_frame = start;
        self.output_frame = start as f64;
        self.end_frame = end;
        self.playback_speed = clamp_playback_speed(speed);
        self.set_volume(volume);

        self.input_finished = self.input_frame >= self.end_frame;
        self.flushed = self.input_finished;
        self.output_finished = self.input_finished;

        let sr = self.provider.sample_rate().max(8000) as usize;
        let ch = self.channels();
        if self.stretcher.sample_rate() != sr || self.stretcher.channels() != ch {
            self.stretcher.configure(sr, ch);
        } else {
            self.stretcher.clear();
        }
        self.stretcher.set_tempo(self.playback_speed);
    }

    /// Dynamically extend or shorten the playback end boundary.
    pub fn set_end_frame(&mut self, end: i64) {
        if end == self.end_frame {
            return;
        }
        self.end_frame = end;
        if self.output_frame >= self.end_frame as f64 {
            self.output_frame = self.end_frame as f64;
            self.input_finished = self.input_frame >= self.end_frame;
            self.output_finished = true;
            return;
        }
        self.output_finished = false;
        if self.input_frame < self.end_frame {
            self.input_finished = false;
            self.flushed = false;
        } else {
            self.input_finished = true;
        }
    }

    /// Update playback speed multiplier (clamped to `[0.25, 4.0]`).
    pub fn set_playback_speed(&mut self, speed: f64) {
        self.playback_speed = clamp_playback_speed(speed);
        self.stretcher.set_tempo(self.playback_speed);
    }

    /// Current playback speed multiplier.
    pub fn playback_speed(&self) -> f64 {
        self.playback_speed
    }

    /// Current source input frame cursor.
    pub fn input_frame(&self) -> i64 {
        self.input_frame
    }

    /// Current output playback frame position, clamped to `end_frame`.
    pub fn output_frame(&self) -> i64 {
        self.end_frame.min(self.output_frame.round() as i64)
    }

    /// End frame boundary.
    pub fn end_frame(&self) -> i64 {
        self.end_frame
    }

    /// Whether playback has reached the end boundary and drained all output.
    pub fn is_finished(&self) -> bool {
        self.output_finished
    }

    fn feed_more(&mut self) {
        if self.input_frame >= self.end_frame {
            self.input_finished = true;
            return;
        }

        let ch = self.channels();
        let frames = 4096_i64.min(self.end_frame - self.input_frame) as usize;
        let sample_count = frames * ch;

        if self.source_buffer.len() < sample_count {
            self.source_buffer.resize(sample_count, 0);
        }
        if self.process_buffer.len() < sample_count {
            self.process_buffer.resize(sample_count, 0.0);
        }

        get_audio_i16(
            self.provider.as_ref(),
            &mut self.source_buffer[..sample_count],
            self.input_frame,
            frames as i64,
        );
        self.input_frame += frames as i64;

        let scale = SOUNDTOUCH_INPUT_HEADROOM / 32768.0_f32;
        for i in 0..sample_count {
            self.process_buffer[i] = (self.source_buffer[i] as f32) * scale;
        }

        self.stretcher
            .put_samples(&self.process_buffer[..sample_count]);
    }

    /// Fill `dst` with up to `frames_requested` interleaved 16-bit PCM frames.
    /// Zero-fills any remaining frames if the playback range finishes early.
    /// Returns the number of audio frames actually produced before silence padding.
    pub fn fill(&mut self, dst: &mut [i16], frames_requested: usize) -> usize {
        let ch = self.channels();
        let frames_requested = frames_requested.min(dst.len() / ch);
        if frames_requested == 0 {
            return 0;
        }

        let volume = self.current_volume();

        // Bypass time-stretching when speed is within 0.1% of 1.0x
        if (self.playback_speed - 1.0).abs() < 0.001 {
            let available = (frames_requested as i64)
                .min(self.end_frame - self.input_frame)
                .max(0) as usize;
            if available > 0 {
                let sample_count = available * ch;
                get_audio_i16(
                    self.provider.as_ref(),
                    &mut dst[..sample_count],
                    self.input_frame,
                    available as i64,
                );
                apply_gain_limiter(&mut dst[..sample_count], volume);
            }
            if available < frames_requested {
                dst[available * ch..frames_requested * ch].fill(0);
            }

            self.input_frame += available as i64;
            self.output_frame += available as f64;
            self.input_finished = self.input_frame >= self.end_frame;
            self.output_finished = self.input_finished;
            return available;
        }

        let mut filled = 0usize;
        if self.output_buffer.len() < frames_requested * ch {
            self.output_buffer.resize(frames_requested * ch, 0.0);
        }

        while filled < frames_requested && !self.output_finished {
            let remaining_source = (self.end_frame as f64 - self.output_frame).max(0.0);
            if remaining_source == 0.0 {
                self.output_finished = true;
                break;
            }
            let remaining_output = (remaining_source / self.playback_speed).ceil() as usize;
            let requested = (frames_requested - filled).min(remaining_output.max(1));

            let got = self
                .stretcher
                .receive_samples(&mut self.output_buffer[..requested * ch], requested);
            if got > 0 {
                let sample_count = got * ch;
                convert_float_to_int16_limited(
                    &mut dst[filled * ch..filled * ch + sample_count],
                    &self.output_buffer[..sample_count],
                    volume,
                );
                filled += got;
                self.output_frame =
                    (self.output_frame + (got as f64) * self.playback_speed).min(self.end_frame as f64);
                if self.output_frame >= self.end_frame as f64 {
                    self.output_finished = true;
                }
                continue;
            }

            if !self.input_finished {
                self.feed_more();
                continue;
            }

            if !self.flushed {
                self.stretcher.flush();
                self.flushed = true;
                continue;
            }

            self.output_finished = true;
            self.output_frame = self.end_frame as f64;
        }

        if filled < frames_requested {
            dst[filled * ch..frames_requested * ch].fill(0);
        }

        filled
    }
}
