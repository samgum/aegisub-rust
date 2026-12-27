//! Wire-compatible document shadow state, 64-bit SyncUID generator, diffing,
//! operation application, inverse-op generation, and deterministic document hashing.
//!
//! Matches upstream `samgum/Aegisub` (`src/collab_state.h` & `.cpp`).

use crate::crypto::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

/// Bitmask identifying which fields of a [`DialogueSnapshot`] were modified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FieldMask(pub u32);

impl FieldMask {
    pub const NONE: Self = Self(0);
    pub const COMMENT: Self = Self(1 << 0);
    pub const LAYER: Self = Self(1 << 1);
    pub const MARGIN: Self = Self(1 << 2);
    pub const START: Self = Self(1 << 3);
    pub const END: Self = Self(1 << 4);
    pub const STYLE: Self = Self(1 << 5);
    pub const ACTOR: Self = Self(1 << 6);
    pub const EFFECT: Self = Self(1 << 7);
    pub const TEXT: Self = Self(1 << 8);
    pub const EXTRADATA: Self = Self(1 << 9);
    pub const ALL: Self = Self(0x3FF);

    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl BitOr for FieldMask {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for FieldMask {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for FieldMask {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl BitAndAssign for FieldMask {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl Not for FieldMask {
    type Output = Self;
    fn not(self) -> Self::Output {
        Self(!self.0)
    }
}

/// Formats a [`FieldMask`] into human-readable field names (e.g. `"Text, Timing"`).
pub fn describe_field_mask(mask: FieldMask) -> String {
    let mut parts: Vec<&'static str> = Vec::new();
    if mask.intersects(FieldMask::TEXT) {
        parts.push("Text");
    }
    if mask.intersects(FieldMask::START | FieldMask::END) {
        parts.push("Timing");
    }
    if mask.intersects(FieldMask::STYLE) {
        parts.push("Style");
    }
    if mask.intersects(FieldMask::LAYER) {
        parts.push("Layer");
    }
    if mask.intersects(FieldMask::COMMENT) {
        parts.push("Comment");
    }
    if mask.intersects(FieldMask::MARGIN) {
        parts.push("Margin");
    }
    if mask.intersects(FieldMask::ACTOR) {
        parts.push("Actor");
    }
    if mask.intersects(FieldMask::EFFECT) {
        parts.push("Effect");
    }
    if mask.intersects(FieldMask::EXTRADATA) {
        parts.push("Extradata");
    }
    if parts.is_empty() {
        "Fields".to_string()
    } else {
        parts.join(", ")
    }
}

/// Wire snapshot of a single ASS dialogue event line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogueSnapshot {
    pub uid: u64,
    pub comment: bool,
    pub layer: i32,
    pub margin: [i32; 3],
    pub start_ms: i32,
    pub end_ms: i32,
    pub style: String,
    pub actor: String,
    pub effect: String,
    pub text: String,
    pub extradata_ids: Vec<u32>,
}

impl Default for DialogueSnapshot {
    fn default() -> Self {
        Self {
            uid: 0,
            comment: false,
            layer: 0,
            margin: [0, 0, 0],
            start_ms: 0,
            end_ms: 5000,
            style: "Default".to_string(),
            actor: String::new(),
            effect: String::new(),
            text: String::new(),
            extradata_ids: Vec::new(),
        }
    }
}

impl DialogueSnapshot {
    /// Serializes to wire-exact JSON (`uid` encoded as decimal string, `ed` omitted if empty).
    pub fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("uid".to_string(), Value::String(self.uid.to_string()));
        obj.insert("comment".to_string(), Value::Bool(self.comment));
        obj.insert("layer".to_string(), json!(self.layer));
        obj.insert(
            "margin".to_string(),
            json!([self.margin[0], self.margin[1], self.margin[2]]),
        );
        obj.insert("start".to_string(), json!(self.start_ms));
        obj.insert("end".to_string(), json!(self.end_ms));
        obj.insert("style".to_string(), Value::String(self.style.clone()));
        obj.insert("actor".to_string(), Value::String(self.actor.clone()));
        obj.insert("effect".to_string(), Value::String(self.effect.clone()));
        obj.insert("text".to_string(), Value::String(self.text.clone()));
        if !self.extradata_ids.is_empty() {
            obj.insert("ed".to_string(), json!(self.extradata_ids));
        }
        Value::Object(obj)
    }

    /// Deserializes from wire JSON (accepts decimal string or integer `uid`).
    pub fn from_json(val: &Value) -> Self {
        let mut d = Self::default();
        let Some(o) = val.as_object() else {
            return d;
        };
        d.uid = read_u64(o, "uid");
        d.comment = read_bool(o, "comment", false);
        d.layer = read_i64(o, "layer", 0) as i32;
        if let Some(arr) = o.get("margin").and_then(Value::as_array) {
            for (i, el) in arr.iter().take(3).enumerate() {
                if let Some(n) = el.as_i64() {
                    d.margin[i] = n as i32;
                }
            }
        }
        d.start_ms = read_i64(o, "start", 0) as i32;
        d.end_ms = read_i64(o, "end", 5000) as i32;
        let style = read_str(o, "style");
        d.style = if style.is_empty() {
            "Default".to_string()
        } else {
            style
        };
        d.actor = read_str(o, "actor");
        d.effect = read_str(o, "effect");
        d.text = read_str(o, "text");
        if let Some(arr) = o.get("ed").and_then(Value::as_array) {
            for el in arr {
                if let Some(n) = el.as_u64() {
                    d.extradata_ids.push(n as u32);
                } else if let Some(n) = el.as_i64() {
                    d.extradata_ids.push(n as u32);
                }
            }
        }
        d
    }
}

/// Wire snapshot of a single `[Aegisub Extradata]` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtradataEntry {
    pub id: u32,
    pub key: String,
    pub value: String,
}

impl ExtradataEntry {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "key": self.key,
            "val": self.value,
        })
    }

    pub fn from_json(val: &Value) -> Self {
        let Some(o) = val.as_object() else {
            return Self {
                id: 0,
                key: String::new(),
                value: String::new(),
            };
        };
        Self {
            id: read_i64(o, "id", 0) as u32,
            key: read_str(o, "key"),
            value: read_str(o, "val"),
        }
    }
}

