//! Constant and Variable Framerate (CFR / VFR v1 & v2) timecode handling and SMPTE conversion.
//!
//! Faithful port of `libaegisub/common/vfr.cpp`.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::charset::{decode_bytes, detect_encoding_file};
use crate::{Error, Result};

const DEFAULT_DENOMINATOR: i64 = 1_000_000_000;
const MAX_TIMECODES: usize = 10_000_000;

/// Time snapping mode for frame/time conversions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeMode {
    /// Exact frame display timestamp.
    Exact,
    /// Subtitle start time snapping (`FrameAtTime(ms - 1) + 1`, midpoint before frame).
    Start,
    /// Subtitle end time snapping (`FrameAtTime(ms - 1)`, midpoint after frame).
    End,
}

/// Represents a constant or variable framerate mapping between frame numbers and milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Framerate {
    denominator: i64,
    numerator: i64,
    /// Unrounded timestamp of the last frame in `timecodes`, scaled by `numerator`.
    last: i64,
    /// Sorted frame start times in ms (normalized so `timecodes[0] == 0`).
    timecodes: Vec<i32>,
    /// Whether SMPTE drop-frame timecodes are enabled.
    drop: bool,
}

impl Default for Framerate {
    fn default() -> Self {
        Self {
            denominator: 0,
            numerator: 0,
            last: 0,
            timecodes: vec![0],
            drop: false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TimecodeRange {
    start: i32,
    end: i32,
    fps: f64,
}

fn checked_fps_numerator(fps: f64) -> Result<i64> {
    if !fps.is_finite() || fps < 0.0 {
        return Err(Error::InvalidFramerate(
            "FPS must be greater than zero".into(),
        ));
    }
    if fps > 1000.0 {
        return Err(Error::InvalidFramerate(
            "FPS must not be greater than 1000".into(),
        ));
    }
    Ok((fps * DEFAULT_DENOMINATOR as f64) as i64)
}

fn append_v1_timecode(timecodes: &mut Vec<i32>, time: f64) -> Result<()> {
    if !time.is_finite() || time < 0.0 || time > (i32::MAX as f64 - 0.5) {
        return Err(Error::InvalidFramerate(
            "V1 timecode exceeds the supported timestamp range".into(),
        ));
    }
    timecodes.push((time + 0.5) as i32);
    Ok(())
}

fn validate_timecodes(timecodes: &[i32]) -> Result<()> {
    if timecodes.len() <= 1 {
        return Err(Error::InvalidFramerate(
            "Must have at least two timecodes to do anything useful".into(),
        ));
    }
    if !timecodes.windows(2).all(|w| w[0] <= w[1]) {
        return Err(Error::InvalidFramerate("Timecodes are out of order".into()));
    }
    if timecodes.first() == timecodes.last() {
        return Err(Error::InvalidFramerate(
            "Timecodes are all identical".into(),
        ));
    }
    Ok(())
}

fn normalize_timecodes(timecodes: &mut [i32]) {
    if let Some(&front) = timecodes.first() {
        if front != 0 {
            for tc in timecodes.iter_mut() {
                *tc -= front;
            }
        }
    }
}

fn v1_parse_line(line: &str) -> Result<Option<TimecodeRange>> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(None);
    }
    let parts: Vec<&str> = trimmed.split(',').collect();
    if parts.len() != 3 {
        return Err(Error::InvalidFramerate(format!("Malformed line: {line}")));
    }
    let start: i32 = parts[0]
        .trim()
        .parse()
        .map_err(|_| Error::InvalidFramerate(format!("Malformed line: {line}")))?;
    let end: i32 = parts[1]
        .trim()
        .parse()
        .map_err(|_| Error::InvalidFramerate(format!("Malformed line: {line}")))?;
    let fps: f64 = parts[2]
        .trim()
        .parse()
        .map_err(|_| Error::InvalidFramerate(format!("Malformed line: {line}")))?;

    if start < 0 || end < 0 {
        return Err(Error::InvalidFramerate(
            "Cannot specify frame rate for negative frames.".into(),
        ));
    }
    if end < start {
        return Err(Error::InvalidFramerate(
            "End frame must be greater than or equal to start frame".into(),
        ));
    }
    if (end as usize) > MAX_TIMECODES - 2 {
        return Err(Error::InvalidFramerate(format!(
            "V1 timecode range exceeds the {} frame limit",
            MAX_TIMECODES
        )));
    }
    if !fps.is_finite() || fps <= 0.0 {
        return Err(Error::InvalidFramerate(
            "FPS must be greater than zero".into(),
        ));
    }
    if fps > 1000.0 {
        return Err(Error::InvalidFramerate("FPS must be at most 1000".into()));
    }
    Ok(Some(TimecodeRange { start, end, fps }))
}

impl Framerate {
    /// Construct a constant framerate from a floating-point FPS value.
    pub fn from_fps(fps: f64) -> Result<Self> {
        let numerator = checked_fps_numerator(fps)?;
        Ok(Self {
            denominator: DEFAULT_DENOMINATOR,
            numerator,
            last: 0,
            timecodes: vec![0],
            drop: false,
        })
    }

