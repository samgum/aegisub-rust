//! Hierarchical `/` option store with typed values, typed JSON arrays, and default/user overlay.
//!
//! Faithful port of `libaegisub/common/option.cpp` and `libaegisub/include/libaegisub/option_value.h`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

use crate::color::Color;
use crate::{Error, Result};

/// A typed configuration value matching Aegisub's `OptionType`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OptionValue {
    String(String),
    Int(i64),
    Double(f64),
    Color(Color),
    Bool(bool),
    ListString(Vec<String>),
    ListInt(Vec<i64>),
    ListDouble(Vec<f64>),
    ListColor(Vec<Color>),
    ListBool(Vec<bool>),
}

impl OptionValue {
    /// Return a human-readable type name.
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::String(_) => "string",
            Self::Int(_) => "int",
            Self::Double(_) => "double",
            Self::Color(_) => "color",
            Self::Bool(_) => "bool",
            Self::ListString(_) => "list<string>",
            Self::ListInt(_) => "list<int>",
            Self::ListDouble(_) => "list<double>",
            Self::ListColor(_) => "list<color>",
            Self::ListBool(_) => "list<bool>",
        }
    }

    /// Returns `true` if `self` and `other` have the exact same variant discriminant.
    pub fn same_type(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    pub fn as_str(&self) -> Result<&str> {
        match self {
            Self::String(s) => Ok(s),
            _ => Err(Error::Config(format!(
                "expected string, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_int(&self) -> Result<i64> {
        match self {
            Self::Int(v) => Ok(*v),
            _ => Err(Error::Config(format!(
                "expected int, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_double(&self) -> Result<f64> {
        match self {
            Self::Double(v) => Ok(*v),
            _ => Err(Error::Config(format!(
                "expected double, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_color(&self) -> Result<Color> {
        match self {
            Self::Color(c) => Ok(*c),
            _ => Err(Error::Config(format!(
                "expected color, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_bool(&self) -> Result<bool> {
        match self {
            Self::Bool(b) => Ok(*b),
            _ => Err(Error::Config(format!(
                "expected bool, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_list_string(&self) -> Result<&[String]> {
        match self {
            Self::ListString(v) => Ok(v),
            _ => Err(Error::Config(format!(
                "expected list<string>, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_list_int(&self) -> Result<&[i64]> {
        match self {
            Self::ListInt(v) => Ok(v),
            _ => Err(Error::Config(format!(
                "expected list<int>, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_list_double(&self) -> Result<&[f64]> {
        match self {
            Self::ListDouble(v) => Ok(v),
            _ => Err(Error::Config(format!(
                "expected list<double>, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_list_color(&self) -> Result<&[Color]> {
        match self {
            Self::ListColor(v) => Ok(v),
            _ => Err(Error::Config(format!(
                "expected list<color>, found {}",
                self.type_name()
            ))),
        }
    }

    pub fn as_list_bool(&self) -> Result<&[bool]> {
        match self {
            Self::ListBool(v) => Ok(v),
            _ => Err(Error::Config(format!(
                "expected list<bool>, found {}",
                self.type_name()
            ))),
        }
    }
}

/// Hierarchical `/` configuration manager matching Aegisub's `agi::Options`.
#[derive(Debug, Default, Clone)]
pub struct Options {
    config_file: Option<PathBuf>,
    values: BTreeMap<String, OptionValue>,
}

fn looks_like_color_string(s: &str) -> bool {
    let size = s.len();
    (size == 4 && s.starts_with('#'))
        || (size == 7 && s.starts_with('#'))
        || (size >= 10 && s.starts_with("rgb("))
        || (size >= 13 && s.starts_with("rgba("))
        || ((size == 9 || size == 10) && s.starts_with("&H"))
}

fn visit_json(
    prefix: &str,
    val: &Value,
    out: &mut BTreeMap<String, OptionValue>,
    ignore_errors: bool,
) -> Result<()> {
    let err = |msg: &str| -> Result<()> {
        if ignore_errors {
            tracing::error!("Error loading option '{}': {}", prefix, msg);
            Ok(())
        } else {
            Err(Error::Config(format!("{prefix}: {msg}")))
        }
    };

    match val {
        Value::Object(map) => {
            for (k, v) in map {
                let next = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}/{k}")
                };
                visit_json(&next, v, out, ignore_errors)?;
            }
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return err("Cannot infer the type of an empty array");
            }
            let Some(first_obj) = arr[0].as_object() else {
                return err("Invalid array member");
            };
            if first_obj.len() != 1 {
                return err("Invalid array member");
            }
            let array_type = first_obj.keys().next().unwrap().as_str();
            for elem in arr {
                let Some(obj) = elem.as_object() else {
                    return err("Invalid array member");
                };
                if obj.len() != 1 || obj.keys().next().map(String::as_str) != Some(array_type) {
                    return err("Attempt to insert value into array of wrong type");
                }
            }

            match array_type {
                "string" => {
                    let mut v = Vec::with_capacity(arr.len());
                    for elem in arr {
                        let Some(s) = elem["string"].as_str() else {
                            return err("Expected string in string array");
                        };
                        v.push(s.to_string());
                    }
                    out.insert(prefix.to_string(), OptionValue::ListString(v));
                }
                "int" => {
                    let mut v = Vec::with_capacity(arr.len());
                    for elem in arr {
                        let Some(n) = elem["int"].as_i64() else {
                            return err("Expected int in int array");
                        };
                        v.push(n);
                    }
                    out.insert(prefix.to_string(), OptionValue::ListInt(v));
                }
                "double" => {
                    let mut v = Vec::with_capacity(arr.len());
                    for elem in arr {
                        let Some(n) = elem["double"].as_f64() else {
                            return err("Expected double in double array");
                        };
                        v.push(n);
                    }
                    out.insert(prefix.to_string(), OptionValue::ListDouble(v));
                }
                "bool" => {
                    let mut v = Vec::with_capacity(arr.len());
                    for elem in arr {
                        let Some(b) = elem["bool"].as_bool() else {
                            return err("Expected bool in bool array");
                        };
                        v.push(b);
                    }
                    out.insert(prefix.to_string(), OptionValue::ListBool(v));
                }
                "color" => {
                    let mut v = Vec::with_capacity(arr.len());
                    for elem in arr {
                        let Some(s) = elem["color"].as_str() else {
                            return err("Expected color string in color array");
                        };
                        v.push(Color::parse(s).unwrap_or_default());
                    }
                    out.insert(prefix.to_string(), OptionValue::ListColor(v));
                }
                _ => return err("Array type not handled"),
            }
        }
        Value::Bool(b) => {
            out.insert(prefix.to_string(), OptionValue::Bool(*b));
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.insert(prefix.to_string(), OptionValue::Int(i));
            } else if let Some(f) = n.as_f64() {
                out.insert(prefix.to_string(), OptionValue::Double(f));
            } else {
                return err("Unsupported JSON number");
            }
        }
        Value::String(s) => {
            if looks_like_color_string(s) {
                let c = Color::parse(s).unwrap_or_default();
                out.insert(prefix.to_string(), OptionValue::Color(c));
            } else {
                out.insert(prefix.to_string(), OptionValue::String(s.clone()));
            }
        }
        Value::Null => {
            return err("Attempt to read null value");
        }
    }

    Ok(())
}

fn put_option(obj: &mut Map<String, Value>, path: &str, value: Value) {
    if let Some((head, tail)) = path.split_once('/') {
        let child = obj
            .entry(head.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(child_map) = child {
            put_option(child_map, tail, value);
        }
    } else {
        obj.insert(path.to_string(), value);
    }
}

fn make_typed_array<T>(key: &str, items: &[T], mut conv: impl FnMut(&T) -> Value) -> Value {
    let arr = items
        .iter()
        .map(|item| {
            let mut m = Map::new();
            m.insert(key.to_string(), conv(item));
            Value::Object(m)
        })
        .collect();
    Value::Array(arr)
}

impl Options {
    /// Load default options from JSON and optionally associate a user config file path.
    pub fn load_defaults(config_file: Option<&Path>, default_json: &str) -> Result<Self> {
        let mut opts = Self {
            config_file: config_file.map(Path::to_path_buf),
            values: BTreeMap::new(),
        };
        opts.load_config_str(default_json, false)?;
        Ok(opts)
    }

    /// Overlay the configured user config file on top of defaults (ignoring missing file or bad entries).
    pub fn config_user(&mut self) -> Result<()> {
        let Some(path) = self.config_file.clone() else {
            return Ok(());
        };
        if !path.exists() {
            return Ok(());
        }
        let content = fs::read_to_string(&path)?;
        let _ = self.load_config_str(&content, true);
        Ok(())
    }

    /// Load a JSON configuration string. If defaults are already loaded, only matching keys are overlaid.
    pub fn load_config_str(&mut self, json_str: &str, ignore_errors: bool) -> Result<()> {
        let root: Value = match serde_json::from_str(json_str) {
            Ok(v) => v,
            Err(e) => {
                if ignore_errors {
                    tracing::error!("option/load parse error: {}", e);
                    return Ok(());
                }
                return Err(e.into());
            }
        };

        let mut parsed = BTreeMap::new();
        visit_json("", &root, &mut parsed, ignore_errors)?;
        if parsed.is_empty() {
            return Ok(());
        }

        if self.values.is_empty() {
            self.values = parsed;
            return Ok(());
        }

        for (k, v) in parsed {
            if let Some(existing) = self.values.get_mut(&k) {
                if existing.same_type(&v) {
                    *existing = v;
                } else if matches!(existing, OptionValue::Double(_)) {
                    // JSON integer literal overlaying a Double option
                    if let OptionValue::Int(i) = v {
                        *existing = OptionValue::Double(i as f64);
                    } else if !ignore_errors {
                        return Err(Error::Config(format!(
                            "type mismatch for option '{k}': expected {}, got {}",
                            existing.type_name(),
                            v.type_name()
                        )));
                    }
                } else if ignore_errors {
                    tracing::error!(
                        "Error loading option '{}': type mismatch (expected {}, got {})",
                        k,
                        existing.type_name(),
                        v.type_name()
                    );
                } else {
                    *existing = v;
                }
            }
        }

        Ok(())
    }

    /// Retrieve an option value by `/` path.
    pub fn get(&self, name: &str) -> Result<&OptionValue> {
        self.values
            .get(name)
            .ok_or_else(|| Error::Config(format!("Option value not found: {name}")))
    }

    /// Set an existing option value (enforcing type equality).
    pub fn set(&mut self, name: &str, value: OptionValue) -> Result<()> {
        let existing = self
            .values
            .get_mut(name)
            .ok_or_else(|| Error::Config(format!("Option value not found: {name}")))?;
        if !existing.same_type(&value) {
            return Err(Error::Config(format!(
                "Type mismatch for option '{name}': expected {}, got {}",
                existing.type_name(),
                value.type_name()
            )));
        }
        *existing = value;
        Ok(())
    }

    /// Insert or overwrite an option unconditionally.
    pub fn insert(&mut self, name: impl Into<String>, value: OptionValue) {
        self.values.insert(name.into(), value);
    }

    pub fn get_string(&self, name: &str) -> Result<&str> {
        self.get(name)?.as_str()
    }
    pub fn get_int(&self, name: &str) -> Result<i64> {
        self.get(name)?.as_int()
    }
    pub fn get_double(&self, name: &str) -> Result<f64> {
        self.get(name)?.as_double()
    }
    pub fn get_color(&self, name: &str) -> Result<Color> {
        self.get(name)?.as_color()
    }
    pub fn get_bool(&self, name: &str) -> Result<bool> {
        self.get(name)?.as_bool()
    }

    /// Serialize all options into Aegisub's nested JSON format.
    pub fn to_json_string(&self) -> Result<String> {
        let mut obj_out = Map::new();
        for (name, ov) in &self.values {
            let val = match ov {
                OptionValue::String(s) => Value::String(s.clone()),
                OptionValue::Int(i) => Value::Number((*i).into()),
                OptionValue::Double(d) => Number::from_f64(*d)
                    .map(Value::Number)
                    .unwrap_or(Value::Number(0.into())),
                OptionValue::Color(c) => Value::String(c.rgb_formatted()),
                OptionValue::Bool(b) => Value::Bool(*b),
                OptionValue::ListString(list) => {
                    make_typed_array("string", list, |s| Value::String(s.clone()))
                }
                OptionValue::ListInt(list) => {
                    make_typed_array("int", list, |&i| Value::Number(i.into()))
                }
                OptionValue::ListDouble(list) => make_typed_array("double", list, |&d| {
                    Number::from_f64(d)
                        .map(Value::Number)
                        .unwrap_or(Value::Number(0.into()))
                }),
                OptionValue::ListColor(list) => {
                    make_typed_array("color", list, |c| Value::String(c.rgb_formatted()))
                }
                OptionValue::ListBool(list) => {
                    make_typed_array("bool", list, |&b| Value::Bool(b))
                }
            };
            put_option(&mut obj_out, name, val);
        }
        Ok(serde_json::to_string_pretty(&Value::Object(obj_out))?)
    }

    /// Persist options to disk.
    pub fn flush(&self, path_override: Option<&Path>) -> Result<()> {
        let path = path_override
            .or(self.config_file.as_deref())
            .ok_or_else(|| Error::Config("No options config file path configured".into()))?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        fs::write(path, self.to_json_string()?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_load_overlay_and_flush() {
        let defaults = r##"{
            "Limits": { "MRU": 16 },
            "Colour": {
                "Primary": "rgb(255, 255, 255)",
                "Accent": "#112233",
                "Palette": [
                    { "color": "rgb(1, 2, 3)" },
                    { "color": "rgba(4, 5, 6, 7)" }
                ]
            },
            "Audio": {
                "Volume": 1.5,
                "AutoFocus": true,
                "Provider": "default",
                "Recent": [{ "string": "a" }, { "string": "b" }]
            }
        }"##;

        let dir = tempfile::tempdir().unwrap();
        let cfg_path = dir.path().join("config.json");
        fs::write(
            &cfg_path,
            r#"{
                "Limits": { "MRU": 32 },
                "Unknown": { "Ignored": 999 },
                "Audio": { "AutoFocus": "wrong_type_ignored" }
            }"#,
        )
        .unwrap();

        let mut opts = Options::load_defaults(Some(&cfg_path), defaults).unwrap();
        opts.config_user().unwrap();

        assert_eq!(opts.get_int("Limits/MRU").unwrap(), 32);
        assert_eq!(opts.get_bool("Audio/AutoFocus").unwrap(), true);
        assert!(opts.get("Unknown/Ignored").is_err());
        assert_eq!(
            opts.get_color("Colour/Primary").unwrap(),
            Color::new(255, 255, 255, 0)
        );
        assert_eq!(
            opts.get_color("Colour/Accent").unwrap(),
            Color::new(0x11, 0x22, 0x33, 0)
        );
        assert_eq!(
            opts.get("Colour/Palette").unwrap().as_list_color().unwrap().len(),
            2
        );

        let out_path = dir.path().join("saved.json");
        opts.flush(Some(&out_path)).unwrap();
        let saved = fs::read_to_string(&out_path).unwrap();
        let reloaded = Options::load_defaults(None, &saved).unwrap();
        assert_eq!(reloaded.get_int("Limits/MRU").unwrap(), 32);
        assert_eq!(reloaded.get_double("Audio/Volume").unwrap(), 1.5);
    }
}
