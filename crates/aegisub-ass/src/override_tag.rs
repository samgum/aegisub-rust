//! ASS override tags, parameter prototypes (all 56 upstream tags), recursive `\t(...)`
//! parsing, and `AssDialogueBlock` representation.
//!
//! Faithful port of `src/ass_override.h`, `src/ass_override.cpp`, and block types from
//! `src/ass_dialogue.h` / `src/ass_dialogue.cpp`.

use aegisub_core::color::Color;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};

use crate::float_to_string;

/// Semantic classification of an ASS override tag parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AssParameterClass {
    Normal,
    AbsoluteSizeX,
    AbsoluteSizeY,
    AbsoluteSizeXY,
    AbsolutePosX,
    AbsolutePosY,
    RelativeSizeX,
    RelativeSizeY,
    RelativeTimeStart,
    RelativeTimeEnd,
    Karaoke,
    Drawing,
    Alpha,
    Color,
}

/// Underlying data type of an ASS override tag parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VariableDataType {
    Int,
    Float,
    Text,
    Bool,
    Block,
}

const NOT_OPTIONAL: u8 = 0xFF;
const OPTIONAL_2: u8 = 0x02;
const OPTIONAL_3: u8 = 0x04;
const OPTIONAL_4: u8 = 0x08;

#[derive(Debug, Clone, Copy)]
struct AssOverrideParamProto {
    optional: u8,
    param_type: VariableDataType,
    classification: AssParameterClass,
}

#[derive(Debug, Clone)]
struct AssOverrideTagProto {
    name: &'static str,
    params: Vec<AssOverrideParamProto>,
}

impl AssOverrideTagProto {
    fn single(
        name: &'static str,
        param_type: VariableDataType,
        classification: AssParameterClass,
    ) -> Self {
        Self {
            name,
            params: vec![AssOverrideParamProto {
                optional: NOT_OPTIONAL,
                param_type,
                classification,
            }],
        }
    }

    fn multi(name: &'static str, params: Vec<AssOverrideParamProto>) -> Self {
        Self { name, params }
    }
}

fn p(param_type: VariableDataType, classification: AssParameterClass, optional: u8) -> AssOverrideParamProto {
    AssOverrideParamProto {
        optional,
        param_type,
        classification,
    }
}