    /// Construct a constant framerate from rational `numerator / denominator` and drop-frame flag.
    pub fn from_rational(numerator: i64, denominator: i64, drop: bool) -> Result<Self> {
        if numerator <= 0 || denominator <= 0 {
            return Err(Error::InvalidFramerate(
                "Numerator and denominator must both be greater than zero".into(),
            ));
        }
        if numerator / denominator > 1000 {
            return Err(Error::InvalidFramerate(
                "FPS must not be greater than 1000".into(),
            ));
        }
        Ok(Self {
            denominator,
            numerator,
            last: 0,
            timecodes: vec![0],
            drop: drop && (numerator % denominator != 0),
        })
    }

    /// Construct a VFR framerate from an explicit list of frame timestamps in milliseconds.
    pub fn from_timecodes(mut timecodes: Vec<i32>) -> Result<Self> {
        validate_timecodes(&timecodes)?;
        normalize_timecodes(&mut timecodes);
        let denominator = DEFAULT_DENOMINATOR;
        let count = (timecodes.len() - 1) as i128;
        let back = *timecodes.last().unwrap() as i128;
        let numerator = (count * denominator as i128 * 1000 / back) as i64;
        let last = (count * denominator as i128 * 1000) as i64;
        Ok(Self {
            denominator,
            numerator,
            last,
            timecodes,
            drop: false,
        })
    }

