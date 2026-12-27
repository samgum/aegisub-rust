//! ASS/SSA dialogue event lines (`[Events]`).
//!
//! Faithful port of `src/ass_dialogue.h` and `src/ass_dialogue.cpp`.

use std::sync::atomic::{AtomicI32, Ordering};

use aegisub_core::time::Time;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::attachment::AssEntryGroup;
use crate::override_tag::{parse_tags, strip_tags, update_text, AssDialogueBlock};
use crate::{Error, Result};

static NEXT_DIALOGUE_ID: AtomicI32 = AtomicI32::new(1);

fn next_dialogue_id() -> i32 {
    NEXT_DIALOGUE_ID.fetch_add(1, Ordering::Relaxed)
}

static EXTRADATA_PREFIX_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\{(?:=\d+)+\}").expect("valid extradata prefix regex"));
static EXTRADATA_ID_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"=(\d+)").expect("valid extradata id regex"));

/// A single `Dialogue:` or `Comment:` event line in an ASS/SSA file.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssDialogue {
    /// Monotonically assigned unique ID (preserved in undo snapshots; regenerated on `clone_new_id`).
    pub id: i32,
    /// Globally stable collaboration UID (memory-only, never serialized to `.ass`).
    #[serde(default)]
    pub sync_uid: u64,
    /// Zero-based row index in `AssFile::events` (`-1` if unindexed).
    pub row: i32,

    /// Whether this event is a `Comment:` line (`false` = `Dialogue:`).
    pub comment: bool,
    /// Layer number.
    pub layer: i32,
    /// Margins: `[Left, Right, Vertical]`, clamped to `[-9999, 99999]`.
    pub margin: [i32; 3],
    /// Start timestamp.
    pub start: Time,
    /// End timestamp.
    pub end: Time,
    /// Style name.
    pub style: String,
    /// Actor / Name field.
    pub actor: String,
    /// Effect field.
    pub effect: String,
    /// Referenced extradata entry IDs (serialized as leading `{=id1=id2}`).
    pub extradata_ids: Vec<u32>,
    /// Raw dialogue text (without the leading `{=id}` extradata prefix).
    pub text: String,
}

impl Default for AssDialogue {
    fn default() -> Self {
        Self {
            id: next_dialogue_id(),
            sync_uid: 0,
            row: -1,
            comment: false,
            layer: 0,
            margin: [0, 0, 0],
            start: Time::new(0),
            end: Time::new(5000),
            style: "Default".to_string(),
            actor: String::new(),
            effect: String::new(),
            extradata_ids: Vec::new(),
            text: String::new(),
        }
    }
}

impl Clone for AssDialogue {
    /// Clone preserving `id` (for undo/redo snapshots and file copies).
    /// Use [`AssDialogue::duplicate`] when creating a distinct new line with a fresh `id`.
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            sync_uid: self.sync_uid,
            row: self.row,
            comment: self.comment,
            layer: self.layer,
            margin: self.margin,
            start: self.start,
            end: self.end,
            style: self.style.clone(),
            actor: self.actor.clone(),
            effect: self.effect.clone(),
            extradata_ids: self.extradata_ids.clone(),
            text: self.text.clone(),
        }
    }
}

impl AssDialogue {
    /// Create a new default dialogue line with a fresh monotonic `id`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Duplicate this dialogue line with a freshly allocated monotonic `id` and `sync_uid = 0`
    /// (matching upstream `AssDialogue(AssDialogue const&)`).
    pub fn duplicate(&self) -> Self {
        let mut copy = self.clone();
        copy.id = next_dialogue_id();
        copy.sync_uid = 0;
        copy
    }

    /// Return `AssEntryGroup::Dialogue`.
    #[inline]
    pub const fn group(&self) -> AssEntryGroup {
        AssEntryGroup::Dialogue
    }

