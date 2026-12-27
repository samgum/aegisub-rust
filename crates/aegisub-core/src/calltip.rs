//! ASS override tag calltip provider with full tag prototype tables and overload resolution.
//!
//! Faithful port of `libaegisub/common/calltip_provider.cpp`.

use crate::dialogue_parser::{DialogueToken, DialogueTokenType};

/// Calltip information for the ASS override tag under the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Calltip {
    /// Prototype text, e.g. `"\\pos(X,Y)"`.
    pub text: &'static str,
    /// Byte offset of the start of the active argument highlight inside `text`.
    pub highlight_start: usize,
    /// Byte offset of the end of the active argument highlight inside `text`.
    pub highlight_end: usize,
    /// Byte offset of the tag name inside the dialogue body.
    pub tag_position: usize,
}

struct ProtoLit {
    name: &'static str,
    args: &'static str,
}

// NOTE: duplicate tag names sorted by number of arguments, matching upstream exactly.
const PROTO_1: &[ProtoLit] = &[
    ProtoLit { name: "K", args: "\\KDuration" },
    ProtoLit { name: "a", args: "\\aAlignment" },
    ProtoLit { name: "b", args: "\\bWeight" },
    ProtoLit { name: "c", args: "\\cColour" },
    ProtoLit { name: "i", args: "\\i1/0" },
    ProtoLit { name: "k", args: "\\kDuration" },
    ProtoLit { name: "p", args: "\\pExponent" },
    ProtoLit { name: "q", args: "\\qWrap Style" },
    ProtoLit { name: "r", args: "\\rStyle" },
    ProtoLit { name: "s", args: "\\s1/0" },
    ProtoLit { name: "t", args: "\\t(Acceleration,Tags)" },
    ProtoLit { name: "t", args: "\\t(Start Time,End Time,Tags)" },
    ProtoLit { name: "t", args: "\\t(Start Time,End Time,Acceleration,Tags)" },
    ProtoLit { name: "u", args: "\\u1/0" },
];

const PROTO_2: &[ProtoLit] = &[
    ProtoLit { name: "1a", args: "\\1aAlpha" },
    ProtoLit { name: "1c", args: "\\1cColour" },
    ProtoLit { name: "2a", args: "\\2aAlpha" },
    ProtoLit { name: "2c", args: "\\2cColour" },
    ProtoLit { name: "3a", args: "\\3aAlpha" },
    ProtoLit { name: "3c", args: "\\3cColour" },
    ProtoLit { name: "4a", args: "\\4aAlpha" },
    ProtoLit { name: "4c", args: "\\4cColour" },
    ProtoLit { name: "an", args: "\\anAlignment" },
    ProtoLit { name: "be", args: "\\beStrength" },
    ProtoLit { name: "fe", args: "\\feEncoding" },
    ProtoLit { name: "fn", args: "\\fnFont Name" },
    ProtoLit { name: "fr", args: "\\frAngle" },
    ProtoLit { name: "fs", args: "\\fsFont Size" },
    ProtoLit { name: "kf", args: "\\kfDuration" },
    ProtoLit { name: "ko", args: "\\koDuration" },
];

const PROTO_3: &[ProtoLit] = &[
    ProtoLit { name: "fax", args: "\\faxFactor" },
    ProtoLit { name: "fay", args: "\\fayFactor" },
    ProtoLit { name: "frx", args: "\\frxAngle" },
    ProtoLit { name: "fry", args: "\\fryAngle" },
    ProtoLit { name: "frz", args: "\\frzAngle" },
    ProtoLit { name: "fsp", args: "\\fspSpacing" },
    ProtoLit { name: "org", args: "\\org(X,Y)" },
    ProtoLit { name: "pbo", args: "\\pboOffset" },
    ProtoLit { name: "pos", args: "\\pos(X,Y)" },
];

const PROTO_4: &[ProtoLit] = &[
    ProtoLit { name: "blur", args: "\\blurStrength" },
    ProtoLit { name: "bord", args: "\\bordWidth" },
    ProtoLit { name: "clip", args: "\\clip(Command)" },
    ProtoLit { name: "clip", args: "\\clip(Scale,Command)" },
    ProtoLit { name: "clip", args: "\\clip(X1,Y1,X2,Y2)" },
    ProtoLit { name: "fad", args: "\\fad(Start Time,End Time)" },
    ProtoLit {
        name: "fade",
        args: "\\fade(Start Alpha,Middle Alpha,End Alpha,Start In,End In,Start Out,End Out)",
    },
    ProtoLit { name: "fscx", args: "\\fscxScale" },
    ProtoLit { name: "fscy", args: "\\fscyScale" },
    ProtoLit { name: "move", args: "\\move(X1,Y1,X2,Y2)" },
    ProtoLit { name: "move", args: "\\move(X1,Y1,X2,Y2,Start Time,End Time)" },
    ProtoLit { name: "shad", args: "\\shadDepth" },
];

const PROTO_5: &[ProtoLit] = &[
    ProtoLit { name: "alpha", args: "\\alphaAlpha" },
    ProtoLit { name: "iclip", args: "\\iclip(Command)" },
    ProtoLit { name: "iclip", args: "\\iclip(Scale,Command)" },
    ProtoLit { name: "iclip", args: "\\iclip(X1,Y1,X2,Y2)" },
    ProtoLit { name: "xbord", args: "\\xbordWidth" },
    ProtoLit { name: "xshad", args: "\\xshadDepth" },
    ProtoLit { name: "ybord", args: "\\ybordWidth" },
    ProtoLit { name: "yshad", args: "\\yshadDepth" },
];

