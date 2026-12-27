//! Internationalization (`aegisub-i18n`) crate for `aegisub-rust`.
//!
//! Provides a complete pure-Rust GNU gettext `.po` parser, safe C-expression
//! plural evaluator, in-memory message catalog, cross-platform locale matching
//! & detection, and a thread-safe global translation runtime with all 34
//! upstream Aegisub `.po` translation catalogs embedded directly into the
//! binary so translations work out-of-the-box on Windows, macOS, Linux, and
//! Android with zero external runtime files.

pub mod catalog;
pub mod locale;
pub mod plural;
pub mod po_parser;

use std::collections::HashMap;
use std::sync::Arc;

use once_cell::sync::Lazy;
use parking_lot::RwLock;
use thiserror::Error;

pub use catalog::{Catalog, Translation};
pub use locale::{
    canonical_locale, detect_best_language, detect_system_locale, find_best_language,
    find_language_info, languages_match, localized_language_name, LanguageInfo, LANGUAGES,
};
pub use plural::{PluralError, PluralRule};
pub use po_parser::{
    parse_po, parse_po_with_options, ParseOptions, PoEntry, PoError, PoFile, PoHeaders,
};

/// Errors returned by the [`I18n`] runtime.
#[derive(Debug, Error)]
pub enum I18nError {
    /// Requested language code does not match any built-in or loaded catalog.
    #[error("unsupported language code: '{0}'")]
    UnsupportedLanguage(String),

    /// Failed to parse an embedded or supplied `.po` catalog.
    #[error("failed to parse PO catalog for '{language}': {source}")]
    CatalogParse {
        language: String,
        #[source]
        source: PoError,
    },
}

/// Return the raw embedded `.po` source text for any language code in
/// `assets/po/LINGUAS`, or `None` for `"en_US"` / unknown codes.
pub fn embedded_po(code: &str) -> Option<&'static str> {
    match code {
        "ar" => Some(include_str!("../../../assets/po/ar.po")),
        "be" => Some(include_str!("../../../assets/po/be.po")),
        "bg" => Some(include_str!("../../../assets/po/bg.po")),
        "ca" => Some(include_str!("../../../assets/po/ca.po")),
        "cs" => Some(include_str!("../../../assets/po/cs.po")),
        "da" => Some(include_str!("../../../assets/po/da.po")),
        "de" => Some(include_str!("../../../assets/po/de.po")),
        "el" => Some(include_str!("../../../assets/po/el.po")),
        "es" => Some(include_str!("../../../assets/po/es.po")),
        "eu" => Some(include_str!("../../../assets/po/eu.po")),
        "fa" => Some(include_str!("../../../assets/po/fa.po")),
        "fi" => Some(include_str!("../../../assets/po/fi.po")),
        "fr_FR" => Some(include_str!("../../../assets/po/fr_FR.po")),
        "gl" => Some(include_str!("../../../assets/po/gl.po")),
        "hu" => Some(include_str!("../../../assets/po/hu.po")),
        "id" => Some(include_str!("../../../assets/po/id.po")),
        "it" => Some(include_str!("../../../assets/po/it.po")),
        "ja" => Some(include_str!("../../../assets/po/ja.po")),
        "ko" => Some(include_str!("../../../assets/po/ko.po")),
        "lt" => Some(include_str!("../../../assets/po/lt.po")),
        "nl" => Some(include_str!("../../../assets/po/nl.po")),
        "pl" => Some(include_str!("../../../assets/po/pl.po")),
        "pt_BR" => Some(include_str!("../../../assets/po/pt_BR.po")),
        "pt_PT" => Some(include_str!("../../../assets/po/pt_PT.po")),
        "ru" => Some(include_str!("../../../assets/po/ru.po")),
        "sr_RS" => Some(include_str!("../../../assets/po/sr_RS.po")),
        "sr_RS@latin" => Some(include_str!("../../../assets/po/sr_RS@latin.po")),
        "sv" => Some(include_str!("../../../assets/po/sv.po")),
        "th" => Some(include_str!("../../../assets/po/th.po")),
        "tr" => Some(include_str!("../../../assets/po/tr.po")),
        "uk_UA" => Some(include_str!("../../../assets/po/uk_UA.po")),
        "vi" => Some(include_str!("../../../assets/po/vi.po")),
        "zh_CN" => Some(include_str!("../../../assets/po/zh_CN.po")),
        "zh_TW" => Some(include_str!("../../../assets/po/zh_TW.po")),
        _ => None,
    }
}

