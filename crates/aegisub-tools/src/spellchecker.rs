//! Pure-Rust Hunspell-compatible Spellchecker.
//!
//! Reads standard Hunspell `.dic` and `.aff` word lists (with `SFX` / `PFX` affix expansion),
//! supports persistent user added/removed dictionaries, Damerau-Levenshtein (OSA) ranked
//! suggestions, and dialogue-level checking with `skip_comments` and `skip_uppercase`.
//!
//! 100% pure Rust with zero C/C++ Hunspell dependencies — works identically on Windows,
//! macOS, Linux, and Android.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_core::dialogue_parser::{split_words, tokenize_dialogue_body, DialogueTokenType};
use serde::{Deserialize, Serialize};

use crate::Result;

/// Abstract spellchecker interface mirroring upstream `agi::SpellChecker`.
pub trait Spellchecker: Send + Sync {
    /// Add `word` to the user dictionary.
    fn add_word(&mut self, word: &str);
    /// Remove `word` from the dictionary (or suppress a base dictionary word).
    fn remove_word(&mut self, word: &str);
    /// Whether `word` is eligible to be added to the user dictionary.
    fn can_add_word(&self, word: &str) -> bool;
    /// Whether `word` can currently be removed from the user dictionary.
    fn can_remove_word(&self, word: &str) -> bool;
    /// Returns `true` if `word` is spelled correctly.
    fn check_word(&self, word: &str) -> bool;
    /// Return ranked spelling suggestions for `word`.
    fn get_suggestions(&self, word: &str) -> Vec<String>;
    /// Return discovered language codes (e.g. `["en_US", "ja_JP"]`).
    fn get_language_list(&self) -> Vec<String>;
}

/// Options controlling subtitle spellcheck scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellCheckOptions {
    /// Skip `Comment:` lines.
    pub skip_comments: bool,
    /// Ignore ALL-UPPERCASE words (acronyms like `NASA`, `USA`, `DVD`).
    pub skip_uppercase: bool,
}

impl Default for SpellCheckOptions {
    fn default() -> Self {
        Self {
            skip_comments: true,
            skip_uppercase: true,
        }
    }
}

/// A single misspelling located in a subtitle dialogue line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpellingError {
    /// 1-based row number in `AssFile::events`.
    pub row: usize,
    /// Start byte offset in `AssDialogue::text`.
    pub start_byte: usize,
    /// End byte offset in `AssDialogue::text`.
    pub end_byte: usize,
    pub word: String,
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone)]
struct AffixRule {
    strip: String,
    affix: String,
    condition: String,
}

#[derive(Debug, Clone)]
struct AffixGroup {
    is_prefix: bool,
    cross_product: bool,
    rules: Vec<AffixRule>,
}

/// Pure-Rust spellchecker backed by Hunspell `.dic`/`.aff` word lists and user dictionaries.
#[derive(Debug, Clone, Default)]
pub struct HunspellDictSpellchecker {
    /// Lowercased canonical word set (expanded from `.dic` + `.aff`).
    base_words: HashSet<String>,
    /// Case-sensitive proper nouns / capitalized entries preserved from `.dic`.
    exact_words: HashSet<String>,
    /// Words explicitly added by the user.
    user_added: BTreeSet<String>,
    /// Words explicitly suppressed/removed by the user.
    user_removed: BTreeSet<String>,
    /// Known language codes discovered in dictionary directories.
    languages: Vec<String>,
    /// Maximum number of suggestions returned per misspelled word.
    pub max_suggestions: usize,
}

impl HunspellDictSpellchecker {
    /// Create an empty spellchecker.
    pub fn new() -> Self {
        Self {
            max_suggestions: 8,
            ..Default::default()
        }
    }

    /// Construct a spellchecker directly from an iterable word list.
    pub fn from_word_list<I, S>(words: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut sc = Self::new();
        for w in words {
            let trimmed = w.as_ref().trim();
            if !trimmed.is_empty() {
                sc.insert_base_word(trimmed);
            }
        }
        sc
    }

