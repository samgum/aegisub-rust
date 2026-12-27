//! `LuaAssFile` userdata bridging `mlua` Lua 5.4 and [`aegisub_ass::AssFile`].
//!
//! Faithful port of `src/auto4_lua_assfile.cpp`:
//! - Flat 1-based indexing over `[Info..., Styles..., Events...]`
//! - `__len` (`#subs`), `__index` (`subs.n`, `subs[i]`, methods `delete`, `deleterange`,
//!   `insert`, `append`, `script_resolution`), `__newindex` (`subs[i] = tbl`,
//!   `subs[i] = nil`, `subs[-i] = tbl`, `subs[0] = tbl`), `__ipairs`
//! - Exact Lua table <-> Rust `AssInfo` / `AssStyle` / `AssDialogue` conversion
//! - Atomic rollback snapshot on `aegisub.cancel()` or runtime error.

use std::sync::Arc;

use aegisub_ass::{AssDialogue, AssFile, AssInfo, AssStyle, CommitType};
use aegisub_core::color::Color;
use aegisub_core::time::Time;
use mlua::{
    Error as LuaError, Lua, MetaMethod, MultiValue, Result as LuaResult, Table, UserData,
    UserDataMethods, Value, Variadic,
};
use parking_lot::Mutex;

/// A single entry in the flattened `LuaAssFile` array (`[Info..., Styles..., Events...]`).
#[derive(Debug, Clone)]
pub enum LuaAssEntry {
    Info(AssInfo),
    Style(AssStyle),
    Dialogue(AssDialogue),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryGroup {
    Info,
    Style,
    Dialogue,
}

impl LuaAssEntry {
    fn group(&self) -> EntryGroup {
        match self {
            LuaAssEntry::Info(_) => EntryGroup::Info,
            LuaAssEntry::Style(_) => EntryGroup::Style,
            LuaAssEntry::Dialogue(_) => EntryGroup::Dialogue,
        }
    }

    fn modification_mask(&self) -> CommitType {
        match self {
            LuaAssEntry::Info(_) => CommitType::SCRIPTINFO,
            LuaAssEntry::Style(_) => CommitType::STYLES,
            LuaAssEntry::Dialogue(_) => CommitType::DIAG_ADDREM | CommitType::DIAG_FULL,
        }
    }
}

struct LuaAssFileState {
    file: Arc<Mutex<AssFile>>,
    rollback_snapshot: Option<AssFile>,
    lines: Vec<LuaAssEntry>,
    can_modify: bool,
    can_set_undo: bool,
    valid: bool,
    pending_modification: CommitType,
    total_modification: CommitType,
    undo_points: Vec<String>,
}

impl LuaAssFileState {
    fn check_valid(&self) -> LuaResult<()> {
        if !self.valid {
            return Err(LuaError::RuntimeError(
                "Subtitles object is no longer valid".to_string(),
            ));
        }
        Ok(())
    }

    fn check_allow_modify(&self) -> LuaResult<()> {
        self.check_valid()?;
        if !self.can_modify {
            return Err(LuaError::RuntimeError(
                "Attempt to modify subtitles in read-only feature context.".to_string(),
            ));
        }
        Ok(())
    }

    fn check_bounds(&self, idx: i64) -> LuaResult<usize> {
        self.check_valid()?;
        if idx <= 0 || (idx as usize) > self.lines.len() {
            return Err(LuaError::RuntimeError(format!(
                "Requested out-of-range line from subtitle file: {idx}"
            )));
        }
        Ok((idx - 1) as usize)
    }

    fn record_mod(&mut self, mask: CommitType) {
        self.pending_modification |= mask;
        self.total_modification |= mask;
    }

    fn append_entries(&mut self, entries: Vec<LuaAssEntry>) {
        for entry in entries {
            self.record_mod(entry.modification_mask());
            if self.lines.is_empty() {
                self.lines.push(entry);
                continue;
            }
            let group = entry.group();
            let insert_pos = (0..self.lines.len())
                .rev()
                .find(|&i| self.lines[i].group() == group)
                .map(|i| i + 1)
                .unwrap_or(self.lines.len());
            self.lines.insert(insert_pos, entry);
        }
    }

