//! RGBA color representation, parsing, formatting, and HSL/HSV conversions.
//!
//! Faithful port of `libaegisub/common/color.cpp`, `libaegisub/common/parser.cpp` (color grammar),
//! and `src/colorspace.cpp` (0..255 Aegisub HSL/HSV scale).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// RGBA color where `a` is ASS-style alpha (`0` = opaque, `255` = fully transparent)
/// or standard byte value as parsed/stored by Aegisub.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    /// Construct a new `Color`.
    #[inline]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Construct an opaque color (`a = 0` in ASS convention).
    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 0 }
    }

    /// Unpack a 32-bit ABGR integer (`0xAABBGGRR`) into a `Color`.
    #[inline]
    pub const fn from_abgr(abgr: u32) -> Self {
        Self {
            r: (abgr & 0xFF) as u8,
            g: ((abgr >> 8) & 0xFF) as u8,
            b: ((abgr >> 16) & 0xFF) as u8,
            a: ((abgr >> 24) & 0xFF) as u8,
        }
    }

    /// Pack into a 32-bit ABGR integer (`0xAABBGGRR`).
    #[inline]
    pub const fn to_abgr(self) -> u32 {
        ((self.a as u32) << 24)
            | ((self.b as u32) << 16)
            | ((self.g as u32) << 8)
            | (self.r as u32)
    }

    /// Parse a color string in any supported Aegisub format:
    /// - CSS hex: `#RGB`, `#RRGGBB`, `#RRGGBBAA`
    /// - CSS functional: `rgb(r, g, b)`, `rgba(r, g, b, a)`
    /// - SSA signed/unsigned decimal (32-bit ABGR)
    /// - ASS hex: `&HAABBGGRR`, `&HBBGGRR&`, `&HBBGGRR`, `HBBGGRR`, `BBGGRR`, etc.
    pub fn parse(s: &str) -> Result<Self> {
        if s.is_empty() {
            return Err(Error::InvalidColor(s.to_string()));
        }

        if let Some(c) = try_parse_css(s) {
            return Ok(c);
        }
        if let Some(c) = try_parse_ass_or_ssa(s) {
            return Ok(c);
        }

        Err(Error::InvalidColor(s.to_string()))
    }

    /// Format as ASS style color: `&HAABBGGRR`.
    pub fn ass_style_formatted(self) -> String {
        format!("&H{:02X}{:02X}{:02X}{:02X}", self.a, self.b, self.g, self.r)
    }

    /// Format as ASS override tag color: `&HBBGGRR&`.
    pub fn ass_override_formatted(self) -> String {
        format!("&H{:02X}{:02X}{:02X}&", self.b, self.g, self.r)
    }

    /// Format as SSA decimal string (signed 32-bit or unsigned matching upstream `std::to_string((a<<24)+(b<<16)+(g<<8)+r)`).
    pub fn ssa_formatted(self) -> String {
        // Upstream C++ computes `(int)((a << 24) + (b << 16) + (g << 8) + r)` on 32-bit int.
        // Wait: in C++, `unsigned char` promotes to `int`; `(a << 24)` wraps in signed 32-bit if a >= 128,
        // or as `i32` via wrapping addition. Let's match exact C++ 32-bit signed `int` value.
        let val = self.to_abgr() as i32;
        val.to_string()
    }

    /// Format as CSS hex: `#RRGGBB` or `#RRGGBBAA` if `rgba` is true.
    pub fn hex_formatted(self, rgba: bool) -> String {
        if rgba {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        } else {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        }
    }

    /// Format as `rgb(r, g, b)` when `a == 0`, or `rgba(r, g, b, a)` when `a != 0`.
    pub fn rgb_formatted(self) -> String {
        if self.a != 0 {
            format!("rgba({}, {}, {}, {})", self.r, self.g, self.b, self.a)
        } else {
            format!("rgb({}, {}, {})", self.r, self.g, self.b)
        }
    }
}

impl FromStr for Color {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.rgb_formatted())
    }
}