    /// Parse standard Hunspell `.dic` and optional `.aff` text content.
    pub fn from_dic_and_aff_str(dic_content: &str, aff_content: Option<&str>) -> Self {
        let mut sc = Self::new();
        let aff_groups = aff_content.map(parse_aff_rules).unwrap_or_default();

        let dic_clean = dic_content.strip_prefix('\u{FEFF}').unwrap_or(dic_content);
        let mut lines = dic_clean.lines();

        // First line in a Hunspell .dic file is typically the entry count integer.
        if let Some(first) = lines.next() {
            let trimmed = first.trim();
            if !trimmed.is_empty() && !trimmed.bytes().all(|b| b.is_ascii_digit()) {
                sc.ingest_dic_entry(trimmed, &aff_groups);
            }
        }

        for line in lines {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            sc.ingest_dic_entry(trimmed, &aff_groups);
        }

        sc
    }

    /// Load a Hunspell dictionary from a `.dic` path and optional `.aff` path.
    pub fn load_from_paths(dic_path: &Path, aff_path: Option<&Path>) -> Result<Self> {
        let dic_content = fs::read_to_string(dic_path)?;
        let aff_content = match aff_path {
            Some(p) if p.exists() => Some(fs::read_to_string(p)?),
            _ => {
                let sibling_aff = dic_path.with_extension("aff");
                if sibling_aff.exists() {
                    Some(fs::read_to_string(sibling_aff)?)
                } else {
                    None
                }
            }
        };
        let mut sc = Self::from_dic_and_aff_str(&dic_content, aff_content.as_deref());
        if let Some(parent) = dic_path.parent() {
            sc.languages = Self::discover_languages_in_dir(parent);
        }
        Ok(sc)
    }

