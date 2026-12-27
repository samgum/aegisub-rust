//! ASS/SRT/SMPTE timestamp representation and formatting.
//!
//! Faithful port of `libaegisub/ass/time.cpp` and `libaegisub/include/libaegisub/ass/time.h`.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::vfr::Framerate;

/// Maximum representable time in milliseconds: `10 * 60 * 60 * 1000 - 6 = 35_999_994`.
///
/// This is the largest millisecond value that rounds to `9:59:59.99` (centisecond precision).
pub const MAX_TIME_MS: i32 = 10 * 60 * 60 * 1000 - 6;

/// Subtitle timestamp in milliseconds, clamped to `[0, 35_999_994]`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Time {
    /// Raw time in milliseconds, always in `[0, MAX_TIME_MS]`.
    ms: i32,
}

impl Time {
    /// Create a new `Time` from milliseconds, clamping to `[0, MAX_TIME_MS]`.
    #[inline]
    pub fn new(ms: i32) -> Self {
        Self {
            ms: ms.clamp(0, MAX_TIME_MS),
        }
    }

    /// Parse an ASS/SRT/general timestamp string (e.g. `"1:23:45.67"`, `"00:01:02,345"`, `"1:02"`).
    ///
    /// Follows upstream `agi::Time(std::string_view)` behavior:
    /// - `:` shifts accumulated time by 60
    /// - `.` or `,` transitions to sub-second digits (hundreds, tens, ones of ms)
    /// - Non-ASCII-digit characters are ignored
    /// - Result is clamped to `[0, MAX_TIME_MS]`
    pub fn from_ass_str(text: &str) -> Self {
        let mut time: i64 = 0;
        let mut after_decimal: i64 = -1;
        let mut current: i64 = 0;

        for b in text.bytes() {
            if b == b':' {
                time = time.saturating_mul(60).saturating_add(current);
                current = 0;
            } else if b == b'.' || b == b',' {
                time = time
                    .saturating_mul(60)
                    .saturating_add(current)
                    .saturating_mul(1000);
                current = 0;
                after_decimal = 100;
            } else if !b.is_ascii_digit() {
                continue;
            } else if after_decimal < 0 {
                current = current.saturating_mul(10).saturating_add((b - b'0') as i64);
            } else {
                time = time.saturating_add(((b - b'0') as i64).saturating_mul(after_decimal));
                after_decimal /= 10;
            }
        }

        if after_decimal < 0 {
            time = time
                .saturating_mul(60)
                .saturating_add(current)
                .saturating_mul(1000);
        }

        let clamped = time.clamp(0, MAX_TIME_MS as i64) as i32;
        Self { ms: clamped }
    }

    /// Return the raw millisecond value (unrounded).
    #[inline]
    pub const fn raw_ms(self) -> i32 {
        self.ms
    }

    /// Return milliseconds rounded to centisecond precision (half-up at 5ms).
    ///
    /// Matches upstream `agi::Time::operator int()`: `(time + 5) - (time + 5) % 10`.
    #[inline]
    pub const fn ms(self) -> i32 {
        let t = self.ms + 5;
        t - (t % 10)
    }

    /// Return the hours component (from centisecond-rounded time).
    #[inline]
    pub const fn hours(self) -> i32 {
        self.ms() / 3_600_000
    }

    /// Return the minutes component (from centisecond-rounded time).
    #[inline]
    pub const fn minutes(self) -> i32 {
        (self.ms() % 3_600_000) / 60_000
    }

    /// Return the seconds component (from centisecond-rounded time).
    #[inline]
    pub const fn seconds(self) -> i32 {
        (self.ms() % 60_000) / 1_000
    }

    /// Return the centiseconds component (from centisecond-rounded time).
    #[inline]
    pub const fn centiseconds(self) -> i32 {
        (self.ms() % 1_000) / 10
    }

    /// Format as ASS timestamp: `H:MM:SS.cc` (or `H:MM:SS.mmm` if `ms_precision` is `true`).
    pub fn ass_formatted(self, ms_precision: bool) -> String {
        let ass_time = if ms_precision { self.ms } else { self.ms() };
        let h = ass_time / 3_600_000;
        let m1 = (ass_time % 3_600_000) / 600_000;
        let m2 = (ass_time % 600_000) / 60_000;
        let s1 = (ass_time % 60_000) / 10_000;
        let s2 = (ass_time % 10_000) / 1_000;
        let c1 = (ass_time % 1_000) / 100;
        let c2 = (ass_time % 100) / 10;

        let mut buf = String::with_capacity(if ms_precision { 11 } else { 10 });
        buf.push((b'0' + h as u8) as char);
        buf.push(':');
        buf.push((b'0' + m1 as u8) as char);
        buf.push((b'0' + m2 as u8) as char);
        buf.push(':');
        buf.push((b'0' + s1 as u8) as char);
        buf.push((b'0' + s2 as u8) as char);
        buf.push('.');
        buf.push((b'0' + c1 as u8) as char);
        buf.push((b'0' + c2 as u8) as char);
        if ms_precision {
            let ms3 = ass_time % 10;
            buf.push((b'0' + ms3 as u8) as char);
        }
        buf
    }