/// Complete wire-serializable shadow state of an ASS document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DocumentShadow {
    pub info: Vec<(String, String)>,
    pub styles_raw: Vec<String>,
    pub line_order: Vec<u64>,
    pub lines: HashMap<u64, DialogueSnapshot>,
    pub extradata: Vec<ExtradataEntry>,
    pub next_extradata_id: u32,
}

impl DocumentShadow {
    /// Serializes the full shadow state to wire-compatible JSON (`SerializeShadow`).
    pub fn to_json(&self) -> Value {
        let info: Vec<Value> = self
            .info
            .iter()
            .map(|(k, v)| json!([k, v]))
            .collect();
        let events: Vec<Value> = self
            .line_order
            .iter()
            .filter_map(|uid| self.lines.get(uid).map(DialogueSnapshot::to_json))
            .collect();
        let extradata: Vec<Value> = self.extradata.iter().map(ExtradataEntry::to_json).collect();

        json!({
            "info": info,
            "styles": self.styles_raw,
            "events": events,
            "extradata": extradata,
            "next_ed_id": self.next_extradata_id,
        })
    }

    /// Deserializes a shadow state from wire JSON (`DeserializeShadow`).
    pub fn from_json(val: &Value) -> Self {
        let mut sh = Self::default();
        let Some(o) = val.as_object() else {
            return sh;
        };

        if let Some(arr) = o.get("info").and_then(Value::as_array) {
            for pair in arr {
                if let Some(p) = pair.as_array() {
                    if p.len() == 2 {
                        if let (Some(k), Some(v)) = (p[0].as_str(), p[1].as_str()) {
                            sh.info.push((k.to_string(), v.to_string()));
                        }
                    }
                }
            }
        }
        if let Some(arr) = o.get("styles").and_then(Value::as_array) {
            for s in arr {
                if let Some(st) = s.as_str() {
                    sh.styles_raw.push(st.to_string());
                }
            }
        }
        if let Some(arr) = o.get("events").and_then(Value::as_array) {
            for ev in arr {
                let d = DialogueSnapshot::from_json(ev);
                sh.line_order.push(d.uid);
                sh.lines.insert(d.uid, d);
            }
        }
        if let Some(arr) = o.get("extradata").and_then(Value::as_array) {
            for ed in arr {
                sh.extradata.push(ExtradataEntry::from_json(ed));
            }
        }
        sh.next_extradata_id = read_i64(o, "next_ed_id", 0) as u32;
        sh
    }
}