    /// Scan `dir` for `.dic` files and return sorted language stems (e.g. `en_US`).
    pub fn discover_languages_in_dir(dir: &Path) -> Vec<String> {
        let mut langs = BTreeSet::new();
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path: PathBuf = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("dic"))
                {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        langs.insert(stem.to_string());
                    }
                }
            }
        }
        langs.into_iter().collect()
    }

    /// Set the list of available dictionary languages.
    pub fn set_languages(&mut self, languages: Vec<String>) {
        self.languages = languages;
    }

    /// Load user dictionary additions (`+word` or `word`) and removals (`-word`) from disk.
    pub fn load_user_dict(&mut self, path: &Path) -> Result<()> {
        match fs::read_to_string(path) {
            Ok(content) => {
                for line in content.lines() {
                    let t = line.trim();
                    if t.is_empty() || t.starts_with('#') {
                        continue;
                    }
                    if let Some(removed) = t.strip_prefix('-') {
                        let w = removed.trim();
                        if !w.is_empty() {
                            self.remove_word(w);
                        }
                    } else {
                        let w = t.strip_prefix('+').unwrap_or(t).trim();
                        if !w.is_empty() {
                            self.add_word(w);
                        }
                    }
                }
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// Save user dictionary additions and removals to disk.
    pub fn save_user_dict(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut out = String::new();
        for w in &self.user_added {
            out.push('+');
            out.push_str(w);
            out.push('\n');
        }
        for w in &self.user_removed {
            out.push('-');
            out.push_str(w);
            out.push('\n');
        }
        fs::write(path, out)?;
        Ok(())
    }

    /// Number of indexed dictionary words (excluding user overrides).
    pub fn base_word_count(&self) -> usize {
        self.base_words.len() + self.exact_words.len()
    }

    fn insert_base_word(&mut self, word: &str) {
        if word.chars().any(|c| c.is_uppercase()) {
            self.exact_words.insert(word.to_string());
        } else {
            self.base_words.insert(word.to_lowercase());
        }
    }

    fn ingest_dic_entry(&mut self, entry: &str, aff_groups: &HashMap<char, AffixGroup>) {
        // Hunspell entries can have trailing morphological fields separated by whitespace/tab.
        let token = entry.split_whitespace().next().unwrap_or("");
        if token.is_empty() {
            return;
        }
        let (stem, flags) = match token.split_once('/') {
            Some((s, f)) => (s, f),
            None => (token, ""),
        };
        if stem.is_empty() {
            return;
        }
        self.insert_base_word(stem);

        if flags.is_empty() || aff_groups.is_empty() {
            return;
        }

        let mut prefix_forms: Vec<String> = Vec::new();
        let mut cross_prefixes: Vec<String> = Vec::new();
        let mut suffix_groups: Vec<&AffixGroup> = Vec::new();

        for flag in flags.chars() {
            if let Some(group) = aff_groups.get(&flag) {
                if group.is_prefix {
                    for rule in &group.rules {
                        if let Some(derived) = apply_prefix_rule(stem, rule) {
                            if group.cross_product {
                                cross_prefixes.push(derived.clone());
                            }
                            prefix_forms.push(derived);
                        }
                    }
                } else {
                    suffix_groups.push(group);
                }
            }
        }

        for form in &prefix_forms {
            self.insert_base_word(form);
        }

        for group in suffix_groups {
            for rule in &group.rules {
                if let Some(derived) = apply_suffix_rule(stem, rule) {
                    self.insert_base_word(&derived);
                }
                if group.cross_product {
                    for prefixed in &cross_prefixes {
                        if let Some(derived) = apply_suffix_rule(prefixed, rule) {
                            self.insert_base_word(&derived);
                        }
                    }
                }
            }
        }
    }

    fn is_in_dictionary(&self, word: &str) -> bool {
        let lower = word.to_lowercase();
        if self.user_removed.contains(word) || self.user_removed.contains(&lower) {
            return false;
        }
        if self.user_added.contains(word) || self.user_added.contains(&lower) {
            return true;
        }
        if self.exact_words.contains(word) || self.base_words.contains(&lower) {
            return true;
        }
        // Accept ALL-UPPERCASE version of a capitalized proper noun (e.g. "LONDON" for "London")
        if word.chars().all(|c| !c.is_lowercase()) {
            let mut chars = lower.chars();
            if let Some(first) = chars.next() {
                let titled: String = first.to_uppercase().chain(chars).collect();
                if self.exact_words.contains(&titled) {
                    return true;
                }
            }
        }
        false
    }

    /// Check all plain-text words in a single dialogue line using `opts`.
    pub fn check_dialogue_line(
        &self,
        line: &AssDialogue,
        row_1based: usize,
        opts: &SpellCheckOptions,
    ) -> Vec<SpellingError> {
        if opts.skip_comments && line.comment {
            return Vec::new();
        }

        let mut errors = Vec::new();
        let mut tokens = tokenize_dialogue_body(&line.text, false);
        split_words(&line.text, &mut tokens);
        let mut offset = 0usize;

        for tok in tokens {
            let end = (offset + tok.length).min(line.text.len());
            if tok.token_type == DialogueTokenType::Word && end > offset {
                let raw = &line.text[offset..end];
                let word = raw.trim_matches(|c: char| !c.is_alphabetic() && c != '\'');
                if !word.is_empty() && word.chars().any(|c| c.is_alphabetic()) {
                    let is_all_upper =
                        word.chars().any(|c| c.is_uppercase()) && !word.chars().any(|c| c.is_lowercase());
                    if !(opts.skip_uppercase && is_all_upper) && !self.check_word(word) {
                        errors.push(SpellingError {
                            row: row_1based,
                            start_byte: offset,
                            end_byte: end,
                            word: word.to_string(),
                            suggestions: self.get_suggestions(word),
                        });
                    }
                }
            }
            offset = end;
        }

        errors
    }

    /// Check all dialogue lines in `file` using `opts`.
    pub fn check_file(&self, file: &AssFile, opts: &SpellCheckOptions) -> Vec<SpellingError> {
        let mut out = Vec::new();
        for (idx, line) in file.events.iter().enumerate() {
            out.extend(self.check_dialogue_line(line, idx + 1, opts));
        }
        out
    }
}

impl Spellchecker for HunspellDictSpellchecker {
    fn add_word(&mut self, word: &str) {
        let w = word.trim();
        if w.is_empty() {
            return;
        }
        self.user_removed.remove(w);
        self.user_removed.remove(&w.to_lowercase());
        self.user_added.insert(w.to_string());
    }

    fn remove_word(&mut self, word: &str) {
        let w = word.trim();
        if w.is_empty() {
            return;
        }
        self.user_added.remove(w);
        self.user_added.remove(&w.to_lowercase());
        self.user_removed.insert(w.to_string());
    }

    fn can_add_word(&self, word: &str) -> bool {
        let w = word.trim();
        !w.is_empty() && !self.check_word(w)
    }

    fn can_remove_word(&self, word: &str) -> bool {
        let w = word.trim();
        !w.is_empty()
            && (self.user_added.contains(w)
                || self.user_added.contains(&w.to_lowercase())
                || self.is_in_dictionary(w))
    }

    fn check_word(&self, word: &str) -> bool {
        let w = word.trim();
        if w.is_empty() {
            return true;
        }
        // Numbers or punctuation-only tokens are never flagged as misspellings.
        if !w.chars().any(|c| c.is_alphabetic()) {
            return true;
        }
        if self.is_in_dictionary(w) {
            return true;
        }
        // Handle English possessive `'s` or `’s` if base word is valid
        if let Some(stem) = w.strip_suffix("'s").or_else(|| w.strip_suffix("’s")) {
            if !stem.is_empty() && self.is_in_dictionary(stem) {
                return true;
            }
        }
        false
    }

    fn get_suggestions(&self, word: &str) -> Vec<String> {
        let w = word.trim();
        if w.is_empty() {
            return Vec::new();
        }
        let target_lower = w.to_lowercase();
        let target_chars: Vec<char> = target_lower.chars().collect();
        let target_len = target_chars.len();
        let max_dist = if target_len <= 3 { 1 } else { 2 };

        let all_upper =
            w.chars().any(|c| c.is_uppercase()) && !w.chars().any(|c| c.is_lowercase());
        let title_case = w.chars().next().is_some_and(|c| c.is_uppercase()) && !all_upper;

        let mut candidates: Vec<(usize, usize, String)> = Vec::new();
        let mut seen = HashSet::new();

        let mut consider = |cand: &str| {
            let cand_lower = cand.to_lowercase();
            if self.user_removed.contains(cand) || self.user_removed.contains(&cand_lower) {
                return;
            }
            if !seen.insert(cand_lower.clone()) {
                return;
            }
            let cand_chars: Vec<char> = cand_lower.chars().collect();
            let len_diff = target_len.abs_diff(cand_chars.len());
            if len_diff > max_dist {
                return;
            }
            let dist = damerau_levenshtein(&target_chars, &cand_chars);
            if dist > 0 && dist <= max_dist {
                let formatted = if all_upper {
                    cand.to_uppercase()
                } else if title_case && !cand.chars().any(|c| c.is_uppercase()) {
                    let mut chs = cand.chars();
                    match chs.next() {
                        Some(f) => f.to_uppercase().chain(chs).collect(),
                        None => cand.to_string(),
                    }
                } else {
                    cand.to_string()
                };
                candidates.push((dist, len_diff, formatted));
            }
        };

        for cand in &self.user_added {
            consider(cand);
        }
        for cand in &self.exact_words {
            consider(cand);
        }
        for cand in &self.base_words {
            consider(cand);
        }

        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));
        let limit = self.max_suggestions.max(1);
        candidates.into_iter().take(limit).map(|(_, _, s)| s).collect()
    }

    fn get_language_list(&self) -> Vec<String> {
        self.languages.clone()
    }
}

