//! Preloaded Automation 4 Lua modules (`aegisub.re`, `aegisub.unicode`, `aegisub.lfs`,
//! `aegisub.clipboard`, `aegisub.util`), legacy shims (`re`, `unicode`, `lfs`, `clipboard`,
//! `utils`), and Lua 5.1/5.2 compatibility shims for vendored Lua 5.4.

use std::fs::{self, OpenOptions};
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use aegisub_core::text_util::fold_case;
use mlua::{
    Error as LuaError, Function, Lua, MultiValue, Result as LuaResult, Table, UserData,
    UserDataMethods, Value, Variadic,
};
use parking_lot::Mutex;
use regex::{Captures, Regex, RegexBuilder};
use unicode_segmentation::UnicodeSegmentation;

use crate::lua_assfile::{lua_string_to_rust, value_to_i64, value_to_lua_string};
use crate::types::AutomationHost;

// Regex flag bit constants matching upstream libaegisub/lua/modules/re.cpp.
const FLAG_ICASE: u32 = 1 << 0;
const FLAG_NOSUB: u32 = 1 << 1;
const FLAG_COLLATE: u32 = 1 << 2;
const FLAG_NEWLINE_ALT: u32 = 1 << 3;
const FLAG_NO_MOD_M: u32 = 1 << 4;
const FLAG_NO_MOD_S: u32 = 1 << 5;
const FLAG_MOD_S: u32 = 1 << 6;
const FLAG_MOD_X: u32 = 1 << 7;
const FLAG_NO_EMPTY_SUBEXPRESSIONS: u32 = 1 << 8;

/// Install Lua 5.1/5.2/LuaJIT compatibility shims so legacy Aegisub Automation 4 scripts
/// (`karaskel.lua`, `kara-templater.lua`, `karaoke-auto-leadin.lua`, etc.) run seamlessly
/// under Lua 5.4.
pub fn install_lua51_compat(lua: &Lua) -> LuaResult<()> {
    const COMPAT_LUA: &str = r##"
-- Lua 5.1 / 5.2 compatibility globals
if not unpack then unpack = table.unpack end
if not loadstring then loadstring = load end
if not table.getn then table.getn = function(t) return #t end end
if not table.maxn then
    table.maxn = function(t)
        local m = 0
        for k in pairs(t) do
            if type(k) == "number" and k > m then m = k end
        end
        return m
    end
end
if not math.mod then math.mod = math.fmod end
if not math.log10 then math.log10 = function(x) return math.log(x, 10) end end
if not math.atan2 then math.atan2 = math.atan end
if not math.pow then math.pow = function(a, b) return a ^ b end end

-- setfenv / getfenv shims using Lua 5.4 debug upvalue API (used by kara-templater.lua)
if not setfenv then
    setfenv = function(fn, env)
        if type(fn) == "number" then
            if fn == 0 then return nil end
            local info = debug.getinfo(fn + 1, "f")
            fn = info and info.func
        end
        if type(fn) ~= "function" then return fn end
        local i = 1
        while true do
            local name = debug.getupvalue(fn, i)
            if name == "_ENV" then
                debug.upvaluejoin(fn, i, function() return env end, 1)
                break
            elseif not name then
                break
            end
            i = i + 1
        end
        return fn
    end
end

if not getfenv then
    getfenv = function(fn)
        if type(fn) == "number" then
            if fn == 0 then return _G end
            local info = debug.getinfo(fn + 1, "f")
            fn = info and info.func
        end
        if type(fn) ~= "function" then return _G end
        local i = 1
        while true do
            local name, val = debug.getupvalue(fn, i)
            if name == "_ENV" then
                return val
            elseif not name then
                return _G
            end
            i = i + 1
        end
    end
end

-- Honor __ipairs metamethod on LuaAssFile userdata under Lua 5.4
do
    local _native_ipairs = ipairs
    ipairs = function(t)
        local mt = getmetatable(t)
        if mt and type(mt.__ipairs) == "function" then
            return mt.__ipairs(t)
        end
        return _native_ipairs(t)
    end
end

-- Lua 5.1 tolerated non-integer floats passed to %d/%i/%u/%o/%x/%X/%c
do
    local _native_format = string.format
    string.format = function(fmt, ...)
        local ok, res = pcall(_native_format, fmt, ...)
        if ok then return res end
        local args = table.pack(...)
        local arg_idx = 0
        local i = 1
        local len = #fmt
        while i <= len do
            local c = fmt:sub(i, i)
            if c == "%" then
                if fmt:sub(i + 1, i + 1) == "%" then
                    i = i + 2
                else
                    local j = i + 1
                    while j <= len and fmt:sub(j, j):match("[%-%+ #0-9%.%*]") do
                        if fmt:sub(j, j) == "*" then
                            arg_idx = arg_idx + 1
                            if type(args[arg_idx]) == "number" then
                                local int_part = math.modf(args[arg_idx])
                                args[arg_idx] = int_part
                            end
                        end
                        j = j + 1
                    end
                    local spec = fmt:sub(j, j)
                    arg_idx = arg_idx + 1
                    if spec:match("[diuoxXc]") and type(args[arg_idx]) == "number" then
                        local int_part = math.modf(args[arg_idx])
                        args[arg_idx] = int_part
                    end
                    i = j + 1
                end
            else
                i = i + 1
            end
        end
        return _native_format(fmt, table.unpack(args, 1, args.n))
    end
end

-- bit32 / LuaJIT bit compatibility library built on Lua 5.4 bitwise operators
do
    local function u32(x)
        return math.floor(x) & 0xFFFFFFFF
    end
    local function i32(x)
        local v = u32(x)
        if v >= 0x80000000 then return v - 0x100000000 end
        return v
    end
    local bit32_mod = {
        band = function(...)
            local acc = 0xFFFFFFFF
            for i = 1, select("#", ...) do acc = acc & u32(select(i, ...)) end
            return acc
        end,
        bor = function(...)
            local acc = 0
            for i = 1, select("#", ...) do acc = acc | u32(select(i, ...)) end
            return acc
        end,
        bxor = function(...)
            local acc = 0
            for i = 1, select("#", ...) do acc = acc ~ u32(select(i, ...)) end
            return acc
        end,
        bnot = function(x) return (~u32(x)) & 0xFFFFFFFF end,
        lshift = function(x, disp)
            disp = math.floor(disp)
            if disp < 0 then return (u32(x) >> (-disp)) & 0xFFFFFFFF end
            if disp >= 32 then return 0 end
            return (u32(x) << disp) & 0xFFFFFFFF
        end,
        rshift = function(x, disp)
            disp = math.floor(disp)
            if disp < 0 then return (u32(x) << (-disp)) & 0xFFFFFFFF end
            if disp >= 32 then return 0 end
            return (u32(x) >> disp) & 0xFFFFFFFF
        end,
        arshift = function(x, disp)
            disp = math.floor(disp)
            if disp < 0 then return (u32(x) << (-disp)) & 0xFFFFFFFF end
            local v = u32(x)
            if disp >= 32 then
                return (v >= 0x80000000) and 0xFFFFFFFF or 0
            end
            if v >= 0x80000000 then
                local mask = ((1 << disp) - 1) << (32 - disp)
                return ((v >> disp) | mask) & 0xFFFFFFFF
            end
            return (v >> disp) & 0xFFFFFFFF
        end,
        btest = function(...)
            local acc = 0xFFFFFFFF
            for i = 1, select("#", ...) do acc = acc & u32(select(i, ...)) end
            return acc ~= 0
        end,
        lrotate = function(x, disp)
            disp = math.floor(disp) % 32
            local v = u32(x)
            return ((v << disp) | (v >> (32 - disp))) & 0xFFFFFFFF
        end,
        rrotate = function(x, disp)
            disp = math.floor(disp) % 32
            local v = u32(x)
            return ((v >> disp) | (v << (32 - disp))) & 0xFFFFFFFF
        end,
        extract = function(n, field, width)
            width = width or 1
            return (u32(n) >> field) & ((1 << width) - 1)
        end,
        replace = function(n, v, field, width)
            width = width or 1
            local mask = ((1 << width) - 1) << field
            return ((u32(n) & (~mask)) | ((u32(v) << field) & mask)) & 0xFFFFFFFF
        end,
        tobit = i32,
        tohex = function(x, n)
            n = n or 8
            local upper = n < 0
            if upper then n = -n end
            local fmt = "%0" .. n .. (upper and "X" or "x")
            return string.format(fmt, u32(x))
        end,
    }
    bit32 = bit32 or bit32_mod
    bit = bit or bit32_mod
    package.preload["bit32"] = function() return bit32 end
    package.preload["bit"] = function() return bit end
end
"##;
    lua.load(COMPAT_LUA)
        .set_name("=aegisub_lua51_compat")
        .exec()
}