    /// Parse a raw ASS or SSA `Dialogue:` / `Comment:` event line.
    ///
    /// Supports both ASS (`Layer`) and SSA (`Marked=0`) first fields, and parses any
    /// leading `{=id1=id2}` extradata reference prefix into `extradata_ids`.
    pub fn parse(raw: &str) -> Result<Self> {
        let (comment, rest) = if let Some(after) = raw.strip_prefix("Dialogue:") {
            (false, after.strip_prefix(' ').unwrap_or(after))
        } else if let Some(after) = raw.strip_prefix("Comment:") {
            (true, after.strip_prefix(' ').unwrap_or(after))
        } else {
            return Err(Error::DialogueParse(format!("Failed parsing line: {raw}")));
        };

        // Split into 10 comma-separated fields (the 10th field `Text` may contain commas)
        let mut fields = rest.splitn(10, ',');
        let mut next_tok = || -> Result<&str> {
            fields
                .next()
                .ok_or_else(|| Error::DialogueParse(format!("Failed parsing line: {rest}")))
        };

        let first = next_tok()?.trim();
        let is_ssa = first.as_bytes().len() >= 7
            && first.as_bytes()[..7].eq_ignore_ascii_case(b"marked=");
        let layer = if is_ssa {
            0
        } else {
            first.parse::<i32>().map_err(|_| {
                Error::DialogueParse(format!("Failed parsing layer '{first}' in: {raw}"))
            })?
        };

        let start = Time::from_ass_str(next_tok()?.trim());
        let end = Time::from_ass_str(next_tok()?.trim());
        let style = next_tok()?.trim().to_string();
        let actor = next_tok()?.trim().to_string();

        let mut margin = [0i32; 3];
        for m in &mut margin {
            let tok = next_tok()?.trim();
            let val = tok.parse::<i32>().map_err(|_| {
                Error::DialogueParse(format!("Failed parsing margin '{tok}' in: {raw}"))
            })?;
            *m = val.clamp(-9999, 99999);
        }

        let effect = next_tok()?.trim().to_string();
        let raw_text = next_tok()?;

        let mut extradata_ids = Vec::new();
        let text = if raw_text.starts_with("{=") {
            if let Some(m) = EXTRADATA_PREFIX_RE.find(raw_text) {
                let prefix = m.as_str();
                for cap in EXTRADATA_ID_RE.captures_iter(prefix) {
                    if let Ok(id) = cap[1].parse::<u32>() {
                        extradata_ids.push(id);
                    }
                }
                raw_text[m.end()..].to_string()
            } else {
                raw_text.to_string()
            }
        } else {
            raw_text.to_string()
        };

        Ok(Self {
            id: next_dialogue_id(),
            sync_uid: 0,
            row: -1,
            comment,
            layer,
            margin,
            start,
            end,
            style,
            actor,
            effect,
            extradata_ids,
            text,
        })
    }

    /// Serialize this dialogue line back to ASS `Dialogue: ...` or `Comment: ...` format.
    ///
    /// Commas in `style`, `actor`, and `effect` are replaced with `;`, `extradata_ids` are
    /// prepended as `{=id1=id2}`, and `\r`/`\n` are stripped from `text`.
    pub fn get_entry_data(&self) -> String {
        let mut out = String::with_capacity(
            51 + self.style.len() + self.actor.len() + self.effect.len() + self.text.len(),
        );
        out.push_str(if self.comment {
            "Comment: "
        } else {
            "Dialogue: "
        });
        out.push_str(&self.layer.to_string());
        out.push(',');
        out.push_str(&self.start.ass_formatted(false));
        out.push(',');
        out.push_str(&self.end.ass_formatted(false));
        out.push(',');
        append_unsafe_str(&mut out, &self.style);
        append_unsafe_str(&mut out, &self.actor);
        for &m in &self.margin {
            out.push_str(&m.to_string());
            out.push(',');
        }
        append_unsafe_str(&mut out, &self.effect);

        if !self.extradata_ids.is_empty() {
            out.push('{');
            for &id in &self.extradata_ids {
                out.push('=');
                out.push_str(&id.to_string());
            }
            out.push('}');
        }

        for ch in self.text.chars() {
            if ch != '\n' && ch != '\r' {
                out.push(ch);
            }
        }

        out
    }

