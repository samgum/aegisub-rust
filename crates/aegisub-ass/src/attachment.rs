//! `[Fonts]` and `[Graphics]` attachments and `AssEntryGroup` definitions.
//!
//! Faithful port of `src/ass_entry.h`, `src/ass_entry.cpp`, `src/ass_attachment.h`,
//! and `src/ass_attachment.cpp`.

use std::fs;
use std::path::Path;

use aegisub_core::uuencode::{uu_decode_str, uu_encode};
use serde::{Deserialize, Serialize};

use crate::Result;

/// Section of an ASS file that an entry belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(usize)]
pub enum AssEntryGroup {
    Info = 0,
    Style = 1,
    Font = 2,
    Graphic = 3,
    Dialogue = 4,
    Extradata = 5,
}

impl AssEntryGroup {
    /// Return the canonical ASS section header string for this group.
    pub const fn header(self) -> &'static str {
        match self {
            Self::Info => "[Script Info]",
            Self::Style => "[V4+ Styles]",
            Self::Font => "[Fonts]",
            Self::Graphic => "[Graphics]",
            Self::Dialogue => "[Events]",
            Self::Extradata => "[Aegisub Extradata]",
        }
    }
}

/// An embedded font (`[Fonts]`) or graphic (`[Graphics]`) attachment in an ASS file.
///
/// The payload is stored in ASS UU-encoded form inside `entry_data`, prefixed with
/// `"fontname: <raw_filename>\n"` or `"filename: <raw_filename>\n"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssAttachment {
    /// Raw embedded filename (including SSA `.ttf` `_0` mangling if present).
    pub filename: String,
    /// Full serialized ASS attachment entry (`fontname: ...\n<uuencoded>` or `filename: ...\n<uuencoded>`).
    pub entry_data: String,
    /// Section group (`AssEntryGroup::Font` or `AssEntryGroup::Graphic`).
    pub group: AssEntryGroup,
}

impl AssAttachment {
    /// Construct an `AssAttachment` from raw parsed ASS section data (`"fontname: ...\n..."`
    /// or `"filename: ...\n..."`).
    pub fn from_raw_data(data: String, group: AssEntryGroup) -> Self {
        let after_prefix = data
            .strip_prefix("fontname: ")
            .or_else(|| data.strip_prefix("filename: "))
            .unwrap_or_else(|| {
                if data.len() >= 10 && data.is_char_boundary(10) {
                    &data[10..]
                } else {
                    ""
                }
            });
        let filename = match after_prefix.find('\n') {
            Some(pos) => after_prefix[..pos].trim_end_matches('\r').to_string(),
            None => after_prefix.trim_end_matches('\r').to_string(),
        };

        Self {
            filename,
            entry_data: data,
            group,
        }
    }

    /// Construct an `AssAttachment` from an in-memory filename and binary payload.
    ///
    /// Automatically applies SSA `.ttf` filename mangling (`foo.ttf` -> `foo_0.ttf`)
    /// matching upstream `AssAttachment::AssAttachment(path, group)`.
    pub fn from_bytes(filename: &str, bytes: &[u8], group: AssEntryGroup) -> Self {
        let mangled = mangle_ttf_filename(filename);
        let prefix = if group == AssEntryGroup::Font {
            "fontname: "
        } else {
            "filename: "
        };
        let encoded = uu_encode(bytes, true);
        let entry_data = format!("{}{}\n{}", prefix, mangled, encoded);
        Self {
            filename: mangled,
            entry_data,
            group,
        }
    }

    /// Read a file from disk and construct an `AssAttachment`.
    pub fn from_file(path: &Path, group: AssEntryGroup) -> Result<Self> {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment");
        let bytes = fs::read(path)?;
        Ok(Self::from_bytes(file_name, &bytes, group))
    }

    /// Return the ASS section group of this attachment.
    #[inline]
    pub const fn group(&self) -> AssEntryGroup {
        self.group
    }

    /// Return the full serialized entry text (`"fontname: ...\n<uuencoded>"`).
    #[inline]
    pub fn get_entry_data(&self) -> &str {
        &self.entry_data
    }

    /// Return the byte size of the encoded payload (excluding the header line and newline).
    pub fn encoded_size(&self) -> usize {
        match self.entry_data.find('\n') {
            Some(header_end) => self.entry_data.len().saturating_sub(header_end + 1),
            None => 0,
        }
    }

