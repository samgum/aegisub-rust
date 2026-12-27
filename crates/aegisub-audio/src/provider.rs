//! Audio providers: trait, safe accessors, WAV/Wave64 PCM, Symphonia universal decoder,
//! dummy generator, format/bitdepth/samplerate converters, mono downmixer, and RAM/HD/Lock caches.
//!
//! Faithful port of `libaegisub/audio/provider*.cpp` plus pure-Rust Symphonia decoding.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::error::{AudioError, Result};

/// Default RAM cache block size: 4 MiB (`1 << 22`), matching upstream `CacheBlockSize`.
pub const RAM_CACHE_BLOCK_SIZE: usize = 1 << 22;

/// Core audio provider interface (pure-Rust equivalent of `agi::AudioProvider`).
///
/// Sample buffers passed to [`AudioProvider::fill_buffer`] and [`AudioProvider::get_audio`]
/// hold interleaved native-endian samples (`channels() * bytes_per_sample()` bytes per frame).
pub trait AudioProvider: Send + Sync {
    /// Number of interleaved channels.
    fn channels(&self) -> i32;

    /// Total number of sample frames in the audio stream.
    fn num_sample_frames(&self) -> i64;

    /// Number of sample frames currently decoded/available (for streaming/cached providers).
    fn decoded_sample_frames(&self) -> i64 {
        self.num_sample_frames()
    }

    /// Sample rate in Hz.
    fn sample_rate(&self) -> i32;

    /// Bytes per individual sample (e.g. `2` for 16-bit PCM, `4` for f32 or 32-bit int).
    fn bytes_per_sample(&self) -> i32;

    /// Whether samples are IEEE 754 floating-point (`f32` / `f64`).
    fn float_samples(&self) -> bool;

    /// Whether downstream consumers should wrap this provider in a RAM/HD cache.
    fn needs_cache(&self) -> bool {
        false
    }

    /// Fill `buf` with `count` sample frames starting at `start`.
    ///
    /// Callers via [`AudioProvider::get_audio`] guarantee `start >= 0`, `count > 0`, and
    /// `start + count <= self.num_sample_frames()`.
    fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64);

    /// Fill `count` sample frames in `buf` with silence (`128` for 8-bit unsigned PCM, `0` otherwise).
    fn zero_fill(&self, buf: &mut [u8], count: i64) {
        if count <= 0 {
            return;
        }
        let frame_bytes =
            (self.channels().max(0) as usize).saturating_mul(self.bytes_per_sample().max(0) as usize);
        let byte_len = (count as usize).saturating_mul(frame_bytes).min(buf.len());
        let fill_byte = if self.bytes_per_sample() == 1 {
            128u8
        } else {
            0u8
        };
        buf[..byte_len].fill(fill_byte);
    }

    /// Safely read `count` sample frames starting at `start`, zero-filling any portion
    /// before frame `0` or past [`Self::num_sample_frames`].
    fn get_audio(&self, buf: &mut [u8], mut start: i64, mut count: i64) {
        if count <= 0 {
            return;
        }
        let frame_bytes =
            (self.channels().max(0) as usize).saturating_mul(self.bytes_per_sample().max(0) as usize);
        if frame_bytes == 0 {
            return;
        }

        let mut slice = buf;

        if start < 0 {
            let zero_count = (-start).min(count);
            self.zero_fill(slice, zero_count);
            let skip_bytes = (zero_count as usize).saturating_mul(frame_bytes);
            if skip_bytes >= slice.len() {
                return;
            }
            slice = &mut slice[skip_bytes..];
            count += start;
            start = 0;
            if count <= 0 {
                return;
            }
        }

        let total = self.num_sample_frames();
        if start + count > total {
            let zero_count = count.min(start + count - total);
            count -= zero_count;
            let offset_bytes = (count.max(0) as usize).saturating_mul(frame_bytes);
            if offset_bytes < slice.len() {
                self.zero_fill(&mut slice[offset_bytes..], zero_count);
            }
        }

        if count <= 0 {
            return;
        }

        let needed = (count as usize).saturating_mul(frame_bytes);
        let end = needed.min(slice.len());
        self.fill_buffer(&mut slice[..end], start, count);
    }
}

/// Free-function wrapper for [`AudioProvider::get_audio`].
#[inline]
pub fn get_audio(provider: &dyn AudioProvider, buf: &mut [u8], start: i64, count: i64) {
    provider.get_audio(buf, start, count);
}

/// Read `count` frames of native-endian 16-bit signed PCM into `buf`.
pub fn get_audio_i16(provider: &dyn AudioProvider, buf: &mut [i16], start: i64, count: i64) {
    if count <= 0 {
        return;
    }
    let ch = provider.channels().max(0) as usize;
    let total_samples = (count as usize).saturating_mul(ch).min(buf.len());
    if total_samples == 0 {
        return;
    }
    let mut raw = vec![0u8; total_samples * 2];
    provider.get_audio(&mut raw, start, count);
    for (dst, chunk) in buf[..total_samples]
        .iter_mut()
        .zip(raw.chunks_exact(2))
    {
        *dst = i16::from_ne_bytes([chunk[0], chunk[1]]);
    }
}

/// Read `count` frames of 16-bit signed PCM scaled by `volume`, clamping to `[-32768, 32767]`.
///
/// Exact port of `agi::AudioProvider::GetAudioWithVolume`.
pub fn get_audio_with_volume(
    provider: &dyn AudioProvider,
    buf: &mut [i16],
    start: i64,
    count: i64,
    volume: f64,
) -> Result<()> {
    if provider.bytes_per_sample() != 2 {
        return Err(AudioError::InvalidParameter(
            "get_audio_with_volume called on unconverted audio stream".into(),
        ));
    }
    if count <= 0 {
        return Ok(());
    }
    get_audio_i16(provider, buf, start, count);
    if volume == 1.0 {
        return Ok(());
    }

    let ch = provider.channels().max(0) as usize;
    let total_samples = (count as usize).saturating_mul(ch).min(buf.len());
    for s in &mut buf[..total_samples] {
        let scaled = (*s as f64 * volume + 0.5) as i64;
        *s = scaled.clamp(-0x8000, 0x7FFF) as i16;
    }
    Ok(())
}