    /// Parse a Matroska timecode v1 or v2 file from string content.
    pub fn from_timecode_str(content: &str) -> Result<Self> {
        let mut lines = content.lines().map(|l| l.trim_end_matches('\r'));
        let first_line = lines
            .next()
            .ok_or_else(|| Error::InvalidFramerate("Empty timecode file".into()))?;

        if first_line == "# timecode format v2" {
            let mut timecodes = Vec::new();
            for line in lines {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                if timecodes.len() >= MAX_TIMECODES {
                    return Err(Error::InvalidFramerate(
                        "Timecode file exceeds the 10000000 entry limit".into(),
                    ));
                }
                // V2 files can contain floating-point ms values; parse float or int like upstream
                let val: i32 = if let Ok(i) = t.parse::<i32>() {
                    i
                } else if let Ok(f) = t.parse::<f64>() {
                    if !f.is_finite() {
                        continue;
                    }
                    f as i32
                } else {
                    continue;
                };
                timecodes.push(val);
            }
            return Self::from_timecodes(timecodes);
        }

        if first_line == "# timecode format v1" || first_line.starts_with("Assume ") {
            let assume_line = if first_line.starts_with('#') {
                lines
                    .next()
                    .ok_or_else(|| Error::InvalidFramerate("Missing Assume line".into()))?
            } else {
                first_line
            };
            if !assume_line.starts_with("Assume ") {
                return Err(Error::InvalidFramerate(format!(
                    "Expected 'Assume <fps>', got: {assume_line}"
                )));
            }
            let fps_str = assume_line[7..].trim();
            let fps: f64 = fps_str.parse().map_err(|_| {
                Error::InvalidFramerate("Assumed FPS must be greater than zero".into())
            })?;
            if !fps.is_finite() || fps <= 0.0 {
                return Err(Error::InvalidFramerate(
                    "Assumed FPS must be greater than zero".into(),
                ));
            }
            if fps > 1000.0 {
                return Err(Error::InvalidFramerate(
                    "Assumed FPS must not be greater than 1000".into(),
                ));
            }

            let mut ranges = Vec::new();
            for line in lines {
                if let Some(r) = v1_parse_line(line)? {
                    if r.fps != 0.0 {
                        ranges.push(r);
                    }
                }
            }
            ranges.sort_by_key(|r| r.start);

            let mut timecodes = Vec::new();
            if let Some(last_r) = ranges.last() {
                timecodes.reserve((last_r.end as usize) + 2);
            }
            let mut time = 0.0_f64;
            let mut frame = 0_i32;
            for r in &ranges {
                if frame > r.start {
                    return Err(Error::InvalidFramerate(
                        "Override ranges must not overlap".into(),
                    ));
                }
                while frame < r.start {
                    append_v1_timecode(&mut timecodes, time)?;
                    time += 1000.0 / fps;
                    frame += 1;
                }
                while frame <= r.end {
                    append_v1_timecode(&mut timecodes, time)?;
                    time += 1000.0 / r.fps;
                    frame += 1;
                }
            }
            append_v1_timecode(&mut timecodes, time)?;
            let last_time = time * fps * DEFAULT_DENOMINATOR as f64;
            if !last_time.is_finite() || last_time >= (2.0_f64).powi(63) {
                return Err(Error::InvalidFramerate(
                    "V1 timecode exceeds the supported timestamp range".into(),
                ));
            }
            return Ok(Self {
                denominator: DEFAULT_DENOMINATOR,
                numerator: (fps * DEFAULT_DENOMINATOR as f64) as i64,
                last: last_time as i64,
                timecodes,
                drop: false,
            });
        }

        Err(Error::InvalidFramerate(format!(
            "Unknown timecode format: {first_line}"
        )))
    }

    /// Load a Matroska timecode v1 or v2 file from disk (auto-detecting charset).
    pub fn from_file(path: &Path) -> Result<Self> {
        let (enc, _) = detect_encoding_file(path)?;
        let raw = std::fs::read(path)?;
        let text = decode_bytes(&raw, &enc)?;
        Self::from_timecode_str(&text)
    }

    /// Save as a Matroska timecode v2 file, generating entries up to at least `length` frames.
    pub fn save(&self, path: &Path, length: usize) -> Result<()> {
        let file = File::create(path)?;
        let mut out = BufWriter::new(file);
        writeln!(out, "# timecode format v2")?;
        for &tc in &self.timecodes {
            writeln!(out, "{tc}")?;
        }
        for frame in self.timecodes.len()..length {
            writeln!(out, "{}", self.time_at_frame(frame as i32, TimeMode::Exact))?;
        }
        out.flush()?;
        Ok(())
    }

    /// Returns `true` if the framerate is loaded (non-zero numerator/denominator).
    #[inline]
    pub fn is_loaded(&self) -> bool {
        self.numerator > 0 && self.denominator > 0
    }

    /// Returns `true` if this framerate has variable frame times.
    #[inline]
    pub fn is_vfr(&self) -> bool {
        self.timecodes.len() > 1
    }

    /// Returns the average frames per second.
    #[inline]
    pub fn fps(&self) -> f64 {
        if self.denominator == 0 {
            0.0
        } else {
            self.numerator as f64 / self.denominator as f64
        }
    }

    /// Returns `true` if SMPTE drop-frame mode is active.
    #[inline]
    pub fn is_drop_frame(&self) -> bool {
        self.drop
    }

    /// Returns the underlying frame timecode table.
    #[inline]
    pub fn timecodes(&self) -> &[i32] {
        &self.timecodes
    }

