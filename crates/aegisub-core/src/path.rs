//! Cross-platform `?token` path resolution, encoding, and relative/absolute conversion.
//!
//! Faithful port of `libaegisub/common/path.cpp` plus platform path initialization.

use std::path::{Component, Path, PathBuf};

use directories::ProjectDirs;

use crate::{Error, Result};

/// The 9 canonical Aegisub path tokens (plus legacy alias `?local` -> `?cache`).
pub const PATH_TOKENS: [&str; 9] = [
    "?audio",
    "?cache", // also aliased as ?local
    "?data",
    "?dictionary",
    "?script",
    "?state",
    "?temp",
    "?user",
    "?video",
];

fn find_token(s: &str) -> Option<(usize, &str)> {
    if s.len() < 5 || !s.starts_with('?') {
        return None;
    }
    if let Some(rest) = s.strip_prefix("?local") {
        return Some((1, rest));
    }
    for (idx, tok) in PATH_TOKENS.iter().enumerate() {
        if let Some(rest) = s.strip_prefix(tok) {
            return Some((idx, rest));
        }
    }
    None
}

fn checked_find_token(s: &str) -> Result<(usize, &str)> {
    find_token(s).ok_or_else(|| Error::InvalidPathToken(s.to_string()))
}

/// Lexically normalize a path (resolving `.` and `..`) without touching the filesystem.
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Manages Aegisub's 9 `?token` directories and encodes/decodes token-prefixed paths.
#[derive(Debug, Clone)]
pub struct PathManager {
    paths: [PathBuf; 9],
}

impl Default for PathManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PathManager {
    /// Initialize platform-appropriate default directories (Windows, macOS, Linux, Android).
    pub fn new() -> Self {
        let mut paths: [PathBuf; 9] = Default::default();
        let temp = std::env::temp_dir();
        paths[6] = temp.clone(); // ?temp

        if let Some(proj) = ProjectDirs::from("org", "Aegisub", "Aegisub") {
            let user_dir = proj.config_dir().to_path_buf();
            let cache_dir = proj.cache_dir().to_path_buf();
            let state_dir = proj
                .state_dir()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| proj.data_local_dir().to_path_buf());
            let data_dir = proj.data_dir().to_path_buf();
            let dict_dir = user_dir.join("dictionaries");

            paths[1] = cache_dir; // ?cache
            paths[2] = data_dir; // ?data
            paths[3] = dict_dir; // ?dictionary
            paths[5] = state_dir; // ?state
            paths[7] = user_dir; // ?user
        } else {
            let fallback = temp.join("aegisub");
            paths[1] = fallback.join("cache");
            paths[2] = fallback.join("data");
            paths[3] = fallback.join("dictionaries");
            paths[5] = fallback.join("state");
            paths[7] = fallback;
        }