/// All 56 ASS override tag prototypes, ordered longest-prefix first exactly as in
/// upstream `src/ass_override.cpp`.
static PROTOS: Lazy<Vec<AssOverrideTagProto>> = Lazy::new(|| {
    use AssParameterClass as C;
    use VariableDataType as T;

    let protos = vec![
        // 0: \alpha&H<aa>&
        AssOverrideTagProto::single("\\alpha", T::Text, C::Alpha),
        // 1..=6: \bord, \xbord, \ybord, \shad, \xshad, \yshad
        AssOverrideTagProto::single("\\bord", T::Float, C::AbsoluteSizeY),
        AssOverrideTagProto::single("\\xbord", T::Float, C::AbsoluteSizeX),
        AssOverrideTagProto::single("\\ybord", T::Float, C::AbsoluteSizeY),
        AssOverrideTagProto::single("\\shad", T::Float, C::AbsoluteSizeY),
        AssOverrideTagProto::single("\\xshad", T::Float, C::AbsoluteSizeX),
        AssOverrideTagProto::single("\\yshad", T::Float, C::AbsoluteSizeY),
        // 7: \fade(<a1>,<a2>,<a3>,<t1>,<t2>,<t3>,<t4>)
        AssOverrideTagProto::multi(
            "\\fade",
            vec![
                p(T::Int, C::Normal, NOT_OPTIONAL),
                p(T::Int, C::Normal, NOT_OPTIONAL),
                p(T::Int, C::Normal, NOT_OPTIONAL),
                p(T::Int, C::RelativeTimeStart, NOT_OPTIONAL),
                p(T::Int, C::RelativeTimeStart, NOT_OPTIONAL),
                p(T::Int, C::RelativeTimeStart, NOT_OPTIONAL),
                p(T::Int, C::RelativeTimeStart, NOT_OPTIONAL),
            ],
        ),
        // 8: \move(<x1>,<y1>,<x2>,<y2>[,<t1>,<t2>])
        AssOverrideTagProto::multi(
            "\\move",
            vec![
                p(T::Float, C::AbsolutePosX, NOT_OPTIONAL),
                p(T::Float, C::AbsolutePosY, NOT_OPTIONAL),
                p(T::Float, C::AbsolutePosX, NOT_OPTIONAL),
                p(T::Float, C::AbsolutePosY, NOT_OPTIONAL),
                p(T::Int, C::RelativeTimeStart, NOT_OPTIONAL),
                p(T::Int, C::RelativeTimeStart, NOT_OPTIONAL),
            ],
        ),
        // 9: \clip(<x1>,<y1>,<x2>,<y2>) (keep adjacent before vector \clip)
        AssOverrideTagProto::multi(
            "\\clip",
            vec![
                p(T::Int, C::AbsolutePosX, NOT_OPTIONAL),
                p(T::Int, C::AbsolutePosY, NOT_OPTIONAL),
                p(T::Int, C::AbsolutePosX, NOT_OPTIONAL),
                p(T::Int, C::AbsolutePosY, NOT_OPTIONAL),
            ],
        ),
        // 10: \clip([<scale>,]<some drawings>)
        AssOverrideTagProto::multi(
            "\\clip",
            vec![
                p(T::Int, C::Normal, OPTIONAL_2),
                p(T::Text, C::Drawing, NOT_OPTIONAL),
            ],
        ),
        // 11: \iclip(<x1>,<y1>,<x2>,<y2>) (keep adjacent before vector \iclip)
        AssOverrideTagProto::multi(
            "\\iclip",
            vec![
                p(T::Int, C::AbsolutePosX, NOT_OPTIONAL),
                p(T::Int, C::AbsolutePosY, NOT_OPTIONAL),
                p(T::Int, C::AbsolutePosX, NOT_OPTIONAL),
                p(T::Int, C::AbsolutePosY, NOT_OPTIONAL),
            ],
        ),
        // 12: \iclip([<scale>,]<some drawings>)
        AssOverrideTagProto::multi(
            "\\iclip",
            vec![
                p(T::Int, C::Normal, OPTIONAL_2),
                p(T::Text, C::Drawing, NOT_OPTIONAL),
            ],
        ),
        // 13..=14: \fscx, \fscy
        AssOverrideTagProto::single("\\fscx", T::Float, C::RelativeSizeX),
        AssOverrideTagProto::single("\\fscy", T::Float, C::RelativeSizeY),
        // 15: \pos(<x>,<y>)
        AssOverrideTagProto::multi(
            "\\pos",
            vec![
                p(T::Float, C::AbsolutePosX, NOT_OPTIONAL),
                p(T::Float, C::AbsolutePosY, NOT_OPTIONAL),
            ],
        ),
        // 16: \org(<x>,<y>)
        AssOverrideTagProto::multi(
            "\\org",
            vec![
                p(T::Float, C::AbsolutePosX, NOT_OPTIONAL),
                p(T::Float, C::AbsolutePosY, NOT_OPTIONAL),
            ],
        ),
        // 17: \pbo<y>
        AssOverrideTagProto::single("\\pbo", T::Int, C::AbsoluteSizeY),
        // 18: \fad(<t1>,<t2>)
        AssOverrideTagProto::multi(
            "\\fad",
            vec![
                p(T::Int, C::RelativeTimeStart, NOT_OPTIONAL),
                p(T::Int, C::RelativeTimeEnd, NOT_OPTIONAL),
            ],
        ),
        // 19..=54
        AssOverrideTagProto::single("\\fsp", T::Float, C::AbsoluteSizeY),
        AssOverrideTagProto::single("\\frx", T::Float, C::Normal),
        AssOverrideTagProto::single("\\fry", T::Float, C::Normal),
        AssOverrideTagProto::single("\\frz", T::Float, C::Normal),
        AssOverrideTagProto::single("\\fr", T::Float, C::Normal),
        AssOverrideTagProto::single("\\fax", T::Float, C::Normal),
        AssOverrideTagProto::single("\\fay", T::Float, C::Normal),
        AssOverrideTagProto::single("\\1c", T::Text, C::Color),
        AssOverrideTagProto::single("\\2c", T::Text, C::Color),
        AssOverrideTagProto::single("\\3c", T::Text, C::Color),
        AssOverrideTagProto::single("\\4c", T::Text, C::Color),
        AssOverrideTagProto::single("\\1a", T::Text, C::Alpha),
        AssOverrideTagProto::single("\\2a", T::Text, C::Alpha),
        AssOverrideTagProto::single("\\3a", T::Text, C::Alpha),
        AssOverrideTagProto::single("\\4a", T::Text, C::Alpha),
        AssOverrideTagProto::single("\\fe", T::Text, C::Normal),
        AssOverrideTagProto::single("\\ko", T::Int, C::Karaoke),
        AssOverrideTagProto::single("\\kf", T::Int, C::Karaoke),
        AssOverrideTagProto::single("\\be", T::Int, C::Normal),
        AssOverrideTagProto::single("\\blur", T::Float, C::Normal),
        AssOverrideTagProto::single("\\fn", T::Text, C::Normal),
        AssOverrideTagProto::single("\\fs+", T::Float, C::Normal),
        AssOverrideTagProto::single("\\fs-", T::Float, C::Normal),
        AssOverrideTagProto::single("\\fs", T::Float, C::AbsoluteSizeY),
        AssOverrideTagProto::single("\\an", T::Int, C::Normal),
        AssOverrideTagProto::single("\\c", T::Text, C::Color),
        AssOverrideTagProto::single("\\b", T::Int, C::Normal),
        AssOverrideTagProto::single("\\i", T::Bool, C::Normal),
        AssOverrideTagProto::single("\\u", T::Bool, C::Normal),
        AssOverrideTagProto::single("\\s", T::Bool, C::Normal),
        AssOverrideTagProto::single("\\a", T::Int, C::Normal),
        AssOverrideTagProto::single("\\k", T::Int, C::Karaoke),
        AssOverrideTagProto::single("\\K", T::Int, C::Karaoke),
        AssOverrideTagProto::single("\\q", T::Int, C::Normal),
        AssOverrideTagProto::single("\\p", T::Int, C::Normal),
        AssOverrideTagProto::single("\\r", T::Text, C::Normal),
        // 55: \t([<t1>,<t2>,][<accel>,]<style modifiers>)
        AssOverrideTagProto::multi(
            "\\t",
            vec![
                p(T::Int, C::RelativeTimeStart, OPTIONAL_3 | OPTIONAL_4),
                p(T::Int, C::RelativeTimeStart, OPTIONAL_3 | OPTIONAL_4),
                p(T::Float, C::Normal, OPTIONAL_2 | OPTIONAL_4),
                p(T::Block, C::Normal, NOT_OPTIONAL),
            ],
        ),
    ];

    debug_assert_eq!(protos.len(), 56);
    protos
});