    /// Decode the UU-encoded payload into raw binary bytes.
    pub fn decode_bytes(&self) -> Vec<u8> {
        match self.entry_data.find('\n') {
            Some(header_end) => uu_decode_str(&self.entry_data[header_end + 1..]),
            None => Vec::new(),
        }
    }

    /// Extract the decoded attachment payload to `dest_path`.
    pub fn extract(&self, dest_path: &Path) -> Result<()> {
        let decoded = self.decode_bytes();
        fs::write(dest_path, decoded)?;
        Ok(())
    }

    /// Return the attachment filename.
    ///
    /// When `raw` is `false` and the filename ends with `.ttf` (case-insensitive),
    /// unmangles the SSA encoding suffix after the last underscore (`foo_0.ttf` -> `foo.ttf`).
    pub fn get_filename(&self, raw: bool) -> String {
        if raw {
            return self.filename.clone();
        }
        unmangle_ttf_filename(&self.filename)
    }
}

/// Apply SSA `.ttf` filename mangling (`foo.ttf` -> `foo_0.ttf`, preserving original extension case).
pub fn mangle_ttf_filename(name: &str) -> String {
    let bytes = name.as_bytes();
    if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".ttf") {
        let split = bytes.len() - 4;
        format!("{}_0{}", &name[..split], &name[split..])
    } else {
        name.to_string()
    }
}

/// Unmangle an SSA `.ttf` filename (`foo_0.ttf` -> `foo.ttf`).
///
/// If the filename does not end in `.ttf` (case-insensitive) or contains no `'_'`,
/// returns the filename unchanged.
pub fn unmangle_ttf_filename(name: &str) -> String {
    let bytes = name.as_bytes();
    if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".ttf") {
        if let Some(last_under) = name.rfind('_') {
            return format!("{}.ttf", &name[..last_under]);
        }
    }
    name.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttf_mangling_roundtrip() {
        assert_eq!(mangle_ttf_filename("Arial.ttf"), "Arial_0.ttf");
        assert_eq!(mangle_ttf_filename("My_Font.TTF"), "My_Font_0.TTF");
        assert_eq!(mangle_ttf_filename("image.png"), "image.png");

        assert_eq!(unmangle_ttf_filename("Arial_0.ttf"), "Arial.ttf");
        assert_eq!(unmangle_ttf_filename("My_Font_0.TTF"), "My_Font.ttf");
        assert_eq!(unmangle_ttf_filename("NoUnderscore.ttf"), "NoUnderscore.ttf");
        assert_eq!(unmangle_ttf_filename("image_0.png"), "image_0.png");
    }

    #[test]
    fn attachment_encode_decode_and_extract() {
        let payload: Vec<u8> = (0u8..=255).collect();
        let att = AssAttachment::from_bytes("DejaVuSans.ttf", &payload, AssEntryGroup::Font);

        assert_eq!(att.group(), AssEntryGroup::Font);
        assert_eq!(att.get_filename(true), "DejaVuSans_0.ttf");
        assert_eq!(att.get_filename(false), "DejaVuSans.ttf");
        assert!(att.get_entry_data().starts_with("fontname: DejaVuSans_0.ttf\n"));
        assert_eq!(att.decode_bytes(), payload);

        let parsed = AssAttachment::from_raw_data(att.entry_data.clone(), AssEntryGroup::Font);
        assert_eq!(parsed.get_filename(true), "DejaVuSans_0.ttf");
        assert_eq!(parsed.get_filename(false), "DejaVuSans.ttf");
        assert_eq!(parsed.decode_bytes(), payload);

        let dir = tempfile::tempdir().unwrap();
        let out_path = dir.path().join("extracted.ttf");
        att.extract(&out_path).unwrap();
        assert_eq!(fs::read(&out_path).unwrap(), payload);
    }

    #[test]
    fn graphic_attachment_prefix() {
        let att = AssAttachment::from_bytes("logo.png", b"\x89PNG\r\n\x1a\n", AssEntryGroup::Graphic);
        assert!(att.get_entry_data().starts_with("filename: logo.png\n"));
        assert_eq!(att.get_filename(false), "logo.png");
        assert_eq!(att.decode_bytes(), b"\x89PNG\r\n\x1a\n");
    }
}