/// Register all preloaded Automation 4 modules (`aegisub.re`, `aegisub.unicode`, `aegisub.lfs`,
/// `aegisub.clipboard`, `aegisub.util`) and their legacy top-level aliases (`re`, `unicode`,
/// `lfs`, `clipboard`, `utils`) in `package.preload`.
pub fn register_preloaded_modules(
    lua: &Lua,
    host_slot: Arc<Mutex<Arc<dyn AutomationHost>>>,
) -> LuaResult<()> {
    let package: Table = lua.globals().get("package")?;
    let preload: Table = package.get("preload")?;

    // aegisub.re + legacy "re"
    let re_loader = lua.create_function(|lua, ()| create_re_module(lua))?;
    preload.set("aegisub.re", re_loader.clone())?;
    preload.set("re", re_loader)?;

    // aegisub.unicode + legacy "unicode"
    let unicode_loader = lua.create_function(|lua, ()| create_unicode_module(lua))?;
    preload.set("aegisub.unicode", unicode_loader.clone())?;
    preload.set("unicode", unicode_loader)?;

    // aegisub.lfs + legacy "lfs"
    let lfs_loader = lua.create_function(|lua, ()| create_lfs_module(lua))?;
    preload.set("aegisub.lfs", lfs_loader.clone())?;
    preload.set("lfs", lfs_loader)?;

    // aegisub.clipboard + legacy "clipboard"
    let clip_slot = Arc::clone(&host_slot);
    let clipboard_loader = lua.create_function(move |lua, ()| {
        create_clipboard_module(lua, Arc::clone(&clip_slot))
    })?;
    preload.set("aegisub.clipboard", clipboard_loader.clone())?;
    preload.set("clipboard", clipboard_loader)?;

    // aegisub.util + legacy "utils"
    let util_loader = lua.create_function(|lua, ()| create_util_module(lua))?;
    preload.set("aegisub.util", util_loader.clone())?;
    preload.set("utils", util_loader)?;

    Ok(())
}

// ============================================================================
// aegisub.re
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct ReFlag {
    bits: u32,
}

impl UserData for ReFlag {}

#[derive(Clone)]
struct CompiledRegex {
    regex: Arc<Regex>,
    flags: u32,
}

impl CompiledRegex {
    fn compile(pattern: &str, flags: u32) -> LuaResult<Self> {
        if pattern.is_empty() {
            return Err(LuaError::RuntimeError(
                "Regular expression must not be empty".to_string(),
            ));
        }
        let mut builder = RegexBuilder::new(pattern);
        builder
            .case_insensitive((flags & FLAG_ICASE) != 0)
            .multi_line((flags & FLAG_NO_MOD_M) == 0)
            .dot_matches_new_line((flags & FLAG_MOD_S) != 0 && (flags & FLAG_NO_MOD_S) == 0)
            .ignore_whitespace((flags & FLAG_MOD_X) != 0);
        let regex = builder
            .build()
            .map_err(|e| LuaError::RuntimeError(format!("Invalid regular expression: {e}")))?;
        Ok(Self {
            regex: Arc::new(regex),
            flags,
        })
    }