    fn delete_indices(&mut self, mut indices: Vec<usize>) {
        if indices.is_empty() {
            return;
        }
        indices.sort_unstable();
        indices.dedup();
        let mut id_idx = 0usize;
        let mut out = Vec::with_capacity(self.lines.len().saturating_sub(indices.len()));
        for (i, entry) in self.lines.drain(..).enumerate() {
            if id_idx < indices.len() && indices[id_idx] == i {
                let mask = entry.modification_mask();
                self.pending_modification |= mask;
                self.total_modification |= mask;
                id_idx += 1;
            } else {
                out.push(entry);
            }
        }
        self.lines = out;
    }

    fn script_resolution(&self) -> (i32, i32) {
        let mut sw = 0i32;
        let mut sh = 0i32;
        for entry in &self.lines {
            if let LuaAssEntry::Info(info) = entry {
                if info.key.eq_ignore_ascii_case("PlayResX") {
                    sw = parse_c_atoi(&info.value);
                } else if info.key.eq_ignore_ascii_case("PlayResY") {
                    sh = parse_c_atoi(&info.value);
                }
            }
        }
        if sw == 0 && sh == 0 {
            (384, 288)
        } else if sw == 0 {
            let w = if sh == 1024 { 1280 } else { sh * 4 / 3 };
            (w, sh)
        } else if sh == 0 {
            let h = if sw == 1280 { 1024 } else { sw * 3 / 4 };
            (sw, h)
        } else {
            (sw, sh)
        }
    }
}

/// Lua userdata wrapper around an [`AssFile`] with 1-based flat indexing and rollback support.
#[derive(Clone)]
pub struct LuaAssFile {
    state: Arc<Mutex<LuaAssFileState>>,
}

impl LuaAssFile {
    /// Create a new `LuaAssFile` wrapping `file`.
    ///
    /// When `can_modify` is `true`, captures a complete rollback snapshot of `file` so
    /// [`Self::cancel`] restores the file identically (including any extradata added during execution).
    pub fn new(file: Arc<Mutex<AssFile>>, can_modify: bool, can_set_undo: bool) -> Self {
        let (lines, snapshot) = {
            let guard = file.lock();
            let mut lines =
                Vec::with_capacity(guard.info.len() + guard.styles.len() + guard.events.len());
            for info in &guard.info {
                lines.push(LuaAssEntry::Info(info.clone()));
            }
            for style in &guard.styles {
                lines.push(LuaAssEntry::Style(style.clone()));
            }
            for ev in &guard.events {
                lines.push(LuaAssEntry::Dialogue(ev.clone()));
            }
            let snap = if can_modify {
                Some(guard.clone())
            } else {
                None
            };
            (lines, snap)
        };

        Self {
            state: Arc::new(Mutex::new(LuaAssFileState {
                file,
                rollback_snapshot: snapshot,
                lines,
                can_modify,
                can_set_undo,
                valid: true,
                pending_modification: CommitType::empty(),
                total_modification: CommitType::empty(),
                undo_points: Vec::new(),
            })),
        }
    }

    /// Install `aegisub.parse_karaoke_data` and `aegisub.set_undo_point` bound to this
    /// active `LuaAssFile` instance.
    pub fn install_aegisub_hooks(&self, lua: &Lua) -> LuaResult<()> {
        let aegisub: Table = lua.globals().get("aegisub")?;

        // aegisub.parse_karaoke_data(line)
        let parse_kara_state = Arc::clone(&self.state);
        let parse_kara_fn = lua.create_function(move |lua, line: Table| {
            let file_arc = Arc::clone(&parse_kara_state.lock().file);
            let entry = {
                let mut f = file_arc.lock();
                lua_to_ass_entry(&line, Some(&mut *f))?
            };
            let LuaAssEntry::Dialogue(dia) = entry else {
                return Err(LuaError::RuntimeError(
                    "Subtitle line must be a dialogue line".to_string(),
                ));
            };
            karaoke_syllables_to_lua(lua, &dia)
        })?;
        aegisub.set("parse_karaoke_data", parse_kara_fn)?;

        // aegisub.set_undo_point(description)
        let undo_state = Arc::clone(&self.state);
        let undo_fn = lua.create_function(move |_, desc: Value| {
            let mut st = undo_state.lock();
            st.check_valid()?;
            if !st.can_set_undo {
                return Err(LuaError::RuntimeError(
                    "Attempt to set an undo point in a context where it makes no sense to do so."
                        .to_string(),
                ));
            }
            let description = value_to_lua_string(&desc).ok_or_else(|| {
                LuaError::RuntimeError("Undo point description must be a string".to_string())
            })?;
            if !st.pending_modification.is_empty() {
                st.undo_points.push(description);
                st.pending_modification = CommitType::empty();
            }
            Ok(())
        })?;
        aegisub.set("set_undo_point", undo_fn)?;

        Ok(())
    }

