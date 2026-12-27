//! Karaoke syllable model and timing/splitting operations.
//!
//! Faithful port of `libaegisub/ass/karaoke.cpp`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A single karaoke syllable with timing, text, karaoke tag type (`\k`, `\kf`, `\ko`, `\K`),
/// and inline override tags indexed by byte offset within `text`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KaraokeSyllable {
    /// Start time of this syllable in milliseconds.
    pub start_time: i32,
    /// Duration of this syllable in milliseconds.
    pub duration: i32,
    /// Plain syllable text (without override tags).
    pub text: String,
    /// Tag type prefix, e.g. `"\\k"`, `"\\kf"`, `"\\ko"`, `"\\K"`.
    pub tag_type: String,
    /// Non-karaoke override tags keyed by byte offset into `text`.
    pub ovr_tags: BTreeMap<usize, String>,
}

impl Default for KaraokeSyllable {
    fn default() -> Self {
        Self {
            start_time: 0,
            duration: 0,
            text: String::new(),
            tag_type: "\\k".to_string(),
            ovr_tags: BTreeMap::new(),
        }
    }
}

impl KaraokeSyllable {
    /// Serialize this syllable to ASS text, optionally prepending `{\k<cs>}`.
    pub fn get_text(&self, k_tag: bool) -> String {
        let mut ret = String::new();
        if k_tag {
            ret.push_str(&format!("{{{}{}}}", self.tag_type, (self.duration + 5) / 10));
        }

        let mut idx = 0usize;
        for (&pos, tag) in &self.ovr_tags {
            let clamped = pos.min(self.text.len());
            if clamped > idx {
                ret.push_str(&self.text[idx..clamped]);
            }
            ret.push_str(tag);
            idx = clamped;
        }
        if idx <= self.text.len() {
            ret.push_str(&self.text[idx..]);
        }
        ret
    }
}

/// Container and editor for a line's karaoke syllables.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Karaoke {
    syls: Vec<KaraokeSyllable>,
}

impl Karaoke {
    /// Create an empty `Karaoke` container.
    pub fn new() -> Self {
        Self { syls: Vec::new() }
    }

    /// Access all syllables as a slice.
    #[inline]
    pub fn syllables(&self) -> &[KaraokeSyllable] {
        &self.syls
    }

    /// Number of syllables.
    #[inline]
    pub fn len(&self) -> usize {
        self.syls.len()
    }

