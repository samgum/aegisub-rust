//! ASS/SSA style definitions and `.sty` style catalog storage.
//!
//! Faithful port of `src/ass_style.h`, `src/ass_style.cpp`, `src/ass_style_storage.h`,
//! and `src/ass_style_storage.cpp`.

use std::fs;
use std::path::{Path, PathBuf};

use aegisub_core::color::Color;
use serde::{Deserialize, Serialize};

use crate::attachment::AssEntryGroup;
use crate::file::AssFile;
use crate::{Error, Result};

/// Format a floating-point value similarly to C `printf("%g", val)` (6 significant digits,
/// stripping trailing zeros and trailing decimal point).
pub(crate) fn format_c_g(val: f64) -> String {
    let v = if val == 0.0 { 0.0 } else { val };
    if !v.is_finite() {
        return "0".to_string();
    }
    if v == 0.0 {
        return "0".to_string();
    }
    let abs = v.abs();
    let exp = abs.log10().floor() as i32;
    let mut s = if exp < -4 || exp >= 6 {
        // Scientific notation with 5 fractional digits (6 significant digits total)
        let sci = format!("{:.5e}", v);
        if let Some((mant, ex)) = sci.split_once('e') {
            let mut m = mant.to_string();
            if m.contains('.') {
                while m.ends_with('0') {
                    m.pop();
                }
                if m.ends_with('.') {
                    m.pop();
                }
            }
            let e_num: i32 = ex.parse().unwrap_or(0);
            format!("{}e{:+03}", m, e_num)
        } else {
            sci
        }
    } else {
        let prec = (5 - exp).max(0) as usize;
        let mut f = format!("{:.prec$}", v, prec = prec);
        if f.contains('.') {
            while f.ends_with('0') {
                f.pop();
            }
            if f.ends_with('.') {
                f.pop();
            }
        }
        f
    };
    if s == "-0" {
        s = "0".to_string();
    }
    s
}

/// ASS/SSA style definition (`[V4+ Styles]` / `[V4 Styles]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssStyle {
    /// Name of the style (case-insensitively unique within a file; commas escaped to `;`).
    pub name: String,
    /// Font face name (commas escaped to `;`).
    pub font: String,
    /// Font size in script pixels.
    pub fontsize: f64,

    /// Default text color.
    pub primary: Color,
    /// Secondary (karaoke pre-highlight) color.
    pub secondary: Color,
    /// Outline color.
    pub outline: Color,
    /// Shadow / back color.
    pub shadow: Color,

    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,

    /// Font X scale (100.0 = 100%).
    pub scalex: f64,
    /// Font Y scale (100.0 = 100%).
    pub scaley: f64,
    /// Additional inter-character spacing in pixels.
    pub spacing: f64,
    /// Counterclockwise Z rotation in degrees.
    pub angle: f64,
    /// Border style (`1` = outline+shadow, `3` = opaque box, `4` = libass shadow box).
    pub borderstyle: i32,
    /// Outline width in pixels.
    pub outline_w: f64,
    /// Shadow distance in pixels.
    pub shadow_w: f64,
    /// ASS numpad alignment (`1..=9`).
    pub alignment: i32,
    /// Margins: `[Left, Right, Vertical]`, clamped to `[-9999, 99999]`.
    pub margin: [i32; 3],
    /// ASS font encoding (`1` = Default).
    pub encoding: i32,

    /// Cached serialized ASS `Style: ...` line.
    data: String,
}

impl Default for AssStyle {
    fn default() -> Self {
        let mut s = Self {
            name: "Default".to_string(),
            font: "Arial".to_string(),
            fontsize: 48.0,
            primary: Color::rgb(255, 255, 255),
            secondary: Color::rgb(255, 0, 0),
            outline: Color::rgb(0, 0, 0),
            shadow: Color::rgb(0, 0, 0),
            bold: false,
            italic: false,
            underline: false,
            strikeout: false,
            scalex: 100.0,
            scaley: 100.0,
            spacing: 0.0,
            angle: 0.0,
            borderstyle: 1,
            outline_w: 2.0,
            shadow_w: 2.0,
            alignment: 2,
            margin: [10, 10, 10],
            encoding: 1,
            data: String::new(),
        };
        s.update_data();
        s
    }
}