    /// Commit any changes back into the wrapped [`AssFile`], invalidate this handle,
    /// and return `(final_entries, commit_bits, undo_points)`.
    pub fn processing_complete(&self) -> (Vec<LuaAssEntry>, CommitType, Vec<String>) {
        let mut st = self.state.lock();
        if st.can_modify && !st.total_modification.is_empty() {
            let mut file = st.file.lock();
            file.info.clear();
            file.styles.clear();
            file.events.clear();
            for entry in &st.lines {
                match entry {
                    LuaAssEntry::Info(info) => file.info.push(info.clone()),
                    LuaAssEntry::Style(style) => file.styles.push(style.clone()),
                    LuaAssEntry::Dialogue(dia) => file.events.push(dia.clone()),
                }
            }
            file.reindex_rows();
        }
        st.valid = false;
        let entries = std::mem::take(&mut st.lines);
        let commit = st.total_modification;
        let undos = std::mem::take(&mut st.undo_points);
        (entries, commit, undos)
    }

    /// Roll back all changes (including extradata) to the pre-run snapshot and invalidate this handle.
    pub fn cancel(&self) {
        let mut st = self.state.lock();
        if let Some(snapshot) = st.rollback_snapshot.take() {
            *st.file.lock() = snapshot;
        }
        st.lines.clear();
        st.valid = false;
    }

    /// Map a 1-based flat index in `entries` to its 0-based row index in `AssFile::events`.
    /// Returns `None` if out of range or not a `Dialogue` entry.
    pub fn flat_entry_to_dialogue_row(entries: &[LuaAssEntry], one_based_idx: usize) -> Option<usize> {
        if one_based_idx == 0 || one_based_idx > entries.len() {
            return None;
        }
        let target = one_based_idx - 1;
        if !matches!(entries[target], LuaAssEntry::Dialogue(_)) {
            return None;
        }
        let row = entries[..target]
            .iter()
            .filter(|e| matches!(e, LuaAssEntry::Dialogue(_)))
            .count();
        Some(row)
    }
}

impl UserData for LuaAssFile {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Len, |_, this, ()| {
            let st = this.state.lock();
            st.check_valid()?;
            Ok(st.lines.len() as i64)
        });