fn is_blank(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

fn trim_blank(s: &str) -> &str {
    s.trim_matches(|c| c == ' ' || c == '\t')
}

fn parse_hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_hex_byte(hi: u8, lo: u8) -> Option<u8> {
    Some((parse_hex_digit(hi)? << 4) | parse_hex_digit(lo)?)
}

fn try_parse_css(s: &str) -> Option<Color> {
    if let Some(rest) = s.strip_prefix('#') {
        let bytes = rest.as_bytes();
        match bytes.len() {
            8 => {
                let r = parse_hex_byte(bytes[0], bytes[1])?;
                let g = parse_hex_byte(bytes[2], bytes[3])?;
                let b = parse_hex_byte(bytes[4], bytes[5])?;
                let a = parse_hex_byte(bytes[6], bytes[7])?;
                return Some(Color::new(r, g, b, a));
            }
            6 => {
                let r = parse_hex_byte(bytes[0], bytes[1])?;
                let g = parse_hex_byte(bytes[2], bytes[3])?;
                let b = parse_hex_byte(bytes[4], bytes[5])?;
                return Some(Color::new(r, g, b, 0));
            }
            3 => {
                let r = parse_hex_digit(bytes[0])?;
                let g = parse_hex_digit(bytes[1])?;
                let b = parse_hex_digit(bytes[2])?;
                return Some(Color::new(r * 17, g * 17, b * 17, 0));
            }
            _ => return None,
        }
    }

    if let Some(inner) = s.strip_prefix("rgb(").and_then(|x| x.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() != 3 {
            return None;
        }
        let r = parse_rgb_component(trim_blank(parts[0]))?;
        let g = parse_rgb_component(trim_blank(parts[1]))?;
        let b = parse_rgb_component(trim_blank(parts[2]))?;
        return Some(Color::new(r, g, b, 0));
    }

    if let Some(inner) = s.strip_prefix("rgba(").and_then(|x| x.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() != 4 {
            return None;
        }
        let r = parse_rgb_component(trim_blank(parts[0]))?;
        let g = parse_rgb_component(trim_blank(parts[1]))?;
        let b = parse_rgb_component(trim_blank(parts[2]))?;
        let a = parse_rgb_component(trim_blank(parts[3]))?;
        return Some(Color::new(r, g, b, a));
    }

    None
}

fn parse_rgb_component(s: &str) -> Option<u8> {
    if s.is_empty() || s.len() > 3 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u8>().ok()
}

fn try_parse_ass_or_ssa(s: &str) -> Option<Color> {
    // Strip trailing blanks only (matching upstream `>> blank >> qi::eoi`)
    let bytes = s.as_bytes();
    let mut end = bytes.len();
    while end > 0 && is_blank(bytes[end - 1]) {
        end -= 1;
    }
    let trimmed_end = &s[..end];
    if trimmed_end.is_empty() {
        return None;
    }

    // 1. Try SSA decimal (signed or unsigned 32-bit integer) FIRST,
    // because decimal numbers of length 6 or 8 are also valid hex.
    if let Some(c) = try_parse_ssa_decimal(trimmed_end) {
        return Some(c);
    }

    // 2. Try ASS hex: optional '&', optional 'H'/'h', 8 or 6 hex digits, optional '&'
    let mut rest = trimmed_end;
    if let Some(r) = rest.strip_prefix('&') {
        rest = r;
    }
    if let Some(r) = rest.strip_prefix('H').or_else(|| rest.strip_prefix('h')) {
        rest = r;
    }
    if let Some(r) = rest.strip_suffix('&') {
        rest = r;
    }

    if (rest.len() == 8 || rest.len() == 6) && rest.bytes().all(|b| b.is_ascii_hexdigit()) {
        let abgr = u32::from_str_radix(rest, 16).ok()?;
        return Some(Color::from_abgr(abgr));
    }

    None
}

fn try_parse_ssa_decimal(s: &str) -> Option<Color> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let digits = if bytes[0] == b'+' || bytes[0] == b'-' {
        &s[1..]
    } else {
        s
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if let Ok(v) = s.parse::<i32>() {
        return Some(Color::from_abgr(v as u32));
    }
    if let Ok(v) = s.parse::<u32>() {
        return Some(Color::from_abgr(v));
    }
    None
}

#[inline]
fn clip_colorval(val: i32) -> u8 {
    val.clamp(0, 255) as u8
}

/// Convert HSL (0..255 Aegisub scale) to RGB (0..255).
///
/// Exact port of `hsl_to_rgb` from `src/colorspace.cpp`.
pub fn hsl_to_rgb(h: i32, s: i32, l: i32) -> (u8, u8, u8) {
    if s == 0 {
        let g = clip_colorval(l);
        return (g, g, g);
    }

    if l == 128 && s == 255 {
        match h {
            0 | 255 => return (255, 0, 0),
            43 => return (255, 255, 0),
            85 => return (0, 255, 0),
            128 => return (0, 255, 255),
            171 => return (0, 0, 255),
            213 => return (255, 0, 255),
            _ => {}
        }
    }

    let hf = h as f32 / 255.0_f32;
    let sf = s as f32 / 255.0_f32;
    let lf = l as f32 / 255.0_f32;

    let temp2 = if lf < 0.5_f32 {
        lf * (1.0_f32 + sf)
    } else {
        lf + sf - lf * sf
    };
    let temp1 = 2.0_f32 * lf - temp2;

    let mut temp3 = [hf + 1.0_f32 / 3.0_f32, hf, hf - 1.0_f32 / 3.0_f32];
    if temp3[0] > 1.0_f32 {
        temp3[0] -= 1.0_f32;
    }
    if temp3[2] < 0.0_f32 {
        temp3[2] += 1.0_f32;
    }

    let chan = |t: f32| -> f32 {
        if 6.0_f32 * t < 1.0_f32 {
            temp1 + (temp2 - temp1) * 6.0_f32 * t
        } else if 2.0_f32 * t < 1.0_f32 {
            temp2
        } else if 3.0_f32 * t < 2.0_f32 {
            temp1 + (temp2 - temp1) * ((2.0_f32 / 3.0_f32) - t) * 6.0_f32
        } else {
            temp1
        }
    };

    let r = clip_colorval((chan(temp3[0]) * 255.0_f32) as i32);
    let g = clip_colorval((chan(temp3[1]) * 255.0_f32) as i32);
    let b = clip_colorval((chan(temp3[2]) * 255.0_f32) as i32);
    (r, g, b)
}

/// Convert HSV (0..255 Aegisub scale) to RGB (0..255).
///
/// Exact port of `hsv_to_rgb` from `src/colorspace.cpp`.
pub fn hsv_to_rgb(h: i32, s: i32, v: i32) -> (u8, u8, u8) {
    if s == 255 {
        let vc = clip_colorval(v);
        match h {
            0 | 255 => return (vc, 0, 0),
            43 => return (vc, vc, 0),
            85 => return (0, vc, 0),
            128 => return (0, vc, vc),
            171 => return (0, 0, vc),
            213 => return (vc, 0, vc),
            _ => {}
        }
    }

    if s == 0 {
        let vc = clip_colorval(v);
        return (vc, vc, vc);
    }

    let hu = (h.max(0) as u32) * 360;
    let su = (clip_colorval(s) as u32) * 256;
    let vu = (clip_colorval(v) as u32) * 256;

    let hi = hu / 60 / 256;
    let f = hu / 60 - hi * 256;
    let p = vu * (65535 - su) / 65536;
    let q = vu * (65535 - (f * su) / 256) / 65536;
    let t = vu * (65535 - ((255_u32.saturating_sub(f)) * su) / 256) / 65536;

    let (r, g, b) = match hi {
        0 => (vu, t, p),
        1 => (q, vu, p),
        2 => (p, vu, t),
        3 => (p, q, vu),
        4 => (t, p, vu),
        _ => (vu, p, q),
    };

    (
        clip_colorval((r / 256) as i32),
        clip_colorval((g / 256) as i32),
        clip_colorval((b / 256) as i32),
    )
}

/// Convert RGB (0..255) to HSL (0..255 Aegisub scale).
///
/// Exact port of `rgb_to_hsl` from `src/colorspace.cpp`.
pub fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let rf = r as f32 / 255.0_f32;
    let gf = g as f32 / 255.0_f32;
    let bf = b as f32 / 255.0_f32;

    let maxrgb = rf.max(gf.max(bf));
    let minrgb = rf.min(gf.min(bf));

    let l = (minrgb + maxrgb) / 2.0_f32;
    let (mut h, s) = if minrgb == maxrgb {
        (0.0_f32, 0.0_f32)
    } else {
        let s = if l < 0.5_f32 {
            (maxrgb - minrgb) / (maxrgb + minrgb)
        } else {
            (maxrgb - minrgb) / (2.0_f32 - maxrgb - minrgb)
        };
        let h = if rf == maxrgb {
            (gf - bf) / (maxrgb - minrgb)
        } else if gf == maxrgb {
            (bf - rf) / (maxrgb - minrgb) + 2.0_f32
        } else {
            (rf - gf) / (maxrgb - minrgb) + 4.0_f32
        };
        (h, s)
    };

    if h < 0.0_f32 {
        h += 6.0_f32;
    }
    if h >= 6.0_f32 {
        h -= 6.0_f32;
    }

    (
        clip_colorval((h * 256.0_f32 / 6.0_f32) as i32),
        clip_colorval((s * 255.0_f32) as i32),
        clip_colorval((l * 255.0_f32) as i32),
    )
}

