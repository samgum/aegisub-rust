//! Message catalog for fast runtime translation lookup.
//!
//! Stores parsed `.po` translations keyed by `(Option<msgctxt>, msgid)` and
//! implements GNU gettext's `gettext`, `pgettext`, `ngettext`, and `npgettext`
//! semantics with safe fallback to the original English source string.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::plural::PluralRule;
use crate::po_parser::{
    parse_po, parse_po_with_options, ParseOptions, PoError, PoFile, PoHeaders,
};

/// A translated entry stored inside a [`Catalog`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Translation {
    /// Singular message translation (`msgstr`).
    Singular(String),
    /// Plural message translation (`msgstr[0]`, `msgstr[1]`, ...).
    Plural {
        /// Original plural source string (`msgid_plural`), if present.
        msgid_plural: Option<String>,
        /// Translated forms indexed by the catalog's [`PluralRule`].
        forms: Vec<String>,
    },
}

impl Translation {
    /// Return the singular translation string if non-empty.
    pub fn singular(&self) -> Option<&str> {
        match self {
            Translation::Singular(s) => (!s.is_empty()).then_some(s.as_str()),
            Translation::Plural { forms, .. } => forms
                .first()
                .map(String::as_str)
                .filter(|s| !s.is_empty()),
        }
    }

    /// Return the plural form at `index`, falling back cleanly if the catalog
    /// entry provides fewer forms than the plural rule's output range.
    pub fn plural(&self, index: usize) -> Option<&str> {
        match self {
            Translation::Singular(s) => (!s.is_empty()).then_some(s.as_str()),
            Translation::Plural { forms, .. } => {
                if forms.is_empty() {
                    return None;
                }
                if let Some(form) = forms.get(index) {
                    return (!form.is_empty()).then_some(form.as_str());
                }
                // Some legacy PO files omit Plural-Forms and store only 2 forms
                // for a 3-form language; clamp to the last non-empty form.
                forms
                    .iter()
                    .rev()
                    .find(|s| !s.is_empty())
                    .map(String::as_str)
            }
        }
    }

    /// Return `true` if all translation strings in this entry are empty.
    pub fn is_empty(&self) -> bool {
        match self {
            Translation::Singular(s) => s.is_empty(),
            Translation::Plural { forms, .. } => forms.iter().all(String::is_empty),
        }
    }
}

/// In-memory translation catalog for a single language.
#[derive(Debug, Clone)]
pub struct Catalog {
    entries: HashMap<(Option<String>, String), Translation>,
    headers: PoHeaders,
    plural_rule: PluralRule,
    language: Option<String>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self::empty()
    }
}

impl Catalog {
    /// Create an empty catalog (pass-through English fallback).
    pub fn empty() -> Self {
        Self {
            entries: HashMap::new(),
            headers: PoHeaders::default(),
            plural_rule: PluralRule::default(),
            language: Some("en_US".to_string()),
        }
    }

    /// Parse a `.po` document into a [`Catalog`] using default options
    /// (skipping fuzzy entries).
    pub fn from_po_str(po_source: &str, lang_hint: Option<&str>) -> Result<Self, PoError> {
        let po = parse_po(po_source)?;
        Ok(Self::from_po_file(po, lang_hint))
    }

    /// Parse a `.po` document into a [`Catalog`] with explicit [`ParseOptions`].
    pub fn from_po_str_with_options(
        po_source: &str,
        options: ParseOptions,
        lang_hint: Option<&str>,
    ) -> Result<Self, PoError> {
        let po = parse_po_with_options(po_source, options)?;
        Ok(Self::from_po_file(po, lang_hint))
    }

    /// Build a [`Catalog`] from a previously parsed [`PoFile`].
    pub fn from_po_file(po: PoFile, lang_hint: Option<&str>) -> Self {
        let language = lang_hint
            .map(str::to_owned)
            .or_else(|| po.headers.language.clone());

        let plural_rule = po
            .headers
            .plural_expr
            .as_deref()
            .and_then(|expr| PluralRule::parse(po.headers.nplurals.unwrap_or(2), expr).ok())
            .or_else(|| {
                po.headers
                    .plural_forms
                    .as_deref()
                    .and_then(|raw| PluralRule::parse_header(raw).ok())
            })
            .or_else(|| language.as_deref().map(PluralRule::for_language))
            .unwrap_or_default();

        let mut entries = HashMap::with_capacity(po.entries.len());

        for entry in po.entries {
            if entry.msgid.is_empty() && entry.msgctxt.is_none() {
                continue;
            }

            let translation = if entry.msgid_plural.is_some() || entry.msgstr.len() > 1 {
                Translation::Plural {
                    msgid_plural: entry.msgid_plural,
                    forms: entry.msgstr,
                }
            } else {
                let text = entry.msgstr.into_iter().next().unwrap_or_default();
                Translation::Singular(text)
            };

            if translation.is_empty() {
                continue;
            }

            entries.insert((entry.msgctxt, entry.msgid), translation);
        }

        Self {
            entries,
            headers: po.headers,
            plural_rule,
            language,
        }
    }

    /// Translate a singular message (`msgid`), falling back to `msgid`.
    pub fn gettext<'a>(&'a self, msgid: &'a str) -> &'a str {
        if msgid.is_empty() {
            return msgid;
        }
        let key = (None, msgid.to_owned());
        self.entries
            .get(&key)
            .and_then(Translation::singular)
            .unwrap_or(msgid)
    }