        methods.add_meta_method(MetaMethod::Index, |lua, this, key: Value| match key {
            Value::Integer(idx) => {
                let st = this.state.lock();
                st.check_valid()?;
                if idx < 1 || (idx as usize) > st.lines.len() {
                    return Ok(Value::Nil);
                }
                let entry = &st.lines[(idx - 1) as usize];
                let file = st.file.lock();
                let tbl = ass_entry_to_lua(lua, entry, &file)?;
                Ok(Value::Table(tbl))
            }
            Value::Number(num) => {
                let idx = num as i64;
                let st = this.state.lock();
                st.check_valid()?;
                if idx < 1 || (idx as usize) > st.lines.len() {
                    return Ok(Value::Nil);
                }
                let entry = &st.lines[(idx - 1) as usize];
                let file = st.file.lock();
                let tbl = ass_entry_to_lua(lua, entry, &file)?;
                Ok(Value::Table(tbl))
            }
            Value::String(s) => {
                let name = lua_string_to_rust(&s);
                match name.as_str() {
                    "n" => {
                        let st = this.state.lock();
                        st.check_valid()?;
                        Ok(Value::Integer(st.lines.len() as i64))
                    }
                    "delete" => {
                        let state = Arc::clone(&this.state);
                        let f = lua.create_function(move |_, args: Variadic<Value>| {
                            let slice = strip_optional_self(&args);
                            let mut st = state.lock();
                            st.check_allow_modify()?;
                            if slice.is_empty() {
                                return Ok(());
                            }
                            let mut ids = Vec::new();
                            if slice.len() == 1 {
                                if let Value::Table(tbl) = &slice[0] {
                                    for pair in tbl.pairs::<Value, Value>() {
                                        let (_, v) = pair?;
                                        let n = value_to_i64(&v).ok_or_else(|| {
                                            LuaError::RuntimeError(
                                                "Invalid line index in delete table".to_string(),
                                            )
                                        })?;
                                        let idx = st.check_bounds(n)?;
                                        ids.push(idx);
                                    }
                                    st.delete_indices(ids);
                                    return Ok(());
                                }
                            }
                            for arg in slice {
                                let n = value_to_i64(arg).ok_or_else(|| {
                                    LuaError::RuntimeError(
                                        "Invalid line index passed to delete".to_string(),
                                    )
                                })?;
                                let idx = st.check_bounds(n)?;
                                ids.push(idx);
                            }
                            st.delete_indices(ids);
                            Ok(())
                        })?;
                        Ok(Value::Function(f))
                    }
                    "deleterange" => {
                        let state = Arc::clone(&this.state);
                        let f = lua.create_function(move |_, args: Variadic<Value>| {
                            let slice = strip_optional_self(&args);
                            let mut st = state.lock();
                            st.check_allow_modify()?;
                            if slice.len() < 2 {
                                return Err(LuaError::RuntimeError(
                                    "deleterange requires two arguments (start, end)".to_string(),
                                ));
                            }
                            let a_raw = value_to_i64(&slice[0]).ok_or_else(|| {
                                LuaError::RuntimeError(
                                    "Invalid start index in deleterange".to_string(),
                                )
                            })?;
                            let b_raw = value_to_i64(&slice[1]).ok_or_else(|| {
                                LuaError::RuntimeError(
                                    "Invalid end index in deleterange".to_string(),
                                )
                            })?;
                            let a = (a_raw.max(1) - 1) as usize;
                            let b = (b_raw.max(0) as usize).min(st.lines.len());
                            if a < b {
                                let indices: Vec<usize> = (a..b).collect();
                                st.delete_indices(indices);
                            }
                            Ok(())
                        })?;
                        Ok(Value::Function(f))
                    }
                    "append" => {
                        let state = Arc::clone(&this.state);
                        let f = lua.create_function(move |_, args: Variadic<Value>| {
                            let slice = strip_optional_self(&args);
                            let mut st = state.lock();
                            st.check_allow_modify()?;
                            let mut entries = Vec::with_capacity(slice.len());
                            {
                                let mut file = st.file.lock();
                                for arg in slice {
                                    let Value::Table(tbl) = arg else {
                                        return Err(LuaError::RuntimeError(
                                            "Can't convert a non-table value to AssEntry"
                                                .to_string(),
                                        ));
                                    };
                                    entries.push(lua_to_ass_entry(tbl, Some(&mut *file))?);
                                }
                            }
                            st.append_entries(entries);
                            Ok(())
                        })?;
                        Ok(Value::Function(f))
                    }
                    "insert" => {
                        let state = Arc::clone(&this.state);
                        let f = lua.create_function(move |_, args: Variadic<Value>| {
                            let slice = strip_optional_self(&args);
                            let mut st = state.lock();
                            st.check_allow_modify()?;
                            if slice.is_empty() {
                                return Err(LuaError::RuntimeError(
                                    "insert requires a line index".to_string(),
                                ));
                            }
                            let before = value_to_i64(&slice[0]).ok_or_else(|| {
                                LuaError::RuntimeError(
                                    "Invalid line index passed to insert".to_string(),
                                )
                            })?;
                            if before <= 0 || (before as usize) > st.lines.len() + 1 {
                                return Err(LuaError::RuntimeError(format!(
                                    "Out of range line index: {before}"
                                )));
                            }
                            let mut entries = Vec::with_capacity(slice.len().saturating_sub(1));
                            {
                                let mut file = st.file.lock();
                                for arg in &slice[1..] {
                                    let Value::Table(tbl) = arg else {
                                        return Err(LuaError::RuntimeError(
                                            "Can't convert a non-table value to AssEntry"
                                                .to_string(),
                                        ));
                                    };
                                    entries.push(lua_to_ass_entry(tbl, Some(&mut *file))?);
                                }
                            }
                            if (before as usize) == st.lines.len() + 1 {
                                st.append_entries(entries);
                            } else {
                                let insert_pos = (before - 1) as usize;
                                for e in &entries {
                                    st.record_mod(e.modification_mask());
                                }
                                st.lines.splice(insert_pos..insert_pos, entries);
                            }
                            Ok(())
                        })?;
                        Ok(Value::Function(f))
                    }
                    "script_resolution" => {
                        let state = Arc::clone(&this.state);
                        let f = lua.create_function(move |_, _args: Variadic<Value>| {
                            let st = state.lock();
                            st.check_valid()?;
                            Ok(st.script_resolution())
                        })?;
                        Ok(Value::Function(f))
                    }
                    other => Err(LuaError::RuntimeError(format!(
                        "Invalid indexing in Subtitle File object: '{other}'"
                    ))),
                }
            }
            other => Err(LuaError::RuntimeError(format!(
                "Attempt to index a Subtitle File object with value of type '{}'.",
                other.type_name()
            ))),
        });