    fn do_split(&self, s: &str, skip_empty: bool, max_split: Option<i64>) -> Vec<String> {
        let mut remaining = match max_split {
            Some(n) if n > 0 => n as usize,
            _ => usize::MAX,
        };
        let mut results = Vec::new();
        if s.is_empty() {
            return results;
        }
        let mut search_pos = 0usize;
        let mut prev_pos = 0usize;

        while remaining > 0 && search_pos <= s.len() {
            let Some(m) = self.regex.find_at(s, search_pos) else {
                break;
            };
            let piece = &s[prev_pos..m.start()];
            prev_pos = m.end();
            search_pos = if m.end() > search_pos {
                m.end()
            } else if search_pos < s.len() {
                next_char_boundary(s, search_pos)
            } else {
                s.len() + 1
            };

            if skip_empty && piece.is_empty() {
                continue;
            }
            results.push(piece.to_string());
            remaining -= 1;
        }

        if prev_pos <= s.len() {
            let tail = &s[prev_pos..];
            if !(skip_empty && tail.is_empty()) {
                results.push(tail.to_string());
            }
        }
        results
    }

    fn do_find_all(&self, s: &str) -> Vec<(String, usize, usize)> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos <= s.len() {
            let Some(m) = self.regex.find_at(s, pos) else {
                break;
            };
            // 1-based inclusive byte indices (for empty match at p: first = p + 1, last = p)
            out.push((m.as_str().to_string(), m.start() + 1, m.end()));
            pos = if m.end() > pos {
                m.end()
            } else if pos < s.len() {
                next_char_boundary(s, pos)
            } else {
                break;
            };
        }
        out
    }

    fn do_match(&self, s: &str, start_1based: Option<i64>) -> Option<Vec<(String, usize, usize)>> {
        let start_byte = match start_1based {
            Some(n) if n > 1 => {
                let b = (n - 1) as usize;
                if b > s.len() {
                    return None;
                }
                align_char_boundary(s, b)
            }
            _ => 0,
        };
        let slice = &s[start_byte..];
        let caps = self.regex.captures(slice)?;
        let limit = if (self.flags & FLAG_NOSUB) != 0 {
            1
        } else {
            caps.len()
        };
        let mut out = Vec::with_capacity(limit);
        for i in 0..limit {
            if let Some(m) = caps.get(i) {
                out.push((
                    m.as_str().to_string(),
                    start_byte + m.start() + 1,
                    start_byte + m.end(),
                ));
            }
        }
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    }

    fn do_sub_string(&self, s: &str, repl: &str, max_count: Option<i64>) -> String {
        let limit = match max_count {
            Some(n) if n > 0 => n as usize,
            _ => usize::MAX,
        };
        let mut out = String::with_capacity(s.len());
        let mut last_copied = 0usize;
        let mut search_pos = 0usize;
        let mut count = 0usize;

        while count < limit && search_pos <= s.len() {
            let Some(caps) = self.regex.captures_at(s, search_pos) else {
                break;
            };
            let Some(full) = caps.get(0) else {
                break;
            };
            out.push_str(&s[last_copied..full.start()]);
            expand_replacement(repl, &caps, &mut out);
            last_copied = full.end();
            count += 1;

            if full.end() > search_pos {
                search_pos = full.end();
            } else if search_pos < s.len() {
                let next = next_char_boundary(s, search_pos);
                out.push_str(&s[last_copied..next]);
                last_copied = next;
                search_pos = next;
            } else {
                break;
            }
        }

        if last_copied <= s.len() {
            out.push_str(&s[last_copied..]);
        }
        out
    }

    fn do_sub_func(&self, s: &str, func: &Function, max_count: Option<i64>) -> LuaResult<String> {
        let limit = match max_count {
            Some(n) if n > 0 => n as usize,
            _ => usize::MAX,
        };
        let mut out = String::with_capacity(s.len());
        let mut last_copied = 0usize;
        let mut search_pos = 0usize;
        let mut count = 0usize;

        while count < limit && search_pos <= s.len() {
            let Some(caps) = self.regex.captures_at(s, search_pos) else {
                break;
            };
            let Some(full) = caps.get(0) else {
                break;
            };

            let group_start = if (self.flags & FLAG_NOSUB) != 0 || caps.len() <= 1 {
                0
            } else {
                1
            };
            let group_end = if group_start == 0 { 1 } else { caps.len() };

            for gi in group_start..group_end {
                let Some(m) = caps.get(gi) else {
                    continue;
                };
                if last_copied < m.start() {
                    out.push_str(&s[last_copied..m.start()]);
                }
                let first_1b = (m.start() + 1) as i64;
                let last_1b = m.end() as i64;
                let ret: Value = func.call((m.as_str(), first_1b, last_1b))?;
                match ret {
                    Value::String(rs) => out.push_str(&lua_string_to_rust(&rs)),
                    _ => out.push_str(m.as_str()),
                }
                last_copied = m.end();
            }

            if last_copied < full.end() {
                out.push_str(&s[last_copied..full.end()]);
                last_copied = full.end();
            }

            count += 1;
            if full.end() > search_pos {
                search_pos = full.end();
            } else if search_pos < s.len() {
                let next = next_char_boundary(s, search_pos);
                if last_copied < next {
                    out.push_str(&s[last_copied..next]);
                    last_copied = next;
                }
                search_pos = next;
            } else {
                break;
            }
        }

        if last_copied <= s.len() {
            out.push_str(&s[last_copied..]);
        }
        Ok(out)
    }
}

impl UserData for CompiledRegex {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method(
            "split",
            |lua, this, (s, skip_empty, max_split): (String, Option<bool>, Option<i64>)| {
                let parts = this.do_split(&s, skip_empty.unwrap_or(false), max_split);
                let tbl = lua.create_table_with_capacity(parts.len(), 0)?;
                for (i, part) in parts.into_iter().enumerate() {
                    tbl.raw_set((i + 1) as i64, part)?;
                }
                Ok(tbl)
            },
        );

