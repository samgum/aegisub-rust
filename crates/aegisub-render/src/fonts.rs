//! Cross-platform font enumeration (`FontFileLister`) and Fonts Collector (`collect_fonts`).
//!
//! Faithful port of upstream `src/font_file_lister.cpp` and `src/dialog_fonts_collector.cpp`,
//! backed by `fontdb` (Windows, macOS, Linux, and Android `/system/fonts`) and `zip`.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use ab_glyph::{Font, FontVec, GlyphId};
use aegisub_ass::{AssDialogueBlock, AssFile};
use fontdb::{Database, Source, Style as FontStyle};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::{RenderError, Result};

/// Threshold (32 MiB) above which Matroska attachment players may fail to load all fonts.
const MKV_FONT_SIZE_WARNING_BYTES: u64 = 32 * 1024 * 1024;

/// Metadata for a discovered font face on disk.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct FontInfo {
    /// Font family name.
    pub family: String,
    /// Path to the font file on disk.
    pub path: PathBuf,
    /// Whether this face is bold (weight >= 600).
    pub bold: bool,
    /// Whether this face is italic or oblique.
    pub italic: bool,
    /// Face index inside a `.ttc` / TrueType collection (`0` for single-face fonts).
    pub index: u32,
}

/// Result of looking up a font family + style + character coverage in [`FontFileLister`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontMatchResult {
    /// Matched font face(s) on disk.
    pub fonts: Vec<FontInfo>,
    /// `true` if bold was requested but only a non-bold face was available.
    pub fake_bold: bool,
    /// `true` if italic was requested but only a non-italic face was available.
    pub fake_italic: bool,
    /// Characters requested that were missing from the matched font's cmap.
    pub missing_chars: Vec<char>,
}

/// Cross-platform system & custom font file lister backed by `fontdb`.
pub struct FontFileLister {
    db: Database,
    extra_fonts: Vec<FontInfo>,
}

impl Default for FontFileLister {
    fn default() -> Self {
        Self::new()
    }
}

impl FontFileLister {
    /// Create a lister populated with all system fonts on Windows, macOS, Linux, or Android.
    pub fn new() -> Self {
        let mut db = Database::new();
        db.load_system_fonts();
        #[cfg(target_os = "android")]
        if db.is_empty() {
            db.load_fonts_dir("/system/fonts");
            db.load_fonts_dir("/product/fonts");
        }
        Self {
            db,
            extra_fonts: Vec::new(),
        }
    }

    /// Create an empty lister without scanning OS font directories.
    pub fn empty() -> Self {
        Self {
            db: Database::new(),
            extra_fonts: Vec::new(),
        }
    }

    /// Scan and add all font files from a directory.
    pub fn load_fonts_dir(&mut self, dir: impl AsRef<Path>) {
        self.db.load_fonts_dir(dir);
    }

    /// Load a single font file from disk into the `fontdb` index.
    pub fn load_font_file(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.db.load_font_file(path)?;
        Ok(())
    }

    /// Register a [`FontInfo`] entry directly (useful for custom catalogs and tests).
    pub fn register_font(&mut self, info: FontInfo) {
        self.extra_fonts.push(info);
    }

    /// Return all discovered font faces with backing filesystem paths.
    pub fn list_fonts(&self) -> Vec<FontInfo> {
        let mut seen = BTreeSet::new();
        for face in self.db.faces() {
            let Some(path) = source_path(&face.source) else {
                continue;
            };
            let bold = face.weight.0 >= 600;
            let italic = matches!(face.style, FontStyle::Italic | FontStyle::Oblique);
            if face.families.is_empty() {
                if !face.post_script_name.is_empty() {
                    seen.insert(FontInfo {
                        family: face.post_script_name.clone(),
                        path,
                        bold,
                        italic,
                        index: face.index,
                    });
                }
            } else {
                for (fam, _) in &face.families {
                    seen.insert(FontInfo {
                        family: fam.clone(),
                        path: path.clone(),
                        bold,
                        italic,
                        index: face.index,
                    });
                }
            }
        }

        for extra in &self.extra_fonts {
            seen.insert(extra.clone());
        }

        seen.into_iter().collect()
    }

