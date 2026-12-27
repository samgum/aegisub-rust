//! Supported language metadata, locale matching, and cross-platform system
//! locale detection.
//!
//! Includes metadata for English (`en_US`) plus all 34 translation catalogs
//! listed in `assets/po/LINGUAS`, faithful `languages_match` semantics matching
//! upstream `src/language_match.h`, and native locale auto-detection across
//! Windows, macOS, Linux, and Android.

use serde::Serialize;

/// Static metadata describing a supported Aegisub UI language.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct LanguageInfo {
    /// Catalog code matching `assets/po/LINGUAS` (or `"en_US"` for built-in English).
    pub code: &'static str,
    /// Native endonym (e.g. `"简体中文"`, `"日本語"`, `"Türkçe"`).
    pub native_name: &'static str,
    /// English display name (e.g. `"Chinese (Simplified)"`, `"Japanese"`).
    pub english_name: &'static str,
    /// Canonical POSIX locale identifier (e.g. `"tr_TR"` for `"tr"`).
    pub canonical_locale: &'static str,
}

impl LanguageInfo {
    /// Human-readable label suitable for a language picker UI.
    pub fn display_name(&self) -> String {
        if self.native_name == self.english_name {
            self.native_name.to_string()
        } else {
            format!("{} ({})", self.native_name, self.english_name)
        }
    }
}