        methods.add_method(
            "gsplit",
            |lua, this, (s, skip_empty, max_split): (String, Option<bool>, Option<i64>)| {
                let parts = this.do_split(&s, skip_empty.unwrap_or(false), max_split);
                let mut iter = parts.into_iter();
                lua.create_function_mut(move |_, ()| Ok(iter.next()))
            },
        );

        methods.add_method("find", |lua, this, s: String| {
            let matches = this.do_find_all(&s);
            if matches.is_empty() {
                return Ok(Value::Nil);
            }
            let tbl = lua.create_table_with_capacity(matches.len(), 0)?;
            for (i, (mstr, first, last)) in matches.into_iter().enumerate() {
                let entry = lua.create_table_with_capacity(0, 3)?;
                entry.set("str", mstr)?;
                entry.set("first", first as i64)?;
                entry.set("last", last as i64)?;
                tbl.raw_set((i + 1) as i64, entry)?;
            }
            Ok(Value::Table(tbl))
        });

        methods.add_method("gfind", |lua, this, s: String| {
            let matches = this.do_find_all(&s);
            let mut iter = matches.into_iter();
            lua.create_function_mut(move |lua, ()| match iter.next() {
                Some((mstr, first, last)) => Ok(MultiValue::from_iter([
                    Value::String(lua.create_string(&mstr)?),
                    Value::Integer(first as i64),
                    Value::Integer(last as i64),
                ])),
                None => Ok(MultiValue::new()),
            })
        });

        methods.add_method("match", |lua, this, (s, start): (String, Option<i64>)| {
            let Some(groups) = this.do_match(&s, start) else {
                return Ok(Value::Nil);
            };
            let tbl = lua.create_table_with_capacity(groups.len(), 0)?;
            for (i, (mstr, first, last)) in groups.into_iter().enumerate() {
                let entry = lua.create_table_with_capacity(0, 3)?;
                entry.set("str", mstr)?;
                entry.set("first", first as i64)?;
                entry.set("last", last as i64)?;
                tbl.raw_set((i + 1) as i64, entry)?;
            }
            Ok(Value::Table(tbl))
        });

        methods.add_method("gmatch", |lua, this, (s, start): (String, Option<i64>)| {
            let groups = this.do_match(&s, start).unwrap_or_default();
            let mut iter = groups.into_iter();
            lua.create_function_mut(move |lua, ()| match iter.next() {
                Some((mstr, first, last)) => {
                    let entry = lua.create_table_with_capacity(0, 3)?;
                    entry.set("str", mstr)?;
                    entry.set("first", first as i64)?;
                    entry.set("last", last as i64)?;
                    Ok(Value::Table(entry))
                }
                None => Ok(Value::Nil),
            })
        });

        methods.add_method(
            "sub",
            |_, this, (s, repl, max_count): (String, Value, Option<i64>)| match repl {
                Value::String(rs) => {
                    let repl_str = lua_string_to_rust(&rs);
                    Ok(this.do_sub_string(&s, &repl_str, max_count))
                }
                Value::Function(func) => this.do_sub_func(&s, &func, max_count),
                _ => Err(LuaError::RuntimeError(
                    "re.sub replacement must be a string or function".to_string(),
                )),
            },
        );
    }
}

fn extract_re_flags(args: &[Value]) -> LuaResult<(u32, &[Value])> {
    let mut split_at = args.len();
    for (idx, v) in args.iter().enumerate() {
        if let Value::UserData(ud) = v {
            if ud.is::<ReFlag>() {
                split_at = idx;
                break;
            }
        }
    }
    let mut flags = 0u32;
    for v in &args[split_at..] {
        match v {
            Value::UserData(ud) => {
                let flag = ud.borrow::<ReFlag>().map_err(|_| {
                    LuaError::RuntimeError(
                        "Flags must follow all non-flag arguments".to_string(),
                    )
                })?;
                flags |= flag.bits;
            }
            _ => {
                return Err(LuaError::RuntimeError(
                    "Flags must follow all non-flag arguments".to_string(),
                ));
            }
        }
    }
    Ok((flags, &args[..split_at]))
}