    /// Find the best matching font face for `(family, bold, italic)` and verify glyph coverage
    /// for `chars` when the font file is readable as TrueType/OpenType.
    pub fn find_font(
        &self,
        family: &str,
        bold: bool,
        italic: bool,
        chars: &[char],
    ) -> FontMatchResult {
        let target = family.trim();
        if target.is_empty() {
            return FontMatchResult::default();
        }

        let mut candidates: Vec<(FontInfo, Option<fontdb::ID>)> = Vec::new();

        for face in self.db.faces() {
            let Some(path) = source_path(&face.source) else {
                continue;
            };
            let family_match = face
                .families
                .iter()
                .any(|(f, _)| f.eq_ignore_ascii_case(target))
                || face.post_script_name.eq_ignore_ascii_case(target);
            if !family_match {
                continue;
            }
            let matched_name = face
                .families
                .iter()
                .find(|(f, _)| f.eq_ignore_ascii_case(target))
                .map(|(f, _)| f.clone())
                .unwrap_or_else(|| target.to_string());
            candidates.push((
                FontInfo {
                    family: matched_name,
                    path,
                    bold: face.weight.0 >= 600,
                    italic: matches!(face.style, FontStyle::Italic | FontStyle::Oblique),
                    index: face.index,
                },
                Some(face.id),
            ));
        }

        for extra in &self.extra_fonts {
            if extra.family.eq_ignore_ascii_case(target) {
                candidates.push((extra.clone(), None));
            }
        }

        if candidates.is_empty() {
            return FontMatchResult::default();
        }

        // Rank candidates: exact bold & italic match (0) -> best fallback (higher score is worse)
        candidates.sort_by_key(|(info, _)| {
            let bold_pen = if info.bold == bold {
                0
            } else if bold && !info.bold {
                1
            } else {
                2
            };
            let italic_pen = if info.italic == italic {
                0
            } else if italic && !info.italic {
                1
            } else {
                2
            };
            (bold_pen * 4 + italic_pen, info.path.clone(), info.index)
        });

        let (best_info, best_id) = candidates.remove(0);
        let fake_bold = bold && !best_info.bold;
        let fake_italic = italic && !best_info.italic;

        let missing_chars = if chars.is_empty() {
            Vec::new()
        } else {
            let font_vec = best_id
                .and_then(|id| {
                    self.db.with_face_data(id, |data, idx| {
                        FontVec::try_from_vec_and_index(data.to_vec(), idx).ok()
                    })?
                })
                .or_else(|| {
                    fs::read(&best_info.path)
                        .ok()
                        .and_then(|bytes| FontVec::try_from_vec_and_index(bytes, best_info.index).ok())
                });

            if let Some(font) = font_vec {
                chars
                    .iter()
                    .copied()
                    .filter(|&c| !c.is_control() && font.glyph_id(c) == GlyphId(0))
                    .collect()
            } else {
                Vec::new()
            }
        };

        FontMatchResult {
            fonts: vec![best_info],
            fake_bold,
            fake_italic,
            missing_chars,
        }
    }
}

fn source_path(source: &Source) -> Option<PathBuf> {
    match source {
        Source::File(p) => Some(p.clone()),
        Source::SharedFile(p, _) => Some(p.clone()),
        Source::Binary(_) => None,
    }
}

// ============================================================================
// Fonts Collector
// ============================================================================

/// Action to execute during [`collect_fonts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FontsCollectorAction {
    /// Only check availability and glyph coverage without copying files.
    CheckOnly,
    /// Copy found font files into `dest_dir`.
    CopyToFolder,
    /// Copy found font files into the subtitle script's folder (`dest_dir`).
    CopyToScriptFolder,
    /// Package found font files into a `.zip` archive at `dest_dir` (or `dest_dir/fonts.zip`).
    ZipArchive,
    /// Symlink found font files into `dest_dir` (falls back to copy on Windows without privileges).
    Symlink,
}