/// Save a range `[start_ms, end_ms]` from `provider` as a 44-byte header RIFF/WAVE PCM file.
///
/// Exact port of `agi::SaveAudioClip`.
pub fn save_audio_clip(
    provider: &dyn AudioProvider,
    path: impl AsRef<Path>,
    start_ms: i32,
    end_ms: i32,
) -> Result<()> {
    let max_samples = provider.num_sample_frames();
    let sr = provider.sample_rate() as i64;
    let start_sample = (((start_ms as i64) * sr + 999) / 1000).clamp(0, max_samples);
    let end_sample = (((end_ms as i64) * sr + 999) / 1000).clamp(start_sample, max_samples);

    let sample_bytes = provider.bytes_per_sample().max(1) as usize;
    let channels = provider.channels().max(1) as usize;
    let frame_bytes = sample_bytes * channels;
    let bufsize = ((end_sample - start_sample) as usize) * frame_bytes;

    let file = File::create(path.as_ref())?;
    let mut out = BufWriter::new(file);

    // 44-byte RIFF/WAVE header (little-endian)
    out.write_all(b"RIFF")?;
    out.write_all(&((bufsize as u32).wrapping_add(36)).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?; // fmt chunk size
    out.write_all(&1u16.to_le_bytes())?; // PCM compression
    out.write_all(&(channels as u16).to_le_bytes())?;
    out.write_all(&(provider.sample_rate() as u32).to_le_bytes())?;
    out.write_all(&((provider.sample_rate() as usize * frame_bytes) as u32).to_le_bytes())?;
    out.write_all(&(frame_bytes as u16).to_le_bytes())?;
    out.write_all(&((sample_bytes * 8) as u16).to_le_bytes())?;
    out.write_all(b"data")?;
    out.write_all(&(bufsize as u32).to_le_bytes())?;

    let max_spr = (65536 / frame_bytes).max(1) as i64;
    let mut buf = vec![0u8; (max_spr as usize) * frame_bytes];
    let mut i = start_sample;
    while i < end_sample {
        let spr = max_spr.min(end_sample - i);
        let byte_len = (spr as usize) * frame_bytes;
        provider.get_audio(&mut buf[..byte_len], i, spr);
        #[cfg(target_endian = "big")]
        if sample_bytes > 1 {
            for sample in buf[..byte_len].chunks_exact_mut(sample_bytes) {
                sample.reverse();
            }
        }
        out.write_all(&buf[..byte_len])?;
        i += spr;
    }
    out.flush()?;
    Ok(())
}

// ============================================================================
// DummyAudioProvider
// ============================================================================

/// Duration of dummy audio: 2.5 hours at 44.1 kHz = 396,900,000 frames.
pub const DUMMY_AUDIO_FRAMES: i64 = 5 * 30 * 60 * 44100;

/// Procedural dummy audio provider (`dummy-audio:` silence or `dummy-audio:noise?` deterministic PRNG).
///
/// Exact port of `libaegisub/audio/provider_dummy.cpp`.
#[derive(Debug, Clone)]
pub struct DummyAudioProvider {
    noise: bool,
    channels: i32,
    sample_rate: i32,
    bytes_per_sample: i32,
    num_sample_frames: i64,
}

impl DummyAudioProvider {
    /// Open a dummy audio provider if `uri` begins with `"dummy-audio:"`; returns `None` otherwise.
    pub fn open(uri: &str) -> Option<Self> {
        if !uri.starts_with("dummy-audio:") {
            return None;
        }
        let noise = uri.contains(":noise?");
        let frames = uri.split_once('?').and_then(|(_,params)| params.split('&')
            .find_map(|part| part.strip_prefix("ln=")?.parse::<i64>().ok()))
            .filter(|&frames| frames>0 && frames<=i64::MAX/1000)
            .unwrap_or(DUMMY_AUDIO_FRAMES);
        Some(Self {
            noise,
            channels: 1,
            sample_rate: 44100,
            bytes_per_sample: 2,
            num_sample_frames: frames,
        })
    }

    /// Construct a silent dummy audio provider directly.
    pub fn blank() -> Self {
        Self::open("dummy-audio:").unwrap()
    }

    /// Construct a noise dummy audio provider directly.
    pub fn noise() -> Self {
        Self::open("dummy-audio:noise?").unwrap()
    }
}

impl AudioProvider for DummyAudioProvider {
    fn channels(&self) -> i32 {
        self.channels
    }

    fn num_sample_frames(&self) -> i64 {
        self.num_sample_frames
    }

    fn sample_rate(&self) -> i32 {
        self.sample_rate
    }

    fn bytes_per_sample(&self) -> i32 {
        self.bytes_per_sample
    }

    fn float_samples(&self) -> bool {
        false
    }

    fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
        let byte_len = ((count.max(0) as usize) * (self.bytes_per_sample as usize)).min(buf.len());
        if !self.noise {
            buf[..byte_len].fill(0);
            return;
        }
        // Deterministic PRNG seeded from `start`, producing i16 in [-5000, 5000].
        let seed_lo = ((start >> 32) as u32) ^ (start as u32);
        let mut state: u64 = (seed_lo as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xA076_1D64_78BD_642F;
        if state == 0 {
            state = 0x517C_C1B7_2722_0A95;
        }
        for chunk in buf[..byte_len].chunks_exact_mut(2) {
            // xorshift64*
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let rnd = state.wrapping_mul(0x2545_F491_4F6C_DD1D);
            let sample = ((rnd % 10001) as i32 - 5000) as i16;
            chunk.copy_from_slice(&sample.to_ne_bytes());
        }
    }
}

// ============================================================================
// PcmAudioProvider (RIFF WAV + Sony Wave64)
// ============================================================================

const W64_GUID_RIFF: [u8; 16] = [
    0x72, 0x69, 0x66, 0x66, 0x2E, 0x91, 0xCF, 0x11, 0xA5, 0xD6, 0x28, 0xDB, 0x04, 0xC1, 0x00, 0x00,
];
const W64_GUID_WAVE: [u8; 16] = [
    0x77, 0x61, 0x76, 0x65, 0xF3, 0xAC, 0xD3, 0x11, 0x8C, 0xD1, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];
const W64_GUID_FMT: [u8; 16] = [
    0x66, 0x6D, 0x74, 0x20, 0xF3, 0xAC, 0xD3, 0x11, 0x8C, 0xD1, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];
const W64_GUID_DATA: [u8; 16] = [
    0x64, 0x61, 0x74, 0x61, 0xF3, 0xAC, 0xD3, 0x11, 0x8C, 0xD1, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];

#[derive(Debug, Clone, Copy)]
struct IndexPoint {
    start_byte: u64,
    num_samples: u64,
}

enum PcmParseErr {
    FileEnded,
    DataNotFound(String),
    Provider(String),
}

struct PcmReader<'a> {
    file: &'a mut File,
    file_len: u64,
    file_pos: u64,
}

impl<'a> PcmReader<'a> {
    fn new(file: &'a mut File, file_len: u64) -> Self {
        Self {
            file,
            file_len,
            file_pos: 0,
        }
    }

    fn read_bytes<const N: usize>(&mut self, data_left: &mut u64) -> std::result::Result<[u8; N], PcmParseErr> {
        let n = N as u64;
        if *data_left < n || self.file_pos > self.file_len || self.file_len - self.file_pos < n {
            return Err(PcmParseErr::FileEnded);
        }
        self.file
            .seek(SeekFrom::Start(self.file_pos))
            .map_err(|_| PcmParseErr::FileEnded)?;
        let mut buf = [0u8; N];
        self.file
            .read_exact(&mut buf)
            .map_err(|_| PcmParseErr::FileEnded)?;
        self.file_pos += n;
        *data_left -= n;
        Ok(buf)
    }

    fn read_u16_le(&mut self, data_left: &mut u64) -> std::result::Result<u16, PcmParseErr> {
        Ok(u16::from_le_bytes(self.read_bytes::<2>(data_left)?))
    }

    fn read_u32_le(&mut self, data_left: &mut u64) -> std::result::Result<u32, PcmParseErr> {
        Ok(u32::from_le_bytes(self.read_bytes::<4>(data_left)?))
    }

    fn read_u64_le(&mut self, data_left: &mut u64) -> std::result::Result<u64, PcmParseErr> {
        Ok(u64::from_le_bytes(self.read_bytes::<8>(data_left)?))
    }
}