    /// Format as SRT timestamp: `HH:MM:SS,mmm` (uses exact millisecond value).
    pub fn srt_formatted(self) -> String {
        let t = self.ms;
        let h = t / 3_600_000;
        let m1 = (t % 3_600_000) / 600_000;
        let m2 = (t % 600_000) / 60_000;
        let s1 = (t % 60_000) / 10_000;
        let s2 = (t % 10_000) / 1_000;
        let ms1 = (t % 1_000) / 100;
        let ms2 = (t % 100) / 10;
        let ms3 = t % 10;

        let mut buf = String::with_capacity(12);
        buf.push('0');
        buf.push((b'0' + h as u8) as char);
        buf.push(':');
        buf.push((b'0' + m1 as u8) as char);
        buf.push((b'0' + m2 as u8) as char);
        buf.push(':');
        buf.push((b'0' + s1 as u8) as char);
        buf.push((b'0' + s2 as u8) as char);
        buf.push(',');
        buf.push((b'0' + ms1 as u8) as char);
        buf.push((b'0' + ms2 as u8) as char);
        buf.push((b'0' + ms3 as u8) as char);
        buf
    }
}

impl From<i32> for Time {
    #[inline]
    fn from(ms: i32) -> Self {
        Self::new(ms)
    }
}

impl From<Time> for i32 {
    #[inline]
    fn from(t: Time) -> i32 {
        t.ms()
    }
}

impl FromStr for Time {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self::from_ass_str(s))
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.ass_formatted(false))
    }
}

/// Formatter for SMPTE timecodes (`HH:MM:SS:FF` or custom separator).
#[derive(Debug, Clone)]
pub struct SmpteFormatter {
    fps: Framerate,
    sep: char,
}

impl SmpteFormatter {
    /// Create a new `SmpteFormatter` with the given framerate and separator character.
    pub fn new(fps: Framerate, sep: char) -> Self {
        Self { fps, sep }
    }

    /// Convert a `Time` into an SMPTE formatted string.
    pub fn to_smpte(&self, time: Time) -> String {
        let (h, m, s, f) = self.fps.smpte_at_time(time.ms());
        format!(
            "{:02}{}{:02}{}{:02}{}{:02}",
            h, self.sep, m, self.sep, s, self.sep, f
        )
    }

    /// Parse an SMPTE string into a `Time`. Returns `Time::new(0)` on invalid format.
    pub fn from_smpte(&self, s: &str) -> Time {
        let toks: Vec<&str> = s.split(self.sep).collect();
        if toks.len() != 4 {
            return Time::new(0);
        }
        let h = toks[0].trim().parse::<i32>().unwrap_or(0);
        let m = toks[1].trim().parse::<i32>().unwrap_or(0);
        let sec = toks[2].trim().parse::<i32>().unwrap_or(0);
        let f = toks[3].trim().parse::<i32>().unwrap_or(0);
        Time::new(self.fps.time_at_smpte(h, m, sec, f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_clamping_and_rounding() {
        assert_eq!(Time::new(-100).raw_ms(), 0);
        assert_eq!(Time::new(-100).ms(), 0);
        assert_eq!(Time::new(0).ms(), 0);
        assert_eq!(Time::new(4).ms(), 0);
        assert_eq!(Time::new(5).ms(), 10);
        assert_eq!(Time::new(14).ms(), 10);
        assert_eq!(Time::new(15).ms(), 20);
        assert_eq!(Time::new(MAX_TIME_MS).raw_ms(), 35_999_994);
        assert_eq!(Time::new(MAX_TIME_MS).ms(), 35_999_990);
        assert_eq!(Time::new(MAX_TIME_MS + 1000).raw_ms(), 35_999_994);
        assert_eq!(Time::new(MAX_TIME_MS).ass_formatted(false), "9:59:59.99");
        assert_eq!(Time::new(MAX_TIME_MS).ass_formatted(true), "9:59:59.994");
    }

    #[test]
    fn time_parse_and_format() {
        assert_eq!(Time::from_ass_str("0:00:00.00").ms(), 0);
        assert_eq!(Time::from_ass_str("1:23:45.67").ass_formatted(false), "1:23:45.67");
        assert_eq!(Time::from_ass_str("01:23:45,678").srt_formatted(), "01:23:45,678");
        assert_eq!(Time::from_ass_str("01:23:45,678").ass_formatted(false), "1:23:45.68");
        assert_eq!(Time::from_ass_str("01:23:45,678").ass_formatted(true), "1:23:45.678");
        assert_eq!(Time::from_ass_str("0:00:01.005").ass_formatted(false), "0:00:01.01");
        assert_eq!(Time::from_ass_str("0:00:01.004").ass_formatted(false), "0:00:01.00");
        assert_eq!(Time::from_ass_str("1:05").ass_formatted(false), "0:01:05.00");
        assert_eq!(Time::from_ass_str("12").ass_formatted(false), "0:00:12.00");
        assert_eq!(Time::from_ass_str("99:99:99.99").ass_formatted(false), "9:59:59.99");
    }

    #[test]
    fn smpte_roundtrip() {
        let fps = Framerate::from_fps(24.0).unwrap();
        let fmt = SmpteFormatter::new(fps, ':');
        assert_eq!(fmt.to_smpte(Time::new(0)), "00:00:00:00");
        assert_eq!(fmt.to_smpte(Time::new(1000)), "00:00:01:00");
        let t = fmt.from_smpte("00:01:02:12");
        assert_eq!(fmt.to_smpte(t), "00:01:02:12");
        assert_eq!(fmt.from_smpte("invalid").ms(), 0);
    }
}