/// Summary report produced by [`collect_fonts`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontsCollectorReport {
    /// Names of missing styles or font families that could not be located.
    pub missing_fonts: Vec<String>,
    /// Unique font faces located on disk.
    pub found_fonts: Vec<FontInfo>,
    /// Destination files (or zip archive path) written on disk.
    pub copied_files: Vec<PathBuf>,
    /// Human-readable chronological log lines (matching upstream Fonts Collector log).
    pub log_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct StyleKey {
    facename: String,
    bold: bool,
    italic: bool,
}

#[derive(Debug, Default)]
struct UsageData {
    styles: Vec<String>,
    lines: Vec<usize>,
    chars: BTreeSet<char>,
    drawing: bool,
}

/// Scan every style and inline `\fn`/`\b`/`\i`/`\r` override tag across all non-comment dialogue
/// lines in `file`, check availability & glyph coverage via `lister`, and execute `action`.
pub fn collect_fonts(
    file: &AssFile,
    lister: &FontFileLister,
    action: FontsCollectorAction,
    dest_dir: Option<&Path>,
) -> Result<FontsCollectorReport> {
    let mut report = FontsCollectorReport::default();
    report.log_lines.push("Parsing file".to_string());

    // Map lowercase style name -> StyleKey
    let mut style_map: HashMap<String, StyleKey> = HashMap::with_capacity(file.styles.len());
    let mut used_styles: BTreeMap<StyleKey, UsageData> = BTreeMap::new();

    for style in &file.styles {
        let key = StyleKey {
            facename: style.font.clone(),
            bold: style.bold,
            italic: style.italic,
        };
        style_map.insert(style.name.to_ascii_lowercase(), key.clone());
        used_styles
            .entry(key)
            .or_default()
            .styles
            .push(style.name.clone());
    }

    let mut missing_set: HashSet<String> = HashSet::new();

    for (idx, line) in file.events.iter().enumerate() {
        let line_num = idx + 1;
        if line.comment {
            continue;
        }

        let Some(base_style) = style_map.get(&line.style.to_ascii_lowercase()).cloned() else {
            report
                .log_lines
                .push(format!("Style '{}' does not exist", line.style));
            if missing_set.insert(format!("Style:{}", line.style)) {
                report.missing_fonts.push(line.style.clone());
            }
            continue;
        };

        let mut current = base_style.clone();
        let mut reset = base_style;
        let mut overridden = false;

        for block in line.parse_tags() {
            match block {
                AssDialogueBlock::Override(ovr) => {
                    for tag in &ovr.tags {
                        if !tag.is_valid() {
                            continue;
                        }
                        match tag.name.as_str() {
                            "\\r" => {
                                let name = tag
                                    .params
                                    .first()
                                    .and_then(|p| p.get_str())
                                    .unwrap_or_default();
                                let trimmed = name.trim();
                                let target_key = if trimmed.is_empty() {
                                    line.style.to_ascii_lowercase()
                                } else {
                                    trimmed.to_ascii_lowercase()
                                };
                                if let Some(s) = style_map.get(&target_key) {
                                    current = s.clone();
                                    reset = s.clone();
                                } else {
                                    current = reset.clone();
                                }
                                overridden = false;
                            }
                            "\\b" => {
                                if let Some(p) = tag.params.first() {
                                    if p.omitted {
                                        current.bold = reset.bold;
                                    } else {
                                        let v = p.get_int(0);
                                        current.bold = v == 1 || v >= 600;
                                    }
                                    overridden = true;
                                }
                            }
                            "\\i" => {
                                if let Some(p) = tag.params.first() {
                                    current.italic = p.get_bool(reset.italic);
                                    overridden = true;
                                }
                            }
                            "\\fn" => {
                                if let Some(p) = tag.params.first() {
                                    let raw = p.get_str().unwrap_or_default();
                                    let trimmed = raw.trim();
                                    if trimmed.is_empty() || trimmed == "0" {
                                        current.facename = reset.facename.clone();
                                    } else {
                                        current.facename = trimmed.to_string();
                                    }
                                    overridden = true;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                AssDialogueBlock::Plain(text) => {
                    if text.is_empty() {
                        continue;
                    }
                    let usage = used_styles.entry(current.clone()).or_default();
                    if overridden && usage.lines.last().copied() != Some(line_num) {
                        usage.lines.push(line_num);
                    }

                    let bytes = text.as_bytes();
                    let mut i = 0usize;
                    while i < bytes.len() {
                        if bytes[i] == b'\\' && i + 1 < bytes.len() {
                            let next = bytes[i + 1];
                            if next == b'N' || next == b'n' {
                                i += 2;
                                continue;
                            }
                            if next == b'h' {
                                usage.chars.insert('\u{00A0}');
                                i += 2;
                                continue;
                            }
                            usage.chars.insert('\\');
                            i += 1;
                            continue;
                        }
                        let ch = text[i..].chars().next().unwrap();
                        usage.chars.insert(ch);
                        i += ch.len_utf8();
                    }
                }
                AssDialogueBlock::Drawing { .. } => {
                    used_styles.entry(current.clone()).or_default().drawing = true;
                }
                AssDialogueBlock::Comment(_) => {}
            }
        }
    }

    report.log_lines.push("Searching for font files".to_string());

    let mut found_paths: HashSet<PathBuf> = HashSet::new();
    let mut missing_glyph_fonts = 0usize;

    for (style_key, usage) in &used_styles {
        if usage.chars.is_empty() && !usage.drawing {
            continue;
        }
        if usage.chars.is_empty() && usage.drawing {
            report.log_lines.push(format!(
                "Font '{}' is used in a drawing, but not in any text.",
                style_key.facename
            ));
        }

        let chars_vec: Vec<char> = usage.chars.iter().copied().collect();
        let res = lister.find_font(
            &style_key.facename,
            style_key.bold,
            style_key.italic,
            &chars_vec,
        );

        if res.fonts.is_empty() {
            report
                .log_lines
                .push(format!("Could not find font '{}'", style_key.facename));
            push_usage_log(&mut report.log_lines, usage);
            if missing_set.insert(style_key.facename.to_ascii_lowercase()) {
                report.missing_fonts.push(style_key.facename.clone());
            }
        } else {
            for font in res.fonts {
                if found_paths.insert(font.path.clone()) {
                    report.log_lines.push(format!(
                        "Found '{}' at '{}'",
                        style_key.facename,
                        font.path.display()
                    ));
                    report.found_fonts.push(font);
                }
            }

            if res.fake_bold {
                report.log_lines.push(format!(
                    "'{}' does not have a bold variant.",
                    style_key.facename
                ));
            }
            if res.fake_italic {
                report.log_lines.push(format!(
                    "'{}' does not have an italic variant.",
                    style_key.facename
                ));
            }
            if !res.missing_chars.is_empty() {
                if res.missing_chars.len() > 50 {
                    report.log_lines.push(format!(
                        "'{}' is missing {} glyphs used.",
                        style_key.facename,
                        res.missing_chars.len()
                    ));
                } else {
                    report.log_lines.push(format!(
                        "'{}' is missing the following glyphs used: {}",
                        style_key.facename,
                        format_missing_chars(&res.missing_chars)
                    ));
                }
                push_usage_log(&mut report.log_lines, usage);
                missing_glyph_fonts += 1;
            } else if res.fake_bold || res.fake_italic {
                push_usage_log(&mut report.log_lines, usage);
            }
        }
    }

    report.log_lines.push("Done".to_string());
    if report.missing_fonts.is_empty() {
        report.log_lines.push("All fonts found.".to_string());
    } else if report.missing_fonts.len() == 1 {
        report
            .log_lines
            .push("One font could not be found.".to_string());
    } else {
        report.log_lines.push(format!(
            "{} fonts could not be found.",
            report.missing_fonts.len()
        ));
    }
    if missing_glyph_fonts > 0 {
        report.log_lines.push(format!(
            "{missing_glyph_fonts} font(s) were found, but were missing glyphs used in the script."
        ));
    }

    if action == FontsCollectorAction::CheckOnly || report.found_fonts.is_empty() {
        return Ok(report);
    }

    let dest = dest_dir.ok_or_else(|| {
        RenderError::InvalidDestination("Destination path is required for this fonts collector action".into())
    })?;

    let mut total_size: u64 = 0;

    match action {
        FontsCollectorAction::CheckOnly => {}
        FontsCollectorAction::CopyToFolder
        | FontsCollectorAction::CopyToScriptFolder
        | FontsCollectorAction::Symlink => {
            if dest.is_file() {
                return Err(RenderError::InvalidDestination(format!(
                    "Destination '{}' is a file, expected a directory",
                    dest.display()
                )));
            }
            fs::create_dir_all(dest)?;

            let op_msg = if action == FontsCollectorAction::Symlink {
                "Symlinking fonts to folder..."
            } else {
                "Copying fonts to folder..."
            };
            report.log_lines.push(op_msg.to_string());

            let mut all_ok = true;
            for font in &report.found_fonts {
                let Some(file_name) = font.path.file_name() else {
                    all_ok = false;
                    continue;
                };
                if let Ok(meta) = fs::metadata(&font.path) {
                    total_size = total_size.saturating_add(meta.len());
                }
                let target = dest.join(file_name);
                if target.exists() {
                    report.log_lines.push(format!(
                        "* {} already exists on destination.",
                        file_name.to_string_lossy()
                    ));
                    continue;
                }

                if action == FontsCollectorAction::Symlink {
                    match create_font_symlink(&font.path, &target) {
                        Ok(true) => {
                            report
                                .log_lines
                                .push(format!("* Symlinked {}.", font.path.display()));
                            report.copied_files.push(target);
                        }
                        Ok(false) => {
                            report
                                .log_lines
                                .push(format!("* Copied {}.", font.path.display()));
                            report.copied_files.push(target);
                        }
                        Err(err) => {
                            report.log_lines.push(format!(
                                "* Failed to symlink {}: {err}",
                                font.path.display()
                            ));
                            all_ok = false;
                        }
                    }
                } else {
                    match fs::copy(&font.path, &target) {
                        Ok(_) => {
                            report
                                .log_lines
                                .push(format!("* Copied {}.", font.path.display()));
                            report.copied_files.push(target);
                        }
                        Err(err) => {
                            report.log_lines.push(format!(
                                "* Failed to copy {}: {err}",
                                font.path.display()
                            ));
                            all_ok = false;
                        }
                    }
                }
            }

            report.log_lines.push(if all_ok {
                "Done. All fonts copied.".to_string()
            } else {
                "Done. Some fonts could not be copied.".to_string()
            });
        }
        FontsCollectorAction::ZipArchive => {
            report
                .log_lines
                .push("Copying fonts to archive...".to_string());

            let zip_path = if dest.is_dir() {
                dest.join("fonts.zip")
            } else {
                dest.to_path_buf()
            };
            if let Some(parent) = zip_path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }

            let out_file = File::create(&zip_path)?;
            let mut zip = ZipWriter::new(out_file);
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated);

            let mut used_names: HashSet<String> = HashSet::new();
            let mut all_ok = true;

            for font in &report.found_fonts {
                let Some(file_name) = font.path.file_name().and_then(|n| n.to_str()) else {
                    all_ok = false;
                    continue;
                };
                let entry_name = if used_names.insert(file_name.to_string()) {
                    file_name.to_string()
                } else {
                    format!("{}_{}", used_names.len(), file_name)
                };

                match fs::read(&font.path) {
                    Ok(bytes) => {
                        total_size = total_size.saturating_add(bytes.len() as u64);
                        zip.start_file(entry_name.as_str(), options)?;
                        zip.write_all(&bytes)?;
                        report
                            .log_lines
                            .push(format!("* Copied {}.", font.path.display()));
                    }
                    Err(err) => {
                        report.log_lines.push(format!(
                            "* Failed to copy {}: {err}",
                            font.path.display()
                        ));
                        all_ok = false;
                    }
                }
            }

            zip.finish()?;
            report.copied_files.push(zip_path);
            report.log_lines.push(if all_ok {
                "Done. All fonts copied.".to_string()
            } else {
                "Done. Some fonts could not be copied.".to_string()
            });
        }
    }

    if total_size > MKV_FONT_SIZE_WARNING_BYTES {
        report.log_lines.push(
            "Over 32 MB of fonts were copied. Some of the fonts may not be loaded by the player if they are all attached to a Matroska file."
                .to_string(),
        );
    }

    Ok(report)
}

/// Returns `Ok(true)` if symlinked, `Ok(false)` if fell back to file copy on Windows.
fn create_font_symlink(src: &Path, dst: &Path) -> std::io::Result<bool> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst)?;
        Ok(true)
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_file(src, dst) {
            Ok(()) => Ok(true),
            Err(_) => {
                fs::copy(src, dst)?;
                Ok(false)
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        fs::copy(src, dst)?;
        Ok(false)
    }
}

fn push_usage_log(log: &mut Vec<String>, usage: &UsageData) {
    if !usage.styles.is_empty() {
        log.push("Used in styles:".to_string());
        for s in &usage.styles {
            log.push(format!("  - {s}"));
        }
    }
    if !usage.lines.is_empty() {
        let nums: Vec<String> = usage.lines.iter().map(|n| n.to_string()).collect();
        log.push(format!("Used on lines: {}", nums.join(" ")));
    }
}

fn format_missing_chars(chars: &[char]) -> String {
    let mut printable = String::new();
    let mut unprintable = String::new();
    for &c in chars {
        if !c.is_whitespace() {
            printable.push(c);
        } else {
            unprintable.push_str(&format!("\n - U+{:04X}", c as u32));
            if c == '\u{00A0}' {
                unprintable.push_str(" (\\h)");
            }
        }
    }
    format!("{printable}{unprintable}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use aegisub_ass::{AssDialogue, AssStyle};
    use aegisub_core::Time;
    use std::io::Read;

    fn make_script_with_fonts() -> AssFile {
        let mut file = AssFile::new();
        file.load_default_with_resolution(false, Some((1280, 720)));
        file.styles[0].font = "TestSans".to_string();
        file.styles[0].update_data();

        let mut alt = AssStyle::default();
        alt.name = "Sign".to_string();
        alt.font = "MissingFontXYZ".to_string();
        alt.bold = true;
        alt.update_data();
        file.styles.push(alt);

        let mut d1 = AssDialogue::new();
        d1.start = Time::new(0);
        d1.end = Time::new(2000);
        d1.style = "Default".to_string();
        d1.text = r"Hello {\fnInlineFont\b1}World".to_string();
        file.events.push(d1);

        let mut d2 = AssDialogue::new();
        d2.start = Time::new(2000);
        d2.end = Time::new(4000);
        d2.style = "Sign".to_string();
        d2.text = "Road Sign".to_string();
        file.events.push(d2);

        file
    }

    #[test]
    fn collect_fonts_check_only_copy_and_zip_with_synthetic_files() {
        let tmp = tempfile::tempdir().unwrap();
        let src_dir = tmp.path().join("src_fonts");
        fs::create_dir_all(&src_dir).unwrap();

        let f1_path = src_dir.join("TestSans-Regular.ttf");
        let f2_path = src_dir.join("InlineFont-Bold.ttf");
        fs::write(&f1_path, b"SYNTHETIC_TTF_DATA_TESTSANS").unwrap();
        fs::write(&f2_path, b"SYNTHETIC_TTF_DATA_INLINEFONT_BOLD").unwrap();

        let mut lister = FontFileLister::empty();
        lister.register_font(FontInfo {
            family: "TestSans".to_string(),
            path: f1_path.clone(),
            bold: false,
            italic: false,
            index: 0,
        });
        lister.register_font(FontInfo {
            family: "InlineFont".to_string(),
            path: f2_path.clone(),
            bold: true,
            italic: false,
            index: 0,
        });

        assert_eq!(lister.list_fonts().len(), 2);

        let file = make_script_with_fonts();

        // 1. CheckOnly
        let report_check =
            collect_fonts(&file, &lister, FontsCollectorAction::CheckOnly, None).unwrap();
        assert_eq!(report_check.found_fonts.len(), 2);
        assert_eq!(report_check.missing_fonts, vec!["MissingFontXYZ".to_string()]);
        assert!(report_check.copied_files.is_empty());

        // 2. CopyToFolder
        let out_dir = tmp.path().join("collected");
        let report_copy = collect_fonts(
            &file,
            &lister,
            FontsCollectorAction::CopyToFolder,
            Some(&out_dir),
        )
        .unwrap();
        assert_eq!(report_copy.copied_files.len(), 2);
        assert_eq!(
            fs::read(out_dir.join("TestSans-Regular.ttf")).unwrap(),
            b"SYNTHETIC_TTF_DATA_TESTSANS"
        );
        assert_eq!(
            fs::read(out_dir.join("InlineFont-Bold.ttf")).unwrap(),
            b"SYNTHETIC_TTF_DATA_INLINEFONT_BOLD"
        );

        // Second copy skips existing files cleanly
        let report_copy2 = collect_fonts(
            &file,
            &lister,
            FontsCollectorAction::CopyToFolder,
            Some(&out_dir),
        )
        .unwrap();
        assert!(report_copy2.copied_files.is_empty());
        assert!(report_copy2
            .log_lines
            .iter()
            .any(|l| l.contains("already exists")));

        // 3. ZipArchive
        let zip_path = tmp.path().join("bundle").join("fonts.zip");
        let report_zip = collect_fonts(
            &file,
            &lister,
            FontsCollectorAction::ZipArchive,
            Some(&zip_path),
        )
        .unwrap();
        assert_eq!(report_zip.copied_files, vec![zip_path.clone()]);
        assert!(zip_path.exists());

        let zip_file = File::open(&zip_path).unwrap();
        let mut archive = zip::ZipArchive::new(zip_file).unwrap();
        assert_eq!(archive.len(), 2);
        let mut entry = archive.by_name("TestSans-Regular.ttf").unwrap();
        let mut content = Vec::new();
        entry.read_to_end(&mut content).unwrap();
        assert_eq!(content, b"SYNTHETIC_TTF_DATA_TESTSANS");
    }

    #[test]
    fn find_font_prefers_exact_weight_and_flags_fake_bold_italic() {
        let mut lister = FontFileLister::empty();
        lister.register_font(FontInfo {
            family: "MyFam".into(),
            path: PathBuf::from("MyFam-Regular.ttf"),
            bold: false,
            italic: false,
            index: 0,
        });
        lister.register_font(FontInfo {
            family: "MyFam".into(),
            path: PathBuf::from("MyFam-Bold.ttf"),
            bold: true,
            italic: false,
            index: 0,
        });

        // Bold + non-italic -> exact bold match
        let m_bold = lister.find_font("myfam", true, false, &[]);
        assert_eq!(m_bold.fonts.len(), 1);
        assert_eq!(m_bold.fonts[0].path, PathBuf::from("MyFam-Bold.ttf"));
        assert!(!m_bold.fake_bold);
        assert!(!m_bold.fake_italic);

        // Bold + italic -> falls back to Bold face, flags fake_italic
        let m_bi = lister.find_font("MyFam", true, true, &[]);
        assert_eq!(m_bi.fonts[0].path, PathBuf::from("MyFam-Bold.ttf"));
        assert!(!m_bi.fake_bold);
        assert!(m_bi.fake_italic);
    }
}