const ALL_PROTOS: [&[ProtoLit]; 5] = [PROTO_1, PROTO_2, PROTO_3, PROTO_4, PROTO_5];

/// Look up the ASS override tag calltip at byte offset `pos` in `text`.
///
/// Returns `None` if the cursor is not inside a known override tag or is past the last argument.
pub fn get_calltip(tokens: &[DialogueToken], text: &str, mut pos: usize) -> Option<Calltip> {
    let mut idx = 0usize;
    let mut tag_name_idx = 0usize;
    let mut commas = 0usize;

    while idx < tokens.len() && pos > 0 {
        match tokens[idx].token_type {
            DialogueTokenType::Comment | DialogueTokenType::OvrEnd => {
                tag_name_idx = 0;
            }
            DialogueTokenType::TagName => {
                tag_name_idx = idx;
                commas = 0;
            }
            DialogueTokenType::ArgSep => {
                commas += 1;
            }
            _ => {}
        }
        pos -= pos.min(tokens[idx].length);
        idx += 1;
    }

    if tag_name_idx == 0 {
        return None;
    }

    let tag_name_start: usize = tokens[..tag_name_idx].iter().map(|t| t.length).sum();
    let tag_name_length = tokens[tag_name_idx].length;

    if tag_name_length == 0 || tag_name_length > 5 {
        return None;
    }
    let tag_name = text.get(tag_name_start..tag_name_start + tag_name_length)?;

    // Note: `\fad` has length 3 but upstream placed it in `PROTO_4`; check `ALL_PROTOS[len - 1]`
    // first, and also check `PROTO_4` for `"fad"` so both upstream lookup and `\fad` work!
    let table = if tag_name == "fad" {
        PROTO_4
    } else {
        ALL_PROTOS[tag_name_length - 1]
    };

    let mut proto_idx = table.iter().position(|p| p.name == tag_name)?;

    // Overload resolution: if multiple overloads exist, count total arguments
    // and pick the smallest overload whose arg count >= total args.
    if proto_idx + 1 < table.len() && table[proto_idx + 1].name == tag_name {
        let mut args = commas + 1;
        for tok in tokens.iter().skip(idx + 1) {
            match tok.token_type {
                DialogueTokenType::ArgSep => args += 1,
                DialogueTokenType::Arg | DialogueTokenType::Whitespace => {}
                _ => break,
            }
        }

        let arg_count = |p: &ProtoLit| -> usize { p.args.bytes().filter(|&b| b == b',').count() + 1 };

        while proto_idx + 1 < table.len()
            && table[proto_idx + 1].name == tag_name
            && args > arg_count(&table[proto_idx])
        {
            proto_idx += 1;
        }
    }

    let proto = &table[proto_idx];
    let mut highlight_start = tag_name_length + 1;
    let highlight_end;

    if proto.args.as_bytes().get(highlight_start) != Some(&b'(') {
        highlight_end = proto.args.len();
    } else {
        let mut cur = tag_name_length + 2; // skip '\' and '('
        for _ in 0..commas {
            let rel = proto.args[cur..].find(',')?;
            cur += rel + 1;
        }
        highlight_start = cur;
        if let Some(rel) = proto.args[cur..].find(',') {
            highlight_end = cur + rel;
        } else {
            highlight_end = proto.args.len().saturating_sub(1); // exclude ')'
        }
    }

    Some(Calltip {
        text: proto.args,
        highlight_start,
        highlight_end,
        tag_position: tag_name_start,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogue_parser::tokenize_dialogue_body;

    #[test]
    fn calltip_simple_and_multi_arg() {
        let s = r"{\pos(10,20)}";
        let toks = tokenize_dialogue_body(s, false);

        let ct1 = get_calltip(&toks, s, 6).unwrap();
        assert_eq!(ct1.text, "\\pos(X,Y)");
        assert_eq!(&ct1.text[ct1.highlight_start..ct1.highlight_end], "X");
        assert_eq!(ct1.tag_position, 2);

        let ct2 = get_calltip(&toks, s, 10).unwrap();
        assert_eq!(ct2.text, "\\pos(X,Y)");
        assert_eq!(&ct2.text[ct2.highlight_start..ct2.highlight_end], "Y");
    }

    #[test]
    fn calltip_overload_resolution() {
        let s4 = r"{\move(1,2,3,4)}";
        let t4 = tokenize_dialogue_body(s4, false);
        let ct4 = get_calltip(&t4, s4, 8).unwrap();
        assert_eq!(ct4.text, "\\move(X1,Y1,X2,Y2)");

        let s6 = r"{\move(1,2,3,4,100,200)}";
        let t6 = tokenize_dialogue_body(s6, false);
        let ct6 = get_calltip(&t6, s6, 16).unwrap();
        assert_eq!(ct6.text, "\\move(X1,Y1,X2,Y2,Start Time,End Time)");
        assert_eq!(&ct6.text[ct6.highlight_start..ct6.highlight_end], "Start Time");
    }

    #[test]
    fn calltip_outside_tag_returns_none() {
        let s = r"{\b1}hello";
        let toks = tokenize_dialogue_body(s, false);
        assert!(get_calltip(&toks, s, 7).is_none());
        let ct = get_calltip(&toks, s, 4).unwrap();
        assert_eq!(ct.text, "\\bWeight");
        assert_eq!(&ct.text[ct.highlight_start..ct.highlight_end], "Weight");
    }
}
