//! MyThes `.idx`/`.dat` thesaurus parser and lookup.
//!
//! Faithful port of `libaegisub/common/thesaurus.cpp`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::charset::decode_bytes;
use crate::{Error, Result};

/// A single thesaurus meaning entry: `(definition_header, synonyms)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThesaurusEntry {
    /// Part of speech + headword / definition, e.g. `"(noun) joy"`.
    pub definition: String,
    /// List of synonyms for this meaning.
    pub synonyms: Vec<String>,
}

/// Loaded MyThes thesaurus (`.dat` + `.idx` pair).
#[derive(Debug, Clone)]
pub struct Thesaurus {
    encoding: String,
    dat: Vec<u8>,
    offsets: HashMap<String, usize>,
}

impl Thesaurus {
    /// Load a MyThes thesaurus from `.dat` and `.idx` files on disk.
    pub fn open(dat_path: &Path, idx_path: &Path) -> Result<Self> {
        let dat = fs::read(dat_path)?;
        let idx = fs::read(idx_path)?;
        Self::from_bytes(dat, &idx)
    }

    /// Construct a `Thesaurus` directly from raw `.dat` and `.idx` byte buffers.
    pub fn from_bytes(dat: Vec<u8>, idx_bytes: &[u8]) -> Result<Self> {
        // First line of .idx is the encoding name (ASCII), second line is the entry count
        let mut idx_pos = 0usize;
        let encoding = read_raw_line(idx_bytes, &mut idx_pos)
            .ok_or_else(|| Error::Thesaurus("Empty thesaurus .idx file".into()))?;
        let encoding = String::from_utf8_lossy(encoding).trim().to_string();
        if encoding.is_empty() {
            return Err(Error::Thesaurus("Missing encoding in thesaurus .idx".into()));
        }

        // Skip unused entry count line
        let _ = read_raw_line(idx_bytes, &mut idx_pos);

        let mut offsets = HashMap::new();
        while let Some(raw_line) = read_raw_line(idx_bytes, &mut idx_pos) {
            if raw_line.is_empty() {
                continue;
            }
            let decoded = decode_bytes(raw_line, &encoding)?;
            if let Some(pos) = decoded.find('|') {
                if decoded[pos + 1..].find('|').is_none() {
                    if let Ok(off) = decoded[pos + 1..].trim().parse::<usize>() {
                        offsets.insert(decoded[..pos].to_string(), off);
                    }
                }
            }
        }

        Ok(Self {
            encoding,
            dat,
            offsets,
        })
    }

    /// Return the character encoding declared by the `.idx` header.
    #[inline]
    pub fn encoding(&self) -> &str {
        &self.encoding
    }

    /// Return the number of indexed words.
    #[inline]
    pub fn word_count(&self) -> usize {
        self.offsets.len()
    }

    /// Look up `word` in the thesaurus and return all meaning entries.
    pub fn lookup(&self, word: &str) -> Vec<ThesaurusEntry> {
        let Some(&offset) = self.offsets.get(word) else {
            return Vec::new();
        };
        if offset >= self.dat.len() {
            return Vec::new();
        }

        let mut pos = offset;
        let read_decoded_line = |pos: &mut usize| -> Option<String> {
            let raw = read_raw_line(&self.dat, pos)?;
            decode_bytes(raw, &self.encoding).ok()
        };

        let Some(header_line) = read_decoded_line(&mut pos) else {
            return Vec::new();
        };
        let header: Vec<&str> = header_line.split('|').collect();
        if header.len() != 2 {
            return Vec::new();
        }
        let meanings: usize = header[1].trim().parse().unwrap_or(0);

        let mut out = Vec::with_capacity(meanings);
        for _ in 0..meanings {
            let Some(line_str) = read_decoded_line(&mut pos) else {
                break;
            };
            let parts: Vec<&str> = line_str.split('|').collect();
            if parts.len() < 2 {
                continue;
            }

            let mut definition = String::new();
            if !parts[0].is_empty() {
                definition.push_str(parts[0]);
                definition.push(' ');
            }
            definition.push_str(parts[1]);

            let synonyms: Vec<String> = parts[2..]
                .iter()
                .filter(|s| !s.is_empty())
                .map(|s| (*s).to_string())
                .collect();

            out.push(ThesaurusEntry {
                definition,
                synonyms,
            });
        }

        out
    }
}

fn read_raw_line<'a>(buf: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    if *pos >= buf.len() {
        return None;
    }
    let start = *pos;
    let rel_end = buf[start..].iter().position(|&b| b == b'\n');
    let end = match rel_end {
        Some(rel) => {
            *pos = start + rel + 1;
            start + rel
        }
        None => {
            *pos = buf.len();
            buf.len()
        }
    };
    let trimmed_end = if end > start && buf[end - 1] == b'\r' {
        end - 1
    } else {
        end
    };
    Some(&buf[start..trimmed_end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mythes_parse_and_lookup() {
        let dat = b"UTF-8\nhappy|2\n(adj)|glad|cheerful|joyful\n(adj)|content|pleased\nsad|1\n(adj)|unhappy|sorrowful\n";
        let happy_off = dat
            .windows(b"happy|".len())
            .position(|w| w == b"happy|")
            .unwrap();
        let sad_off = dat
            .windows(b"sad|".len())
            .position(|w| w == b"sad|")
            .unwrap();
        let idx = format!("UTF-8\n2\nhappy|{happy_off}\nsad|{sad_off}\n");

        let th = Thesaurus::from_bytes(dat.to_vec(), idx.as_bytes()).unwrap();
        assert_eq!(th.word_count(), 2);

        let happy = th.lookup("happy");
        assert_eq!(happy.len(), 2);
        assert_eq!(happy[0].definition, "(adj) glad");
        assert_eq!(happy[0].synonyms, vec!["cheerful", "joyful"]);
        assert_eq!(happy[1].definition, "(adj) content");
        assert_eq!(happy[1].synonyms, vec!["pleased"]);

        let sad = th.lookup("sad");
        assert_eq!(sad.len(), 1);
        assert_eq!(sad[0].synonyms, vec!["sorrowful"]);

        assert!(th.lookup("nonexistent").is_empty());
    }
}