    /// Translate a message with disambiguating context (`msgctxt`, `msgid`),
    /// falling back to `msgid`.
    pub fn pgettext<'a>(&'a self, ctx: &str, msgid: &'a str) -> &'a str {
        if msgid.is_empty() {
            return msgid;
        }
        let key = (Some(ctx.to_owned()), msgid.to_owned());
        self.entries
            .get(&key)
            .and_then(Translation::singular)
            .unwrap_or(msgid)
    }

    /// Translate a plural message (`msgid`, `msgid_plural`, count `n`), falling
    /// back to `singular` when `n == 1` or `plural` otherwise.
    pub fn ngettext<'a>(&'a self, singular: &'a str, plural: &'a str, n: u64) -> &'a str {
        let fallback = if n == 1 { singular } else { plural };
        if singular.is_empty() {
            return fallback;
        }
        let key = (None, singular.to_owned());
        let idx = self.plural_rule.evaluate(n);
        self.entries
            .get(&key)
            .and_then(|tr| tr.plural(idx))
            .unwrap_or(fallback)
    }

    /// Translate a contextual plural message (`msgctxt`, `msgid`, `msgid_plural`,
    /// count `n`), falling back to `singular` when `n == 1` or `plural` otherwise.
    pub fn npgettext<'a>(
        &'a self,
        ctx: &str,
        singular: &'a str,
        plural: &'a str,
        n: u64,
    ) -> &'a str {
        let fallback = if n == 1 { singular } else { plural };
        if singular.is_empty() {
            return fallback;
        }
        let key = (Some(ctx.to_owned()), singular.to_owned());
        let idx = self.plural_rule.evaluate(n);
        self.entries
            .get(&key)
            .and_then(|tr| tr.plural(idx))
            .unwrap_or(fallback)
    }

    /// Retrieve the raw [`Translation`] entry for an optional context and `msgid`.
    pub fn get(&self, ctx: Option<&str>, msgid: &str) -> Option<&Translation> {
        let key = (ctx.map(str::to_owned), msgid.to_owned());
        self.entries.get(&key)
    }

    /// Access the underlying entries map.
    pub fn entries(&self) -> &HashMap<(Option<String>, String), Translation> {
        &self.entries
    }

    /// Access parsed PO headers.
    pub fn headers(&self) -> &PoHeaders {
        &self.headers
    }

    /// Access the active [`PluralRule`].
    pub fn plural_rule(&self) -> &PluralRule {
        &self.plural_rule
    }

    /// Return the catalog's language code, if known.
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    /// Number of non-empty translated entries in this catalog.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if this catalog contains no translated entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gettext_pgettext_ngettext_npgettext_and_fallback() {
        let po = r#"
msgid ""
msgstr ""
"Language: ru\n"
"Plural-Forms: nplurals=3; plural=(n%10==1 && n%100!=11 ? 0 : "
"n%10>=2 && n%10<=4 && (n%100<12 || n%100>14) ? 1 : 2);\n"

msgid "Language"
msgstr "Язык"

msgctxt "dialog title"
msgid "Open Audio File"
msgstr "Открыть аудиофайл"

msgid "Untranslated"
msgstr ""

msgid "One line"
msgid_plural "%u lines"
msgstr[0] "%u строка"
msgstr[1] "%u строки"
msgstr[2] "%u строк"

msgctxt "subtitle"
msgid "One event"
msgid_plural "%u events"
msgstr[0] "%u событие"
msgstr[1] "%u события"
msgstr[2] "%u событий"
"#;

        let catalog = Catalog::from_po_str(po, Some("ru")).expect("catalog parses");
        assert_eq!(catalog.len(), 4);
        assert_eq!(catalog.gettext("Language"), "Язык");
        assert_eq!(catalog.gettext("Untranslated"), "Untranslated");
        assert_eq!(catalog.gettext("Missing"), "Missing");
        assert_eq!(catalog.gettext(""), "");

        assert_eq!(
            catalog.pgettext("dialog title", "Open Audio File"),
            "Открыть аудиофайл"
        );
        // Different context falls back to msgid.
        assert_eq!(
            catalog.pgettext("other context", "Open Audio File"),
            "Open Audio File"
        );

        assert_eq!(catalog.ngettext("One line", "%u lines", 1), "%u строка");
        assert_eq!(catalog.ngettext("One line", "%u lines", 2), "%u строки");
        assert_eq!(catalog.ngettext("One line", "%u lines", 5), "%u строк");
        assert_eq!(catalog.ngettext("One line", "%u lines", 11), "%u строк");
        assert_eq!(catalog.ngettext("One line", "%u lines", 21), "%u строка");

        assert_eq!(
            catalog.npgettext("subtitle", "One event", "%u events", 1),
            "%u событие"
        );
        assert_eq!(
            catalog.npgettext("subtitle", "One event", "%u events", 3),
            "%u события"
        );
        assert_eq!(
            catalog.npgettext("subtitle", "One event", "%u events", 7),
            "%u событий"
        );
        // Missing plural falls back to English singular/plural.
        assert_eq!(catalog.ngettext("One box", "%u boxes", 1), "One box");
        assert_eq!(catalog.ngettext("One box", "%u boxes", 0), "%u boxes");
        assert_eq!(catalog.ngettext("One box", "%u boxes", 5), "%u boxes");
    }
}