/// All supported UI languages: built-in English (`en_US`) followed by all 34
/// languages in `assets/po/LINGUAS`.
pub const LANGUAGES: &[LanguageInfo] = &[
    LanguageInfo {
        code: "en_US",
        native_name: "English (US)",
        english_name: "English (US)",
        canonical_locale: "en_US",
    },
    LanguageInfo {
        code: "ar",
        native_name: "العربية",
        english_name: "Arabic",
        canonical_locale: "ar_SA",
    },
    LanguageInfo {
        code: "be",
        native_name: "Беларуская",
        english_name: "Belarusian",
        canonical_locale: "be_BY",
    },
    LanguageInfo {
        code: "bg",
        native_name: "Български",
        english_name: "Bulgarian",
        canonical_locale: "bg_BG",
    },
    LanguageInfo {
        code: "ca",
        native_name: "Català",
        english_name: "Catalan",
        canonical_locale: "ca_ES",
    },
    LanguageInfo {
        code: "cs",
        native_name: "Čeština",
        english_name: "Czech",
        canonical_locale: "cs_CZ",
    },
    LanguageInfo {
        code: "da",
        native_name: "Dansk",
        english_name: "Danish",
        canonical_locale: "da_DK",
    },
    LanguageInfo {
        code: "de",
        native_name: "Deutsch",
        english_name: "German",
        canonical_locale: "de_DE",
    },
    LanguageInfo {
        code: "el",
        native_name: "Ελληνικά",
        english_name: "Greek",
        canonical_locale: "el_GR",
    },
    LanguageInfo {
        code: "es",
        native_name: "Español",
        english_name: "Spanish",
        canonical_locale: "es_ES",
    },
    LanguageInfo {
        code: "eu",
        native_name: "Euskara",
        english_name: "Basque",
        canonical_locale: "eu_ES",
    },
    LanguageInfo {
        code: "fa",
        native_name: "فارسی",
        english_name: "Persian",
        canonical_locale: "fa_IR",
    },
    LanguageInfo {
        code: "fi",
        native_name: "Suomi",
        english_name: "Finnish",
        canonical_locale: "fi_FI",
    },
    LanguageInfo {
        code: "fr_FR",
        native_name: "Français",
        english_name: "French",
        canonical_locale: "fr_FR",
    },
    LanguageInfo {
        code: "gl",
        native_name: "Galego",
        english_name: "Galician",
        canonical_locale: "gl_ES",
    },
    LanguageInfo {
        code: "hu",
        native_name: "Magyar",
        english_name: "Hungarian",
        canonical_locale: "hu_HU",
    },
    LanguageInfo {
        code: "id",
        native_name: "Bahasa Indonesia",
        english_name: "Indonesian",
        canonical_locale: "id_ID",
    },
    LanguageInfo {
        code: "it",
        native_name: "Italiano",
        english_name: "Italian",
        canonical_locale: "it_IT",
    },
    LanguageInfo {
        code: "ja",
        native_name: "日本語",
        english_name: "Japanese",
        canonical_locale: "ja_JP",
    },
    LanguageInfo {
        code: "ko",
        native_name: "한국어",
        english_name: "Korean",
        canonical_locale: "ko_KR",
    },
    LanguageInfo {
        code: "lt",
        native_name: "Lietuvių",
        english_name: "Lithuanian",
        canonical_locale: "lt_LT",
    },
    LanguageInfo {
        code: "nl",
        native_name: "Nederlands",
        english_name: "Dutch",
        canonical_locale: "nl_NL",
    },
    LanguageInfo {
        code: "pl",
        native_name: "Polski",
        english_name: "Polish",
        canonical_locale: "pl_PL",
    },
    LanguageInfo {
        code: "pt_BR",
        native_name: "Português (Brasil)",
        english_name: "Portuguese (Brazil)",
        canonical_locale: "pt_BR",
    },
    LanguageInfo {
        code: "pt_PT",
        native_name: "Português (Portugal)",
        english_name: "Portuguese (Portugal)",
        canonical_locale: "pt_PT",
    },
    LanguageInfo {
        code: "ru",
        native_name: "Русский",
        english_name: "Russian",
        canonical_locale: "ru_RU",
    },
    LanguageInfo {
        code: "sr_RS",
        native_name: "Српски (ћирилица)",
        english_name: "Serbian (Cyrillic)",
        canonical_locale: "sr_RS",
    },
    LanguageInfo {
        code: "sr_RS@latin",
        native_name: "Srpski (latinica)",
        english_name: "Serbian (Latin)",
        canonical_locale: "sr_RS@latin",
    },
    LanguageInfo {
        code: "sv",
        native_name: "Svenska",
        english_name: "Swedish",
        canonical_locale: "sv_SE",
    },
    LanguageInfo {
        code: "th",
        native_name: "ไทย",
        english_name: "Thai",
        canonical_locale: "th_TH",
    },
    LanguageInfo {
        code: "tr",
        native_name: "Türkçe",
        english_name: "Turkish",
        canonical_locale: "tr_TR",
    },
    LanguageInfo {
        code: "uk_UA",
        native_name: "Українська",
        english_name: "Ukrainian",
        canonical_locale: "uk_UA",
    },
    LanguageInfo {
        code: "vi",
        native_name: "Tiếng Việt",
        english_name: "Vietnamese",
        canonical_locale: "vi_VN",
    },
    LanguageInfo {
        code: "zh_CN",
        native_name: "简体中文",
        english_name: "Chinese (Simplified)",
        canonical_locale: "zh_CN",
    },
    LanguageInfo {
        code: "zh_TW",
        native_name: "繁體中文",
        english_name: "Chinese (Traditional)",
        canonical_locale: "zh_TW",
    },
];

/// Return metadata for a language by exact catalog code or matching locale.
pub fn find_language_info(code: &str) -> Option<&'static LanguageInfo> {
    if let Some(exact) = LANGUAGES.iter().find(|info| info.code == code) {
        return Some(exact);
    }
    LANGUAGES
        .iter()
        .find(|info| languages_match(info.code, code))
}