/// Uncompressed PCM audio provider supporting standard RIFF WAV and Sony Wave64 containers,
/// multiple `data` chunks, and graceful handling of truncated files.
///
/// Exact port of `libaegisub/audio/provider_pcm.cpp`.
pub struct PcmAudioProvider {
    file: Mutex<File>,
    channels: i32,
    sample_rate: i32,
    bytes_per_sample: i32,
    num_sample_frames: i64,
    decoded_sample_frames: i64,
    index_points: Vec<IndexPoint>,
}

impl PcmAudioProvider {
    /// Open a RIFF WAV or Wave64 uncompressed PCM file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path_ref = path.as_ref();
        let mut file = match File::open(path_ref) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(AudioError::FileNotFound(path_ref.display().to_string()));
            }
            Err(e) => return Err(AudioError::Io(e)),
        };
        let file_len = file.metadata()?.len();

        let mut wrong_file_type = true;

        let mut msg = match Self::parse_riff(&mut file, file_len) {
            Ok(parsed) => return Ok(parsed.into_provider(file)),
            Err(AudioError::DataNotFound(e)) => format!("RIFF PCM WAV audio provider: {e}"),
            Err(AudioError::Provider(e)) => {
                wrong_file_type = false;
                format!("RIFF PCM WAV audio provider: {e}")
            }
            Err(e) => return Err(e),
        };

        match Self::parse_wave64(&mut file, file_len) {
            Ok(parsed) => return Ok(parsed.into_provider(file)),
            Err(AudioError::DataNotFound(e)) => {
                msg.push_str(&format!("\nWave64 audio provider: {e}"));
            }
            Err(AudioError::Provider(e)) => {
                wrong_file_type = false;
                msg.push_str(&format!("\nWave64 audio provider: {e}"));
            }
            Err(e) => return Err(e),
        }

        if wrong_file_type {
            Err(AudioError::DataNotFound(msg))
        } else {
            Err(AudioError::Provider(msg))
        }
    }

    fn parse_riff(file: &mut File, file_len: u64) -> Result<ParsedPcm> {
        let mut r = PcmReader::new(file, file_len);
        let mut parsed = ParsedPcm::default();

        let res: std::result::Result<(), PcmParseErr> = (|| {
            let mut data_left = u32::MAX as u64;
            let riff = r.read_bytes::<4>(&mut data_left)?;
            if &riff != b"RIFF" {
                return Err(PcmParseErr::DataNotFound("File is not a RIFF file".into()));
            }
            data_left = r.read_u32_le(&mut data_left)? as u64;

            let wave = r.read_bytes::<4>(&mut data_left)?;
            if &wave != b"WAVE" {
                return Err(PcmParseErr::DataNotFound(
                    "File is not a RIFF WAV file".into(),
                ));
            }

            while data_left > 0 {
                let chunk_fcc = r.read_bytes::<4>(&mut data_left)?;
                let mut chunk_size = r.read_u32_le(&mut data_left)? as u64;

                let chunk_end = r.file_pos.saturating_add(chunk_size);
                data_left = data_left.saturating_sub(chunk_size);

                if &chunk_fcc == b"fmt " {
                    Self::parse_fmt_chunk(&mut r, &mut chunk_size, &mut parsed)?;
                } else if &chunk_fcc == b"data" {
                    Self::parse_data_chunk(&r, chunk_size, file_len, &mut parsed)?;
                }

                // RIFF chunks are 2-byte aligned (alignment = 1)
                r.file_pos = (chunk_end.saturating_add(1)) & !1u64;
            }
            Ok(())
        })();

        Self::finalize_parse(res, parsed)
    }

    fn parse_wave64(file: &mut File, file_len: u64) -> Result<ParsedPcm> {
        let mut r = PcmReader::new(file, file_len);
        let mut parsed = ParsedPcm::default();

        let res: std::result::Result<(), PcmParseErr> = (|| {
            let mut data_left = u64::MAX;
            let riff = r.read_bytes::<16>(&mut data_left)?;
            if riff != W64_GUID_RIFF {
                return Err(PcmParseErr::DataNotFound(
                    "File is not a Wave64 file".into(),
                ));
            }
            let raw_size = r.read_u64_le(&mut data_left)?;
            data_left = raw_size.checked_sub(24).ok_or(PcmParseErr::FileEnded)?;

            let wave = r.read_bytes::<16>(&mut data_left)?;
            if wave != W64_GUID_WAVE {
                return Err(PcmParseErr::DataNotFound(
                    "File is not a Wave64 WAV file".into(),
                ));
            }

            while data_left > 0 {
                let chunk_guid = r.read_bytes::<16>(&mut data_left)?;
                let raw_chunk_size = r.read_u64_le(&mut data_left)?;
                let mut chunk_size = raw_chunk_size
                    .checked_sub(24)
                    .ok_or(PcmParseErr::FileEnded)?;

                let chunk_end = r.file_pos.saturating_add(chunk_size);
                data_left = data_left.saturating_sub(chunk_size);

                if chunk_guid == W64_GUID_FMT {
                    Self::parse_fmt_chunk(&mut r, &mut chunk_size, &mut parsed)?;
                } else if chunk_guid == W64_GUID_DATA {
                    Self::parse_data_chunk(&r, chunk_size, file_len, &mut parsed)?;
                }

                // Wave64 chunks are 8-byte aligned (alignment = 7)
                r.file_pos = (chunk_end.saturating_add(7)) & !7u64;
            }
            Ok(())
        })();

        Self::finalize_parse(res, parsed)
    }

    fn parse_fmt_chunk(
        r: &mut PcmReader<'_>,
        chunk_size: &mut u64,
        parsed: &mut ParsedPcm,
    ) -> std::result::Result<(), PcmParseErr> {
        if parsed.channels != 0 || parsed.sample_rate != 0 || parsed.bytes_per_sample != 0 {
            return Err(PcmParseErr::Provider(
                "Multiple 'fmt ' chunks not supported".into(),
            ));
        }
        let compression = r.read_u16_le(chunk_size)?;
        if compression != 1 {
            return Err(PcmParseErr::Provider(
                "File is not uncompressed PCM".into(),
            ));
        }
        parsed.channels = r.read_u16_le(chunk_size)? as i32;
        parsed.sample_rate = r.read_u32_le(chunk_size)? as i32;
        let _avg_bytes_per_sec = r.read_u32_le(chunk_size)?;
        let _block_align = r.read_u16_le(chunk_size)?;
        let bits_per_sample = r.read_u16_le(chunk_size)? as i32;
        parsed.bytes_per_sample = (bits_per_sample + 7) / 8;
        Ok(())
    }

    fn parse_data_chunk(
        r: &PcmReader<'_>,
        chunk_size: u64,
        file_len: u64,
        parsed: &mut ParsedPcm,
    ) -> std::result::Result<(), PcmParseErr> {
        if parsed.channels == 0 || parsed.sample_rate == 0 || parsed.bytes_per_sample == 0 {
            return Err(PcmParseErr::Provider(
                "Found 'data' chunk without format being set.".into(),
            ));
        }
        let frame_bytes = (parsed.bytes_per_sample as u64) * (parsed.channels as u64);
        parsed.num_sample_frames += (chunk_size / frame_bytes) as i64;
        let avail = chunk_size.min(file_len.saturating_sub(r.file_pos));
        let chunk_decoded = avail / frame_bytes;
        parsed.decoded_sample_frames += chunk_decoded as i64;
        parsed.index_points.push(IndexPoint {
            start_byte: r.file_pos,
            num_samples: chunk_decoded,
        });
        Ok(())
    }

    fn finalize_parse(
        res: std::result::Result<(), PcmParseErr>,
        parsed: ParsedPcm,
    ) -> Result<ParsedPcm> {
        match res {
            Ok(()) => {}
            Err(PcmParseErr::FileEnded) => {
                if parsed.channels == 0 || parsed.sample_rate == 0 || parsed.bytes_per_sample == 0 {
                    return Err(AudioError::DataNotFound(
                        "File ended before reaching format chunk".into(),
                    ));
                }
            }
            Err(PcmParseErr::DataNotFound(msg)) => return Err(AudioError::DataNotFound(msg)),
            Err(PcmParseErr::Provider(msg)) => return Err(AudioError::Provider(msg)),
        }

        if parsed.channels == 0 || parsed.sample_rate == 0 || parsed.bytes_per_sample == 0 {
            return Err(AudioError::DataNotFound(
                "File ended before reaching format chunk".into(),
            ));
        }
        if parsed.decoded_sample_frames == 0 {
            return Err(AudioError::DataNotFound(
                "No audio sample can be decoded".into(),
            ));
        }
        Ok(parsed)
    }
}