        Self { paths }
    }

    /// Decode a path string that may begin with a `?token` (including legacy `?local`).
    pub fn decode(&self, path: &str) -> PathBuf {
        let Some((idx, mut tail)) = find_token(path) else {
            return PathBuf::from(path);
        };
        if self.paths[idx].as_os_str().is_empty() {
            return PathBuf::from(path);
        }
        if let Some(stripped) = tail.strip_prefix('/').or_else(|| tail.strip_prefix('\\')) {
            tail = stripped;
        }
        if tail.is_empty() {
            self.paths[idx].clone()
        } else {
            self.paths[idx].join(tail)
        }
    }

    /// Returns `true` if `path` represents a dummy video or dummy audio source.
    pub fn is_dummy_path(path: &Path) -> bool {
        let s = path.to_string_lossy();
        s.starts_with("?dummy") || s.starts_with("dummy-audio:")
    }

    /// Make `path` relative to `base`.
    ///
    /// Returns `path` unchanged if either is empty, `path` is a dummy path,
    /// or the two paths reside on different roots/volumes.
    pub fn make_relative(path: &Path, base: &Path) -> PathBuf {
        if path.as_os_str().is_empty() || base.as_os_str().is_empty() {
            return path.to_path_buf();
        }
        if Self::is_dummy_path(path) {
            return path.to_path_buf();
        }

        let p_comps: Vec<Component<'_>> = path.components().collect();
        let b_comps: Vec<Component<'_>> = base.components().collect();

        // Check differing Windows drive/UNC prefixes
        if let Some(Component::Prefix(p_pref)) = p_comps.first() {
            match b_comps.first() {
                Some(Component::Prefix(b_pref)) if p_pref == b_pref => {}
                _ => return path.to_path_buf(),
            }
        }

        let mut i = 0usize;
        while i < p_comps.len() && i < b_comps.len() && p_comps[i] == b_comps[i] {
            i += 1;
        }

        let mut result = PathBuf::new();
        for _ in i..b_comps.len() {
            result.push("..");
        }
        for comp in &p_comps[i..] {
            result.push(comp);
        }
        result
    }

    /// Make `path` relative to the directory bound to `token`.
    pub fn make_relative_to_token(&self, path: &Path, token: &str) -> Result<PathBuf> {
        let (idx, _) = checked_find_token(token)?;
        Ok(Self::make_relative(path, &self.paths[idx]))
    }

    /// Resolve a potentially relative `path` against `token` and normalize lexically.
    pub fn make_absolute(&self, path: &Path, token: &str) -> Result<PathBuf> {
        if path.as_os_str().is_empty() {
            return Ok(PathBuf::new());
        }
        let (idx, _) = checked_find_token(token)?;
        if Self::is_dummy_path(path) {
            return Ok(path.to_path_buf());
        }
        let joined = if !self.paths[idx].as_os_str().is_empty() && !path.is_absolute() {
            self.paths[idx].join(path)
        } else {
            path.to_path_buf()
        };
        Ok(normalize_path(&joined))
    }

    /// Encode `path` using whichever configured `?token` produces the shortest component count.
    pub fn encode(&self, path: &Path) -> String {
        let mut shortest = path.to_string_lossy().into_owned();
        let mut best_len = path.components().count();

        for (idx, tok) in PATH_TOKENS.iter().enumerate() {
            if self.paths[idx].as_os_str().is_empty() {
                continue;
            }
            let rel = Self::make_relative(path, &self.paths[idx]);
            let d = rel.components().count();
            if d < best_len {
                best_len = d;
                shortest = PathBuf::from(tok).join(rel).to_string_lossy().into_owned();
            }
        }

        shortest
    }

    /// Bind `token_name` (including `?local` alias) to `token_value`.
    ///
    /// If `token_value` is an existing regular file, its parent directory is stored.
    /// Non-empty relative paths clear the token (matching upstream `Path::SetToken`).
    pub fn set_token(&mut self, token_name: &str, token_value: &Path) -> Result<()> {
        let (idx, _) = checked_find_token(token_name)?;
        if token_value.as_os_str().is_empty() {
            self.paths[idx] = PathBuf::new();
        } else if !token_value.is_absolute() {
            self.paths[idx].clear();
        } else if token_value.is_file() {
            self.paths[idx] = token_value
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| token_value.to_path_buf());
        } else {
            self.paths[idx] = token_value.to_path_buf();
        }
        Ok(())
    }

    /// Convenience helper setting `?user`, `?cache`, and `?state` to `dir`.
    pub fn set_user_dir(&mut self, dir: &Path) -> Result<()> {
        self.set_token("?user", dir)?;
        self.set_token("?cache", dir)?;
        self.set_token("?state", dir)?;
        Ok(())
    }

    /// Inspect the current path bound to `token_name`.
    pub fn token_path(&self, token_name: &str) -> Result<&Path> {
        let (idx, _) = checked_find_token(token_name)?;
        Ok(&self.paths[idx])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_decode_alias_and_dummy() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();

        let mut pm = PathManager::new();
        pm.set_token("?local", root).unwrap();
        assert_eq!(pm.token_path("?cache").unwrap(), root);
        assert_eq!(pm.decode("?cache/foo.ass"), root.join("foo.ass"));
        assert_eq!(pm.decode("?local/foo.ass"), root.join("foo.ass"));
        assert_eq!(pm.decode("?cache"), root);

        assert!(PathManager::is_dummy_path(Path::new("?dummy:23.976:40000:640:480:0:0:0:")));
        assert!(PathManager::is_dummy_path(Path::new("dummy-audio:silence")));
        assert!(!PathManager::is_dummy_path(Path::new("/tmp/video.mkv")));
    }

    #[test]
    fn make_relative_absolute_and_encode() {
        let dir = tempfile::tempdir().unwrap();
        let script_dir = dir.path().join("project").join("subs");
        std::fs::create_dir_all(&script_dir).unwrap();
        let video_file = dir.path().join("project").join("video.mkv");

        let mut pm = PathManager::new();
        pm.set_token("?script", &script_dir).unwrap();

        let rel = pm.make_relative_to_token(&video_file, "?script").unwrap();
        assert_eq!(rel, PathBuf::from("..").join("video.mkv"));

        let abs = pm.make_absolute(&rel, "?script").unwrap();
        assert_eq!(abs, normalize_path(&video_file));

        let sub_file = script_dir.join("ep01.ass");
        let encoded = pm.encode(&sub_file);
        assert!(encoded.starts_with("?script"));
        assert_eq!(pm.decode(&encoded), sub_file);
    }
}