        methods.add_meta_method(
            MetaMethod::NewIndex,
            |_, this, (key, val): (Value, Value)| {
                let mut st = this.state.lock();
                st.check_allow_modify()?;
                let n = value_to_i64(&key).ok_or_else(|| {
                    LuaError::RuntimeError(
                        "Subtitle File assignment key must be an integer".to_string(),
                    )
                })?;

                if n < 0 {
                    // subs[-i] = line -> insert before index i
                    let target = -n;
                    if target <= 0 || (target as usize) > st.lines.len() + 1 {
                        return Err(LuaError::RuntimeError(format!(
                            "Out of range line index: {target}"
                        )));
                    }
                    let Value::Table(tbl) = val else {
                        return Err(LuaError::RuntimeError(
                            "Can't convert a non-table value to AssEntry".to_string(),
                        ));
                    };
                    let entry = {
                        let mut file = st.file.lock();
                        lua_to_ass_entry(&tbl, Some(&mut *file))?
                    };
                    if (target as usize) == st.lines.len() + 1 {
                        st.append_entries(vec![entry]);
                    } else {
                        st.record_mod(entry.modification_mask());
                        st.lines.insert((target - 1) as usize, entry);
                    }
                } else if n == 0 {
                    // subs[0] = line -> append to its section
                    let Value::Table(tbl) = val else {
                        return Err(LuaError::RuntimeError(
                            "Can't convert a non-table value to AssEntry".to_string(),
                        ));
                    };
                    let entry = {
                        let mut file = st.file.lock();
                        lua_to_ass_entry(&tbl, Some(&mut *file))?
                    };
                    st.append_entries(vec![entry]);
                } else if matches!(val, Value::Nil) {
                    // subs[i] = nil -> delete line i
                    let idx = st.check_bounds(n)?;
                    st.delete_indices(vec![idx]);
                } else {
                    // subs[i] = line -> replace line i
                    let idx = st.check_bounds(n)?;
                    let Value::Table(tbl) = val else {
                        return Err(LuaError::RuntimeError(
                            "Can't convert a non-table value to AssEntry".to_string(),
                        ));
                    };
                    let entry = {
                        let mut file = st.file.lock();
                        lua_to_ass_entry(&tbl, Some(&mut *file))?
                    };
                    let old_mask = st.lines[idx].modification_mask();
                    let new_mask = entry.modification_mask();
                    st.record_mod(old_mask | new_mask);
                    st.lines[idx] = entry;
                }
                Ok(())
            },
        );

        methods.add_meta_method("__ipairs", |lua, this, ()| {
            let state = Arc::clone(&this.state);
            let iter = lua.create_function(move |lua, (_state_arg, prev): (Value, i64)| {
                let st = state.lock();
                st.check_valid()?;
                let next_idx = prev.max(0) as usize;
                if next_idx >= st.lines.len() {
                    return Ok(MultiValue::from_iter([Value::Nil]));
                }
                let entry = &st.lines[next_idx];
                let file = st.file.lock();
                let tbl = ass_entry_to_lua(lua, entry, &file)?;
                Ok(MultiValue::from_iter([
                    Value::Integer((next_idx + 1) as i64),
                    Value::Table(tbl),
                ]))
            })?;
            Ok((iter, Value::Nil, Value::Integer(0)))
        });
    }
}