#[derive(Default)]
struct ParsedPcm {
    channels: i32,
    sample_rate: i32,
    bytes_per_sample: i32,
    num_sample_frames: i64,
    decoded_sample_frames: i64,
    index_points: Vec<IndexPoint>,
}

impl ParsedPcm {
    fn into_provider(self, file: File) -> PcmAudioProvider {
        PcmAudioProvider {
            file: Mutex::new(file),
            channels: self.channels,
            sample_rate: self.sample_rate,
            bytes_per_sample: self.bytes_per_sample,
            num_sample_frames: self.num_sample_frames,
            decoded_sample_frames: self.decoded_sample_frames,
            index_points: self.index_points,
        }
    }
}

impl AudioProvider for PcmAudioProvider {
    fn channels(&self) -> i32 {
        self.channels
    }

    fn num_sample_frames(&self) -> i64 {
        self.num_sample_frames
    }

    fn decoded_sample_frames(&self) -> i64 {
        self.decoded_sample_frames
    }

    fn sample_rate(&self) -> i32 {
        self.sample_rate
    }

    fn bytes_per_sample(&self) -> i32 {
        self.bytes_per_sample
    }

    fn float_samples(&self) -> bool {
        false
    }

    fn fill_buffer(&self, buf: &mut [u8], mut start: i64, mut count: i64) {
        let frame_bytes = (self.bytes_per_sample as usize) * (self.channels as usize);
        let mut write_offset = 0usize;
        let mut pos: u64 = 0;

        let mut file = self.file.lock();

        for ip in &self.index_points {
            if count <= 0 {
                break;
            }
            if pos + ip.num_samples <= start as u64 {
                pos += ip.num_samples;
                continue;
            }

            let read_offset = (start as u64) - pos;
            let read_count = (count as u64).min(ip.num_samples - read_offset);
            let byte_count = (read_count as usize) * frame_bytes;
            let end_offset = (write_offset + byte_count).min(buf.len());
            let dst = &mut buf[write_offset..end_offset];

            let file_byte_off = ip.start_byte + read_offset * (frame_bytes as u64);
            if file.seek(SeekFrom::Start(file_byte_off)).is_err()
                || file.read_exact(dst).is_err()
            {
                let fill_byte = if self.bytes_per_sample == 1 { 128 } else { 0 };
                dst.fill(fill_byte);
            } else {
                #[cfg(target_endian = "big")]
                if self.bytes_per_sample > 1 {
                    let bps = self.bytes_per_sample as usize;
                    for sample in dst.chunks_exact_mut(bps) {
                        sample.reverse();
                    }
                }
            }

            write_offset = end_offset;
            count -= read_count as i64;
            start += read_count as i64;
            pos += ip.num_samples;
        }

        if count > 0 && write_offset < buf.len() {
            self.zero_fill(&mut buf[write_offset..], count);
        }
    }
}

// ============================================================================
// SymphoniaAudioProvider (FLAC, MP3, AAC, OGG, Opus, MP4, MKV, WAV, AIFF)
// ============================================================================

/// Pure-Rust universal audio decoder backed by `symphonia`.
pub struct SymphoniaAudioProvider {
    samples: Vec<i16>,
    channels: i32,
    sample_rate: i32,
    num_sample_frames: i64,
}

impl SymphoniaAudioProvider {
    /// Open and decode the default audio track from `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_track(path, None)
    }

    /// Open and decode a specific 0-based audio track index (or first decodable audio track if `None`).
    pub fn open_track(path: impl AsRef<Path>, track_index: Option<usize>) -> Result<Self> {
        let mut samples = Vec::new();
        let (channels, sample_rate, num_sample_frames) =
            Self::decode_track(path.as_ref(), track_index, |chunk| {
                samples.extend_from_slice(chunk);
                Ok(())
            })?;
        Ok(Self { samples, channels, sample_rate, num_sample_frames })
    }

    fn decode_track(
        path_ref: &Path,
        track_index: Option<usize>,
        mut emit: impl FnMut(&[i16]) -> Result<()>,
    ) -> Result<(i32, i32, i64)> {
        let file = match File::open(path_ref) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(AudioError::FileNotFound(path_ref.display().to_string()));
            }
            Err(e) => return Err(AudioError::Io(e)),
        };

        let mss = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path_ref.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| AudioError::DataNotFound(format!("Symphonia probe failed: {e}")))?;

        let mut format = probed.format;
        let audio_tracks: Vec<_> = format
            .tracks()
            .iter()
            .filter(|t| {
                t.codec_params.codec != CODEC_TYPE_NULL
                    && symphonia::default::get_codecs()
                        .get_codec(t.codec_params.codec)
                        .is_some()
            })
            .collect();

        let track = match track_index {
            Some(idx) => audio_tracks.get(idx).copied(),
            None => format
                .default_track()
                .filter(|t| audio_tracks.iter().any(|audio| audio.id == t.id))
                .or_else(|| audio_tracks.first().copied()),
        }
        .ok_or_else(|| AudioError::DataNotFound("No supported audio track found".into()))?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();

        let mut decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| AudioError::Decode(format!("Symphonia codec init failed: {e}")))?;

        let mut sample_rate = codec_params.sample_rate.unwrap_or(0) as i32;
        let mut channels = codec_params.channels.map(|c| c.count()).unwrap_or(0) as i32;
        let mut sample_count = 0_i64;
        let mut sample_buf: Option<SampleBuffer<i16>> = None;
        let mut sample_buf_cap: usize = 0;

        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::IoError(ref err))
                    if err.kind() == io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(SymphoniaError::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(err) => {
                    tracing::debug!("Symphonia packet loop ended: {err}");
                    break;
                }
            };

            if packet.track_id() != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = *decoded.spec();
                    if sample_count > 0
                        && (spec.rate as i32 != sample_rate || spec.channels.count() as i32 != channels)
                    {
                        return Err(AudioError::Decode("Audio format changed during decoding".into()));
                    }
                    sample_rate = spec.rate as i32;
                    channels = spec.channels.count() as i32;
                    let cap = decoded.capacity();
                    if sample_buf.is_none() || cap > sample_buf_cap {
                        sample_buf = Some(SampleBuffer::<i16>::new(cap as u64, spec));
                        sample_buf_cap = cap;
                    }
                    if let Some(sbuf) = sample_buf.as_mut() {
                        sbuf.copy_interleaved_ref(decoded);
                        emit(sbuf.samples())?;
                        sample_count += sbuf.samples().len() as i64;
                    }
                }
                Err(SymphoniaError::DecodeError(err)) => {
                    tracing::debug!("Skipping corrupt audio packet: {err}");
                    continue;
                }
                Err(SymphoniaError::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(err) => {
                    tracing::warn!("Symphonia decode stopped: {err}");
                    break;
                }
            }
        }

        if channels <= 0 || sample_rate <= 0 || sample_count == 0 {
            return Err(AudioError::DataNotFound(
                "Symphonia decoded zero audio frames".into(),
            ));
        }

        Ok((channels, sample_rate, sample_count / i64::from(channels)))
    }
}