/// Find the best available catalog language for an arbitrary locale string.
///
/// First attempts an exact canonical match via [`languages_match`] (so
/// `"tr_TR"` matches `"tr"`, `"zh-Hans"` matches `"zh_CN"`, `"sr-Latn"`
/// matches `"sr_RS@latin"`). If no exact regional match exists, falls back by
/// script or base language (e.g. `"zh-HK"` -> `"zh_TW"`, `"es_MX"` -> `"es"`,
/// `"en_GB"` -> `"en_US"`).
pub fn find_best_language(locale: &str) -> Option<&'static LanguageInfo> {
    if let Some(info) = find_language_info(locale) {
        return Some(info);
    }

    let parsed = parse_locale(locale)?;

    // Chinese script / regional fallback.
    if parsed.lang == "zh" {
        let is_traditional = matches!(parsed.script.as_deref(), Some("Hant"))
            || matches!(parsed.region.as_deref(), Some("TW" | "HK" | "MO"));
        let target = if is_traditional { "zh_TW" } else { "zh_CN" };
        return LANGUAGES.iter().find(|info| info.code == target);
    }

    // Serbian script fallback.
    if parsed.lang == "sr" {
        let target = if matches!(parsed.script.as_deref(), Some("Latn")) {
            "sr_RS@latin"
        } else {
            "sr_RS"
        };
        return LANGUAGES.iter().find(|info| info.code == target);
    }

    // Portuguese regional fallback (Portugal default unless Brazil).
    if parsed.lang == "pt" {
        let target = if matches!(parsed.region.as_deref(), Some("BR")) {
            "pt_BR"
        } else {
            "pt_PT"
        };
        return LANGUAGES.iter().find(|info| info.code == target);
    }

    // Base language fallback (e.g. `de_AT` -> `de`, `es_419` -> `es`, `en_GB` -> `en_US`).
    LANGUAGES.iter().find(|info| {
        parse_locale(info.code)
            .map(|p| p.lang == parsed.lang)
            .unwrap_or(false)
    })
}

/// Return a localized display name for a language code (matching upstream
/// `LocalizedLanguageName`), falling back to the raw code if unknown.
pub fn localized_language_name(code: &str) -> String {
    find_best_language(code)
        .map(LanguageInfo::display_name)
        .unwrap_or_else(|| code.to_string())
}

/// Check whether two locale identifiers refer to the same canonical language.
///
/// Faithfully matches upstream `src/language_match.h` (`LanguagesMatch`):
/// - Exact matches (`"en_US"` vs `"en_US"` or `"en-US"`) return `true`.
/// - Base language aliases matching their canonical regional locale (`"tr"` vs
///   `"tr_TR"`, `"de"` vs `"de_DE"`, `"ja"` vs `"ja_JP"`, `"fr"` vs `"fr_FR"`,
///   `"uk"` vs `"uk_UA"`) return `true`.
/// - Script-equivalent tags (`"zh_CN"` vs `"zh-Hans"` / `"zh-Hans-CN"`,
///   `"zh_TW"` vs `"zh-Hant"` / `"zh-Hant-TW"`, `"sr_RS@latin"` vs `"sr-Latn"`
///   / `"sr-Latn-RS"`, `"sr_RS"` vs `"sr"` / `"sr-Cyrl-RS"`) return `true`.
/// - Distinct regional variants (`"en_GB"` vs `"en_US"`, `"pt_BR"` vs
///   `"pt_PT"`, `"zh_CN"` vs `"zh_TW"`) return `false`.
/// - Unrelated languages (`"de"` vs `"tr"`) return `false`.
pub fn languages_match(a: &str, b: &str) -> bool {
    let Some(pa) = parse_locale(a) else {
        return false;
    };
    let Some(pb) = parse_locale(b) else {
        return false;
    };
    canonicalize_locale(&pa) == canonicalize_locale(&pb)
}

/// Return the canonical POSIX locale representation for a locale tag, or `None`
/// if the tag cannot be parsed (e.g. empty or `"C"`/`"POSIX"`).
pub fn canonical_locale(locale: &str) -> Option<String> {
    parse_locale(locale).map(|p| canonicalize_locale(&p))
}