/// Wire-compatible atomic synchronization operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncOp {
    LineInsert {
        uid: u64,
        after_uid: u64,
        line: DialogueSnapshot,
    },
    LineDelete {
        uid: u64,
    },
    LinePatch {
        uid: u64,
        field_mask: FieldMask,
        line: DialogueSnapshot,
    },
    LineOrder {
        order: Vec<u64>,
    },
    StylesReplace {
        styles_raw: Vec<String>,
    },
    InfoReplace {
        info: Vec<(String, String)>,
    },
    ExtradataReplace {
        extradata: Vec<ExtradataEntry>,
        next_extradata_id: u32,
    },
}

impl SyncOp {
    /// Serializes this op into its exact wire JSON object (`k: "ins"|"del"|"pat"|"ord"|"sty"|"inf"|"ext"`).
    pub fn to_json(&self) -> Value {
        match self {
            Self::LineInsert {
                uid,
                after_uid,
                line,
            } => json!({
                "k": "ins",
                "uid": uid.to_string(),
                "after": after_uid.to_string(),
                "line": line.to_json(),
            }),
            Self::LineDelete { uid } => json!({
                "k": "del",
                "uid": uid.to_string(),
            }),
            Self::LinePatch {
                uid,
                field_mask,
                line,
            } => json!({
                "k": "pat",
                "uid": uid.to_string(),
                "mask": field_mask.bits(),
                "line": line.to_json(),
            }),
            Self::LineOrder { order } => {
                let ord: Vec<Value> = order.iter().map(|u| Value::String(u.to_string())).collect();
                json!({
                    "k": "ord",
                    "order": ord,
                })
            }
            Self::StylesReplace { styles_raw } => json!({
                "k": "sty",
                "styles": styles_raw,
            }),
            Self::InfoReplace { info } => {
                let inf: Vec<Value> = info.iter().map(|(k, v)| json!([k, v])).collect();
                json!({
                    "k": "inf",
                    "info": inf,
                })
            }
            Self::ExtradataReplace {
                extradata,
                next_extradata_id,
            } => {
                let ed: Vec<Value> = extradata.iter().map(ExtradataEntry::to_json).collect();
                json!({
                    "k": "ext",
                    "next_id": next_extradata_id,
                    "ed": ed,
                })
            }
        }
    }

    /// Deserializes a single op from a wire JSON object.
    pub fn from_json(val: &Value) -> Option<Self> {
        let o = val.as_object()?;
        let k = o.get("k").and_then(Value::as_str)?;
        match k {
            "ins" => {
                let uid = read_u64(o, "uid");
                let after_uid = read_u64(o, "after");
                let mut line = o
                    .get("line")
                    .map(DialogueSnapshot::from_json)
                    .unwrap_or_default();
                line.uid = uid;
                Some(Self::LineInsert {
                    uid,
                    after_uid,
                    line,
                })
            }
            "del" => {
                let uid = read_u64(o, "uid");
                Some(Self::LineDelete { uid })
            }
            "pat" => {
                let uid = read_u64(o, "uid");
                let field_mask = FieldMask(read_i64(o, "mask", 0) as u32);
                let mut line = o
                    .get("line")
                    .map(DialogueSnapshot::from_json)
                    .unwrap_or_default();
                line.uid = uid;
                Some(Self::LinePatch {
                    uid,
                    field_mask,
                    line,
                })
            }
            "ord" => {
                let mut order = Vec::new();
                if let Some(arr) = o.get("order").and_then(Value::as_array) {
                    for u in arr {
                        if let Some(uid) = parse_u64_value(u) {
                            order.push(uid);
                        }
                    }
                }
                Some(Self::LineOrder { order })
            }
            "sty" => {
                let mut styles_raw = Vec::new();
                if let Some(arr) = o.get("styles").and_then(Value::as_array) {
                    for s in arr {
                        if let Some(st) = s.as_str() {
                            styles_raw.push(st.to_string());
                        }
                    }
                }
                Some(Self::StylesReplace { styles_raw })
            }
            "inf" => {
                let mut info = Vec::new();
                if let Some(arr) = o.get("info").and_then(Value::as_array) {
                    for pair in arr {
                        if let Some(p) = pair.as_array() {
                            if p.len() == 2 {
                                if let (Some(k), Some(v)) = (p[0].as_str(), p[1].as_str()) {
                                    info.push((k.to_string(), v.to_string()));
                                }
                            }
                        }
                    }
                }
                Some(Self::InfoReplace { info })
            }
            "ext" => {
                let next_extradata_id = read_i64(o, "next_id", 0) as u32;
                let mut extradata = Vec::new();
                if let Some(arr) = o.get("ed").and_then(Value::as_array) {
                    for ed in arr {
                        extradata.push(ExtradataEntry::from_json(ed));
                    }
                }
                Some(Self::ExtradataReplace {
                    extradata,
                    next_extradata_id,
                })
            }
            _ => None,
        }
    }
}