fn create_re_module(lua: &Lua) -> LuaResult<Table> {
    let re = lua.create_table()?;

    // Register flag userdata constants
    let flag_defs: &[(&str, u32)] = &[
        ("ICASE", FLAG_ICASE),
        ("NOSUB", FLAG_NOSUB),
        ("COLLATE", FLAG_COLLATE),
        ("NEWLINE_ALT", FLAG_NEWLINE_ALT),
        ("NO_MOD_M", FLAG_NO_MOD_M),
        ("NO_MOD_S", FLAG_NO_MOD_S),
        ("MOD_S", FLAG_MOD_S),
        ("MOD_X", FLAG_MOD_X),
        ("NO_EMPTY_SUBEXPRESSIONS", FLAG_NO_EMPTY_SUBEXPRESSIONS),
    ];
    for &(name, bits) in flag_defs {
        re.set(name, lua.create_userdata(ReFlag { bits })?)?;
    }

    // re.compile(pattern, ...flags)
    re.set(
        "compile",
        lua.create_function(|_, args: Variadic<Value>| {
            let Some(pat_val) = args.first() else {
                return Err(LuaError::RuntimeError(
                    "re.compile requires a pattern string".to_string(),
                ));
            };
            let pattern = value_to_lua_string(pat_val).ok_or_else(|| {
                LuaError::RuntimeError("re.compile pattern must be a string".to_string())
            })?;
            let mut flags = 0u32;
            for v in &args[1..] {
                match v {
                    Value::UserData(ud) => {
                        let f = ud.borrow::<ReFlag>().map_err(|_| {
                            LuaError::RuntimeError("Invalid regex flag".to_string())
                        })?;
                        flags |= f.bits;
                    }
                    Value::Integer(i) => flags |= *i as u32,
                    _ => {
                        return Err(LuaError::RuntimeError(
                            "Flags must be valid re flag constants".to_string(),
                        ));
                    }
                }
            }
            CompiledRegex::compile(&pattern, flags)
        })?,
    )?;

    // re.split(str, pattern, [skip_empty], [max_split], ...flags)
    re.set(
        "split",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (s, pat, rest) = parse_str_pattern(&args, "split")?;
            let (flags, pos) = extract_re_flags(rest)?;
            let skip_empty = matches!(pos.first(), Some(Value::Boolean(true)));
            let max_split = pos.get(1).and_then(value_to_i64);
            let compiled = CompiledRegex::compile(&pat, flags)?;
            let parts = compiled.do_split(&s, skip_empty, max_split);
            let tbl = lua.create_table_with_capacity(parts.len(), 0)?;
            for (i, part) in parts.into_iter().enumerate() {
                tbl.raw_set((i + 1) as i64, part)?;
            }
            Ok(tbl)
        })?,
    )?;

    // re.gsplit(str, pattern, [skip_empty], [max_split], ...flags)
    re.set(
        "gsplit",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (s, pat, rest) = parse_str_pattern(&args, "gsplit")?;
            let (flags, pos) = extract_re_flags(rest)?;
            let skip_empty = matches!(pos.first(), Some(Value::Boolean(true)));
            let max_split = pos.get(1).and_then(value_to_i64);
            let compiled = CompiledRegex::compile(&pat, flags)?;
            let parts = compiled.do_split(&s, skip_empty, max_split);
            let mut iter = parts.into_iter();
            lua.create_function_mut(move |_, ()| Ok(iter.next()))
        })?,
    )?;

    // re.find(str, pattern, ...flags)
    re.set(
        "find",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (s, pat, rest) = parse_str_pattern(&args, "find")?;
            let (flags, _) = extract_re_flags(rest)?;
            let compiled = CompiledRegex::compile(&pat, flags)?;
            let matches = compiled.do_find_all(&s);
            if matches.is_empty() {
                return Ok(Value::Nil);
            }
            let tbl = lua.create_table_with_capacity(matches.len(), 0)?;
            for (i, (mstr, first, last)) in matches.into_iter().enumerate() {
                let entry = lua.create_table_with_capacity(0, 3)?;
                entry.set("str", mstr)?;
                entry.set("first", first as i64)?;
                entry.set("last", last as i64)?;
                tbl.raw_set((i + 1) as i64, entry)?;
            }
            Ok(Value::Table(tbl))
        })?,
    )?;

    // re.gfind(str, pattern, ...flags)
    re.set(
        "gfind",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (s, pat, rest) = parse_str_pattern(&args, "gfind")?;
            let (flags, _) = extract_re_flags(rest)?;
            let compiled = CompiledRegex::compile(&pat, flags)?;
            let matches = compiled.do_find_all(&s);
            let mut iter = matches.into_iter();
            lua.create_function_mut(move |lua, ()| match iter.next() {
                Some((mstr, first, last)) => Ok(MultiValue::from_iter([
                    Value::String(lua.create_string(&mstr)?),
                    Value::Integer(first as i64),
                    Value::Integer(last as i64),
                ])),
                None => Ok(MultiValue::new()),
            })
        })?,
    )?;

    // re.match(str, pattern, [start], ...flags)
    re.set(
        "match",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (s, pat, rest) = parse_str_pattern(&args, "match")?;
            let (flags, pos) = extract_re_flags(rest)?;
            let start = pos.first().and_then(value_to_i64);
            let compiled = CompiledRegex::compile(&pat, flags)?;
            let Some(groups) = compiled.do_match(&s, start) else {
                return Ok(Value::Nil);
            };
            let tbl = lua.create_table_with_capacity(groups.len(), 0)?;
            for (i, (mstr, first, last)) in groups.into_iter().enumerate() {
                let entry = lua.create_table_with_capacity(0, 3)?;
                entry.set("str", mstr)?;
                entry.set("first", first as i64)?;
                entry.set("last", last as i64)?;
                tbl.raw_set((i + 1) as i64, entry)?;
            }
            Ok(Value::Table(tbl))
        })?,
    )?;

    // re.gmatch(str, pattern, [start], ...flags)
    re.set(
        "gmatch",
        lua.create_function(|lua, args: Variadic<Value>| {
            let (s, pat, rest) = parse_str_pattern(&args, "gmatch")?;
            let (flags, pos) = extract_re_flags(rest)?;
            let start = pos.first().and_then(value_to_i64);
            let compiled = CompiledRegex::compile(&pat, flags)?;
            let groups = compiled.do_match(&s, start).unwrap_or_default();
            let mut iter = groups.into_iter();
            lua.create_function_mut(move |lua, ()| match iter.next() {
                Some((mstr, first, last)) => {
                    let entry = lua.create_table_with_capacity(0, 3)?;
                    entry.set("str", mstr)?;
                    entry.set("first", first as i64)?;
                    entry.set("last", last as i64)?;
                    Ok(Value::Table(entry))
                }
                None => Ok(Value::Nil),
            })
        })?,
    )?;

    // re.sub(str, pattern, repl, [max_count], ...flags)
    re.set(
        "sub",
        lua.create_function(|_, args: Variadic<Value>| {
            let (s, pat, rest) = parse_str_pattern(&args, "sub")?;
            let (flags, pos) = extract_re_flags(rest)?;
            let Some(repl) = pos.first() else {
                return Err(LuaError::RuntimeError(
                    "re.sub requires a replacement argument".to_string(),
                ));
            };
            let max_count = pos.get(1).and_then(value_to_i64);
            let compiled = CompiledRegex::compile(&pat, flags)?;
            match repl {
                Value::String(rs) => {
                    let repl_str = lua_string_to_rust(rs);
                    Ok(compiled.do_sub_string(&s, &repl_str, max_count))
                }
                Value::Function(func) => compiled.do_sub_func(&s, func, max_count),
                _ => Err(LuaError::RuntimeError(
                    "re.sub replacement must be a string or function".to_string(),
                )),
            }
        })?,
    )?;

    Ok(re)
}