struct StyleFieldParser<'a> {
    fields: std::vec::IntoIter<&'a str>,
}

impl<'a> StyleFieldParser<'a> {
    fn new(raw: &'a str) -> Result<Self> {
        let colon = raw
            .find(':')
            .ok_or_else(|| Error::StyleParse("Malformed style: missing ':'".into()))?;
        let rest = &raw[colon + 1..];
        let parts: Vec<&'a str> = rest.split(',').collect();
        Ok(Self {
            fields: parts.into_iter(),
        })
    }

    fn next_tok(&mut self) -> Result<&'a str> {
        self.fields
            .next()
            .map(str::trim)
            .ok_or_else(|| Error::StyleParse("Malformed style: not enough fields".into()))
    }

    fn check_done(&mut self) -> Result<()> {
        if self.fields.next().is_some() {
            return Err(Error::StyleParse(
                "Malformed style: too many fields".into(),
            ));
        }
        Ok(())
    }

    fn next_str(&mut self) -> Result<String> {
        Ok(self.next_tok()?.to_string())
    }

    fn next_color(&mut self) -> Result<Color> {
        let tok = self.next_tok()?;
        // Upstream agi::Color constructor from string_view defaults to black (0,0,0,0) on parse failure?
        // Wait: in upstream AssStyle::parser::next_color(), `return next_tok();` calls `agi::Color(string_view)`,
        // which parses if valid and otherwise stays default black (0,0,0,0).
        // Let's parse strictly if valid, and fall back to Color::default() only if empty; wait:
        // let's match upstream: `Color::parse(tok).unwrap_or_default()`.
        Ok(Color::parse(tok).unwrap_or_default())
    }

    fn next_int(&mut self) -> Result<i32> {
        let tok = self.next_tok()?;
        tok.parse::<i32>()
            .map_err(|_| Error::StyleParse(format!("Malformed style: bad int field '{tok}'")))
    }

    fn next_double(&mut self) -> Result<f64> {
        let tok = self.next_tok()?;
        tok.parse::<f64>()
            .map_err(|_| Error::StyleParse(format!("Malformed style: bad double field '{tok}'")))
    }

    fn skip_token(&mut self) {
        let _ = self.fields.next();
    }
}

impl AssStyle {
    /// Parse an ASS v4+ (`version != 0`) or SSA v4 (`version == 0`) style line.
    pub fn parse(raw: &str, version: i32) -> Result<Self> {
        let mut p = StyleFieldParser::new(raw)?;

        let name = p.next_str()?;
        let font = p.next_str()?;
        let fontsize = p.next_double()?;

        let (primary, secondary, outline, shadow) = if version != 0 {
            (
                p.next_color()?,
                p.next_color()?,
                p.next_color()?,
                p.next_color()?,
            )
        } else {
            let primary = p.next_color()?;
            let secondary = p.next_color()?;
            // Skip tertiary color
            p.skip_token();
            // Read shadow/outline color
            let outline = p.next_color()?;
            (primary, secondary, outline, outline)
        };

        let bold = p.next_int()? != 0;
        let italic = p.next_int()? != 0;

        let (underline, strikeout, scalex, scaley, spacing, angle) = if version != 0 {
            (
                p.next_int()? != 0,
                p.next_int()? != 0,
                p.next_double()?,
                p.next_double()?,
                p.next_double()?,
                p.next_double()?,
            )
        } else {
            (false, false, 100.0, 100.0, 0.0, 0.0)
        };

        let borderstyle = p.next_int()?;
        let outline_w = p.next_double()?;
        let shadow_w = p.next_double()?;
        let mut alignment = p.next_int()?;
        if version == 0 {
            alignment = Self::ssa_to_ass_alignment(alignment);
        }

        let margin = [
            p.next_int()?.clamp(-9999, 99999),
            p.next_int()?.clamp(-9999, 99999),
            p.next_int()?.clamp(-9999, 99999),
        ];

        // Skip alpha level in SSA v4
        if version == 0 {
            p.skip_token();
        }

        let encoding = p.next_int()?;
        p.check_done()?;

        let mut style = Self {
            name,
            font,
            fontsize,
            primary,
            secondary,
            outline,
            shadow,
            bold,
            italic,
            underline,
            strikeout,
            scalex,
            scaley,
            spacing,
            angle,
            borderstyle,
            outline_w,
            shadow_w,
            alignment,
            margin,
            encoding,
            data: String::new(),
        };
        style.update_data();
        Ok(style)
    }