/// Parse and return a fresh [`Catalog`] for one of the built-in languages.
///
/// Accepts exact catalog codes (`"zh_CN"`, `"tr"`) as well as locale aliases
/// (`"zh-Hans"`, `"tr_TR"`, `"en-US"`).
pub fn embedded_catalog(code: &str) -> Result<Catalog, I18nError> {
    let info = find_best_language(code)
        .ok_or_else(|| I18nError::UnsupportedLanguage(code.to_string()))?;

    if info.code == "en_US" {
        return Ok(Catalog::empty());
    }

    let raw = embedded_po(info.code)
        .ok_or_else(|| I18nError::UnsupportedLanguage(code.to_string()))?;

    Catalog::from_po_str(raw, Some(info.code)).map_err(|source| I18nError::CatalogParse {
        language: info.code.to_string(),
        source,
    })
}

struct I18nState {
    current_code: String,
    active: Arc<Catalog>,
    cache: HashMap<String, Arc<Catalog>>,
}

/// Thread-safe internationalization runtime managing active and cached catalogs.
pub struct I18n {
    state: RwLock<I18nState>,
}

impl Default for I18n {
    fn default() -> Self {
        Self::new()
    }
}

impl I18n {
    /// Create a new [`I18n`] runtime initialized to built-in English (`en_US`).
    pub fn new() -> Self {
        let english = Arc::new(Catalog::empty());
        let mut cache = HashMap::new();
        cache.insert("en_US".to_string(), Arc::clone(&english));
        Self {
            state: RwLock::new(I18nState {
                current_code: "en_US".to_string(),
                active: english,
                cache,
            }),
        }
    }

    /// Access the process-wide global [`I18n`] instance.
    pub fn global() -> &'static Self {
        static GLOBAL: Lazy<I18n> = Lazy::new(I18n::new);
        &GLOBAL
    }

    /// Detect the system locale and activate the best matching built-in
    /// language (falling back to `"en_US"`). Returns the activated language code.
    pub fn init_from_system_locale(&self) -> String {
        let best = detect_best_language();
        if self.set_language(best).is_ok() {
            best.to_string()
        } else {
            let _ = self.set_language("en_US");
            "en_US".to_string()
        }
    }

    /// Switch the active language by catalog code or locale identifier
    /// (e.g. `"zh_CN"`, `"zh-Hans"`, `"tr_TR"`, `"ja"`, `"en_US"`).
    ///
    /// Parsed catalogs are cached in memory so subsequent switches are instant.
    pub fn set_language(&self, code: &str) -> Result<(), I18nError> {
        // Fast path: check if an exact custom or cached catalog already exists.
        {
            let mut guard = self.state.write();
            if let Some(cached) = guard.cache.get(code).cloned() {
                guard.current_code = code.to_string();
                guard.active = cached;
                return Ok(());
            }
        }

        let info = find_best_language(code)
            .ok_or_else(|| I18nError::UnsupportedLanguage(code.to_string()))?;
        let canonical_code = info.code;

        // Check cache under the resolved catalog code before parsing.
        {
            let mut guard = self.state.write();
            if let Some(cached) = guard.cache.get(canonical_code).cloned() {
                guard.current_code = canonical_code.to_string();
                guard.active = cached;
                return Ok(());
            }
        }

        // Parse outside the write lock to minimize contention.
        let catalog = Arc::new(embedded_catalog(canonical_code)?);

        let mut guard = self.state.write();
        guard
            .cache
            .insert(canonical_code.to_string(), Arc::clone(&catalog));
        guard.current_code = canonical_code.to_string();
        guard.active = catalog;
        Ok(())
    }

    /// Register and activate a custom runtime [`Catalog`] (for example, loaded
    /// from an external user-supplied `.po` file).
    pub fn set_custom_catalog(&self, code: impl Into<String>, catalog: Catalog) {
        let code = code.into();
        let arc = Arc::new(catalog);
        let mut guard = self.state.write();
        guard.cache.insert(code.clone(), Arc::clone(&arc));
        guard.current_code = code;
        guard.active = arc;
    }

    /// Return the currently active language code (e.g. `"en_US"`, `"zh_CN"`).
    pub fn current_language(&self) -> String {
        self.state.read().current_code.clone()
    }

    /// Return a cheap handle to the currently active [`Catalog`].
    pub fn active_catalog(&self) -> Arc<Catalog> {
        Arc::clone(&self.state.read().active)
    }

    /// Return metadata for all built-in supported languages.
    pub fn available_languages(&self) -> &'static [LanguageInfo] {
        LANGUAGES
    }

    /// Translate a singular message (`msgid`) using the active catalog.
    pub fn tr(&self, msgid: &str) -> String {
        let catalog = self.active_catalog();
        catalog.gettext(msgid).to_string()
    }

    /// Translate a contextual message (`msgctxt`, `msgid`) using the active catalog.
    pub fn tr_ctx(&self, ctx: &str, msgid: &str) -> String {
        let catalog = self.active_catalog();
        catalog.pgettext(ctx, msgid).to_string()
    }

    /// Translate a plural message (`singular`, `plural`, `n`) using the active catalog.
    pub fn tr_plural(&self, singular: &str, plural: &str, n: u64) -> String {
        let catalog = self.active_catalog();
        catalog.ngettext(singular, plural, n).to_string()
    }

    /// Translate a contextual plural message (`ctx`, `singular`, `plural`, `n`)
    /// using the active catalog.
    pub fn tr_ctx_plural(&self, ctx: &str, singular: &str, plural: &str, n: u64) -> String {
        let catalog = self.active_catalog();
        catalog.npgettext(ctx, singular, plural, n).to_string()
    }
}