/// Optimal String Alignment (Damerau-Levenshtein) edit distance over Unicode scalar values.
pub fn damerau_levenshtein(a: &[char], b: &[char]) -> usize {
    let n = a.len();
    let m = b.len();
    if n == 0 {
        return m;
    }
    if m == 0 {
        return n;
    }
    let mut d = vec![vec![0usize; m + 1]; n + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for j in 0..=m {
        d[0][j] = j;
    }
    for i in 1..=n {
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = best;
        }
    }
    d[n][m]
}

fn parse_aff_rules(aff_content: &str) -> HashMap<char, AffixGroup> {
    let mut groups: HashMap<char, AffixGroup> = HashMap::new();
    let clean = aff_content.strip_prefix('\u{FEFF}').unwrap_or(aff_content);

    for line in clean.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let is_prefix = match parts[0] {
            "PFX" => true,
            "SFX" => false,
            _ => continue,
        };
        let Some(flag) = parts[1].chars().next() else {
            continue;
        };

        // Header line: SFX <flag> <Y|N> <count>
        if parts.len() == 4 && matches!(parts[2], "Y" | "N") && parts[3].bytes().all(|b| b.is_ascii_digit()) {
            groups.entry(flag).or_insert_with(|| AffixGroup {
                is_prefix,
                cross_product: parts[2] == "Y",
                rules: Vec::new(),
            });
            continue;
        }

        // Rule line: SFX <flag> <strip> <affix>[/flags] [condition]
        if parts.len() >= 4 {
            let strip = if parts[2] == "0" {
                String::new()
            } else {
                parts[2].to_string()
            };
            let raw_affix = parts[3].split('/').next().unwrap_or("");
            let affix = if raw_affix == "0" {
                String::new()
            } else {
                raw_affix.to_string()
            };
            let condition = parts.get(4).copied().unwrap_or(".").to_string();

            groups
                .entry(flag)
                .or_insert_with(|| AffixGroup {
                    is_prefix,
                    cross_product: false,
                    rules: Vec::new(),
                })
                .rules
                .push(AffixRule {
                    strip,
                    affix,
                    condition,
                });
        }
    }

    groups
}