/// Convert RGB (0..255) to HSV (0..255 Aegisub scale).
///
/// Exact port of `rgb_to_hsv` from `src/colorspace.cpp`.
pub fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    let rf = r as f32 / 255.0_f32;
    let gf = g as f32 / 255.0_f32;
    let bf = b as f32 / 255.0_f32;

    let maxrgb = rf.max(gf.max(bf));
    let minrgb = rf.min(gf.min(bf));

    let v = maxrgb;
    let s = if maxrgb < 0.001_f32 {
        1.0_f32
    } else {
        (maxrgb - minrgb) / maxrgb
    };

    let mut h = if minrgb == maxrgb {
        0.0_f32
    } else if maxrgb == rf {
        (gf - bf) / (maxrgb - minrgb)
    } else if maxrgb == gf {
        (bf - rf) / (maxrgb - minrgb) + 2.0_f32
    } else {
        (rf - gf) / (maxrgb - minrgb) + 4.0_f32
    };

    if h < 0.0_f32 {
        h += 6.0_f32;
    }
    if h >= 6.0_f32 {
        h -= 6.0_f32;
    }

    (
        clip_colorval((h * 256.0_f32 / 6.0_f32) as i32),
        clip_colorval((s * 255.0_f32) as i32),
        clip_colorval((v * 255.0_f32) as i32),
    )
}