impl AudioProvider for SymphoniaAudioProvider {
    fn channels(&self) -> i32 {
        self.channels
    }

    fn num_sample_frames(&self) -> i64 {
        self.num_sample_frames
    }

    fn sample_rate(&self) -> i32 {
        self.sample_rate
    }

    fn bytes_per_sample(&self) -> i32 {
        2
    }

    fn float_samples(&self) -> bool {
        false
    }

    fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
        let ch = self.channels as usize;
        let first = (start as usize) * ch;
        let total = (count as usize) * ch;
        let end = (first + total).min(self.samples.len());
        let mut out_idx = 0usize;
        for &s in &self.samples[first..end] {
            if out_idx + 2 > buf.len() {
                break;
            }
            buf[out_idx..out_idx + 2].copy_from_slice(&s.to_ne_bytes());
            out_idx += 2;
        }
        if out_idx < buf.len() {
            buf[out_idx..].fill(0);
        }
    }
}

// ============================================================================
// Conversion Providers: Float -> S16, Bitdepth -> S16, SampleDoubling, MonoDownmix
// ============================================================================

struct FloatConvertAudioProvider {
    source: Arc<dyn AudioProvider>,
    src_bytes_per_sample: i32,
}

impl AudioProvider for FloatConvertAudioProvider {
    fn channels(&self) -> i32 {
        self.source.channels()
    }

    fn num_sample_frames(&self) -> i64 {
        self.source.num_sample_frames()
    }

    fn decoded_sample_frames(&self) -> i64 {
        self.source.decoded_sample_frames()
    }

    fn sample_rate(&self) -> i32 {
        self.source.sample_rate()
    }

    fn bytes_per_sample(&self) -> i32 {
        2
    }

    fn float_samples(&self) -> bool {
        false
    }

    fn needs_cache(&self) -> bool {
        self.source.needs_cache()
    }

    fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
        let ch = self.source.channels().max(0) as usize;
        let total_samples = (count.max(0) as usize) * ch;
        let bps = self.src_bytes_per_sample as usize;
        let mut src_raw = vec![0u8; total_samples * bps];
        self.source.get_audio(&mut src_raw, start, count);

        for (i, dst) in buf.chunks_exact_mut(2).take(total_samples).enumerate() {
            let val: f64 = if bps == 4 {
                let off = i * 4;
                f32::from_ne_bytes([
                    src_raw[off],
                    src_raw[off + 1],
                    src_raw[off + 2],
                    src_raw[off + 3],
                ]) as f64
            } else {
                let off = i * 8;
                f64::from_ne_bytes([
                    src_raw[off],
                    src_raw[off + 1],
                    src_raw[off + 2],
                    src_raw[off + 3],
                    src_raw[off + 4],
                    src_raw[off + 5],
                    src_raw[off + 6],
                    src_raw[off + 7],
                ])
            };

            let expanded = if val < 0.0 {
                (val * 32768.0 - 0.5).trunc()
            } else {
                (val * 32767.0 + 0.5).trunc()
            };
            let sample = expanded.clamp(-32768.0, 32767.0) as i16;
            dst.copy_from_slice(&sample.to_ne_bytes());
        }
    }
}

struct BitdepthConvertAudioProvider {
    source: Arc<dyn AudioProvider>,
    src_bytes_per_sample: i32,
}

impl BitdepthConvertAudioProvider {
    fn new(source: Arc<dyn AudioProvider>) -> Result<Self> {
        let bps = source.bytes_per_sample();
        if bps <= 0 || bps > 8 {
            return Err(AudioError::Provider(format!(
                "Audio format converter: unsupported bitdepth ({bps} bytes/sample)"
            )));
        }
        Ok(Self {
            source,
            src_bytes_per_sample: bps,
        })
    }
}

impl AudioProvider for BitdepthConvertAudioProvider {
    fn channels(&self) -> i32 {
        self.source.channels()
    }

    fn num_sample_frames(&self) -> i64 {
        self.source.num_sample_frames()
    }

    fn decoded_sample_frames(&self) -> i64 {
        self.source.decoded_sample_frames()
    }

    fn sample_rate(&self) -> i32 {
        self.source.sample_rate()
    }

    fn bytes_per_sample(&self) -> i32 {
        2
    }

    fn float_samples(&self) -> bool {
        false
    }

    fn needs_cache(&self) -> bool {
        self.source.needs_cache()
    }

    fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
        let ch = self.source.channels().max(0) as usize;
        let total_samples = (count.max(0) as usize) * ch;
        let src_bps = self.src_bytes_per_sample as usize;
        let mut src_raw = vec![0u8; total_samples * src_bps];
        self.source.get_audio(&mut src_raw, start, count);

        for (i, dst) in buf.chunks_exact_mut(2).take(total_samples).enumerate() {
            let sample: i16 = if src_bps == 1 {
                ((src_raw[i] as i32 - 128) * 256) as i16
            } else {
                let bytes = &src_raw[i * src_bps..(i + 1) * src_bps];
                let mut acc: u64 = 0;
                #[cfg(target_endian = "big")]
                for &b in bytes {
                    acc = (acc << 8) | (b as u64);
                }
                #[cfg(target_endian = "little")]
                for &b in bytes.iter().rev() {
                    acc = (acc << 8) | (b as u64);
                }
                if src_bps > 2 {
                    (acc >> ((src_bps - 2) * 8)) as u16 as i16
                } else {
                    (acc << ((2 - src_bps) * 8)) as u16 as i16
                }
            };
            dst.copy_from_slice(&sample.to_ne_bytes());
        }
    }
}

struct SampleDoublingAudioProvider {
    source: Arc<dyn AudioProvider>,
}

impl AudioProvider for SampleDoublingAudioProvider {
    fn channels(&self) -> i32 {
        self.source.channels()
    }

    fn num_sample_frames(&self) -> i64 {
        self.source.num_sample_frames() * 2
    }

    fn decoded_sample_frames(&self) -> i64 {
        self.source.decoded_sample_frames() * 2
    }

    fn sample_rate(&self) -> i32 {
        self.source.sample_rate() * 2
    }

    fn bytes_per_sample(&self) -> i32 {
        self.source.bytes_per_sample()
    }

    fn float_samples(&self) -> bool {
        false
    }

    fn needs_cache(&self) -> bool {
        self.source.needs_cache()
    }

    fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
        if count <= 0 {
            return;
        }
        let ch = self.source.channels().max(1) as usize;
        let src_start = start / 2;
        let src_count = if count == 1 {
            2
        } else {
            (start + count) / 2 - src_start + 1
        };
        let mut src_samples = vec![0i16; (src_count as usize) * ch];
        get_audio_i16(self.source.as_ref(), &mut src_samples, src_start, src_count);

        for i in 0..(count as usize) {
            let out_frame = start + i as i64;
            let src_index = (out_frame / 2 - src_start) as usize;
            let odd = (out_frame & 1) != 0;
            for c in 0..ch {
                let s0 = src_samples[src_index * ch + c];
                let out_s = if odd {
                    let s1 = src_samples[(src_index + 1) * ch + c];
                    (((s0 as i32) + (s1 as i32)) / 2) as i16
                } else {
                    s0
                };
                let byte_off = (i * ch + c) * 2;
                if byte_off + 2 <= buf.len() {
                    buf[byte_off..byte_off + 2].copy_from_slice(&out_s.to_ne_bytes());
                }
            }
        }
    }
}

/// Wrap `provider` in format converters ensuring 16-bit signed integer PCM and `sample_rate >= 32000` Hz.
///
/// Exact port of `agi::CreateConvertAudioProvider`.
pub fn create_convert_audio_provider(
    mut provider: Arc<dyn AudioProvider>,
) -> Result<Arc<dyn AudioProvider>> {
    if provider.float_samples() {
        let bps = provider.bytes_per_sample();
        if bps != 4 && bps != 8 {
            return Err(AudioError::Provider(format!(
                "Unsupported floating-point sample width: {bps} bytes"
            )));
        }
        provider = Arc::new(FloatConvertAudioProvider {
            source: provider,
            src_bytes_per_sample: bps,
        });
    }

    if provider.bytes_per_sample() != 2 {
        provider = Arc::new(BitdepthConvertAudioProvider::new(provider)?);
    }

    while provider.sample_rate() > 0 && provider.sample_rate() < 32000 {
        provider = Arc::new(SampleDoublingAudioProvider { source: provider });
    }

    Ok(provider)
}

/// Downmixes multi-channel 16-bit signed PCM audio to mono by averaging channels.
///
/// Exact port of `DownmixAudioProvider`.
pub struct MonoDownmixAudioProvider {
    source: Arc<dyn AudioProvider>,
    src_channels: i32,
}

impl MonoDownmixAudioProvider {
    /// Wrap `source` to produce mono 16-bit signed PCM.
    pub fn new(source: Arc<dyn AudioProvider>) -> Self {
        let src_channels = source.channels();
        Self {
            source,
            src_channels,
        }
    }
}

impl AudioProvider for MonoDownmixAudioProvider {
    fn channels(&self) -> i32 {
        1
    }

    fn num_sample_frames(&self) -> i64 {
        self.source.num_sample_frames()
    }

    fn decoded_sample_frames(&self) -> i64 {
        self.source.decoded_sample_frames()
    }

    fn sample_rate(&self) -> i32 {
        self.source.sample_rate()
    }

    fn bytes_per_sample(&self) -> i32 {
        self.source.bytes_per_sample()
    }

    fn float_samples(&self) -> bool {
        self.source.float_samples()
    }

    fn needs_cache(&self) -> bool {
        self.source.needs_cache()
    }

    fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
        if self.src_channels <= 1 {
            self.source.get_audio(buf, start, count);
            return;
        }
        let ch = self.src_channels as usize;
        let frames = count.max(0) as usize;
        let mut src = vec![0i16; frames * ch];
        get_audio_i16(self.source.as_ref(), &mut src, start, count);

        for (i, dst) in buf.chunks_exact_mut(2).take(frames).enumerate() {
            let mut sum: i32 = 0;
            for c in 0..ch {
                sum += src[i * ch + c] as i32;
            }
            let avg = (sum / self.src_channels) as i16;
            dst.copy_from_slice(&avg.to_ne_bytes());
        }
    }
}

// ============================================================================
// RamCacheAudioProvider (4 MiB blocks, lock-free reads)
// ============================================================================

/// Background-decoded in-memory block cache using 4 MiB blocks (`1 << 22` bytes).
///
/// Faithful port of `libaegisub/audio/provider_ram.cpp`.
pub struct RamCacheAudioProvider {
    channels: i32,
    sample_rate: i32,
    bytes_per_sample: i32,
    float_samples: bool,
    num_sample_frames: i64,
    sample_frames_per_block: i64,
    blocks: Arc<Vec<OnceLock<Vec<u8>>>>,
    decoded_sample_frames: Arc<AtomicI64>,
    cancelled: Arc<AtomicBool>,
    decoder: Option<JoinHandle<()>>,
}

impl RamCacheAudioProvider {
    /// Start caching `source` into 4 MiB RAM blocks on a background thread.
    pub fn new(source: Arc<dyn AudioProvider>) -> Self {
        let channels = source.channels();
        let sample_rate = source.sample_rate();
        let bytes_per_sample = source.bytes_per_sample();
        let float_samples = source.float_samples();
        let num_sample_frames = source.num_sample_frames();

        let frame_bytes = (channels.max(1) as usize) * (bytes_per_sample.max(1) as usize);
        let sample_frames_per_block = (RAM_CACHE_BLOCK_SIZE / frame_bytes).max(1) as i64;
        let num_blocks = if num_sample_frames <= 0 {
            0
        } else {
            ((num_sample_frames + sample_frames_per_block - 1) / sample_frames_per_block) as usize
        };

        let mut slot_vec = Vec::with_capacity(num_blocks);
        for _ in 0..num_blocks {
            slot_vec.push(OnceLock::new());
        }
        let blocks = Arc::new(slot_vec);
        let decoded_sample_frames = Arc::new(AtomicI64::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));

        let blocks_bg = Arc::clone(&blocks);
        let decoded_bg = Arc::clone(&decoded_sample_frames);
        let cancelled_bg = Arc::clone(&cancelled);

        let decoder = thread::spawn(move || {
            for i in 0..num_blocks {
                if cancelled_bg.load(Ordering::Relaxed) {
                    break;
                }
                let start_frame = (i as i64) * sample_frames_per_block;
                let actual_read = sample_frames_per_block.min(num_sample_frames - start_frame);
                let byte_len = (actual_read as usize) * frame_bytes;
                let mut block = vec![0u8; byte_len];
                source.get_audio(&mut block, start_frame, actual_read);
                let _ = blocks_bg[i].set(block);
                decoded_bg.fetch_add(actual_read, Ordering::Release);
            }
        });

        Self {
            channels,
            sample_rate,
            bytes_per_sample,
            float_samples,
            num_sample_frames,
            sample_frames_per_block,
            blocks,
            decoded_sample_frames,
            cancelled,
            decoder: Some(decoder),
        }
    }
}

impl Drop for RamCacheAudioProvider {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(handle) = self.decoder.take() {
            let _ = handle.join();
        }
    }
}

impl AudioProvider for RamCacheAudioProvider {
    fn channels(&self) -> i32 {
        self.channels
    }

    fn num_sample_frames(&self) -> i64 {
        self.num_sample_frames
    }

    fn decoded_sample_frames(&self) -> i64 {
        self.decoded_sample_frames.load(Ordering::Acquire)
    }

    fn sample_rate(&self) -> i32 {
        self.sample_rate
    }