/// Convert a [`LuaAssEntry`] to an Automation 4 Lua table matching upstream `LuaAssFile::AssEntryToLua`.
pub fn ass_entry_to_lua(lua: &Lua, entry: &LuaAssEntry, file: &AssFile) -> LuaResult<Table> {
    let tbl = lua.create_table()?;
    match entry {
        LuaAssEntry::Info(info) => {
            tbl.set("section", "[Script Info]")?;
            tbl.set("raw", info.get_entry_data())?;
            tbl.set("key", info.key.as_str())?;
            tbl.set("value", info.value.as_str())?;
            tbl.set("class", "info")?;
        }
        LuaAssEntry::Style(sty) => {
            tbl.set("section", "[V4+ Styles]")?;
            tbl.set("raw", sty.get_entry_data())?;
            tbl.set("name", sty.name.as_str())?;
            tbl.set("fontname", sty.font.as_str())?;
            tbl.set("fontsize", sty.fontsize)?;
            tbl.set("color1", format!("{}&", sty.primary.ass_style_formatted()))?;
            tbl.set(
                "color2",
                format!("{}&", sty.secondary.ass_style_formatted()),
            )?;
            tbl.set("color3", format!("{}&", sty.outline.ass_style_formatted()))?;
            tbl.set("color4", format!("{}&", sty.shadow.ass_style_formatted()))?;
            tbl.set("bold", sty.bold)?;
            tbl.set("italic", sty.italic)?;
            tbl.set("underline", sty.underline)?;
            tbl.set("strikeout", sty.strikeout)?;
            tbl.set("scale_x", sty.scalex)?;
            tbl.set("scale_y", sty.scaley)?;
            tbl.set("spacing", sty.spacing)?;
            tbl.set("angle", sty.angle)?;
            tbl.set("borderstyle", sty.borderstyle)?;
            tbl.set("outline", sty.outline_w)?;
            tbl.set("shadow", sty.shadow_w)?;
            tbl.set("align", sty.alignment)?;
            tbl.set("margin_l", sty.margin[0])?;
            tbl.set("margin_r", sty.margin[1])?;
            tbl.set("margin_t", sty.margin[2])?;
            tbl.set("margin_b", sty.margin[2])?;
            tbl.set("encoding", sty.encoding)?;
            tbl.set("relative_to", 2)?;
            tbl.set("class", "style")?;
        }
        LuaAssEntry::Dialogue(dia) => {
            tbl.set("section", "[Events]")?;
            tbl.set("raw", dia.get_entry_data())?;
            tbl.set("comment", dia.comment)?;
            tbl.set("layer", dia.layer)?;
            tbl.set("start_time", dia.start.ms())?;
            tbl.set("end_time", dia.end.ms())?;
            tbl.set("style", dia.style.as_str())?;
            tbl.set("actor", dia.actor.as_str())?;
            tbl.set("effect", dia.effect.as_str())?;
            tbl.set("margin_l", dia.margin[0])?;
            tbl.set("margin_r", dia.margin[1])?;
            tbl.set("margin_t", dia.margin[2])?;
            tbl.set("margin_b", dia.margin[2])?;
            tbl.set("text", dia.text.as_str())?;

            let extra = lua.create_table()?;
            for ed in file.get_extradata(&dia.extradata_ids) {
                extra.set(ed.key, ed.value)?;
            }
            tbl.set("extra", extra)?;
            tbl.set("class", "dialogue")?;
        }
    }
    Ok(tbl)
}

/// Convert an Automation 4 Lua entry table back into a [`LuaAssEntry`].
pub fn lua_to_ass_entry(tbl: &Table, file: Option<&mut AssFile>) -> LuaResult<LuaAssEntry> {
    let class_val: Value = tbl.get("class")?;
    let Some(class_str) = value_to_lua_string(&class_val) else {
        return Err(LuaError::RuntimeError(
            "Table lacks 'class' field, can't convert to AssEntry".to_string(),
        ));
    };
    let lclass = class_str.to_ascii_lowercase();

    match lclass.as_str() {
        "info" => {
            let key = get_string_field(tbl, "key", "info")?;
            let value = get_string_field(tbl, "value", "info")?;
            Ok(LuaAssEntry::Info(AssInfo::new(key, value)))
        }
        "style" => Ok(LuaAssEntry::Style(lua_to_style(tbl)?)),
        "dialogue" => {
            let mut dia = AssDialogue::new();
            dia.comment = get_bool_field(tbl, "comment", "dialogue")?;
            dia.layer = get_int_field(tbl, "layer", "dialogue")? as i32;
            dia.start = Time::new(get_int_field(tbl, "start_time", "dialogue")? as i32);
            dia.end = Time::new(get_int_field(tbl, "end_time", "dialogue")? as i32);
            dia.style = get_string_field(tbl, "style", "dialogue")?;
            dia.actor = get_string_field(tbl, "actor", "dialogue")?;
            dia.margin[0] = (get_int_field(tbl, "margin_l", "dialogue")? as i32).clamp(-9999, 99999);
            dia.margin[1] = (get_int_field(tbl, "margin_r", "dialogue")? as i32).clamp(-9999, 99999);
            dia.margin[2] = (get_int_field(tbl, "margin_t", "dialogue")? as i32).clamp(-9999, 99999);
            dia.effect = get_string_field(tbl, "effect", "dialogue")?;
            dia.text = get_string_field(tbl, "text", "dialogue")?;

            let extra_val: Value = tbl.get("extra")?;
            match extra_val {
                Value::Table(extra_tbl) => {
                    if let Some(ass_file) = file {
                        let mut new_ids = Vec::new();
                        for pair in extra_tbl.pairs::<Value, Value>() {
                            let (k, v) = pair?;
                            if let Value::String(ks) = k {
                                let key_str = lua_string_to_rust(&ks);
                                let val_str = value_to_lua_string(&v).unwrap_or_default();
                                new_ids.push(ass_file.add_extradata(&key_str, &val_str));
                            }
                        }
                        new_ids.sort_unstable();
                        dia.extradata_ids = new_ids;
                    }
                }
                Value::Nil => {}
                _ => {
                    return Err(LuaError::RuntimeError(
                        "dialogue extradata must be a table".to_string(),
                    ));
                }
            }

            Ok(LuaAssEntry::Dialogue(dia))
        }
        other => Err(LuaError::RuntimeError(format!(
            "Found line with unknown class: {other}"
        ))),
    }
}