    /// Parse an ASS v4+ style line (`version = 1`).
    pub fn parse_ass(raw: &str) -> Result<Self> {
        Self::parse(raw, 1)
    }

    /// Parse an SSA v4 style line (`version = 0`).
    pub fn parse_ssa(raw: &str) -> Result<Self> {
        Self::parse(raw, 0)
    }

    /// Sanitize commas in `name` and `font` (`',' -> ';'`) and regenerate the cached ASS line.
    pub fn update_data(&mut self) {
        if self.name.contains(',') {
            self.name = self.name.replace(',', ";");
        }
        if self.font.contains(',') {
            self.font = self.font.replace(',', ";");
        }
        for m in &mut self.margin {
            *m = (*m).clamp(-9999, 99999);
        }

        self.data = format!(
            "Style: {},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            self.name,
            self.font,
            format_c_g(self.fontsize),
            self.primary.ass_style_formatted(),
            self.secondary.ass_style_formatted(),
            self.outline.ass_style_formatted(),
            self.shadow.ass_style_formatted(),
            if self.bold { -1 } else { 0 },
            if self.italic { -1 } else { 0 },
            if self.underline { -1 } else { 0 },
            if self.strikeout { -1 } else { 0 },
            format_c_g(self.scalex),
            format_c_g(self.scaley),
            format_c_g(self.spacing),
            format_c_g(self.angle),
            self.borderstyle,
            format_c_g(self.outline_w),
            format_c_g(self.shadow_w),
            self.alignment,
            self.margin[0],
            self.margin[1],
            self.margin[2],
            self.encoding,
        );
    }

    /// Return the serialized ASS v4+ `Style: ...` line.
    #[inline]
    pub fn get_entry_data(&self) -> &str {
        &self.data
    }

    /// Serialize this style as an SSA v4 `Style: ...` line.
    pub fn to_ssa_line(&self) -> String {
        let name = self.name.replace(',', ";");
        let font = self.font.replace(',', ";");
        format!(
            "Style: {},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            name,
            font,
            format_c_g(self.fontsize),
            self.primary.ssa_formatted(),
            self.secondary.ssa_formatted(),
            self.outline.ssa_formatted(),
            self.shadow.ssa_formatted(),
            if self.bold { -1 } else { 0 },
            if self.italic { -1 } else { 0 },
            self.borderstyle,
            format_c_g(self.outline_w),
            format_c_g(self.shadow_w),
            Self::ass_to_ssa_alignment(self.alignment),
            self.margin[0].clamp(-9999, 99999),
            self.margin[1].clamp(-9999, 99999),
            self.margin[2].clamp(-9999, 99999),
            0, // AlphaLevel
            self.encoding,
        )
    }

    /// Return `AssEntryGroup::Style`.
    #[inline]
    pub const fn group(&self) -> AssEntryGroup {
        AssEntryGroup::Style
    }

    /// Convert an ASS alignment (`1..=9`) to the equivalent SSA alignment.
    pub const fn ass_to_ssa_alignment(ass_align: i32) -> i32 {
        match ass_align {
            1 => 1,
            2 => 2,
            3 => 3,
            4 => 9,
            5 => 10,
            6 => 11,
            7 => 5,
            8 => 6,
            9 => 7,
            _ => 2,
        }
    }