/// Convert HSV (0..255) directly to HSL (0..255).
pub fn hsv_to_hsl(h: i32, s: i32, v: i32) -> (u8, u8, u8) {
    let p = v * (255 - s);
    let ol = clip_colorval((p + v * 255) / 255 / 2);
    let os = if ol == 0 {
        clip_colorval(s)
    } else if ol <= 128 {
        clip_colorval((v * 255 - p) / (2 * ol as i32))
    } else {
        clip_colorval((v * 255 - p) / (511 - 2 * ol as i32))
    };
    (clip_colorval(h), os, ol)
}

/// Convert HSL (0..255) directly to HSV (0..255).
pub fn hsl_to_hsv(h: i32, s: i32, l: i32) -> (u8, u8, u8) {
    if s == 0 {
        return (clip_colorval(h), 0, clip_colorval(l));
    }
    if l < 128 {
        let ov = l * (255 + s) / 255;
        let os = 2 * 255 * s / (255 + s);
        (clip_colorval(h), clip_colorval(os), clip_colorval(ov))
    } else {
        let denom = l * 255 + s * 255 - l * s;
        let ov = denom / 255;
        let os = if denom == 0 {
            0
        } else {
            2 * 255 * s * (255 - l) / denom
        };
        (clip_colorval(h), clip_colorval(os), clip_colorval(ov))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_parse_css() {
        assert_eq!(Color::parse("#123").unwrap(), Color::new(0x11, 0x22, 0x33, 0));
        assert_eq!(Color::parse("#123456").unwrap(), Color::new(0x12, 0x34, 0x56, 0));
        assert_eq!(Color::parse("#12345678").unwrap(), Color::new(0x12, 0x34, 0x56, 0x78));
        assert_eq!(Color::parse("rgb(10, 20, 30)").unwrap(), Color::new(10, 20, 30, 0));
        assert_eq!(Color::parse("rgba(10, 20, 30, 40)").unwrap(), Color::new(10, 20, 30, 40));
        assert!(Color::parse("rgb(256, 0, 0)").is_err());
        assert!(Color::parse("").is_err());
    }

    #[test]
    fn color_parse_ass_and_ssa() {
        assert_eq!(Color::parse("&H00112233").unwrap(), Color::new(0x33, 0x22, 0x11, 0x00));
        assert_eq!(Color::parse("&H112233&").unwrap(), Color::new(0x33, 0x22, 0x11, 0x00));
        assert_eq!(Color::parse("&h44112233").unwrap(), Color::new(0x33, 0x22, 0x11, 0x44));
        assert_eq!(Color::parse("H112233").unwrap(), Color::new(0x33, 0x22, 0x11, 0x00));
        // Decimal comes before hex: 112233 decimal = 0x0001B669 -> r=0x69, g=0xB6, b=0x01, a=0
        assert_eq!(Color::parse("112233").unwrap(), Color::from_abgr(112233));
        // Signed negative SSA decimal
        assert_eq!(Color::parse("-1").unwrap(), Color::new(255, 255, 255, 255));
        assert_eq!(Color::parse("4294967295").unwrap(), Color::new(255, 255, 255, 255));
    }

    #[test]
    fn color_formatting() {
        let c = Color::new(0x12, 0x34, 0x56, 0x78);
        assert_eq!(c.ass_style_formatted(), "&H78563412");
        assert_eq!(c.ass_override_formatted(), "&H563412&");
        assert_eq!(c.hex_formatted(false), "#123456");
        assert_eq!(c.hex_formatted(true), "#12345678");
        assert_eq!(c.rgb_formatted(), "rgba(18, 52, 86, 120)");
        assert_eq!(Color::rgb(18, 52, 86).rgb_formatted(), "rgb(18, 52, 86)");
        assert_eq!(Color::parse(&c.ssa_formatted()).unwrap(), c);
    }

    #[test]
    fn hsl_hsv_conversions() {
        // Pure primary colors
        assert_eq!(hsl_to_rgb(0, 255, 128), (255, 0, 0));
        assert_eq!(hsl_to_rgb(85, 255, 128), (0, 255, 0));
        assert_eq!(hsl_to_rgb(171, 255, 128), (0, 0, 255));
        assert_eq!(hsv_to_rgb(0, 255, 255), (255, 0, 0));
        assert_eq!(hsv_to_rgb(128, 255, 200), (0, 200, 200));

        let (h, s, l) = rgb_to_hsl(255, 0, 0);
        assert_eq!((h, s, l), (0, 255, 127));
        let (h, s, v) = rgb_to_hsv(0, 255, 0);
        assert_eq!((h, s, v), (85, 255, 255));

        // Greyscale
        assert_eq!(rgb_to_hsl(120, 120, 120), (0, 0, 120));
        assert_eq!(hsl_to_rgb(100, 0, 120), (120, 120, 120));
        assert_eq!(hsv_to_rgb(100, 0, 120), (120, 120, 120));
    }
}