    /// Convert a millisecond timestamp to a frame number using `mode`.
    pub fn frame_at_time(&self, ms: i32, mode: TimeMode) -> i32 {
        match mode {
            TimeMode::Start => return self.frame_at_time(ms - 1, TimeMode::Exact) + 1,
            TimeMode::End => return self.frame_at_time(ms - 1, TimeMode::Exact),
            TimeMode::Exact => {}
        }

        if self.denominator == 0 || self.numerator == 0 {
            return 0;
        }

        if ms < 0 {
            let num = (ms as i128) * (self.numerator as i128) / (self.denominator as i128) - 999;
            return (num / 1000) as i32;
        }

        let back = *self.timecodes.last().unwrap_or(&0);
        if ms > back {
            let num = ((ms as i128) + 1) * (self.numerator as i128)
                - (self.last as i128)
                - (self.numerator as i128) / 2
                + (1000 * (self.denominator as i128) - 1);
            let den = 1000 * (self.denominator as i128);
            return (num / den + (self.timecodes.len() as i128) - 2) as i32;
        }

        let idx = self.timecodes.partition_point(|&tc| tc <= ms);
        (idx as i32) - 1
    }

    /// Convert a frame number to a millisecond timestamp using `mode`.
    pub fn time_at_frame(&self, frame: i32, mode: TimeMode) -> i32 {
        match mode {
            TimeMode::Start => {
                let prev = self.time_at_frame(frame - 1, TimeMode::Exact);
                let cur = self.time_at_frame(frame, TimeMode::Exact);
                return prev + (cur - prev + 1) / 2;
            }
            TimeMode::End => {
                let cur = self.time_at_frame(frame, TimeMode::Exact);
                let next = self.time_at_frame(frame + 1, TimeMode::Exact);
                return cur + (next - cur + 1) / 2;
            }
            TimeMode::Exact => {}
        }

        if self.numerator == 0 {
            return 0;
        }

        if frame < 0 {
            return ((frame as i128) * (self.denominator as i128) * 1000 / (self.numerator as i128))
                as i32;
        }

        if (frame as usize) >= self.timecodes.len() {
            let frames_past_end = (frame as i128) - (self.timecodes.len() as i128) + 1;
            let num = frames_past_end * 1000 * (self.denominator as i128)
                + (self.last as i128)
                + (self.numerator as i128) / 2;
            return (num / (self.numerator as i128)) as i32;
        }

        self.timecodes[frame as usize]
    }

    /// Convert a frame number to SMPTE `(hours, minutes, seconds, frames)`.
    pub fn smpte_at_frame(&self, frame: i32) -> (i32, i32, i32, i32) {
        let mut frame = frame.max(0);
        let fps = self.fps();
        let ifps = fps.ceil() as i32;
        if ifps <= 0 {
            return (0, 0, 0, 0);
        }

        if self.drop && self.denominator == 1001 && self.numerator % 30_000 == 0 {
            let drop_factor = (self.numerator / 30_000) as i32;
            let one_minute = 60 * 30 * drop_factor - drop_factor * 2;
            let ten_minutes = 60 * 10 * 30 * drop_factor - drop_factor * 18;
            let ten_minute_groups = frame / ten_minutes;
            let last_ten_minutes = frame % ten_minutes;

            frame += ten_minute_groups * 18 * drop_factor;
            frame += (last_ten_minutes - 2 * drop_factor) / one_minute * 2 * drop_factor;
        } else if self.drop && (ifps as f64) != fps {
            frame = ((frame as f64) / fps * (ifps as f64) + 0.5) as i32;
        }

        let h = frame / (ifps * 3600);
        let m = (frame / (ifps * 60)) % 60;
        let s = (frame / ifps) % 60;
        let f = frame % ifps;
        (h, m, s, f)
    }

    /// Convert a millisecond timestamp to SMPTE `(hours, minutes, seconds, frames)`.
    pub fn smpte_at_time(&self, ms: i32) -> (i32, i32, i32, i32) {
        self.smpte_at_frame(self.frame_at_time(ms, TimeMode::Exact))
    }