/// Total number of registered ASS override tag prototypes (56).
pub fn prototype_count() -> usize {
    PROTOS.len()
}

/// C-style `atoi` prefix integer parser.
fn parse_c_int(s: &str) -> i32 {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let neg = if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
        true
    } else if i < bytes.len() && bytes[i] == b'+' {
        i += 1;
        false
    } else {
        false
    };
    let mut acc: i64 = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        acc = acc.saturating_mul(10).saturating_add((bytes[i] - b'0') as i64);
        i += 1;
    }
    let val = if neg { -acc } else { acc };
    val.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// C-style `atof` prefix floating-point parser.
fn parse_c_float(s: &str) -> f64 {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let start = i;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut has_digits = false;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        has_digits = true;
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            has_digits = true;
            i += 1;
        }
    }
    if !has_digits {
        return 0.0;
    }
    if i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
        let exp_start = i;
        i += 1;
        if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let exp_digits_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_digits_start {
            i = exp_start;
        }
    }
    s[start..i].parse::<f64>().unwrap_or(0.0)
}

/// Parse an ASS alpha hex parameter (e.g. `"&H80&"`, `"80"`, `"&hFF"`), clamping to `0..=255`.
///
/// Matches upstream `mid<int>(0, strtol(find_if(value, isxdigit), nullptr, 16), 255)`.
pub fn parse_alpha_hex(s: &str) -> i32 {
    let bytes = s.as_bytes();
    let Some(start) = bytes.iter().position(|b| b.is_ascii_hexdigit()) else {
        return 0;
    };
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
        end += 1;
    }
    let val = i64::from_str_radix(&s[start..end], 16).unwrap_or(255);
    val.clamp(0, 255) as i32
}

/// Format an integer alpha value (`0..=255`) as `&HXX&`.
pub fn format_alpha_hex(alpha: i32) -> String {
    format!("&H{:02X}&", alpha.clamp(0, 255))
}

/// A single parameter of an [`AssOverrideTag`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssOverrideParameter {
    value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    block: Option<Box<AssDialogueBlockOverride>>,
    param_type: VariableDataType,
    /// Semantic classification of this parameter.
    pub classification: AssParameterClass,
    /// Whether this parameter was omitted in the parsed tag.
    pub omitted: bool,
}

impl AssOverrideParameter {
    /// Create a new omitted parameter with the given type and classification.
    pub fn new(param_type: VariableDataType, classification: AssParameterClass) -> Self {
        Self {
            value: String::new(),
            block: None,
            param_type,
            classification,
            omitted: true,
        }
    }