/// Convert a Lua style entry table into an [`AssStyle`] (used by both `LuaAssFile` and `aegisub.text_extents`).
pub fn lua_to_style(tbl: &Table) -> LuaResult<AssStyle> {
    let class_val: Value = tbl.get("class")?;
    let class_ok = value_to_lua_string(&class_val)
        .map(|s| s.eq_ignore_ascii_case("style"))
        .unwrap_or(false);
    if !class_ok {
        return Err(LuaError::RuntimeError("Not a style entry".to_string()));
    }

    let mut sty = AssStyle::default();
    sty.name = get_string_field(tbl, "name", "style")?;
    sty.font = get_string_field(tbl, "fontname", "style")?;
    sty.fontsize = get_double_field(tbl, "fontsize", "style")?;
    sty.primary = get_color_field(tbl, "color1", "style")?;
    sty.secondary = get_color_field(tbl, "color2", "style")?;
    sty.outline = get_color_field(tbl, "color3", "style")?;
    sty.shadow = get_color_field(tbl, "color4", "style")?;
    sty.bold = get_bool_field(tbl, "bold", "style")?;
    sty.italic = get_bool_field(tbl, "italic", "style")?;
    sty.underline = get_bool_field(tbl, "underline", "style")?;
    sty.strikeout = get_bool_field(tbl, "strikeout", "style")?;
    sty.scalex = get_double_field(tbl, "scale_x", "style")?;
    sty.scaley = get_double_field(tbl, "scale_y", "style")?;
    sty.spacing = get_double_field(tbl, "spacing", "style")?;
    sty.angle = get_double_field(tbl, "angle", "style")?;
    sty.borderstyle = get_int_field(tbl, "borderstyle", "style")? as i32;
    sty.outline_w = get_double_field(tbl, "outline", "style")?;
    sty.shadow_w = get_double_field(tbl, "shadow", "style")?;
    sty.alignment = get_int_field(tbl, "align", "style")? as i32;
    sty.margin[0] = get_int_field(tbl, "margin_l", "style")? as i32;
    sty.margin[1] = get_int_field(tbl, "margin_r", "style")? as i32;
    sty.margin[2] = get_int_field(tbl, "margin_t", "style")? as i32;
    sty.encoding = get_int_field(tbl, "encoding", "style")? as i32;
    sty.update_data();
    Ok(sty)
}

/// Parse karaoke syllables from a Lua dialogue table (`aegisub.parse_karaoke_data`).
pub fn parse_karaoke_data_lua(lua: &Lua, line: &Table) -> LuaResult<Table> {
    let entry = lua_to_ass_entry(line, None)?;
    let LuaAssEntry::Dialogue(dia) = entry else {
        return Err(LuaError::RuntimeError(
            "Subtitle line must be a dialogue line".to_string(),
        ));
    };
    karaoke_syllables_to_lua(lua, &dia)
}