    /// Convert SMPTE `(h, m, s, f)` to a frame number.
    pub fn frame_at_smpte(&self, h: i32, mut m: i32, s: i32, mut f: i32) -> i32 {
        let fps = self.fps();
        let ifps = fps.ceil() as i32;
        if ifps <= 0 {
            return 0;
        }

        if self.drop && self.denominator == 1001 && self.numerator % 30_000 == 0 {
            let drop_factor = (self.numerator / 30_000) as i32;
            let one_minute = 60 * 30 * drop_factor - drop_factor * 2;
            let ten_minutes = 60 * 10 * 30 * drop_factor - drop_factor * 18;

            let ten_m = m / 10;
            m %= 10;

            if m != 0 && s == 0 && f < 2 * drop_factor {
                f = 2 * drop_factor;
            }

            return h * ten_minutes * 6 + ten_m * ten_minutes + m * one_minute + s * ifps + f;
        } else if self.drop && (ifps as f64) != fps {
            let frame = (h * 3600 + m * 60 + s) * ifps + f;
            return ((frame as f64) / (ifps as f64) * fps + 0.5) as i32;
        }

        (h * 3600 + m * 60 + s) * ifps + f
    }

    /// Convert SMPTE `(h, m, s, f)` to a millisecond timestamp.
    pub fn time_at_smpte(&self, h: i32, m: i32, s: i32, f: i32) -> i32 {
        self.time_at_frame(self.frame_at_smpte(h, m, s, f), TimeMode::Exact)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfr_frame_time_conversions() {
        let fps = Framerate::from_rational(24_000, 1001, false).unwrap();
        assert!(!fps.is_vfr());
        assert_eq!(fps.frame_at_time(0, TimeMode::Exact), 0);
        assert_eq!(fps.frame_at_time(41, TimeMode::Exact), 0);
        assert_eq!(fps.frame_at_time(42, TimeMode::Exact), 1);
        assert_eq!(fps.time_at_frame(0, TimeMode::Exact), 0);
        assert_eq!(fps.time_at_frame(1, TimeMode::Exact), 42);
        assert_eq!(fps.time_at_frame(24, TimeMode::Exact), 1001);

        // Start/End modes
        assert_eq!(fps.frame_at_time(0, TimeMode::Start), 0);
        assert_eq!(fps.frame_at_time(1, TimeMode::Start), 1);
        assert_eq!(fps.frame_at_time(1, TimeMode::End), 0);
    }

    #[test]
    fn vfr_v1_and_v2_parsing() {
        let v1 = "# timecode format v1\nAssume 23.976\n0,10,29.97\n";
        let fr1 = Framerate::from_timecode_str(v1).unwrap();
        assert!(fr1.is_vfr());
        assert_eq!(fr1.time_at_frame(0, TimeMode::Exact), 0);
        assert_eq!(fr1.time_at_frame(1, TimeMode::Exact), 33);

        let v2 = "# timecode format v2\n100\n142\n183\n225\n";
        let fr2 = Framerate::from_timecode_str(v2).unwrap();
        // Normalized to start at 0
        assert_eq!(fr2.time_at_frame(0, TimeMode::Exact), 0);
        assert_eq!(fr2.time_at_frame(1, TimeMode::Exact), 42);
        assert_eq!(fr2.time_at_frame(2, TimeMode::Exact), 83);
        assert_eq!(fr2.frame_at_time(50, TimeMode::Exact), 1);
    }

    #[test]
    fn ntsc_drop_frame_smpte() {
        let ntsc = Framerate::from_rational(30_000, 1001, true).unwrap();
        assert!(ntsc.is_drop_frame());
        // Frame 1799 is 00:00:59:29; frame 1800 skips :00 and :01 -> 00:01:00:02
        assert_eq!(ntsc.smpte_at_frame(1799), (0, 0, 59, 29));
        assert_eq!(ntsc.smpte_at_frame(1800), (0, 1, 0, 2));
        assert_eq!(ntsc.frame_at_smpte(0, 1, 0, 2), 1800);
        // Non-existent dropped frames snap forward to :02
        assert_eq!(ntsc.frame_at_smpte(0, 1, 0, 0), 1800);
        // Every 10th minute does NOT drop
        assert_eq!(ntsc.smpte_at_frame(17_982), (0, 10, 0, 0));
    }

    #[test]
    fn save_and_reload_v2() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tc.txt");
        let fr = Framerate::from_timecodes(vec![0, 40, 80, 120]).unwrap();
        fr.save(&path, 6).unwrap();
        let reloaded = Framerate::from_file(&path).unwrap();
        assert_eq!(reloaded.timecodes().len(), 6);
        assert_eq!(reloaded.time_at_frame(5, TimeMode::Exact), 200);
    }
}