    /// Return the parameter's data type.
    #[inline]
    pub const fn param_type(&self) -> VariableDataType {
        self.param_type
    }

    /// Return the string representation of this parameter, or `None` if omitted.
    pub fn get_str(&self) -> Option<String> {
        if self.omitted {
            return None;
        }
        if let Some(ref blk) = self.block {
            let mut s = blk.get_text();
            if s.starts_with('{') {
                s.remove(0);
            }
            if s.ends_with('}') {
                s.pop();
            }
            return Some(s);
        }
        Some(self.value.clone())
    }

    /// Get the parameter as an integer (parsing `ALPHA` hex when `classification == Alpha`),
    /// or `default` if omitted.
    pub fn get_int(&self, default: i32) -> i32 {
        if self.omitted {
            return default;
        }
        if self.classification == AssParameterClass::Alpha {
            return parse_alpha_hex(&self.value);
        }
        let s = self.get_str().unwrap_or_default();
        parse_c_int(&s)
    }

    /// Get the parameter as an `f64`, or `default` if omitted.
    pub fn get_float(&self, default: f64) -> f64 {
        if self.omitted {
            return default;
        }
        let s = self.get_str().unwrap_or_default();
        parse_c_float(&s)
    }

    /// Get the parameter as a `bool`, or `default` if omitted.
    pub fn get_bool(&self, default: bool) -> bool {
        if self.omitted {
            return default;
        }
        self.get_int(0) != 0
    }

    /// Get the parameter as a [`Color`], or `default` if omitted.
    pub fn get_color(&self, default: Color) -> Color {
        if self.omitted {
            return default;
        }
        let s = self.get_str().unwrap_or_default();
        Color::parse(&s).unwrap_or_default()
    }

    /// Lazily parse and return a mutable reference to the nested [`AssDialogueBlockOverride`]
    /// (used by `\t(...)` style modifiers). Returns `None` if omitted.
    pub fn as_block_mut(&mut self) -> Option<&mut AssDialogueBlockOverride> {
        if self.omitted {
            return None;
        }
        if self.block.is_none() {
            let mut blk = AssDialogueBlockOverride::new(self.value.clone());
            blk.parse_tags();
            self.block = Some(Box::new(blk));
        }
        self.block.as_deref_mut()
    }

    /// Return a parsed copy of the nested override block, or `None` if omitted.
    pub fn get_block(&self) -> Option<AssDialogueBlockOverride> {
        if self.omitted {
            return None;
        }
        if let Some(ref blk) = self.block {
            return Some((**blk).clone());
        }
        let mut blk = AssDialogueBlockOverride::new(self.value.clone());
        blk.parse_tags();
        Some(blk)
    }

    /// Set the parameter value from a string, marking it present and clearing any cached block.
    pub fn set_str(&mut self, new_value: impl Into<String>) {
        self.omitted = false;
        self.value = new_value.into();
        self.block = None;
    }

    /// Set the parameter value from an integer (formatting as `&HXX&` when `Alpha`).
    pub fn set_int(&mut self, new_value: i32) {
        if self.classification == AssParameterClass::Alpha {
            self.set_str(format_alpha_hex(new_value));
        } else {
            self.set_str(new_value.to_string());
        }
    }

    /// Set the parameter value from an `f64` using upstream `float_to_string(..., 3)`.
    pub fn set_float(&mut self, new_value: f64) {
        self.set_str(float_to_string(new_value, 3));
    }

    /// Set the parameter value from a `bool` (`1` or `0`).
    pub fn set_bool(&mut self, new_value: bool) {
        self.set_int(if new_value { 1 } else { 0 });
    }
}

/// Tokenize the parameter portion of an ASS override tag (everything after the tag name).
fn tokenize_params(text: &str) -> Vec<String> {
    let mut param_list = Vec::with_capacity(6);
    if text.is_empty() {
        return param_list;
    }

    let bytes = text.as_bytes();
    if bytes[0] != b'(' {
        param_list.push(text.trim().to_string());
        return param_list;
    }

    let mut i = 0usize;
    let textlen = bytes.len();
    let mut par_depth: i32 = 1;

    while i < textlen && par_depth > 0 {
        i += 1;
        let start = i;
        while i < textlen && par_depth > 0 {
            let c = bytes[i];
            if c == b',' && par_depth == 1 {
                break;
            }
            if c == b'(' {
                par_depth += 1;
            } else if c == b')' {
                par_depth -= 1;
                if par_depth == 0 {
                    break;
                }
            }
            i += 1;
        }
        let end = i.min(textlen);
        let s = start.min(end);
        param_list.push(text[s..end].trim().to_string());
    }

    if i + 1 < textlen {
        param_list.push(text[i + 1..].to_string());
    }

    param_list
}