    /// Convert an SSA alignment (`1,2,3,5,6,7,9,10,11`) to the equivalent ASS alignment.
    pub const fn ssa_to_ass_alignment(ssa_align: i32) -> i32 {
        match ssa_align {
            1 => 1,
            2 => 2,
            3 => 3,
            5 => 7,
            6 => 8,
            7 => 9,
            9 => 4,
            10 => 5,
            11 => 6,
            _ => 2,
        }
    }

    /// Standard ASS font encoding table `(id, label)` matching upstream `AssStyle::GetEncodings`.
    pub const fn encodings() -> &'static [(i32, &'static str)] {
        &[
            (-1, "Auto-detect base direction (libass only)"),
            (0, "ANSI"),
            (1, "Default"),
            (2, "Symbol"),
            (77, "Mac"),
            (128, "Shift_JIS"),
            (129, "Hangeul"),
            (130, "Johab"),
            (134, "GB2312"),
            (136, "Chinese BIG5"),
            (161, "Greek"),
            (162, "Turkish"),
            (163, "Vietnamese"),
            (177, "Hebrew"),
            (178, "Arabic"),
            (186, "Baltic"),
            (204, "Russian"),
            (222, "Thai"),
            (238, "East European"),
            (255, "OEM"),
        ]
    }
}

/// Persistent `.sty` style catalog storage.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssStyleStorage {
    pub file: PathBuf,
    pub styles: Vec<AssStyle>,
}

impl AssStyleStorage {
    /// Create a new empty `AssStyleStorage`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all styles in memory.
    pub fn clear(&mut self) {
        self.styles.clear();
    }

    /// Append a style to the storage.
    pub fn push(&mut self, style: AssStyle) {
        self.styles.push(style);
    }

    /// Delete the style at `idx` if within bounds.
    pub fn delete(&mut self, idx: usize) {
        if idx < self.styles.len() {
            self.styles.remove(idx);
        }
    }

    /// Return the names of all styles in this storage.
    pub fn get_names(&self) -> Vec<String> {
        self.styles.iter().map(|s| s.name.clone()).collect()
    }

    /// Look up a style by name (ASCII case-insensitive, matching upstream `boost::iequals`).
    pub fn get_style(&self, name: &str) -> Option<&AssStyle> {
        self.styles
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Mutable lookup by name (ASCII case-insensitive).
    pub fn get_style_mut(&mut self, name: &str) -> Option<&mut AssStyle> {
        self.styles
            .iter_mut()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// Save all styles to `self.file` with a UTF-8 BOM (`\xEF\xBB\xBF`), creating parent
    /// directories if needed.
    pub fn save(&self) -> Result<()> {
        if self.file.as_os_str().is_empty() {
            return Ok(());
        }
        if let Some(parent) = self.file.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let mut out = String::from("\u{FEFF}");
        for style in &self.styles {
            out.push_str(style.get_entry_data());
            out.push('\n');
        }
        fs::write(&self.file, out.as_bytes())?;
        Ok(())
    }

    /// Save all styles to `path` and update `self.file`.
    pub fn save_to(&mut self, path: impl Into<PathBuf>) -> Result<()> {
        self.file = path.into();
        self.save()
    }

    /// Load styles from a `.sty` file. Missing files are treated as an empty catalog
    /// (matching upstream), and malformed lines are skipped.
    pub fn load(&mut self, filename: impl Into<PathBuf>) -> Result<()> {
        self.file = filename.into();
        self.styles.clear();

        let content = match fs::read_to_string(&self.file) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(Error::Io(e)),
        };

        let content = content.strip_prefix('\u{FEFF}').unwrap_or(&content);
        for line in content.lines() {
            let trimmed = line.trim_end_matches('\r');
            if let Ok(style) = AssStyle::parse_ass(trimmed) {
                self.styles.push(style);
            }
        }
        Ok(())
    }

    /// Replace matching styles (case-insensitive) in `file` with copies from this storage,
    /// appending any new styles.
    pub fn replace_into_file(&self, file: &mut AssFile) {
        for s in &self.styles {
            file.styles
                .retain(|existing| !existing.name.eq_ignore_ascii_case(&s.name));
            file.styles.push(s.clone());
        }
    }

    /// List available `.sty` catalog names in `catalog_dir`.
    pub fn list_catalogs(catalog_dir: &Path) -> Vec<String> {
        let mut names = Vec::new();
        let Ok(entries) = fs::read_dir(catalog_dir) else {
            return names;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("sty"))
            {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    names.push(stem.to_string());
                }
            }
        }
        names.sort();
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_style_and_roundtrip() {
        let s = AssStyle::default();
        assert_eq!(s.name, "Default");
        assert_eq!(s.font, "Arial");
        assert_eq!(s.fontsize, 48.0);
        assert_eq!(s.margin, [10, 10, 10]);
        assert_eq!(
            s.get_entry_data(),
            "Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1"
        );

        let parsed = AssStyle::parse_ass(s.get_entry_data()).unwrap();
        assert_eq!(parsed, s);
    }