    /// Serialize this dialogue line in SSA v4 format (`Marked=0,...`).
    pub fn get_ssa_entry_data(&self) -> String {
        let mut out = String::with_capacity(
            58 + self.style.len() + self.actor.len() + self.effect.len() + self.text.len(),
        );
        out.push_str(if self.comment {
            "Comment: Marked=0,"
        } else {
            "Dialogue: Marked=0,"
        });
        out.push_str(&self.start.ass_formatted(false));
        out.push(',');
        out.push_str(&self.end.ass_formatted(false));
        out.push(',');
        append_unsafe_str(&mut out, &self.style);
        append_unsafe_str(&mut out, &self.actor);
        for &m in &self.margin {
            out.push_str(&format!("{:04},", m.clamp(0, 9999)));
        }
        append_unsafe_str(&mut out, &self.effect);
        for ch in self.text.chars() {
            if ch != '\n' && ch != '\r' {
                out.push(ch);
            }
        }
        out
    }

    /// Parse `self.text` into [`AssDialogueBlock`]s.
    pub fn parse_tags(&self) -> Vec<AssDialogueBlock> {
        parse_tags(&self.text)
    }

    /// Strip all override tags, comments, and drawings from `self.text` in place.
    pub fn strip_tags(&mut self) {
        self.text = self.get_stripped_text();
    }

    /// Return the visible plain text of `self.text` with all tags, comments, and drawings removed.
    pub fn get_stripped_text(&self) -> String {
        strip_tags(&self.text)
    }

    /// Update `self.text` from parsed [`AssDialogueBlock`]s (no-op if `blocks` is empty).
    pub fn update_text(&mut self, blocks: &[AssDialogueBlock]) {
        if blocks.is_empty() {
            return;
        }
        self.text = update_text(blocks);
    }

    /// Returns `true` if this dialogue line's time range `[start, end)` overlaps `target`.
    pub fn collides_with(&self, target: &AssDialogue) -> bool {
        if self.start < target.start {
            target.start < self.end
        } else {
            self.start < target.end
        }
    }
}

fn append_unsafe_str(out: &mut String, s: &str) {
    for ch in s.chars() {
        if ch == ',' {
            out.push(';');
        } else {
            out.push(ch);
        }
    }
    out.push(',');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ass_and_ssa_and_roundtrip() {
        let line = "Dialogue: 2,0:00:01.50,0:00:04.25,Default,Hero,10,20,30,Banner,{=5=12}{\\i1}Hello, world!";
        let d = AssDialogue::parse(line).unwrap();
        assert!(!d.comment);
        assert_eq!(d.layer, 2);
        assert_eq!(d.start.ass_formatted(false), "0:00:01.50");
        assert_eq!(d.end.ass_formatted(false), "0:00:04.25");
        assert_eq!(d.style, "Default");
        assert_eq!(d.actor, "Hero");
        assert_eq!(d.margin, [10, 20, 30]);
        assert_eq!(d.effect, "Banner");
        assert_eq!(d.extradata_ids, vec![5, 12]);
        assert_eq!(d.text, "{\\i1}Hello, world!");
        assert_eq!(d.get_stripped_text(), "Hello, world!");
        assert_eq!(d.get_entry_data(), line);

        // SSA Marked=0 comment line
        let ssa = "Comment: Marked=0,0:00:00.00,0:00:05.00,Default,,0000,0000,0000,,SSA text";
        let ds = AssDialogue::parse(ssa).unwrap();
        assert!(ds.comment);
        assert_eq!(ds.layer, 0);
        assert_eq!(ds.text, "SSA text");
    }

    #[test]
    fn monotonic_ids_and_collision() {
        let mut a = AssDialogue::new();
        let mut b = AssDialogue::new();
        assert!(b.id > a.id);
        let c = a.duplicate();
        assert!(c.id > b.id);
        assert_eq!(c.sync_uid, 0);

        a.start = Time::new(1000);
        a.end = Time::new(3000);
        b.start = Time::new(2500);
        b.end = Time::new(4000);
        assert!(a.collides_with(&b));
        assert!(b.collides_with(&a));

        b.start = Time::new(3000);
        assert!(!a.collides_with(&b));
        assert!(!b.collides_with(&a));
    }

    #[test]
    fn entry_data_strips_newlines_and_escapes_commas() {
        let mut d = AssDialogue::new();
        d.style = "A,B".into();
        d.actor = "X,Y".into();
        d.effect = "E,F".into();
        d.text = "line1\r\nline2".into();
        let s = d.get_entry_data();
        assert_eq!(
            s,
            "Dialogue: 0,0:00:00.00,0:00:05.00,A;B,X;Y,0,0,0,E;F,line1line2"
        );
    }
}