/// Detect the operating system's preferred UI locale across Windows, macOS,
/// Linux, and Android.
///
/// Environment variables (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`) are
/// checked first on all platforms so users and CI environments can override
/// the locale consistently; native OS APIs are queried on Windows, macOS, and
/// Android when environment variables are unset.
pub fn detect_system_locale() -> Option<String> {
    if let Some(env_loc) = detect_env_locale() {
        return Some(env_loc);
    }

    #[cfg(target_os = "windows")]
    if let Some(win_loc) = detect_windows_locale() {
        return Some(win_loc);
    }

    #[cfg(target_os = "macos")]
    if let Some(mac_loc) = detect_macos_locale() {
        return Some(mac_loc);
    }

    #[cfg(target_os = "android")]
    if let Some(android_loc) = detect_android_locale() {
        return Some(android_loc);
    }

    None
}

/// Detect the best supported Aegisub language code for the current system,
/// falling back to `"en_US"`.
pub fn detect_best_language() -> &'static str {
    detect_system_locale()
        .and_then(|loc| find_best_language(&loc))
        .map(|info| info.code)
        .unwrap_or("en_US")
}

fn detect_env_locale() -> Option<String> {
    // `LANGUAGE` is a colon-separated GNU gettext priority list (e.g. `zh_CN:zh:en_US`).
    if let Ok(val) = std::env::var("LANGUAGE") {
        for item in val.split(':') {
            let trimmed = item.trim();
            if is_usable_locale_env(trimmed) {
                return Some(trimmed.to_string());
            }
        }
    }

    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if is_usable_locale_env(trimmed) {
                return Some(trimmed.to_string());
            }
        }
    }

    None
}

fn is_usable_locale_env(val: &str) -> bool {
    if val.is_empty() {
        return false;
    }
    let base = val.split('.').next().unwrap_or(val);
    !base.eq_ignore_ascii_case("C") && !base.eq_ignore_ascii_case("POSIX")
}

