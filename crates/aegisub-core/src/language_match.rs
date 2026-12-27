//! Locale / language descriptor matching (handling base language vs regional canonical aliases).
//!
//! Faithful port of `src/language_match.h`.

use serde::{Deserialize, Serialize};

/// Language metadata equivalent to `wxLanguageInfo`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LanguageInfo {
    /// Numeric language identifier (e.g., platform or catalog enum ID).
    pub language: i32,
    /// Canonical locale name (e.g. `"tr"`, `"tr_TR"`, `"zh_CN"`).
    pub canonical_name: String,
    /// Optional regional alias that a base language refers to (e.g. `"tr_TR"` for `"tr"`).
    pub canonical_ref: String,
}

impl LanguageInfo {
    /// Construct a new `LanguageInfo`.
    pub fn new(
        language: i32,
        canonical_name: impl Into<String>,
        canonical_ref: impl Into<String>,
    ) -> Self {
        Self {
            language,
            canonical_name: canonical_name.into(),
            canonical_ref: canonical_ref.into(),
        }
    }

    /// Return `canonical_ref` if non-empty, otherwise `canonical_name`.
    #[inline]
    pub fn canonical_locale(&self) -> &str {
        if self.canonical_ref.is_empty() {
            &self.canonical_name
        } else {
            &self.canonical_ref
        }
    }
}

/// Check whether two language descriptions refer to the same locale.
///
/// Matches upstream `LanguagesMatch(wxLanguageInfo const& left, wxLanguageInfo const& right)`.
pub fn languages_match(left: &LanguageInfo, right: &LanguageInfo) -> bool {
    left.language == right.language || left.canonical_locale() == right.canonical_locale()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_exact_id_or_canonical_alias() {
        let tr_base = LanguageInfo::new(100, "tr", "tr_TR");
        let tr_regional = LanguageInfo::new(101, "tr_TR", "");
        let en_us = LanguageInfo::new(200, "en_US", "");
        let en_us_same_id = LanguageInfo::new(200, "en", "");

        assert!(languages_match(&tr_base, &tr_regional));
        assert!(languages_match(&tr_regional, &tr_base));
        assert!(languages_match(&en_us, &en_us_same_id));
        assert!(!languages_match(&tr_base, &en_us));
    }
}