/// A parsed ASS override tag (e.g. `\pos(320,240)`, `\t(0,500,\fscx120)`, `\c&H00FF00&`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssOverrideTag {
    /// Tag name including leading backslash (or raw junk text if `!valid`).
    pub name: String,
    /// Parsed parameters matching the tag prototype.
    pub params: Vec<AssOverrideParameter>,
    valid: bool,
}

impl AssOverrideTag {
    /// Parse a single override tag string (e.g. `"\\fs36"`, `"\\pos(10,20)"`).
    pub fn parse(text: &str) -> Self {
        let mut tag = Self::default();
        tag.set_text(text);
        tag
    }

    /// Returns `true` if the tag matched one of the 56 known ASS tag prototypes.
    #[inline]
    pub const fn is_valid(&self) -> bool {
        self.valid
    }

    /// Clear all parameters and mark invalid.
    pub fn clear(&mut self) {
        self.params.clear();
        self.valid = false;
    }

    /// Parse `text` into this tag using the 56 longest-prefix-ordered prototypes.
    pub fn set_text(&mut self, text: &str) {
        let protos = &*PROTOS;
        for (idx, proto) in protos.iter().enumerate() {
            if text.starts_with(proto.name) {
                self.name = proto.name.to_string();
                self.parse_parameters(&text[proto.name.len()..], idx);
                self.valid = true;
                return;
            }
        }

        // Unrecognized / junk tag
        self.params.clear();
        self.name = text.to_string();
        self.valid = false;
    }

    fn parse_parameters(&mut self, text: &str, mut proto_idx: usize) {
        self.clear();

        let param_list = tokenize_params(text);
        let total_pars = param_list.len();
        let pars_flag: u8 = if total_pars > 0 && total_pars <= 8 {
            1u8 << (total_pars - 1)
        } else {
            0
        };

        // Vector \clip / \iclip is immediately after rectangular \clip / \iclip
        if (self.name == "\\clip" || self.name == "\\iclip") && total_pars != 4 {
            proto_idx += 1;
        }

        let proto = &PROTOS[proto_idx];
        let mut cur_par = 0usize;
        for cur_proto in &proto.params {
            let mut param =
                AssOverrideParameter::new(cur_proto.param_type, cur_proto.classification);
            if (cur_proto.optional & pars_flag) != 0 && cur_par < total_pars {
                param.set_str(param_list[cur_par].as_str());
                cur_par += 1;
            }
            self.params.push(param);
        }
    }

    /// Serialize this tag back to ASS syntax (e.g. `"\pos(10,20)"`, `"\i1"`).
    pub fn to_ass_string(&self) -> String {
        let mut result = self.name.clone();
        let parentheses = self.params.len() > 1;
        if parentheses {
            result.push('(');
        }

        let mut first = true;
        for param in &self.params {
            if param.omitted {
                continue;
            }
            if !first {
                result.push(',');
            }
            first = false;
            if let Some(s) = param.get_str() {
                result.push_str(&s);
            }
        }

        if parentheses {
            result.push(')');
        }
        result
    }
}

impl std::fmt::Display for AssOverrideTag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_ass_string())
    }
}

/// An override block `{...}` containing zero or more [`AssOverrideTag`]s.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssDialogueBlockOverride {
    /// Raw block contents (without surrounding `{}` until `get_text` is called, or cached).
    pub text: String,
    /// Parsed override tags in order.
    pub tags: Vec<AssOverrideTag>,
}