    /// Whether there are no syllables.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.syls.is_empty()
    }

    /// Set the line's syllables, optionally normalizing to `end_time` and auto-splitting spaces.
    pub fn set_line(
        &mut self,
        syls: Vec<KaraokeSyllable>,
        auto_split: bool,
        end_time: Option<i32>,
    ) {
        self.syls = syls;
        if let Some(et) = end_time {
            if !self.syls.is_empty() {
                self.normalize(et);
            }
        }
        if auto_split && self.syls.len() == 1 {
            self.auto_split();
        }
    }

    /// Normalize syllable durations so the final syllable ends exactly at `end_time`.
    pub fn normalize(&mut self, end_time: i32) {
        let Some(last_syl) = self.syls.last_mut() else {
            return;
        };
        let last_end = last_syl.start_time + last_syl.duration;
        if last_end < end_time {
            last_syl.duration += end_time - last_end;
        } else if last_end > end_time {
            for syl in &mut self.syls {
                if syl.start_time > end_time {
                    syl.start_time = end_time;
                    syl.duration = 0;
                } else {
                    syl.duration = syl.duration.min(end_time - syl.start_time);
                }
            }
        }
    }

    /// Split the last syllable on every ASCII space character `' '`.
    pub fn auto_split(&mut self) {
        while let Some(pos) = self.syls.last().and_then(|s| s.text.find(' ')) {
            let last_idx = self.syls.len() - 1;
            self.do_add_split(last_idx, pos + 1);
        }
    }

    /// Render the entire karaoke line as ASS text with karaoke tags.
    pub fn get_text(&self) -> String {
        let mut text = String::with_capacity(self.syls.len() * 10);
        for syl in &self.syls {
            text.push_str(&syl.get_text(true));
        }
        text
    }

    /// Return the karaoke tag type of the first syllable (or `""` if empty).
    pub fn tag_type(&self) -> &str {
        self.syls
            .first()
            .map(|s| s.tag_type.as_str())
            .unwrap_or("")
    }

    /// Change the karaoke tag type on all syllables.
    pub fn set_tag_type(&mut self, new_type: &str) {
        for syl in &mut self.syls {
            syl.tag_type = new_type.to_string();
        }
    }

    fn do_add_split(&mut self, syl_idx: usize, pos: usize) {
        if syl_idx >= self.syls.len() {
            return;
        }
        self.syls.insert(syl_idx + 1, KaraokeSyllable::default());

        let (left, right) = self.syls.split_at_mut(syl_idx + 1);
        let syl = &mut left[syl_idx];
        let new_syl = &mut right[0];

        if pos < syl.text.len() && syl.text.is_char_boundary(pos) {
            new_syl.text = syl.text[pos..].to_string();
            syl.text.truncate(pos);
        }

        if new_syl.text.is_empty() {
            new_syl.duration = 0;
        } else if syl.text.is_empty() {
            new_syl.duration = syl.duration;
            syl.duration = 0;
        } else {
            let total_len = syl.text.len() + new_syl.text.len();
            let new_dur =
                ((syl.duration as i64 * new_syl.text.len() as i64 / total_len as i64 + 5) / 10
                    * 10) as i32;
            new_syl.duration = new_dur;
            syl.duration -= new_dur;
        }

        new_syl.start_time = syl.start_time + syl.duration;
        new_syl.tag_type = syl.tag_type.clone();

        let text_len = syl.text.len();
        let moved_keys: Vec<usize> = syl
            .ovr_tags
            .keys()
            .copied()
            .filter(|&k| k >= text_len)
            .collect();
        for k in moved_keys {
            if let Some(val) = syl.ovr_tags.remove(&k) {
                new_syl.ovr_tags.insert(k - text_len, val);
            }
        }
    }

    /// Split syllable `syl_idx` at byte offset `pos`.
    pub fn add_split(&mut self, syl_idx: usize, pos: usize) {
        self.do_add_split(syl_idx, pos);
    }

    /// Merge syllable `syl_idx` into the preceding syllable (`syl_idx == 0` is a no-op).
    pub fn remove_split(&mut self, syl_idx: usize) {
        if syl_idx == 0 || syl_idx >= self.syls.len() {
            return;
        }
        let syl = self.syls.remove(syl_idx);
        let prev = &mut self.syls[syl_idx - 1];

        prev.duration += syl.duration;
        let offset = prev.text.len();
        for (k, v) in syl.ovr_tags {
            prev.ovr_tags.insert(k + offset, v);
        }
        prev.text.push_str(&syl.text);
    }

    /// Adjust the boundary between `syl_idx - 1` and `syl_idx` to `time` ms.
    pub fn set_start_time(&mut self, syl_idx: usize, time: i32) {
        if syl_idx == 0 || syl_idx >= self.syls.len() {
            return;
        }
        let (left, right) = self.syls.split_at_mut(syl_idx);
        let prev = &mut left[syl_idx - 1];
        let syl = &mut right[0];

        let clamped = time.clamp(prev.start_time, syl.start_time + syl.duration);
        let delta = clamped - syl.start_time;
        syl.start_time = clamped;
        syl.duration -= delta;
        prev.duration += delta;
    }

    /// Update the line's overall `[start_time, end_time]` range, adjusting leading and trailing syllables.
    pub fn set_line_times(&mut self, start_time: i32, end_time: i32) {
        if self.syls.is_empty() || end_time < start_time {
            return;
        }

        let mut idx = 0usize;
        loop {
            let delta = start_time - self.syls[idx].start_time;
            self.syls[idx].start_time = start_time;
            self.syls[idx].duration = (self.syls[idx].duration - delta).max(0);
            idx += 1;
            if idx >= self.syls.len() || self.syls[idx].start_time >= start_time {
                break;
            }
        }

        let mut end_idx = self.syls.len() - 1;
        while end_idx > 0 && self.syls[end_idx].start_time > end_time {
            self.syls[end_idx].start_time = end_time;
            self.syls[end_idx].duration = 0;
            end_idx -= 1;
        }
        if self.syls[end_idx].start_time > end_time {
            self.syls[end_idx].start_time = end_time;
            self.syls[end_idx].duration = 0;
        } else {
            self.syls[end_idx].duration = end_time - self.syls[end_idx].start_time;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn karaoke_auto_split_and_merge() {
        let mut k = Karaoke::new();
        k.set_line(
            vec![KaraokeSyllable {
                start_time: 1000,
                duration: 2000,
                text: "hello world!".to_string(),
                tag_type: "\\k".to_string(),
                ovr_tags: BTreeMap::new(),
            }],
            true,
            Some(3000),
        );
        assert_eq!(k.len(), 2);
        assert_eq!(k.syllables()[0].text, "hello ");
        assert_eq!(k.syllables()[1].text, "world!");
        assert_eq!(
            k.syllables()[0].duration + k.syllables()[1].duration,
            2000
        );
        assert_eq!(k.get_text(), "{\\k100}hello {\\k100}world!");

        k.set_start_time(1, 1500);
        assert_eq!(k.syllables()[0].duration, 500);
        assert_eq!(k.syllables()[1].start_time, 1500);
        assert_eq!(k.syllables()[1].duration, 1500);

        k.remove_split(1);
        assert_eq!(k.len(), 1);
        assert_eq!(k.syllables()[0].text, "hello world!");
        assert_eq!(k.syllables()[0].duration, 2000);
    }

    #[test]
    fn karaoke_set_line_times() {
        let mut k = Karaoke::new();
        k.set_line(
            vec![
                KaraokeSyllable {
                    start_time: 1000,
                    duration: 500,
                    text: "a".into(),
                    tag_type: "\\kf".into(),
                    ovr_tags: BTreeMap::new(),
                },
                KaraokeSyllable {
                    start_time: 1500,
                    duration: 500,
                    text: "b".into(),
                    tag_type: "\\kf".into(),
                    ovr_tags: BTreeMap::new(),
                },
            ],
            false,
            None,
        );
        k.set_line_times(1200, 1800);
        assert_eq!(k.syllables()[0].start_time, 1200);
        assert_eq!(k.syllables()[0].duration, 300);
        assert_eq!(k.syllables()[1].start_time, 1500);
        assert_eq!(k.syllables()[1].duration, 300);
    }
}