#[cfg(target_os = "windows")]
fn detect_windows_locale() -> Option<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
    }

    // LOCALE_NAME_MAX_LENGTH is 85 on Windows.
    let mut buf = [0u16; 85];
    // SAFETY: `buf` is a valid mutable buffer of `buf.len()` UTF-16 code units.
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len > 1 {
        let raw = &buf[..(len as usize - 1)];
        let locale = String::from_utf16_lossy(raw);
        if !locale.is_empty() {
            return Some(locale);
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn detect_macos_locale() -> Option<String> {
    use std::ffi::{c_char, c_void, CStr};

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFLocaleCopyCurrent() -> *const c_void;
        fn CFLocaleGetIdentifier(locale: *const c_void) -> *const c_void;
        fn CFStringGetCString(
            the_string: *const c_void,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(cf: *const c_void);
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    // SAFETY: Standard CoreFoundation APIs; `locale` is released before returning,
    // and `ident` is a borrowed reference valid for the lifetime of `locale`.
    unsafe {
        let locale = CFLocaleCopyCurrent();
        if locale.is_null() {
            return None;
        }
        let ident = CFLocaleGetIdentifier(locale);
        let mut result = None;
        if !ident.is_null() {
            let mut buf = [0 as c_char; 128];
            let ok = CFStringGetCString(
                ident,
                buf.as_mut_ptr(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            );
            if ok != 0 {
                if let Ok(s) = CStr::from_ptr(buf.as_ptr()).to_str() {
                    if !s.is_empty() {
                        result = Some(s.to_string());
                    }
                }
            }
        }
        CFRelease(locale);
        result
    }
}

#[cfg(target_os = "android")]
fn detect_android_locale() -> Option<String> {
    use std::ffi::{c_char, c_int, CStr};

    extern "C" {
        fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int;
    }

    fn get_prop(name: &[u8]) -> Option<String> {
        let mut buf = [0 as c_char; 92]; // PROP_VALUE_MAX = 92
        // SAFETY: `name` is NUL-terminated and `buf` has 92 writable bytes.
        let len = unsafe { __system_property_get(name.as_ptr() as *const c_char, buf.as_mut_ptr()) };
        if len > 0 {
            // SAFETY: `__system_property_get` NUL-terminates `buf`.
            if let Ok(s) = unsafe { CStr::from_ptr(buf.as_ptr()) }.to_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    }

    if let Some(loc) = get_prop(b"persist.sys.locale\0") {
        return Some(loc);
    }
    if let Some(loc) = get_prop(b"ro.product.locale\0") {
        return Some(loc);
    }
    if let Some(lang) = get_prop(b"persist.sys.language\0") {
        if let Some(country) = get_prop(b"persist.sys.country\0") {
            return Some(format!("{lang}_{country}"));
        }
        return Some(lang);
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedLocale {
    lang: String,
    script: Option<String>,
    region: Option<String>,
}

fn parse_locale(raw: &str) -> Option<ParsedLocale> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Separate POSIX `@modifier` (e.g. `sr_RS.UTF-8@latin`).
    let (before_at, modifier) = match trimmed.split_once('@') {
        Some((head, m)) => (head, Some(m.trim())),
        None => (trimmed, None),
    };

    // Strip encoding suffix (e.g. `.UTF-8`).
    let core = before_at.split('.').next().unwrap_or(before_at).trim();
    if core.is_empty() || core.eq_ignore_ascii_case("C") || core.eq_ignore_ascii_case("POSIX") {
        return None;
    }

    let mut parts = core.split(['_', '-']).filter(|s| !s.is_empty());
    let raw_lang = parts.next()?;
    if raw_lang.len() < 2 || raw_lang.len() > 3 || !raw_lang.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    let lang = raw_lang.to_ascii_lowercase();

    let mut script: Option<String> = None;
    let mut region: Option<String> = None;

    for part in parts {
        if script.is_none() && part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
            let mut chars = part.chars();
            let first = chars.next().unwrap().to_ascii_uppercase();
            let rest: String = chars.map(|c| c.to_ascii_lowercase()).collect();
            script = Some(format!("{first}{rest}"));
        } else if region.is_none()
            && ((part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()))
                || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit())))
        {
            region = Some(part.to_ascii_uppercase());
        }
    }

    if let Some(m) = modifier {
        if m.eq_ignore_ascii_case("latin") {
            script = Some("Latn".to_string());
        } else if m.eq_ignore_ascii_case("cyrillic") {
            script = Some("Cyrl".to_string());
        }
    }

    Some(ParsedLocale {
        lang,
        script,
        region,
    })
}

fn canonicalize_locale(parsed: &ParsedLocale) -> String {
    match parsed.lang.as_str() {
        "zh" => match (parsed.script.as_deref(), parsed.region.as_deref()) {
            (Some("Hant"), None | Some("TW")) => "zh_TW".to_string(),
            (Some("Hant"), Some(r)) => format!("zh_{r}"),
            (Some("Hans"), None | Some("CN")) => "zh_CN".to_string(),
            (Some("Hans"), Some(r)) => format!("zh_{r}"),
            (_, Some(r)) => format!("zh_{r}"),
            (_, None) => "zh_CN".to_string(),
        },
        "sr" => {
            let region = parsed.region.as_deref().unwrap_or("RS");
            if matches!(parsed.script.as_deref(), Some("Latn")) {
                format!("sr_{region}@latin")
            } else {
                format!("sr_{region}")
            }
        }
        other => {
            if let Some(ref r) = parsed.region {
                format!("{other}_{r}")
            } else if let Some(default_region) = default_canonical_region(other) {
                format!("{other}_{default_region}")
            } else {
                other.to_string()
            }
        }
    }
}

/// Canonical default regional locale for bare ISO 639-1 language codes
/// (matching wxWidgets `CanonicalRef` semantics in upstream `language_match.h`).
fn default_canonical_region(lang: &str) -> Option<&'static str> {
    match lang {
        "ar" => Some("SA"),
        "be" => Some("BY"),
        "bg" => Some("BG"),
        "ca" => Some("ES"),
        "cs" => Some("CZ"),
        "da" => Some("DK"),
        "de" => Some("DE"),
        "el" => Some("GR"),
        "en" => Some("US"),
        "es" => Some("ES"),
        "eu" => Some("ES"),
        "fa" => Some("IR"),
        "fi" => Some("FI"),
        "fr" => Some("FR"),
        "gl" => Some("ES"),
        "hu" => Some("HU"),
        "id" => Some("ID"),
        "it" => Some("IT"),
        "ja" => Some("JP"),
        "ko" => Some("KR"),
        "lt" => Some("LT"),
        "nl" => Some("NL"),
        "pl" => Some("PL"),
        "pt" => Some("PT"),
        "ru" => Some("RU"),
        "sr" => Some("RS"),
        "sv" => Some("SE"),
        "th" => Some("TH"),
        "tr" => Some("TR"),
        "uk" => Some("UA"),
        "vi" => Some("VN"),
        "zh" => Some("CN"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_language_match_cases() {
        // Exact language
        assert!(languages_match("en_US", "en_US"));
        assert!(languages_match("en-US", "en_US"));

        // Regression test for upstream #211: tr_TR vs tr
        assert!(languages_match("tr_TR", "tr"));
        assert!(languages_match("tr", "tr_TR"));
        assert!(languages_match("tr-TR", "tr"));

        // Distinct regional locales
        assert!(!languages_match("en_GB", "en_US"));
        assert!(!languages_match("pt_BR", "pt_PT"));
        assert!(!languages_match("zh_CN", "zh_TW"));

        // Unrelated languages
        assert!(!languages_match("de", "tr"));
        assert!(!languages_match("ja", "ko"));
    }

    #[test]
    fn script_and_encoding_matching() {
        assert!(languages_match("zh_CN", "zh-Hans"));
        assert!(languages_match("zh_CN", "zh-Hans-CN"));
        assert!(languages_match("zh_CN.UTF-8", "zh_CN"));
        assert!(languages_match("zh_TW", "zh-Hant"));
        assert!(languages_match("zh_TW", "zh-Hant-TW"));
        assert!(!languages_match("zh-Hans", "zh-Hant"));

        assert!(languages_match("sr_RS@latin", "sr-Latn"));
        assert!(languages_match("sr_RS@latin", "sr-Latn-RS"));
        assert!(languages_match("sr_RS.UTF-8@latin", "sr_RS@latin"));
        assert!(languages_match("sr_RS", "sr"));
        assert!(languages_match("sr_RS", "sr-Cyrl-RS"));
        assert!(!languages_match("sr_RS", "sr_RS@latin"));

        assert!(languages_match("fr", "fr_FR"));
        assert!(languages_match("uk", "uk_UA"));
        assert!(languages_match("ja", "ja_JP"));
        assert!(languages_match("de", "de_DE"));
    }

    #[test]
    fn best_language_resolution_and_table_completeness() {
        // 1 built-in en_US + 34 LINGUAS languages = 35 total.
        assert_eq!(LANGUAGES.len(), 35);

        assert_eq!(find_best_language("tr_TR").unwrap().code, "tr");
        assert_eq!(find_best_language("zh-Hans-CN").unwrap().code, "zh_CN");
        assert_eq!(find_best_language("zh-Hant-TW").unwrap().code, "zh_TW");
        assert_eq!(find_best_language("zh-HK").unwrap().code, "zh_TW");
        assert_eq!(find_best_language("sr-Latn-RS").unwrap().code, "sr_RS@latin");
        assert_eq!(find_best_language("es-MX").unwrap().code, "es");
        assert_eq!(find_best_language("en-GB").unwrap().code, "en_US");
        assert_eq!(find_best_language("pt-BR").unwrap().code, "pt_BR");
        assert_eq!(find_best_language("pt-PT").unwrap().code, "pt_PT");
        assert_eq!(find_best_language("C"), None);
    }
}