/// Serializes a slice of [`SyncOp`] into a wire JSON array.
pub fn serialize_ops(ops: &[SyncOp]) -> Value {
    Value::Array(ops.iter().map(SyncOp::to_json).collect())
}

/// Deserializes a wire JSON array into a list of [`SyncOp`].
pub fn deserialize_ops(val: &Value) -> Vec<SyncOp> {
    let Some(arr) = val.as_array() else {
        return Vec::new();
    };
    arr.iter().filter_map(SyncOp::from_json).collect()
}

/// Globally unique 64-bit line UID generator:
/// `((peer_id & 0xFFFFFF) << 40) | (++seq & 0xFFFFFFFFFF)`.
#[derive(Debug, Clone)]
pub struct SyncUidGenerator {
    peer_id: u32,
    seq: u64,
}

impl SyncUidGenerator {
    pub fn new(peer_id: u32) -> Self {
        Self { peer_id, seq: 0 }
    }

    pub fn with_seq(peer_id: u32, seq: u64) -> Self {
        Self { peer_id, seq }
    }

    pub fn peer_id(&self) -> u32 {
        self.peer_id
    }

    pub fn set_peer_id(&mut self, peer_id: u32) {
        self.peer_id = peer_id;
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Generates the next stable non-zero 64-bit SyncUID.
    pub fn next_uid(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        ((u64::from(self.peer_id & 0x00FF_FFFF)) << 40) | (self.seq & 0x0000_00FF_FFFF_FFFF)
    }

    /// Assigns unique non-zero SyncUIDs to any lines in `shadow` that have `uid == 0` or duplicates.
    pub fn ensure_uids(&mut self, shadow: &mut DocumentShadow) {
        let mut seen: HashSet<u64> = HashSet::with_capacity(shadow.line_order.len() * 2 + 16);
        let mut new_order = Vec::with_capacity(shadow.line_order.len());
        let mut new_lines = HashMap::with_capacity(shadow.lines.len());

        for &old_uid in &shadow.line_order {
            let Some(mut line) = shadow.lines.remove(&old_uid) else {
                continue;
            };
            let uid = if line.uid != 0 && seen.insert(line.uid) {
                line.uid
            } else {
                let mut candidate = self.next_uid();
                while candidate == 0 || !seen.insert(candidate) {
                    candidate = self.next_uid();
                }
                line.uid = candidate;
                candidate
            };
            new_order.push(uid);
            new_lines.insert(uid, line);
        }

        shadow.line_order = new_order;
        shadow.lines = new_lines;
    }
}

/// Applies masked fields from `src` onto `dst`.
pub fn apply_fields_to_snapshot(
    dst: &mut DialogueSnapshot,
    src: &DialogueSnapshot,
    mask: FieldMask,
) {
    if mask.intersects(FieldMask::COMMENT) {
        dst.comment = src.comment;
    }
    if mask.intersects(FieldMask::LAYER) {
        dst.layer = src.layer;
    }
    if mask.intersects(FieldMask::MARGIN) {
        dst.margin = src.margin;
    }
    if mask.intersects(FieldMask::START) {
        dst.start_ms = src.start_ms;
    }
    if mask.intersects(FieldMask::END) {
        dst.end_ms = src.end_ms;
    }
    if mask.intersects(FieldMask::STYLE) {
        dst.style = src.style.clone();
    }
    if mask.intersects(FieldMask::ACTOR) {
        dst.actor = src.actor.clone();
    }
    if mask.intersects(FieldMask::EFFECT) {
        dst.effect = src.effect.clone();
    }
    if mask.intersects(FieldMask::TEXT) {
        dst.text = src.text.clone();
    }
    if mask.intersects(FieldMask::EXTRADATA) {
        dst.extradata_ids = src.extradata_ids.clone();
    }
}

/// Computes the bitmask of fields that differ between `a` and `b`.
pub fn diff_dialogue_fields(a: &DialogueSnapshot, b: &DialogueSnapshot) -> FieldMask {
    let mut mask = FieldMask::NONE;
    if a.comment != b.comment {
        mask |= FieldMask::COMMENT;
    }
    if a.layer != b.layer {
        mask |= FieldMask::LAYER;
    }
    if a.margin != b.margin {
        mask |= FieldMask::MARGIN;
    }
    if a.start_ms != b.start_ms {
        mask |= FieldMask::START;
    }
    if a.end_ms != b.end_ms {
        mask |= FieldMask::END;
    }
    if a.style != b.style {
        mask |= FieldMask::STYLE;
    }
    if a.actor != b.actor {
        mask |= FieldMask::ACTOR;
    }
    if a.effect != b.effect {
        mask |= FieldMask::EFFECT;
    }
    if a.text != b.text {
        mask |= FieldMask::TEXT;
    }
    if a.extradata_ids != b.extradata_ids {
        mask |= FieldMask::EXTRADATA;
    }
    mask
}

/// Checks whether two snapshots have identical values on all fields selected by `mask`.
pub fn fields_equal_on_mask(
    a: &DialogueSnapshot,
    b: &DialogueSnapshot,
    mask: FieldMask,
) -> bool {
    if mask.intersects(FieldMask::COMMENT) && a.comment != b.comment {
        return false;
    }
    if mask.intersects(FieldMask::LAYER) && a.layer != b.layer {
        return false;
    }
    if mask.intersects(FieldMask::MARGIN) && a.margin != b.margin {
        return false;
    }
    if mask.intersects(FieldMask::START) && a.start_ms != b.start_ms {
        return false;
    }
    if mask.intersects(FieldMask::END) && a.end_ms != b.end_ms {
        return false;
    }
    if mask.intersects(FieldMask::STYLE) && a.style != b.style {
        return false;
    }
    if mask.intersects(FieldMask::ACTOR) && a.actor != b.actor {
        return false;
    }
    if mask.intersects(FieldMask::EFFECT) && a.effect != b.effect {
        return false;
    }
    if mask.intersects(FieldMask::TEXT) && a.text != b.text {
        return false;
    }
    if mask.intersects(FieldMask::EXTRADATA) && a.extradata_ids != b.extradata_ids {
        return false;
    }
    true
}

/// Computes deterministic SHA-256 hex digest of a [`DocumentShadow`],
/// matching upstream `ComputeDocumentHash` byte-for-byte (`comment` formatted as `0` or `1`).
pub fn compute_document_hash(shadow: &DocumentShadow) -> String {
    let mut s = String::new();
    for (k, v) in &shadow.info {
        let _ = writeln!(s, "I:{}={}", k, v);
    }
    for st in &shadow.styles_raw {
        let _ = writeln!(s, "S:{}", st);
    }
    for &uid in &shadow.line_order {
        let Some(d) = shadow.lines.get(&uid) else {
            continue;
        };
        let comment_num: u8 = if d.comment { 1 } else { 0 };
        let _ = writeln!(
            s,
            "D:{}|{}|{}|{},{},{}|{}|{}|{}|{}|{}|{}",
            uid,
            comment_num,
            d.layer,
            d.margin[0],
            d.margin[1],
            d.margin[2],
            d.start_ms,
            d.end_ms,
            d.style,
            d.actor,
            d.effect,
            d.text
        );
    }
    sha256_hex(s.as_bytes())
}

/// Computes the minimal sequence of [`SyncOp`] transforming `before` into `after`.
pub fn diff_shadows(before: &DocumentShadow, after: &DocumentShadow) -> Vec<SyncOp> {
    let mut ops = Vec::new();

    if after.info != before.info {
        ops.push(SyncOp::InfoReplace {
            info: after.info.clone(),
        });
    }
    if after.styles_raw != before.styles_raw {
        ops.push(SyncOp::StylesReplace {
            styles_raw: after.styles_raw.clone(),
        });
    }
    if after.extradata != before.extradata || after.next_extradata_id != before.next_extradata_id {
        ops.push(SyncOp::ExtradataReplace {
            extradata: after.extradata.clone(),
            next_extradata_id: after.next_extradata_id,
        });
    }

    let cur_uids: HashSet<u64> = after.line_order.iter().copied().collect();

    // Deleted lines
    for &old_uid in &before.line_order {
        if !cur_uids.contains(&old_uid) {
            ops.push(SyncOp::LineDelete { uid: old_uid });
        }
    }

    // Inserted or patched lines
    let mut prev_uid: u64 = 0;
    for &uid in &after.line_order {
        let Some(snap) = after.lines.get(&uid) else {
            continue;
        };
        match before.lines.get(&uid) {
            None => {
                let mut line = snap.clone();
                line.uid = uid;
                ops.push(SyncOp::LineInsert {
                    uid,
                    after_uid: prev_uid,
                    line,
                });
            }
            Some(old_snap) => {
                let mask = diff_dialogue_fields(old_snap, snap);
                if !mask.is_empty() {
                    let mut line = snap.clone();
                    line.uid = uid;
                    ops.push(SyncOp::LinePatch {
                        uid,
                        field_mask: mask,
                        line,
                    });
                }
            }
        }
        prev_uid = uid;
    }

    // Check whether relative order of surviving lines changed
    let old_surviving: Vec<u64> = before
        .line_order
        .iter()
        .copied()
        .filter(|u| cur_uids.contains(u))
        .collect();
    let new_surviving: Vec<u64> = after
        .line_order
        .iter()
        .copied()
        .filter(|u| before.lines.contains_key(u))
        .collect();
    if old_surviving != new_surviving {
        ops.push(SyncOp::LineOrder {
            order: after.line_order.clone(),
        });
    }

    ops
}

/// An insertion of an existing UID is an in-place full update in SGMY.
/// Track only rows touched in this batch so delete-then-insert stays an insertion.
/// Normal edits borrow their original operations without cloning snapshots.
pub(crate) fn normalize_reinserts<'a>(
    shadow: &DocumentShadow,
    ops: &'a [SyncOp],
) -> std::borrow::Cow<'a, [SyncOp]> {
    let mut normalized = std::borrow::Cow::Borrowed(ops);
    let mut present = HashMap::new();
    for (i, op) in ops.iter().enumerate() {
        match op {
            SyncOp::LineDelete { uid } => {
                present.insert(*uid, false);
            }
            SyncOp::LineInsert { uid, line, .. } => {
                if present.insert(*uid, true).unwrap_or_else(|| shadow.lines.contains_key(uid)) {
                    let mut copy = line.clone();
                    copy.uid = *uid;
                    normalized.to_mut()[i] = SyncOp::LinePatch {
                        uid: *uid,
                        field_mask: FieldMask::ALL,
                        line: copy,
                    };
                }
            }
            _ => {}
        }
    }
    normalized
}