/// Evaluate a Hunspell suffix/prefix character-class condition (`.`, `abc`, `[aeiou]`, `[^aeiou]`).
fn matches_hunspell_condition(word: &str, condition: &str, is_prefix: bool) -> bool {
    if condition.is_empty() || condition == "." {
        return true;
    }

    // Parse condition into a list of single-char matchers
    #[derive(Debug)]
    enum CondAtom {
        Any,
        Char(char),
        Class { negated: bool, chars: Vec<char> },
    }

    let mut atoms = Vec::new();
    let cond_chars: Vec<char> = condition.chars().collect();
    let mut i = 0usize;
    while i < cond_chars.len() {
        if cond_chars[i] == '[' {
            i += 1;
            let negated = i < cond_chars.len() && cond_chars[i] == '^';
            if negated {
                i += 1;
            }
            let mut set = Vec::new();
            while i < cond_chars.len() && cond_chars[i] != ']' {
                set.push(cond_chars[i]);
                i += 1;
            }
            if i < cond_chars.len() && cond_chars[i] == ']' {
                i += 1;
            }
            atoms.push(CondAtom::Class {
                negated,
                chars: set,
            });
        } else if cond_chars[i] == '.' {
            atoms.push(CondAtom::Any);
            i += 1;
        } else {
            atoms.push(CondAtom::Char(cond_chars[i]));
            i += 1;
        }
    }

    let w_chars: Vec<char> = word.chars().collect();
    if w_chars.len() < atoms.len() {
        return false;
    }

    let slice = if is_prefix {
        &w_chars[..atoms.len()]
    } else {
        &w_chars[w_chars.len() - atoms.len()..]
    };

    for (ch, atom) in slice.iter().zip(&atoms) {
        let matched = match atom {
            CondAtom::Any => true,
            CondAtom::Char(c) => ch == c,
            CondAtom::Class { negated, chars } => {
                let contains = chars.contains(ch);
                if *negated { !contains } else { contains }
            }
        };
        if !matched {
            return false;
        }
    }

    true
}

fn apply_suffix_rule(stem: &str, rule: &AffixRule) -> Option<String> {
    if !matches_hunspell_condition(stem, &rule.condition, false) {
        return None;
    }
    let base = if rule.strip.is_empty() {
        stem
    } else {
        stem.strip_suffix(rule.strip.as_str())?
    };
    Some(format!("{base}{}", rule.affix))
}

fn apply_prefix_rule(stem: &str, rule: &AffixRule) -> Option<String> {
    if !matches_hunspell_condition(stem, &rule.condition, true) {
        return None;
    }
    let base = if rule.strip.is_empty() {
        stem
    } else {
        stem.strip_prefix(rule.strip.as_str())?
    };
    Some(format!("{}{base}", rule.affix))
}