impl AssDialogueBlockOverride {
    /// Create a new override block from its inner text (without `{` and `}`).
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tags: Vec::new(),
        }
    }

    /// Split `self.text` into individual [`AssOverrideTag`]s, respecting parenthesis nesting
    /// (so `\t(0,100,\fscx120)` stays a single `\t` tag).
    pub fn parse_tags(&mut self) {
        self.tags.clear();

        let bytes = self.text.as_bytes();
        let mut depth: i32 = 0;
        let mut start = 0usize;

        for i in 1..bytes.len() {
            if depth > 0 {
                if bytes[i] == b')' {
                    depth -= 1;
                }
            } else if bytes[i] == b'\\' {
                self.tags.push(AssOverrideTag::parse(&self.text[start..i]));
                start = i;
            } else if bytes[i] == b'(' {
                depth += 1;
            }
        }

        if !self.text.is_empty() {
            self.tags.push(AssOverrideTag::parse(&self.text[start..]));
        }
    }

    /// Append a parsed tag string to this block.
    pub fn add_tag(&mut self, tag: &str) {
        self.tags.push(AssOverrideTag::parse(tag));
    }

    /// Reconstruct `{...}` text from `self.tags`.
    pub fn get_text(&self) -> String {
        let mut out = String::from("{");
        for tag in &self.tags {
            out.push_str(&tag.to_ass_string());
        }
        out.push('}');
        out
    }

    /// Recursively visit every non-omitted parameter in this block (and inside nested
    /// `\t(...)` `VariableDataType::Block` parameters).
    pub fn process_parameters<F>(&mut self, callback: &mut F)
    where
        F: FnMut(&str, &mut AssOverrideParameter),
    {
        for tag in &mut self.tags {
            for param in &mut tag.params {
                if param.omitted {
                    continue;
                }
                callback(&tag.name, param);
                if param.param_type() == VariableDataType::Block {
                    if let Some(sub) = param.as_block_mut() {
                        sub.process_parameters(callback);
                    }
                }
            }
        }
    }
}

/// A parsed block within an ASS dialogue line's text field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssDialogueBlock {
    /// Visible plain text outside `{...}` when drawing mode (`\p`) is 0.
    Plain(String),
    /// Override block `{...}` containing tags (or empty `{}`).
    Override(AssDialogueBlockOverride),
    /// Comment block `{...}` containing text with no backslash (stored with `{}` included).
    Comment(String),
    /// Drawing commands outside `{...}` when `\p<n>` (`n != 0`) is active.
    Drawing { text: String, scale: i32 },
}

impl AssDialogueBlock {
    /// Serialize this block back to ASS text.
    pub fn get_text(&self) -> String {
        match self {
            Self::Plain(s) => s.clone(),
            Self::Override(ovr) => ovr.get_text(),
            Self::Comment(s) => s.clone(),
            Self::Drawing { text, .. } => text.clone(),
        }
    }
}

/// Parse an ASS dialogue text string into [`AssDialogueBlock`]s.
///
/// Faithful port of `AssDialogue::ParseTags()`.
pub fn parse_tags(text: &str) -> Vec<AssDialogueBlock> {
    let mut blocks = Vec::new();
    if text.is_empty() {
        blocks.push(AssDialogueBlock::Plain(String::new()));
        return blocks;
    }

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut cur = 0usize;
    let mut drawing_level: i32 = 0;

    while cur < len {
        if bytes[cur] == b'{' {
            if let Some(rel_end) = text[cur..].find('}') {
                let end = cur + rel_end;
                let work = &text[cur + 1..end];
                cur = end + 1;

                if !work.is_empty() && !work.contains('\\') {
                    blocks.push(AssDialogueBlock::Comment(format!("{{{work}}}")));
                } else {
                    let mut block = AssDialogueBlockOverride::new(work);
                    block.parse_tags();
                    for tag in &block.tags {
                        if tag.name == "\\p" && !tag.params.is_empty() {
                            drawing_level = tag.params[0].get_int(0);
                        }
                    }
                    blocks.push(AssDialogueBlock::Override(block));
                }
                continue;
            }
            // Unclosed '{' falls through to plain text/drawing (matching VSFilter & upstream)
        }

        let work = if let Some(rel_next) = bytes[cur + 1..].iter().position(|&b| b == b'{') {
            let end = cur + 1 + rel_next;
            let slice = &text[cur..end];
            cur = end;
            slice
        } else {
            let slice = &text[cur..];
            cur = len;
            slice
        };

        if drawing_level == 0 {
            blocks.push(AssDialogueBlock::Plain(work.to_string()));
        } else {
            blocks.push(AssDialogueBlock::Drawing {
                text: work.to_string(),
                scale: drawing_level,
            });
        }
    }

    blocks
}

/// Return only the plain-text portion of an ASS dialogue line (stripping override blocks,
/// comment blocks, and `\p` drawings).
pub fn strip_tags(text: &str) -> String {
    let blocks = parse_tags(text);
    let mut out = String::new();
    for blk in blocks {
        if let AssDialogueBlock::Plain(s) = blk {
            out.push_str(&s);
        }
    }
    out
}