/// Computes inverse operations (for per-user local Undo) given pre-op shadow and forward ops.
pub fn compute_inverse_ops(before: &DocumentShadow, forward_ops: &[SyncOp]) -> Vec<SyncOp> {
    let forward_ops = normalize_reinserts(before, forward_ops);
    let mut inv = Vec::with_capacity(forward_ops.len());
    for op in forward_ops.iter().rev() {
        match op {
            SyncOp::LineInsert { uid, .. } => {
                inv.push(SyncOp::LineDelete { uid: *uid });
            }
            SyncOp::LineDelete { uid } => {
                if let Some(old_line) = before.lines.get(uid) {
                    let mut prev = 0u64;
                    for &u in &before.line_order {
                        if u == *uid {
                            break;
                        }
                        prev = u;
                    }
                    inv.push(SyncOp::LineInsert {
                        uid: *uid,
                        after_uid: prev,
                        line: old_line.clone(),
                    });
                }
            }
            SyncOp::LinePatch {
                uid, field_mask, ..
            } => {
                if let Some(old_line) = before.lines.get(uid) {
                    inv.push(SyncOp::LinePatch {
                        uid: *uid,
                        field_mask: *field_mask,
                        line: old_line.clone(),
                    });
                }
            }
            SyncOp::LineOrder { .. } => {
                inv.push(SyncOp::LineOrder {
                    order: before.line_order.clone(),
                });
            }
            SyncOp::StylesReplace { .. } => {
                inv.push(SyncOp::StylesReplace {
                    styles_raw: before.styles_raw.clone(),
                });
            }
            SyncOp::InfoReplace { .. } => {
                inv.push(SyncOp::InfoReplace {
                    info: before.info.clone(),
                });
            }
            SyncOp::ExtradataReplace { .. } => {
                inv.push(SyncOp::ExtradataReplace {
                    extradata: before.extradata.clone(),
                    next_extradata_id: before.next_extradata_id,
                });
            }
        }
    }
    inv
}