fn karaoke_syllables_to_lua(lua: &Lua, dia: &AssDialogue) -> LuaResult<Table> {
    let result = lua.create_table()?;

    // Index 0: empty pre-syllable for Aegisub 2.1.x compatibility (matching auto4_lua_assfile.cpp)
    let zero = lua.create_table_with_capacity(0, 6)?;
    zero.set("duration", 0)?;
    zero.set("start_time", 0)?;
    zero.set("end_time", 0)?;
    zero.set("tag", "")?;
    zero.set("text", "")?;
    zero.set("text_stripped", "")?;
    result.raw_set(0, zero)?;

    let syls = AssFile::parse_karaoke_syllables(dia);
    let line_start = dia.start.ms();
    for (idx, syl) in syls.into_iter().enumerate() {
        let entry = lua.create_table_with_capacity(0, 6)?;
        entry.set("duration", syl.duration)?;
        entry.set("start_time", syl.start_time - line_start)?;
        entry.set("end_time", syl.start_time + syl.duration - line_start)?;
        entry.set("tag", syl.tag_type.as_str())?;
        entry.set("text", syl.get_text(false))?;
        entry.set("text_stripped", syl.text.as_str())?;
        result.raw_set((idx + 1) as i64, entry)?;
    }

    Ok(result)
}

fn strip_optional_self<'a>(args: &'a [Value]) -> &'a [Value] {
    if let Some(Value::UserData(ud)) = args.first() {
        if ud.is::<LuaAssFile>() {
            return &args[1..];
        }
    }
    args
}

pub(crate) fn lua_string_to_rust(s: &mlua::String) -> String {
    match s.to_str() {
        Ok(valid) => valid.to_string(),
        Err(_) => String::from_utf8_lossy(&s.as_bytes()).into_owned(),
    }
}

pub(crate) fn value_to_lua_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(lua_string_to_rust(s)),
        Value::Integer(i) => Some(i.to_string()),
        Value::Number(n) => Some(format!("{n}")),
        _ => None,
    }
}

pub(crate) fn value_to_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Number(n) => Some(*n as i64),
        Value::String(s) => {
            let st = lua_string_to_rust(s);
            st.trim()
                .parse::<i64>()
                .ok()
                .or_else(|| st.trim().parse::<f64>().ok().map(|f| f as i64))
        }
        _ => None,
    }
}

pub(crate) fn value_to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => Some(*n),
        Value::Integer(i) => Some(*i as f64),
        Value::String(s) => lua_string_to_rust(s).trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn bad_field(expected_type: &str, name: &str, line_class: &str) -> LuaError {
    LuaError::RuntimeError(format!(
        "Invalid or missing field '{name}' in '{line_class}' class subtitle line (expected {expected_type})"
    ))
}

fn get_string_field(tbl: &Table, name: &str, line_class: &str) -> LuaResult<String> {
    let val: Value = tbl.get(name)?;
    value_to_lua_string(&val).ok_or_else(|| bad_field("string", name, line_class))
}

fn get_color_field(tbl: &Table, name: &str, line_class: &str) -> LuaResult<Color> {
    let s = get_string_field(tbl, name, line_class)?;
    Ok(Color::parse(&s).unwrap_or_default())
}

fn get_double_field(tbl: &Table, name: &str, line_class: &str) -> LuaResult<f64> {
    let val: Value = tbl.get(name)?;
    value_to_f64(&val).ok_or_else(|| bad_field("number", name, line_class))
}

fn get_int_field(tbl: &Table, name: &str, line_class: &str) -> LuaResult<i64> {
    let val: Value = tbl.get(name)?;
    value_to_i64(&val).ok_or_else(|| bad_field("number", name, line_class))
}

fn get_bool_field(tbl: &Table, name: &str, line_class: &str) -> LuaResult<bool> {
    let val: Value = tbl.get(name)?;
    match val {
        Value::Boolean(b) => Ok(b),
        _ => Err(bad_field("boolean", name, line_class)),
    }
}

fn parse_c_atoi(s: &str) -> i32 {
    let bytes = s.trim_start().as_bytes();
    let mut i = 0;
    let neg = if bytes.first() == Some(&b'-') {
        i = 1;
        true
    } else if bytes.first() == Some(&b'+') {
        i = 1;
        false
    } else {
        false
    };
    let mut acc: i64 = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        acc = acc
            .saturating_mul(10)
            .saturating_add((bytes[i] - b'0') as i64);
        i += 1;
    }
    let val = if neg { -acc } else { acc };
    val.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}
