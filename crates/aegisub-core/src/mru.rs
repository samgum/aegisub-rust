//! Most-Recently-Used (MRU) file & search history manager.
//!
//! Faithful port of `libaegisub/common/mru.cpp`.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::options::Options;
use crate::{Error, Result};

/// All 7 canonical MRU list keys.
pub const MRU_KEYS: [&str; 7] = [
    "Audio",
    "Find",
    "Keyframes",
    "Replace",
    "Subtitle",
    "Timecodes",
    "Video",
];

const OPTION_LIMIT_NAMES: [&str; 7] = [
    "Limits/MRU",
    "Limits/Find Replace",
    "Limits/MRU",
    "Limits/Find Replace",
    "Limits/MRU",
    "Limits/MRU",
    "Limits/MRU",
];

const DEFAULT_MRU_LIMIT: usize = 16;

fn mru_index(key: &str) -> Option<usize> {
    let first = key.as_bytes().first()?;
    let idx = match first {
        b'A' => 0,
        b'F' => 1,
        b'K' => 2,
        b'R' => 3,
        b'S' => 4,
        b'T' => 5,
        b'V' => 6,
        _ => return None,
    };
    if key == MRU_KEYS[idx] {
        Some(idx)
    } else {
        None
    }
}

/// Manages Aegisub's 7 Most-Recently-Used lists with per-key limits and JSON persistence.
#[derive(Debug, Clone)]
pub struct MruManager {
    config_file: Option<PathBuf>,
    lists: [Vec<String>; 7],
    limits: [usize; 7],
}

impl Default for MruManager {
    fn default() -> Self {
        Self {
            config_file: None,
            lists: Default::default(),
            limits: [DEFAULT_MRU_LIMIT; 7],
        }
    }
}

impl MruManager {
    /// Create an empty in-memory `MruManager` with default limits (16).
    pub fn new() -> Self {
        Self::default()
    }

    /// Load MRU lists from `config` file (falling back to `default_config` JSON),
    /// pulling list limits from `options` when provided.
    pub fn load(
        config: Option<&Path>,
        default_config: &str,
        options: Option<&Options>,
    ) -> Result<Self> {
        let mut mgr = Self {
            config_file: config.map(Path::to_path_buf),
            lists: Default::default(),
            limits: [DEFAULT_MRU_LIMIT; 7],
        };

        if let Some(opts) = options {
            mgr.apply_option_limits(opts);
        }

        let json_str = if let Some(path) = config {
            if path.exists() {
                fs::read_to_string(path).unwrap_or_else(|_| default_config.to_string())
            } else {
                default_config.to_string()
            }
        } else {
            default_config.to_string()
        };

        if let Ok(Value::Object(root)) = serde_json::from_str::<Value>(&json_str) {
            for (k, v) in root {
                if let (Some(idx), Some(arr)) = (mru_index(&k), v.as_array()) {
                    for elem in arr {
                        if let Some(s) = elem.as_str() {
                            mgr.lists[idx].push(s.to_string());
                        }
                    }
                    mgr.prune_idx(idx);
                }
            }
        }

        Ok(mgr)
    }

    /// Synchronize MRU list limits from an [`Options`] instance (`Limits/MRU`, `Limits/Find Replace`).
    pub fn apply_option_limits(&mut self, options: &Options) {
        for (idx, opt_name) in OPTION_LIMIT_NAMES.iter().enumerate() {
            if let Ok(limit) = options.get_int(opt_name) {
                self.limits[idx] = limit.max(0) as usize;
                self.prune_idx(idx);
            }
        }
    }

    /// Explicitly set the maximum number of items retained for `key`.
    pub fn set_limit(&mut self, key: &str, limit: usize) -> Result<()> {
        let idx = mru_index(key).ok_or_else(|| Error::Mru(format!("Invalid key value: {key}")))?;
        self.limits[idx] = limit;
        self.prune_idx(idx);
        Ok(())
    }

    fn prune_idx(&mut self, idx: usize) {
        let limit = self.limits[idx];
        if self.lists[idx].len() > limit {
            self.lists[idx].truncate(limit);
        }
    }