/// Reassemble an ASS dialogue line's text from a slice of [`AssDialogueBlock`]s.
pub fn update_text(blocks: &[AssDialogueBlock]) -> String {
    let mut out = String::new();
    for blk in blocks {
        out.push_str(&blk.get_text());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_56_prototypes_registered() {
        assert_eq!(prototype_count(), 56);
    }

    #[test]
    fn longest_prefix_ordering_and_basic_tags() {
        // \fs+ and \fs- must match before \fs
        let t_plus = AssOverrideTag::parse("\\fs+5");
        assert!(t_plus.is_valid());
        assert_eq!(t_plus.name, "\\fs+");
        assert_eq!(t_plus.params[0].get_float(0.0), 5.0);

        let t_minus = AssOverrideTag::parse("\\fs-3.5");
        assert!(t_minus.is_valid());
        assert_eq!(t_minus.name, "\\fs-");
        assert_eq!(t_minus.params[0].get_float(0.0), 3.5);

        let t_fs = AssOverrideTag::parse("\\fs48");
        assert!(t_fs.is_valid());
        assert_eq!(t_fs.name, "\\fs");
        assert_eq!(t_fs.params[0].classification, AssParameterClass::AbsoluteSizeY);

        // \frz before \fr
        let t_frz = AssOverrideTag::parse("\\frz45");
        assert_eq!(t_frz.name, "\\frz");
        let t_fr = AssOverrideTag::parse("\\fr30");
        assert_eq!(t_fr.name, "\\fr");

        // \fade before \fad
        let t_fade = AssOverrideTag::parse("\\fade(255,0,255,0,100,200,300)");
        assert_eq!(t_fade.name, "\\fade");
        assert_eq!(t_fade.params.len(), 7);
        assert_eq!(t_fade.params[6].get_int(0), 300);

        let t_fad = AssOverrideTag::parse("\\fad(100,200)");
        assert_eq!(t_fad.name, "\\fad");
        assert_eq!(t_fad.params.len(), 2);
        assert_eq!(t_fad.params[0].classification, AssParameterClass::RelativeTimeStart);
        assert_eq!(t_fad.params[1].classification, AssParameterClass::RelativeTimeEnd);

        // \alpha before \an before \a
        let t_alpha = AssOverrideTag::parse("\\alpha&H80&");
        assert_eq!(t_alpha.name, "\\alpha");
        assert_eq!(t_alpha.params[0].get_int(0), 0x80);
        let t_an = AssOverrideTag::parse("\\an8");
        assert_eq!(t_an.name, "\\an");
        assert_eq!(t_an.params[0].get_int(0), 8);
        let t_a = AssOverrideTag::parse("\\a6");
        assert_eq!(t_a.name, "\\a");
        assert_eq!(t_a.params[0].get_int(0), 6);

        // \kf, \ko before \k, and \K
        assert_eq!(AssOverrideTag::parse("\\kf50").name, "\\kf");
        assert_eq!(AssOverrideTag::parse("\\ko25").name, "\\ko");
        assert_eq!(AssOverrideTag::parse("\\k10").name, "\\k");
        assert_eq!(AssOverrideTag::parse("\\K10").name, "\\K");

        // \pbo before \pos before \p
        assert_eq!(AssOverrideTag::parse("\\pbo-10").name, "\\pbo");
        assert_eq!(AssOverrideTag::parse("\\pos(100,200)").name, "\\pos");
        assert_eq!(AssOverrideTag::parse("\\p1").name, "\\p");
    }

    #[test]
    fn clip_and_iclip_rect_vs_vector() {
        let rect = AssOverrideTag::parse("\\clip(10,20,300,400)");
        assert!(rect.is_valid());
        assert_eq!(rect.params.len(), 4);
        assert_eq!(rect.params[0].classification, AssParameterClass::AbsolutePosX);
        assert_eq!(rect.params[3].get_int(0), 400);
        assert_eq!(rect.to_ass_string(), "\\clip(10,20,300,400)");

        let vec1 = AssOverrideTag::parse("\\clip(m 0 0 l 100 0 100 100)");
        assert!(vec1.is_valid());
        assert_eq!(vec1.params.len(), 2);
        assert!(vec1.params[0].omitted);
        assert!(!vec1.params[1].omitted);
        assert_eq!(vec1.params[1].classification, AssParameterClass::Drawing);
        assert_eq!(vec1.to_ass_string(), "\\clip(m 0 0 l 100 0 100 100)");

        let vec2 = AssOverrideTag::parse("\\iclip(2,m 0 0 l 50 50)");
        assert!(vec2.is_valid());
        assert_eq!(vec2.params.len(), 2);
        assert!(!vec2.params[0].omitted);
        assert_eq!(vec2.params[0].get_int(0), 2);
        assert_eq!(vec2.params[1].classification, AssParameterClass::Drawing);
        assert_eq!(vec2.to_ass_string(), "\\iclip(2,m 0 0 l 50 50)");
    }

    #[test]
    fn transform_tag_optional_params_and_recursion() {
        // 1 param: (\tags)
        let t1 = AssOverrideTag::parse("\\t(\\fscx150)");
        assert!(t1.params[0].omitted);
        assert!(t1.params[1].omitted);
        assert!(t1.params[2].omitted);
        assert!(!t1.params[3].omitted);
        assert_eq!(t1.to_ass_string(), "\\t(\\fscx150)");

        // 2 params: (accel, \tags)
        let t2 = AssOverrideTag::parse("\\t(0.5,\\fscx150)");
        assert!(t2.params[0].omitted);
        assert!(t2.params[1].omitted);
        assert!(!t2.params[2].omitted);
        assert_eq!(t2.params[2].get_float(1.0), 0.5);
        assert!(!t2.params[3].omitted);

        // 3 params: (t1, t2, \tags)
        let t3 = AssOverrideTag::parse("\\t(0,500,\\fscx150\\alpha&HFF&)");
        assert!(!t3.params[0].omitted);
        assert!(!t3.params[1].omitted);
        assert!(t3.params[2].omitted);
        assert!(!t3.params[3].omitted);

        // 4 params: (t1, t2, accel, \tags)
        let mut blk = AssDialogueBlockOverride::new("\\t(0,500,2,\\fscx100\\clip(10,20,30,40))");
        blk.parse_tags();
        assert_eq!(blk.tags.len(), 1);
        assert_eq!(blk.tags[0].name, "\\t");
        assert_eq!(blk.tags[0].params[2].get_float(0.0), 2.0);

        // Recursive mutation via process_parameters
        blk.process_parameters(&mut |name, param| {
            if name == "\\fscx" {
                param.set_float(param.get_float(0.0) * 2.0);
            }
        });
        assert_eq!(
            blk.get_text(),
            "{\\t(0,500,2,\\fscx200\\clip(10,20,30,40))}"
        );
    }

    #[test]
    fn parse_strip_update_blocks_with_drawing_and_comments() {
        let line = r"Hello {\i1}world{comment}{\p1}m 0 0 l 10 10{\p0}!";
        let blocks = parse_tags(line);
        assert_eq!(blocks.len(), 8);
        assert!(matches!(blocks[0], AssDialogueBlock::Plain(ref s) if s == "Hello "));
        assert!(matches!(blocks[1], AssDialogueBlock::Override(_)));
        assert!(matches!(blocks[2], AssDialogueBlock::Plain(ref s) if s == "world"));
        assert!(matches!(blocks[3], AssDialogueBlock::Comment(ref s) if s == "{comment}"));
        assert!(matches!(blocks[4], AssDialogueBlock::Override(_)));
        assert!(matches!(blocks[5], AssDialogueBlock::Drawing { ref text, scale: 1 } if text == "m 0 0 l 10 10"));
        assert!(matches!(blocks[6], AssDialogueBlock::Override(_)));
        assert!(matches!(blocks[7], AssDialogueBlock::Plain(ref s) if s == "!"));
    }

    #[test]
    fn strip_tags_and_unclosed_brace() {
        let line = r"Hello {\i1}world{comment}{\p1}m 0 0 l 10 10{\p0}!";
        let blocks = parse_tags(line);
        assert_eq!(blocks.len(), 8);
        assert_eq!(strip_tags(line), "Hello world!");
        assert_eq!(update_text(&blocks), line);

        // Unclosed brace treated as plain text
        let unclosed = "Hello {unclosed";
        assert_eq!(strip_tags(unclosed), unclosed);

        // Multi-byte UTF-8 text before and after override blocks
        let jp = r"日本語{\i1}テスト{\i0}字幕";
        assert_eq!(strip_tags(jp), "日本語テスト字幕");
        assert_eq!(update_text(&parse_tags(jp)), jp);
    }

    #[test]
    fn alpha_hex_parse_and_format() {
        let mut p = AssOverrideParameter::new(VariableDataType::Text, AssParameterClass::Alpha);
        p.set_str("&H7F&");
        assert_eq!(p.get_int(0), 0x7F);
        p.set_int(300);
        assert_eq!(p.get_str().as_deref(), Some("&HFF&"));
        p.set_int(-5);
        assert_eq!(p.get_str().as_deref(), Some("&H00&"));
    }
}
