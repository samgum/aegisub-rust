//! `[Script Info]` entries and `[Aegisub Project Garbage]` metadata.
//!
//! Faithful port of `src/ass_info.h` and `ProjectProperties` from `src/ass_file.h`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::attachment::AssEntryGroup;

/// A single `Key: Value` entry in the `[Script Info]` section of an ASS file.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssInfo {
    pub key: String,
    pub value: String,
}

impl AssInfo {
    /// Create a new `AssInfo` entry.
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
        }
    }

    /// Return the ASS section group (`AssEntryGroup::Info`).
    #[inline]
    pub const fn group(&self) -> AssEntryGroup {
        AssEntryGroup::Info
    }

    /// Key name.
    #[inline]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Value string.
    #[inline]
    pub fn value(&self) -> &str {
        &self.value
    }

    /// Update the value string.
    #[inline]
    pub fn set_value(&mut self, new_value: impl Into<String>) {
        self.value = new_value.into();
    }

    /// Serialize as `"Key: Value"`.
    pub fn get_entry_data(&self) -> String {
        format!("{}: {}", self.key, self.value)
    }
}

/// `[Aegisub Project Garbage]` metadata stored alongside an ASS script.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectProperties {
    pub audio_file: String,
    pub video_file: String,
    pub timecodes_file: String,
    pub keyframes_file: String,
    pub style_storage: String,
    pub video_zoom: f64,
    pub ar_value: f64,
    pub ar_mode: i32,
    pub scroll_position: i32,
    pub active_row: i32,
    pub video_position: i32,
    pub automation_scripts: String,
    pub export_filters: String,
    pub export_encoding: String,
    pub automation_settings: BTreeMap<String, String>,
}

impl ProjectProperties {
    /// Returns `true` if all project properties are at their default/empty values.
    pub fn is_empty(&self) -> bool {
        self.audio_file.is_empty()
            && self.video_file.is_empty()
            && self.timecodes_file.is_empty()
            && self.keyframes_file.is_empty()
            && self.style_storage.is_empty()
            && self.video_zoom == 0.0
            && self.ar_value == 0.0
            && self.ar_mode == 0
            && self.scroll_position == 0
            && self.active_row == 0
            && self.video_position == 0
            && self.automation_scripts.is_empty()
            && self.export_filters.is_empty()
            && self.export_encoding.is_empty()
            && self.automation_settings.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ass_info_entry_data() {
        let mut info = AssInfo::new("Title", "Default Aegisub file");
        assert_eq!(info.group(), AssEntryGroup::Info);
        assert_eq!(info.key(), "Title");
        assert_eq!(info.value(), "Default Aegisub file");
        assert_eq!(info.get_entry_data(), "Title: Default Aegisub file");
        info.set_value("Updated Title");
        assert_eq!(info.get_entry_data(), "Title: Updated Title");
    }

    #[test]
    fn project_properties_default() {
        let props = ProjectProperties::default();
        assert!(props.is_empty());
        assert_eq!(props.video_zoom, 0.0);
        assert_eq!(props.active_row, 0);
        assert!(props.automation_settings.is_empty());
    }
}