fn parse_str_pattern<'a>(
    args: &'a [Value],
    fn_name: &str,
) -> LuaResult<(String, String, &'a [Value])> {
    if args.len() < 2 {
        return Err(LuaError::RuntimeError(format!(
            "re.{fn_name} requires at least (str, pattern)"
        )));
    }
    let s = value_to_lua_string(&args[0])
        .ok_or_else(|| LuaError::RuntimeError(format!("re.{fn_name} arg #1 must be a string")))?;
    let pat = value_to_lua_string(&args[1])
        .ok_or_else(|| LuaError::RuntimeError(format!("re.{fn_name} arg #2 must be a string")))?;
    Ok((s, pat, &args[2..]))
}

fn expand_replacement(repl: &str, caps: &Captures<'_>, out: &mut String) {
    let bytes = repl.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (b == b'\\' || b == b'$') && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if next == b {
                out.push(b as char);
                i += 2;
                continue;
            }
            if b == b'$' && next == b'&' {
                if let Some(m) = caps.get(0) {
                    out.push_str(m.as_str());
                }
                i += 2;
                continue;
            }
            if next.is_ascii_digit() {
                let idx = (next - b'0') as usize;
                if let Some(m) = caps.get(idx) {
                    out.push_str(m.as_str());
                }
                i += 2;
                continue;
            }
            if b == b'\\' {
                match next {
                    b'n' => {
                        out.push('\n');
                        i += 2;
                        continue;
                    }
                    b'r' => {
                        out.push('\r');
                        i += 2;
                        continue;
                    }
                    b't' => {
                        out.push('\t');
                        i += 2;
                        continue;
                    }
                    _ => {}
                }
            }
        }
        // Advance one UTF-8 char
        let ch = repl[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
}

fn next_char_boundary(s: &str, mut pos: usize) -> usize {
    pos += 1;
    while pos < s.len() && !s.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

fn align_char_boundary(s: &str, mut pos: usize) -> usize {
    while pos < s.len() && !s.is_char_boundary(pos) {
        pos += 1;
    }
    pos
}

// ============================================================================
// aegisub.unicode
// ============================================================================

fn create_unicode_module(lua: &Lua) -> LuaResult<Table> {
    let u = lua.create_table()?;

    u.set(
        "charwidth",
        lua.create_function(|_, (s, idx): (mlua::String, Option<i64>)| {
            let bytes = s.as_bytes();
            let pos = idx.unwrap_or(1);
            let width = if pos <= 0 || (pos as usize) > bytes.len() {
                1i64
            } else {
                let b = bytes[(pos - 1) as usize];
                if b < 128 {
                    1
                } else if b < 224 {
                    2
                } else if b < 240 {
                    3
                } else {
                    4
                }
            };
            Ok(width)
        })?,
    )?;

    u.set(
        "chars",
        lua.create_function(|lua, s: String| {
            let mut byte_pos = 0usize;
            let mut char_num = 0i64;
            lua.create_function_mut(move |lua, ()| {
                if byte_pos >= s.len() {
                    return Ok(MultiValue::new());
                }
                let ch = s[byte_pos..].chars().next().unwrap();
                let end = byte_pos + ch.len_utf8();
                let slice = &s[byte_pos..end];
                byte_pos = end;
                char_num += 1;
                Ok(MultiValue::from_iter([
                    Value::String(lua.create_string(slice)?),
                    Value::Integer(char_num),
                ]))
            })
        })?,
    )?;

    u.set(
        "graphemes",
        lua.create_function(|lua, s: String| {
            let graphemes: Vec<String> = s.graphemes(true).map(str::to_string).collect();
            let mut iter = graphemes.into_iter();
            let mut idx = 0i64;
            lua.create_function_mut(move |lua, ()| match iter.next() {
                Some(g) => {
                    idx += 1;
                    Ok(MultiValue::from_iter([
                        Value::String(lua.create_string(&g)?),
                        Value::Integer(idx),
                    ]))
                }
                None => Ok(MultiValue::new()),
            })
        })?,
    )?;

    u.set(
        "len",
        lua.create_function(|_, s: String| Ok(s.chars().count() as i64))?,
    )?;

    u.set(
        "codepoint",
        lua.create_function(|_, s: String| Ok(s.chars().next().map(|c| c as u32 as i64)))?,
    )?;

    u.set(
        "to_upper_case",
        lua.create_function(|_, s: String| Ok(s.to_uppercase()))?,
    )?;

    u.set(
        "to_lower_case",
        lua.create_function(|_, s: String| Ok(s.to_lowercase()))?,
    )?;

    u.set(
        "to_fold_case",
        lua.create_function(|_, s: String| Ok(fold_case(&s)))?,
    )?;

    Ok(u)
}

// ============================================================================
// aegisub.lfs
// ============================================================================

struct LfsDirIter {
    entries: Mutex<std::vec::IntoIter<String>>,
    closed: Mutex<bool>,
}

impl UserData for LfsDirIter {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("next", |_, this, ()| {
            if *this.closed.lock() {
                return Ok(None);
            }
            Ok(this.entries.lock().next())
        });
        methods.add_method("close", |_, this, ()| {
            *this.closed.lock() = true;
            Ok(())
        });
    }
}