    fn bytes_per_sample(&self) -> i32 {
        self.bytes_per_sample
    }

    fn float_samples(&self) -> bool {
        self.float_samples
    }

    fn needs_cache(&self) -> bool {
        false
    }

    fn fill_buffer(&self, buf: &mut [u8], mut start: i64, count: i64) {
        let frame_bytes = (self.channels as usize) * (self.bytes_per_sample as usize);
        let decoded = self.decoded_sample_frames.load(Ordering::Acquire);
        let mut remaining = count;
        let mut write_off = 0usize;

        while remaining > 0 && write_off < buf.len() {
            if start >= decoded {
                let tail_bytes = ((remaining as usize) * frame_bytes).min(buf.len() - write_off);
                buf[write_off..write_off + tail_bytes].fill(0);
                break;
            }

            let block_idx = (start / self.sample_frames_per_block) as usize;
            let start_offset = start % self.sample_frames_per_block;
            let avail_in_block = self.sample_frames_per_block - start_offset;
            let avail_decoded = decoded - start;
            let read_count = remaining.min(avail_in_block).min(avail_decoded);
            let read_bytes = (read_count as usize) * frame_bytes;
            let dst_end = (write_off + read_bytes).min(buf.len());
            let copy_len = dst_end - write_off;

            if let Some(block) = self.blocks.get(block_idx).and_then(|slot| slot.get()) {
                let src_off = (start_offset as usize) * frame_bytes;
                let src_end = (src_off + copy_len).min(block.len());
                let actual = src_end.saturating_sub(src_off);
                buf[write_off..write_off + actual].copy_from_slice(&block[src_off..src_end]);
                if actual < copy_len {
                    buf[write_off + actual..dst_end].fill(0);
                }
            } else {
                buf[write_off..dst_end].fill(0);
            }

            write_off = dst_end;
            remaining -= read_count;
            start += read_count;
        }
    }
}

// ============================================================================
// HdCacheAudioProvider (temp file cache)
// ============================================================================

static HD_CACHE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Use the same local FFmpeg dependency as desktop video for codecs absent
/// from Symphonia. Keep the decoder's output bounded and reap cancelled jobs.
#[cfg(not(target_os = "android"))]
fn decode_ffmpeg_audio(
    path: &Path,
    sink: &mut impl Write,
    cancelled: &AtomicBool,
) -> Result<(i32, i32, i64)> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new("ffmpeg");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .args(["-v", "error", "-nostdin", "-protocol_whitelist", "file,pipe", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-vn", "-sn", "-ac", "2", "-ar", "48000",
               "-f", if cfg!(target_endian = "little") { "s16le" } else { "s16be" }, "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| AudioError::Decode(format!("Cannot start FFmpeg audio decoder: {e}")))?;
    let result = (|| -> Result<i64> {
        let mut pipe = child.stdout.take().expect("piped decoder output");
        let mut buf = vec![0_u8; 64 * 1024];
        let mut total = 0_i64;
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(AudioError::Provider("Audio load cancelled".into()));
            }
            let n = pipe.read(&mut buf)?;
            if n == 0 { break; }
            sink.write_all(&buf[..n])?;
            total += n as i64;
        }
        Ok(total)
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let total = result?;
    if !status.success() || total == 0 || total % 4 != 0 {
        return Err(AudioError::Decode("FFmpeg could not decode the audio stream".into()));
    }
    Ok((2, 48_000, total / 4))
}

/// Background-decoded disk-backed temporary cache provider.
///
/// Faithful port of `libaegisub/audio/provider_hd.cpp`.
pub struct HdCacheAudioProvider {
    channels: i32,
    sample_rate: i32,
    bytes_per_sample: i32,
    float_samples: bool,
    num_sample_frames: i64,
    file: Arc<Mutex<Option<File>>>,
    cache_path: PathBuf,
    decoded_sample_frames: Arc<AtomicI64>,
    cancelled: Arc<AtomicBool>,
    decoder: Option<JoinHandle<()>>,
}

impl HdCacheAudioProvider {
    fn create_cache(dir_ref: &Path) -> Result<(PathBuf, File)> {
        fs::create_dir_all(dir_ref)?;

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let pid = std::process::id();
        let seq = HD_CACHE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let cache_path = dir_ref.join(format!("audio-{ts}-{pid}-{seq}.cache"));

        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&cache_path)?;
        Ok((cache_path, file))
    }

    /// Decode directly into the seekable PCM cache on the caller's worker.
    /// No full-length PCM vector is allocated. Partial files are owned by the
    /// provider from creation and removed even on failure or cancellation.
    pub fn decode_file(path: &Path, dir: &Path, cancelled: &AtomicBool) -> Result<Self> {
        let (cache_path, file) = Self::create_cache(dir)?;
        let mut cache = Self {
            channels: 0,
            sample_rate: 0,
            bytes_per_sample: 2,
            float_samples: false,
            num_sample_frames: 0,
            file: Arc::new(Mutex::new(Some(file))),
            cache_path,
            decoded_sample_frames: Arc::new(AtomicI64::new(0)),
            cancelled: Arc::new(AtomicBool::new(false)),
            decoder: None,
        };
        let (channels, rate, frames) = {
            let mut guard = cache.file.lock();
            let file = guard.as_mut().expect("newly created cache");
            let mut sink = BufWriter::with_capacity(128 * 1024, file);
            let mut bytes = Vec::new();
            let decoded = SymphoniaAudioProvider::decode_track(path, None, |samples| {
                if cancelled.load(Ordering::Relaxed) {
                    return Err(AudioError::Provider("Audio load cancelled".into()));
                }
                bytes.clear();
                bytes.extend(samples.iter().flat_map(|sample| sample.to_ne_bytes()));
                sink.write_all(&bytes)?;
                Ok(())
            });
            sink.flush()?;
            #[cfg(not(target_os = "android"))]
            let decoded = match decoded {
                Err(AudioError::DataNotFound(_) | AudioError::Decode(_))
                    if !cancelled.load(Ordering::Relaxed) && path.is_file() =>
                {
                    sink.get_mut().set_len(0)?;
                    sink.seek(SeekFrom::Start(0))?;
                    decode_ffmpeg_audio(path, &mut sink, cancelled)
                }
                other => other,
            };
            sink.flush()?;
            decoded?
        };
        cache.channels = channels;
        cache.sample_rate = rate;
        cache.num_sample_frames = frames;
        cache.decoded_sample_frames.store(frames, Ordering::Release);
        Ok(cache)
    }

    /// Start caching `source` into a temporary file inside `dir` on a background thread.
    pub fn new(source: Arc<dyn AudioProvider>, dir: impl AsRef<Path>) -> Result<Self> {
        let (cache_path, file) = Self::create_cache(dir.as_ref())?;

        let channels = source.channels();
        let sample_rate = source.sample_rate();
        let bytes_per_sample = source.bytes_per_sample();
        let float_samples = source.float_samples();
        let num_sample_frames = source.num_sample_frames();
        let frame_bytes = (channels.max(1) as usize) * (bytes_per_sample.max(1) as usize);

        let file_arc = Arc::new(Mutex::new(Some(file)));
        let decoded_sample_frames = Arc::new(AtomicI64::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));

        let file_bg = Arc::clone(&file_arc);
        let decoded_bg = Arc::clone(&decoded_sample_frames);
        let cancelled_bg = Arc::clone(&cancelled);

        let decoder = thread::spawn(move || {
            const BLOCK: i64 = 65536;
            let mut tmp = vec![0u8; (BLOCK as usize) * frame_bytes];
            let mut i: i64 = 0;
            while i < num_sample_frames {
                if cancelled_bg.load(Ordering::Relaxed) {
                    break;
                }
                let to_read = BLOCK.min(num_sample_frames - i);
                let byte_len = (to_read as usize) * frame_bytes;
                source.get_audio(&mut tmp[..byte_len], i, to_read);
                {
                    let mut guard = file_bg.lock();
                    let Some(ref mut f) = *guard else {
                        break;
                    };
                    let byte_off = (i as u64) * (frame_bytes as u64);
                    if f.seek(SeekFrom::Start(byte_off)).is_err()
                        || f.write_all(&tmp[..byte_len]).is_err()
                    {
                        break;
                    }
                }
                decoded_bg.fetch_add(to_read, Ordering::Release);
                i += to_read;
            }
        });

        Ok(Self {
            channels,
            sample_rate,
            bytes_per_sample,
            float_samples,
            num_sample_frames,
            file: file_arc,
            cache_path,
            decoded_sample_frames,
            cancelled,
            decoder: Some(decoder),
        })
    }

    /// Return the path of the temporary cache file on disk.
    pub fn cache_path(&self) -> &Path {
        &self.cache_path
    }
}