/// Applies a batch of [`SyncOp`] directly to `shadow` (exact port of `ApplyOpsToShadow`).
pub fn apply_ops(shadow: &mut DocumentShadow, ops: &[SyncOp]) {
    for op in ops {
        match op {
            SyncOp::LineInsert {
                uid,
                after_uid,
                line,
            } => {
                let mut copy = line.clone();
                copy.uid = *uid;
                if shadow.lines.insert(*uid, copy).is_some() {
                    // ApplyOpsToAssFile replaces all fields but does not move the row.
                    continue;
                }
                if *after_uid == 0 {
                    shadow.line_order.insert(0, *uid);
                } else if let Some(pos) = shadow.line_order.iter().position(|u| u == after_uid) {
                    shadow.line_order.insert(pos + 1, *uid);
                } else {
                    shadow.line_order.push(*uid);
                }
            }
            SyncOp::LineDelete { uid } => {
                shadow.lines.remove(uid);
                shadow.line_order.retain(|u| u != uid);
            }
            SyncOp::LinePatch {
                uid,
                field_mask,
                line,
            } => {
                if let Some(dst) = shadow.lines.get_mut(uid) {
                    apply_fields_to_snapshot(dst, line, *field_mask);
                }
            }
            SyncOp::LineOrder { order } => {
                let mut next_order = Vec::with_capacity(shadow.line_order.len());
                let mut placed = HashSet::with_capacity(shadow.line_order.len());
                for &u in order {
                    if shadow.lines.contains_key(&u) && placed.insert(u) {
                        next_order.push(u);
                    }
                }
                for &u in &shadow.line_order {
                    if shadow.lines.contains_key(&u) && placed.insert(u) {
                        next_order.push(u);
                    }
                }
                shadow.line_order = next_order;
            }
            SyncOp::StylesReplace { styles_raw } => {
                shadow.styles_raw = styles_raw.clone();
            }
            SyncOp::InfoReplace { info } => {
                shadow.info = info.clone();
            }
            SyncOp::ExtradataReplace {
                extradata,
                next_extradata_id,
            } => {
                shadow.extradata = extradata.clone();
                shadow.next_extradata_id = *next_extradata_id;
            }
        }
    }
}