fn create_lfs_module(lua: &Lua) -> LuaResult<Table> {
    let lfs = lua.create_table()?;

    lfs.set(
        "attributes",
        lua.create_function(|lua, (path, field): (String, Option<String>)| {
            let meta = match fs::metadata(&path) {
                Ok(m) => m,
                Err(e) => {
                    return Ok(MultiValue::from_iter([
                        Value::Nil,
                        Value::String(lua.create_string(e.to_string())?),
                    ]));
                }
            };
            let mode = if meta.is_file() {
                "file"
            } else if meta.is_dir() {
                "directory"
            } else {
                "other"
            };
            let modification = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let size = meta.len() as i64;

            match field.as_deref() {
                Some("mode") => Ok(MultiValue::from_iter([Value::String(
                    lua.create_string(mode)?,
                )])),
                Some("modification") => Ok(MultiValue::from_iter([Value::Integer(modification)])),
                Some("size") => Ok(MultiValue::from_iter([Value::Integer(size)])),
                _ => {
                    let tbl = lua.create_table_with_capacity(0, 3)?;
                    tbl.set("mode", mode)?;
                    tbl.set("modification", modification)?;
                    tbl.set("size", size)?;
                    Ok(MultiValue::from_iter([Value::Table(tbl)]))
                }
            }
        })?,
    )?;

    lfs.set(
        "chdir",
        lua.create_function(|lua, path: String| match std::env::set_current_dir(&path) {
            Ok(()) => Ok(MultiValue::from_iter([Value::Boolean(true)])),
            Err(e) => Ok(MultiValue::from_iter([
                Value::Nil,
                Value::String(lua.create_string(e.to_string())?),
            ])),
        })?,
    )?;

    lfs.set(
        "currentdir",
        lua.create_function(|lua, ()| match std::env::current_dir() {
            Ok(p) => Ok(MultiValue::from_iter([Value::String(
                lua.create_string(p.to_string_lossy().as_bytes())?,
            )])),
            Err(e) => Ok(MultiValue::from_iter([
                Value::Nil,
                Value::String(lua.create_string(e.to_string())?),
            ])),
        })?,
    )?;

    lfs.set(
        "dir",
        lua.create_function(|lua, path: String| {
            let rd = fs::read_dir(&path)
                .map_err(|e| LuaError::RuntimeError(format!("cannot open {path}: {e}")))?;
            let mut names = Vec::new();
            for entry in rd {
                let entry = entry.map_err(|e| LuaError::RuntimeError(e.to_string()))?;
                names.push(entry.file_name().to_string_lossy().into_owned());
            }
            let ud = lua.create_userdata(LfsDirIter {
                entries: Mutex::new(names.into_iter()),
                closed: Mutex::new(false),
            })?;
            let next_fn = lua.create_function(|_, iter_ud: mlua::AnyUserData| {
                let borrowed = iter_ud.borrow::<LfsDirIter>()?;
                if *borrowed.closed.lock() {
                    return Ok(None);
                }
                let next_entry = borrowed.entries.lock().next();
                Ok(next_entry)
            })?;
            Ok((next_fn, ud))
        })?,
    )?;

    lfs.set(
        "mkdir",
        lua.create_function(|lua, path: String| match fs::create_dir(&path) {
            Ok(()) => Ok(MultiValue::from_iter([Value::Boolean(true)])),
            Err(e) => Ok(MultiValue::from_iter([
                Value::Nil,
                Value::String(lua.create_string(e.to_string())?),
            ])),
        })?,
    )?;

    lfs.set(
        "rmdir",
        lua.create_function(|lua, path: String| match fs::remove_dir(&path) {
            Ok(()) => Ok(MultiValue::from_iter([Value::Boolean(true)])),
            Err(e) => Ok(MultiValue::from_iter([
                Value::Nil,
                Value::String(lua.create_string(e.to_string())?),
            ])),
        })?,
    )?;

    lfs.set(
        "touch",
        lua.create_function(|lua, path: String| {
            let res = if Path::new(&path).exists() {
                OpenOptions::new().write(true).open(&path).map(|_| ())
            } else {
                OpenOptions::new()
                    .create(true)
                    .write(true)
                    .open(&path)
                    .map(|_| ())
            };
            match res {
                Ok(()) => Ok(MultiValue::from_iter([Value::Boolean(true)])),
                Err(e) => Ok(MultiValue::from_iter([
                    Value::Nil,
                    Value::String(lua.create_string(e.to_string())?),
                ])),
            }
        })?,
    )?;

    Ok(lfs)
}

// ============================================================================
// aegisub.clipboard
// ============================================================================

fn create_clipboard_module(
    lua: &Lua,
    host_slot: Arc<Mutex<Arc<dyn AutomationHost>>>,
) -> LuaResult<Table> {
    let cb = lua.create_table()?;

    let get_slot = Arc::clone(&host_slot);
    cb.set(
        "get",
        lua.create_function(move |_, ()| {
            let host = Arc::clone(&get_slot.lock());
            Ok(host.clipboard_get())
        })?,
    )?;

    let set_slot = Arc::clone(&host_slot);
    cb.set(
        "set",
        lua.create_function(move |_, text: String| {
            let host = Arc::clone(&set_slot.lock());
            Ok(host.clipboard_set(&text))
        })?,
    )?;

    Ok(cb)
}

// ============================================================================
// aegisub.util
// ============================================================================