    #[test]
    fn ssa_v4_style_parse_and_alignment_conversion() {
        for ass in 1..=9 {
            let ssa = AssStyle::ass_to_ssa_alignment(ass);
            assert_eq!(AssStyle::ssa_to_ass_alignment(ssa), ass);
        }
        assert_eq!(AssStyle::ass_to_ssa_alignment(99), 2);
        assert_eq!(AssStyle::ssa_to_ass_alignment(99), 2);

        // SSA v4 line: 18 fields after "Style:"
        // Name, Fontname, Fontsize, Primary, Secondary, Tertiary, Back, Bold, Italic,
        // BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, AlphaLevel, Encoding
        let ssa_line = "Style: Main,Tahoma,24,16777215,65535,0,0,-1,0,1,2,1,6,20,30,40,0,1";
        let style = AssStyle::parse_ssa(ssa_line).unwrap();
        assert_eq!(style.name, "Main");
        assert_eq!(style.font, "Tahoma");
        assert_eq!(style.fontsize, 24.0);
        assert_eq!(style.primary, Color::rgb(255, 255, 255));
        assert!(style.bold);
        assert!(!style.italic);
        assert!(!style.underline);
        assert_eq!(style.scalex, 100.0);
        assert_eq!(style.alignment, 8); // SSA 6 -> ASS 8 (top-center)
        assert_eq!(style.margin, [20, 30, 40]);
    }

    #[test]
    fn comma_escaping_and_margin_clamping() {
        let mut s = AssStyle::default();
        s.name = "My,Style".to_string();
        s.font = "Font,Face".to_string();
        s.margin = [-50000, 123456, 50];
        s.bold = true;
        s.italic = true;
        s.update_data();

        assert_eq!(s.name, "My;Style");
        assert_eq!(s.font, "Font;Face");
        assert_eq!(s.margin, [-9999, 99999, 50]);
        assert!(s.get_entry_data().contains(",-1,-1,0,0,"));
        assert!(s.get_entry_data().contains(",-9999,99999,50,1"));
    }

    #[test]
    fn style_storage_bom_and_replace() {
        let dir = tempfile::tempdir().unwrap();
        let sty_path = dir.path().join("catalog.sty");

        let mut storage = AssStyleStorage::new();
        let mut s1 = AssStyle::default();
        s1.name = "Sign".to_string();
        s1.fontsize = 36.0;
        s1.update_data();
        storage.push(s1.clone());
        storage.save_to(&sty_path).unwrap();

        let raw_bytes = fs::read(&sty_path).unwrap();
        assert!(raw_bytes.starts_with(&[0xEF, 0xBB, 0xBF]));

        let mut loaded = AssStyleStorage::new();
        loaded.load(&sty_path).unwrap();
        assert_eq!(loaded.styles.len(), 1);
        assert!(loaded.get_style("sign").is_some());
        assert_eq!(loaded.get_style("SIGN").unwrap().fontsize, 36.0);

        let mut file = AssFile::new();
        file.load_default(false);
        loaded.replace_into_file(&mut file);
        assert!(file.get_style("sign").is_some());
        assert_eq!(file.styles.len(), 2);
    }
}