fn parse_u64_value(v: &Value) -> Option<u64> {
    if let Some(s) = v.as_str() {
        s.parse::<u64>().ok()
    } else if let Some(n) = v.as_u64() {
        Some(n)
    } else {
        v.as_i64().map(|n| n as u64)
    }
}

fn read_u64(o: &Map<String, Value>, key: &str) -> u64 {
    o.get(key).and_then(parse_u64_value).unwrap_or(0)
}

fn read_i64(o: &Map<String, Value>, key: &str, default: i64) -> i64 {
    o.get(key).and_then(Value::as_i64).unwrap_or(default)
}

fn read_str(o: &Map<String, Value>, key: &str) -> String {
    o.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn read_bool(o: &Map<String, Value>, key: &str, default: bool) -> bool {
    o.get(key).and_then(Value::as_bool).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_uid_generator_exact_bit_layout() {
        let mut gen = SyncUidGenerator::new(1);
        assert_eq!(gen.next_uid(), (1u64 << 40) | 1);
        assert_eq!(gen.next_uid(), (1u64 << 40) | 2);

        let mut gen2 = SyncUidGenerator::new(0x12_3456_78);
        // peer_id masked to 24 bits: 0x345678
        assert_eq!(gen2.next_uid(), (0x34_5678u64 << 40) | 1);
    }

    #[test]
    fn shadow_and_ops_json_roundtrip_and_decimal_uid_strings() {
        let mut shadow = DocumentShadow {
            info: vec![("Title".to_string(), "Movie Ep 01".to_string())],
            styles_raw: vec![
                "Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1"
                    .to_string(),
            ],
            extradata: vec![ExtradataEntry {
                id: 1,
                key: "k".to_string(),
                value: "v".to_string(),
            }],
            next_extradata_id: 2,
            ..Default::default()
        };

        let mut gen = SyncUidGenerator::new(1);
        for i in 0..200 {
            let uid = gen.next_uid();
            shadow.line_order.push(uid);
            shadow.lines.insert(
                uid,
                DialogueSnapshot {
                    uid,
                    start_ms: i * 2000,
                    end_ms: i * 2000 + 1800,
                    style: "Default".to_string(),
                    text: format!("Line #{}", i + 1),
                    ..Default::default()
                },
            );
        }

        let wire = shadow.to_json();
        // Verify u64 UIDs are serialized as decimal strings!
        let first_uid_json = &wire["events"][0]["uid"];
        assert!(first_uid_json.is_string());
        assert_eq!(first_uid_json.as_str().unwrap(), ((1u64 << 40) | 1).to_string());

        let mut peer_shadow = DocumentShadow::from_json(&wire);
        assert_eq!(
            compute_document_hash(&shadow),
            compute_document_hash(&peer_shadow)
        );
        assert_eq!(peer_shadow.line_order.len(), 200);

        // Bulk edit: shift all 200 lines by +500ms and Layer=2
        let mut modified = shadow.clone();
        for d in modified.lines.values_mut() {
            d.start_ms += 500;
            d.end_ms += 500;
            d.layer = 2;
        }
        let ops = diff_shadows(&shadow, &modified);
        assert_eq!(ops.len(), 200);

        let wire_ops = serialize_ops(&ops);
        assert_eq!(wire_ops[0]["k"], "pat");
        assert!(wire_ops[0]["uid"].is_string());

        let decoded_ops = deserialize_ops(&wire_ops);
        apply_ops(&mut peer_shadow, &decoded_ops);

        assert_eq!(
            compute_document_hash(&modified),
            compute_document_hash(&peer_shadow)
        );
        let first_uid = peer_shadow.line_order[0];
        assert_eq!(peer_shadow.lines[&first_uid].layer, 2);
        assert_eq!(peer_shadow.lines[&first_uid].start_ms, 500);
    }

    #[test]
    fn compute_document_hash_uses_numeric_bool() {
        let mut sh = DocumentShadow::default();
        sh.info.push(("Title".to_string(), "T".to_string()));
        sh.styles_raw.push("Style: Default".to_string());
        sh.line_order.push(101);
        sh.lines.insert(
            101,
            DialogueSnapshot {
                uid: 101,
                comment: true,
                layer: 1,
                margin: [10, 20, 30],
                start_ms: 1000,
                end_ms: 2000,
                style: "Default".to_string(),
                actor: "A".to_string(),
                effect: "E".to_string(),
                text: "Hi".to_string(),
                extradata_ids: vec![],
            },
        );
        let expected = sha256_hex("I:Title=T\nS:Style: Default\nD:101|1|1|10,20,30|1000|2000|Default|A|E|Hi\n");
        assert_eq!(compute_document_hash(&sh), expected);
    }
}