fn create_util_module(lua: &Lua) -> LuaResult<Table> {
    const UTIL_LUA: &str = r##"
local error    = error
local pairs    = pairs
local select   = select
local sformat  = string.format
local tonumber = tonumber
local type     = type
local floor    = math.floor
local abs      = math.abs

local function clamp(val, min, max)
    if val < min then return min elseif val > max then return max else return val end
end

local function to_byte(x)
    return floor(clamp(x, 0, 255))
end

local function copy(tbl)
    if type(tbl) ~= "table" then error("copy expects a table", 2) end
    local res = {}
    for k, v in pairs(tbl) do
        res[k] = v
    end
    return res
end

local function deep_copy(tbl)
    if type(tbl) ~= "table" then error("deep_copy expects a table", 2) end
    local seen = {}
    local function do_copy(val)
        if type(val) ~= "table" then return val end
        if seen[val] then return seen[val] end
        local result = {}
        seen[val] = result
        for k, v in pairs(val) do
            result[k] = do_copy(v)
        end
        return result
    end
    return do_copy(tbl)
end

local function ass_color(r, g, b)
    return sformat("&H%02X%02X%02X&", to_byte(b), to_byte(g), to_byte(r))
end

local function ass_alpha(a)
    return sformat("&H%02X&", to_byte(a))
end

local function ass_style_color(r, g, b, a)
    return sformat("&H%02X%02X%02X%02X", to_byte(a), to_byte(b), to_byte(g), to_byte(r))
end

local function extract_color(s)
    if type(s) ~= "string" then error("extract_color expects a string", 2) end
    local a, b, g, r

    a, b, g, r = s:match("&H(%x%x)(%x%x)(%x%x)(%x%x)")
    if a then
        return tonumber(r, 16), tonumber(g, 16), tonumber(b, 16), tonumber(a, 16)
    end

    b, g, r = s:match("&H(%x%x)(%x%x)(%x%x)&")
    if b then
        return tonumber(r, 16), tonumber(g, 16), tonumber(b, 16), 0
    end

    a = s:match("&H(%x%x)&")
    if a then
        return 0, 0, 0, tonumber(a, 16)
    end

    r, g, b, a = s:match("#(%x%x)(%x?%x?)(%x?%x?)(%x?%x?)")
    if r then
        return tonumber(r, 16), tonumber(g, 16) or 0, tonumber(b, 16) or 0, tonumber(a, 16) or 0
    end
end

local function alpha_from_style(scolor)
    return ass_alpha(select(4, extract_color(scolor)) or 0)
end

local function color_from_style(scolor)
    local r, g, b = extract_color(scolor)
    return ass_color(r or 0, g or 0, b or 0)
end

local function HSV_to_RGB(H, S, V)
    local r, g, b = 0, 0, 0
    if S == 0 then
        r = clamp(V * 255, 0, 255)
        g = r
        b = r
    else
        H = abs(H) % 360
        local Hi = floor(H / 60)
        local f = H / 60.0 - Hi
        local p = V * (1 - S)
        local q = V * (1 - f * S)
        local t = V * (1 - (1 - f) * S)

        if Hi == 0 then
            r, g, b = V * 255.0, t * 255.0, p * 255.0
        elseif Hi == 1 then
            r, g, b = q * 255.0, V * 255.0, p * 255.0
        elseif Hi == 2 then
            r, g, b = p * 255.0, V * 255.0, t * 255.0
        elseif Hi == 3 then
            r, g, b = p * 255.0, q * 255.0, V * 255.0
        elseif Hi == 4 then
            r, g, b = t * 255.0, p * 255.0, V * 255.0
        elseif Hi == 5 then
            r, g, b = V * 255.0, p * 255.0, q * 255.0
        else
            error("HSV_to_RGB: invalid hue sector " .. tostring(Hi))
        end
    end
    return r, g, b
end

local function HSL_to_RGB(H, S, L)
    local r, g, b
    H = abs(H) % 360
    S = clamp(S, 0, 1)
    L = clamp(L, 0, 1)

    if S == 0 then
        r, g, b = L, L, L
    else
        local Q
        if L < 0.5 then
            Q = L * (1.0 + S)
        else
            Q = L + S - (L * S)
        end
        local P = 2.0 * L - Q
        local Hk = H / 360.0

        local Tr, Tg, Tb
        if Hk < 1/3 then
            Tr = Hk + 1/3
            Tg = Hk
            Tb = Hk + 2/3
        elseif Hk > 2/3 then
            Tr = Hk - 2/3
            Tg = Hk
            Tb = Hk - 1/3
        else
            Tr = Hk + 1/3
            Tg = Hk
            Tb = Hk - 1/3
        end

        local function get_component(T)
            if T < 1/6 then
                return P + ((Q - P) * 6.0 * T)
            elseif T < 1/2 then
                return Q
            elseif T < 2/3 then
                return P + ((Q - P) * (2/3 - T) * 6.0)
            else
                return P
            end
        end

        r = get_component(Tr)
        g = get_component(Tg)
        b = get_component(Tb)
    end
    return floor(r * 255 + 0.5), floor(g * 255 + 0.5), floor(b * 255 + 0.5)
end

local function trim(s)
    return (s:gsub("^%s*(.-)%s*$", "%1"))
end

local function headtail(s)
    local a, _, head, tail = s:find("(.-)%s+(.*)")
    if a then return head, tail else return s, "" end
end

local function words(s)
    return function()
        if s == "" then return nil end
        local head, tail = headtail(s)
        s = tail
        return head
    end
end

local function interpolate(pct, min, max)
    if pct <= 0 then return min elseif pct >= 1 then return max else return pct * (max - min) + min end
end

local function interpolate_color(pct, first, last)
    local r1, g1, b1 = extract_color(first)
    local r2, g2, b2 = extract_color(last)
    local r = interpolate(pct, r1, r2)
    local g = interpolate(pct, g1, g2)
    local b = interpolate(pct, b1, b2)
    return ass_color(r, g, b)
end

local function interpolate_alpha(pct, first, last)
    local a1 = select(4, extract_color(first))
    local a2 = select(4, extract_color(last))
    return ass_alpha(interpolate(pct, a1, a2))
end

return {
    copy = copy,
    deep_copy = deep_copy,
    ass_color = ass_color,
    ass_alpha = ass_alpha,
    ass_style_color = ass_style_color,
    extract_color = extract_color,
    alpha_from_style = alpha_from_style,
    color_from_style = color_from_style,
    HSV_to_RGB = HSV_to_RGB,
    HSL_to_RGB = HSL_to_RGB,
    trim = trim,
    headtail = headtail,
    words = words,
    clamp = clamp,
    interpolate = interpolate,
    interpolate_color = interpolate_color,
    interpolate_alpha = interpolate_alpha,
}
"##;
    lua.load(UTIL_LUA).set_name("=aegisub.util").eval::<Table>()
}