/// Set the active global language (accepts catalog codes and locale aliases).
pub fn set_language(code: &str) -> Result<(), I18nError> {
    I18n::global().set_language(code)
}

/// Initialize the global runtime from the operating system's current locale.
pub fn init_from_system_locale() -> String {
    I18n::global().init_from_system_locale()
}

/// Return the currently active global language code.
pub fn current_language() -> String {
    I18n::global().current_language()
}

/// Return metadata for all 35 built-in languages (`en_US` + 34 `LINGUAS` catalogs).
pub fn available_languages() -> &'static [LanguageInfo] {
    LANGUAGES
}

/// Check whether a language code or locale alias is supported.
pub fn has_language(code: &str) -> bool {
    find_best_language(code).is_some()
}

/// Return a handle to the currently active global [`Catalog`].
pub fn active_catalog() -> Arc<Catalog> {
    I18n::global().active_catalog()
}

/// Translate `msgid` in the active global language.
pub fn tr(msgid: &str) -> String {
    I18n::global().tr(msgid)
}

/// Translate `msgid` with context `ctx` in the active global language.
pub fn tr_ctx(ctx: &str, msgid: &str) -> String {
    I18n::global().tr_ctx(ctx, msgid)
}

/// Translate a plural message (`singular`, `plural`, count `n`) in the active
/// global language.
pub fn tr_plural(singular: &str, plural: &str, n: u64) -> String {
    I18n::global().tr_plural(singular, plural, n)
}

/// Translate a contextual plural message (`ctx`, `singular`, `plural`, count `n`)
/// in the active global language.
pub fn tr_ctx_plural(ctx: &str, singular: &str, plural: &str, n: u64) -> String {
    I18n::global().tr_ctx_plural(ctx, singular, plural, n)
}