impl Drop for HdCacheAudioProvider {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(handle) = self.decoder.take() {
            let _ = handle.join();
        }
        // Close the file handle before removing the file (required on Windows).
        let _ = self.file.lock().take();
        let _ = fs::remove_file(&self.cache_path);
    }
}

impl AudioProvider for HdCacheAudioProvider {
    fn channels(&self) -> i32 {
        self.channels
    }

    fn num_sample_frames(&self) -> i64 {
        self.num_sample_frames
    }

    fn decoded_sample_frames(&self) -> i64 {
        self.decoded_sample_frames.load(Ordering::Acquire)
    }

    fn sample_rate(&self) -> i32 {
        self.sample_rate
    }

    fn bytes_per_sample(&self) -> i32 {
        self.bytes_per_sample
    }

    fn float_samples(&self) -> bool {
        self.float_samples
    }

    fn needs_cache(&self) -> bool {
        false
    }

    fn fill_buffer(&self, buf: &mut [u8], start: i64, mut count: i64) {
        let frame_bytes = (self.channels as usize) * (self.bytes_per_sample as usize);
        let decoded = self.decoded_sample_frames.load(Ordering::Acquire);
        let missing = count.min(start + count - decoded);
        if missing > 0 {
            let valid = (count - missing).max(0);
            let off = (valid as usize) * frame_bytes;
            let miss_bytes = (missing as usize) * frame_bytes;
            if off < buf.len() {
                let end = (off + miss_bytes).min(buf.len());
                buf[off..end].fill(0);
            }
            count = valid;
        }
        if count <= 0 {
            return;
        }
        let byte_off = (start as u64) * (frame_bytes as u64);
        let byte_len = ((count as usize) * frame_bytes).min(buf.len());
        let mut guard = self.file.lock();
        if let Some(ref mut f) = *guard {
            if f.seek(SeekFrom::Start(byte_off)).is_err()
                || f.read_exact(&mut buf[..byte_len]).is_err()
            {
                buf[..byte_len].fill(0);
            }
        } else {
            buf[..byte_len].fill(0);
        }
    }
}

// ============================================================================
// LockAudioProvider
// ============================================================================

/// Serializes concurrent `fill_buffer` calls on a wrapped [`AudioProvider`] with a mutex.
pub struct LockAudioProvider {
    source: Arc<dyn AudioProvider>,
    lock: Mutex<()>,
}

impl LockAudioProvider {
    /// Wrap `source` with mutex synchronization.
    pub fn new(source: Arc<dyn AudioProvider>) -> Self {
        Self {
            source,
            lock: Mutex::new(()),
        }
    }
}

impl AudioProvider for LockAudioProvider {
    fn channels(&self) -> i32 {
        self.source.channels()
    }

    fn num_sample_frames(&self) -> i64 {
        self.source.num_sample_frames()
    }

    fn decoded_sample_frames(&self) -> i64 {
        self.source.decoded_sample_frames()
    }

    fn sample_rate(&self) -> i32 {
        self.source.sample_rate()
    }

    fn bytes_per_sample(&self) -> i32 {
        self.source.bytes_per_sample()
    }

    fn float_samples(&self) -> bool {
        self.source.float_samples()
    }

    fn needs_cache(&self) -> bool {
        self.source.needs_cache()
    }

    fn fill_buffer(&self, buf: &mut [u8], start: i64, count: i64) {
        let _guard = self.lock.lock();
        self.source.get_audio(buf, start, count);
    }
}

// ============================================================================
// Factory: open_audio_provider
// ============================================================================

/// Open an audio file or URI via the provider chain:
/// `DummyAudioProvider` -> `PcmAudioProvider` (RIFF WAV / Wave64) -> `SymphoniaAudioProvider`,
/// then wrap with [`create_convert_audio_provider`] to guarantee 16-bit signed PCM at `>= 32 kHz`.
pub fn open_audio_provider(path: impl AsRef<Path>) -> Result<Arc<dyn AudioProvider>> {
    let path_ref = path.as_ref();
    if let Some(s) = path_ref.to_str() {
        if let Some(dummy) = DummyAudioProvider::open(s) {
            return create_convert_audio_provider(Arc::new(dummy));
        }
    }

    match PcmAudioProvider::open(path_ref) {
        Ok(pcm) => return create_convert_audio_provider(Arc::new(pcm)),
        Err(AudioError::FileNotFound(msg)) => return Err(AudioError::FileNotFound(msg)),
        Err(_) => {}
    }

    let symphonia = SymphoniaAudioProvider::open(path_ref)?;
    create_convert_audio_provider(Arc::new(symphonia))
}

#[cfg(test)]
mod streamed_decode_tests {
    use super::*;

    #[test]
    fn direct_file_cache_matches_decoded_pcm_and_cleans_up_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.wav");
        let cache_dir = dir.path().join("cache");
        save_audio_clip(&DummyAudioProvider::noise(), &source, 0, 125).unwrap();
        let mem = SymphoniaAudioProvider::open(&source).unwrap();
        let stop = AtomicBool::new(false);
        let disk = HdCacheAudioProvider::decode_file(&source, &cache_dir, &stop).unwrap();
        assert_eq!(mem.num_sample_frames(), disk.num_sample_frames());
        assert_eq!(mem.channels(), disk.channels());
        assert_eq!(mem.sample_rate(), disk.sample_rate());
        let mut a = [0_i16; 256];
        let mut b = [0_i16; 256];
        for start in [1024, 0, 3000, mem.num_sample_frames() - 40] {
            get_audio_i16(&mem, &mut a, start, 256);
            get_audio_i16(&disk, &mut b, start, 256);
            assert_eq!(a, b);
        }
        drop(disk);
        assert_eq!(fs::read_dir(&cache_dir).unwrap().count(), 0);
        stop.store(true, Ordering::Release);
        assert!(HdCacheAudioProvider::decode_file(&source, &cache_dir, &stop).is_err());
        assert_eq!(fs::read_dir(cache_dir).unwrap().count(), 0);
    }
}