    /// Add an entry to the front of `key`'s MRU list (moving it to the front if already present)
    /// and prune to the configured limit.
    pub fn add(&mut self, key: &str, entry: impl Into<String>) -> Result<()> {
        let idx = mru_index(key).ok_or_else(|| Error::Mru(format!("Invalid key value: {key}")))?;
        let entry = entry.into();
        let list = &mut self.lists[idx];

        if let Some(pos) = list.iter().position(|e| e == &entry) {
            if pos == 0 {
                return Ok(());
            }
            list[..=pos].rotate_right(1);
        } else {
            list.insert(0, entry);
            self.prune_idx(idx);
        }
        Ok(())
    }

    /// Remove all occurrences of `entry` from `key`'s MRU list.
    pub fn remove(&mut self, key: &str, entry: &str) -> Result<()> {
        let idx = mru_index(key).ok_or_else(|| Error::Mru(format!("Invalid key value: {key}")))?;
        self.lists[idx].retain(|e| e != entry);
        Ok(())
    }

    /// Get the MRU slice for `key`.
    pub fn get(&self, key: &str) -> Result<&[String]> {
        let idx = mru_index(key).ok_or_else(|| Error::Mru(format!("Invalid key value: {key}")))?;
        Ok(&self.lists[idx])
    }

    /// Get a single entry by index from `key`'s MRU list.
    pub fn get_entry(&self, key: &str, entry: usize) -> Result<&str> {
        let list = self.get(key)?;
        list.get(entry)
            .map(String::as_str)
            .ok_or_else(|| Error::Mru("Requested element index is out of range.".into()))
    }

    /// Prune all lists to their configured limits.
    pub fn prune_all(&mut self) {
        for idx in 0..7 {
            self.prune_idx(idx);
        }
    }

    /// Serialize MRU lists to pretty JSON.
    pub fn to_json_string(&self) -> Result<String> {
        let mut root = Map::new();
        for (idx, name) in MRU_KEYS.iter().enumerate() {
            let arr = self.lists[idx]
                .iter()
                .map(|s| Value::String(s.clone()))
                .collect();
            root.insert((*name).to_string(), Value::Array(arr));
        }
        Ok(serde_json::to_string_pretty(&Value::Object(root))?)
    }

    /// Write the MRU lists to disk.
    pub fn flush(&self, path_override: Option<&Path>) -> Result<()> {
        let path = path_override
            .or(self.config_file.as_deref())
            .ok_or_else(|| Error::Mru("No MRU config file path configured".into()))?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, self.to_json_string()?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mru_add_rotate_remove_prune() {
        let mut mru = MruManager::new();
        mru.set_limit("Subtitle", 3).unwrap();
        mru.add("Subtitle", "a.ass").unwrap();
        mru.add("Subtitle", "b.ass").unwrap();
        mru.add("Subtitle", "c.ass").unwrap();
        assert_eq!(mru.get("Subtitle").unwrap(), &["c.ass", "b.ass", "a.ass"]);

        // Re-adding existing moves to front without duplicating
        mru.add("Subtitle", "a.ass").unwrap();
        assert_eq!(mru.get("Subtitle").unwrap(), &["a.ass", "c.ass", "b.ass"]);

        // Exceeding limit prunes oldest
        mru.add("Subtitle", "d.ass").unwrap();
        assert_eq!(mru.get("Subtitle").unwrap(), &["d.ass", "a.ass", "c.ass"]);

        mru.remove("Subtitle", "a.ass").unwrap();
        assert_eq!(mru.get("Subtitle").unwrap(), &["d.ass", "c.ass"]);
        assert_eq!(mru.get_entry("Subtitle", 1).unwrap(), "c.ass");
        assert!(mru.get_entry("Subtitle", 5).is_err());
        assert!(mru.get("Bogus").is_err());
    }

    #[test]
    fn mru_persistence_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mru.json");

        let mut mru = MruManager::load(Some(&path), "{}", None).unwrap();
        mru.add("Video", "/path/video.mkv").unwrap();
        mru.add("Find", "hello").unwrap();
        mru.flush(None).unwrap();

        let reloaded = MruManager::load(Some(&path), "{}", None).unwrap();
        assert_eq!(reloaded.get("Video").unwrap(), &["/path/video.mkv"]);
        assert_eq!(reloaded.get("Find").unwrap(), &["hello"]);
    }
}