/// Ergonomic translation macro supporting simple, contextual, and plural lookups.
///
/// # Examples
/// ```
/// use aegisub_i18n::t;
///
/// let label = t!("Language");
/// let title = t!(ctx: "dialog title", "Open Audio File");
/// let count_msg = t!(plural: "Selection was set to one line", "Selection was set to %u lines", 3);
/// let ctx_plural = t!(ctx: "subtitle", plural: "One line", "%u lines", 2);
/// ```
#[macro_export]
macro_rules! t {
    (ctx: $ctx:expr, plural: $singular:expr, $plural:expr, $n:expr $(,)?) => {
        $crate::tr_ctx_plural($ctx, $singular, $plural, ($n) as u64)
    };
    (ctx: $ctx:expr, $msgid:expr $(,)?) => {
        $crate::tr_ctx($ctx, $msgid)
    };
    (plural: $singular:expr, $plural:expr, $n:expr $(,)?) => {
        $crate::tr_plural($singular, $plural, ($n) as u64)
    };
    ($msgid:expr $(,)?) => {
        $crate::tr($msgid)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    static GLOBAL_TEST_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

    #[test]
    fn all_embedded_po_catalogs_parse_cleanly() {
        let mut embedded_count = 0usize;
        for lang in available_languages() {
            if lang.code == "en_US" {
                assert!(embedded_po(lang.code).is_none());
                continue;
            }
            let raw = embedded_po(lang.code)
                .unwrap_or_else(|| panic!("missing embedded PO for {}", lang.code));
            assert!(!raw.is_empty(), "empty embedded PO for {}", lang.code);

            let catalog = embedded_catalog(lang.code)
                .unwrap_or_else(|e| panic!("failed to parse {}.po: {e}", lang.code));
            assert!(
                !catalog.is_empty(),
                "expected non-empty translations in {}.po",
                lang.code
            );
            embedded_count += 1;
        }
        assert_eq!(embedded_count, 34);
    }

    #[test]
    fn embedded_zh_cn_translations_and_context_and_plural() {
        let i18n = I18n::new();
        i18n.set_language("zh_CN").expect("load zh_CN");
        assert_eq!(i18n.current_language(), "zh_CN");

        assert_eq!(i18n.tr("Language"), "语言");
        assert_eq!(i18n.tr("Please choose a language:"), "请选择语言：");
        assert_eq!(i18n.tr("Horizontal zoom"), "水平缩放");
        assert_eq!(i18n.tr("Audio Volume"), "音量");
        assert_eq!(i18n.tr_ctx("dialog title", "Open Audio File"), "打开音频文件");
        assert_eq!(
            i18n.tr_plural(
                "Selection was set to one line",
                "Selection was set to %u lines",
                1
            ),
            "所选被设为 %u 行"
        );
        assert_eq!(
            i18n.tr_plural(
                "Selection was set to one line",
                "Selection was set to %u lines",
                42
            ),
            "所选被设为 %u 行"
        );
        // Unknown msgid falls back to original English string.
        assert_eq!(i18n.tr("__nonexistent_key__"), "__nonexistent_key__");
    }

    #[test]
    fn embedded_zh_tw_and_ja_translations_and_fuzzy_skip() {
        let i18n = I18n::new();

        // zh_TW via BCP-47 alias zh-Hant
        i18n.set_language("zh-Hant").expect("load zh_TW via zh-Hant");
        assert_eq!(i18n.current_language(), "zh_TW");
        assert_eq!(i18n.tr("Language"), "語言");
        assert_eq!(i18n.tr("Audio Volume"), "音量");
        // Untranslated entry in zh_TW.po falls back to English msgid.
        assert_eq!(
            i18n.tr("Please choose a language:"),
            "Please choose a language:"
        );

        // ja via ja_JP alias
        i18n.set_language("ja_JP").expect("load ja via ja_JP");
        assert_eq!(i18n.current_language(), "ja");
        assert_eq!(i18n.tr("Horizontal zoom"), "水平方向ズーム");
        assert_eq!(i18n.tr("Audio Volume"), "音量");
        // Marked `#, fuzzy` in ja.po -> skipped and falls back to English msgid.
        assert_eq!(
            i18n.tr("Please choose a language:"),
            "Please choose a language:"
        );
        // Empty msgstr in ja.po -> falls back to English msgid.
        assert_eq!(i18n.tr("Language"), "Language");
    }

    #[test]
    fn embedded_russian_arabic_serbian_catalogs() {
        let i18n = I18n::new();

        i18n.set_language("ru").expect("load ru");
        assert_eq!(i18n.tr("Language"), "Язык (Language)");
        assert_eq!(
            i18n.tr_plural(
                "Selection was set to one line",
                "Selection was set to %u lines",
                1
            ),
            "Выбор был установлен на %u строку"
        );
        assert_eq!(
            i18n.tr_plural(
                "Selection was set to one line",
                "Selection was set to %u lines",
                2
            ),
            "Выбор был установлен на %u строки"
        );
        assert_eq!(
            i18n.tr_plural(
                "Selection was set to one line",
                "Selection was set to %u lines",
                5
            ),
            "Выбор был установлен на %u строк"
        );
        assert_eq!(
            i18n.tr_plural(
                "Selection was set to one line",
                "Selection was set to %u lines",
                21
            ),
            "Выбор был установлен на %u строку"
        );

        i18n.set_language("ar").expect("load ar");
        assert_eq!(i18n.tr("Language"), "اللغة");

        i18n.set_language("sr_RS").expect("load sr_RS");
        assert_eq!(i18n.tr("Language"), "Језик");

        i18n.set_language("sr-Latn-RS").expect("load sr_RS@latin");
        assert_eq!(i18n.current_language(), "sr_RS@latin");
        assert_eq!(i18n.tr("Language"), "Jezik");
    }

    #[test]
    fn global_runtime_and_t_macro() {
        let _guard = GLOBAL_TEST_LOCK.lock();

        set_language("zh-Hans").expect("set zh-Hans");
        assert_eq!(current_language(), "zh_CN");
        assert_eq!(t!("Language"), "语言");
        assert_eq!(t!(ctx: "dialog title", "Open Audio File"), "打开音频文件");
        assert_eq!(
            t!(
                plural: "Selection was set to one line",
                "Selection was set to %u lines",
                3
            ),
            "所选被设为 %u 行"
        );

        // Regression alias: tr_TR -> tr
        set_language("tr_TR").expect("set tr_TR");
        assert_eq!(current_language(), "tr");
        assert!(has_language("tr_TR"));

        // Unsupported language returns error and preserves current language.
        assert!(matches!(
            set_language("xx_ZZ"),
            Err(I18nError::UnsupportedLanguage(_))
        ));
        assert_eq!(current_language(), "tr");

        // Reset back to en_US
        set_language("en_US").expect("reset to en_US");
        assert_eq!(current_language(), "en_US");
        assert_eq!(t!("Language"), "Language");
        assert_eq!(
            t!(plural: "One line", "%u lines", 1),
            "One line"
        );
        assert_eq!(
            t!(plural: "One line", "%u lines", 5),
            "%u lines"
        );
    }
}
