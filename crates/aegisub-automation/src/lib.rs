//! `aegisub-automation`: Complete Automation 4 (Lua 5.4) scripting engine for `aegisub-rust`
//! (SGMY Fork v3.5.1).
//!
//! Provides:
//! - [`LuaScript`]: Isolated Lua 5.4 VM per script with full `aegisub.*` API, `include()`,
//!   BOM stripping, Lua 5.1/5.2 compatibility shims, macro/filter execution, and atomic
//!   `aegisub.cancel()` rollback.
//! - [`LuaAssFile`]: 1-based flat userdata bridge over [`aegisub_ass::AssFile`] (`#subs`,
//!   `subs[i]`, `subs[-i]`, `subs[0]`, `delete`, `deleterange`, `insert`, `append`,
//!   `script_resolution`, extradata roundtrip).
//! - Preloaded native Rust/Lua modules (`aegisub.re`, `aegisub.unicode`, `aegisub.lfs`,
//!   `aegisub.clipboard`, `aegisub.util`) plus legacy shims (`re`, `unicode`, `lfs`,
//!   `clipboard`, `utils`).
//! - [`ScriptManager`], [`AutoloadScriptManager`], [`LocalScriptManager`], and embedded
//!   bundled upstream scripts from `assets/automation/`.

pub mod engine;
pub mod lua_assfile;
pub mod manager;
pub mod modules;
pub mod moonscript;
pub mod types;

// Top-level re-exports
pub use engine::{bundled_include, parse_dialog_spec, LuaScript};
pub use lua_assfile::{
    ass_entry_to_lua, lua_to_ass_entry, lua_to_style, parse_karaoke_data_lua, LuaAssEntry,
    LuaAssFile,
};
pub use manager::{
    AutoloadScriptManager, LocalScriptManager, ManagedFilterRef, ManagedMacroRef, ScriptManager,
    BUNDLED_AUTOLOAD_SCRIPTS,
};
pub use moonscript::{compile_moonscript_to_lua, is_moonscript_path};
pub use types::{
    deserialize_config, serialize_config, AutomationError, AutomationHost, ConfigControlKind,
    ConfigDialogControl, ConfigDialogSpec, ConfigValue, DefaultAutomationHost, DialogButton,
    DialogResponse, FilterFeature, MacroFeature, MacroRunResult, ProgressEvent, Result, ScriptInfo,
    TextExtents, VideoSize,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    use aegisub_ass::{AssDialogue, AssFile, ProjectProperties};
    use aegisub_core::time::Time;
    use parking_lot::Mutex;

    fn make_sample_file() -> AssFile {
        let mut file = AssFile::new();
        file.load_default_with_resolution(false, Some((1280, 720)));

        let mut d0 = AssDialogue::new();
        d0.start = Time::new(1000);
        d0.end = Time::new(3000);
        d0.text = r"{\pos(640,360)\i1}Hello{\i0} world!".to_string();
        file.events.push(d0);

        let mut d1 = AssDialogue::new();
        d1.start = Time::new(4000);
        d1.end = Time::new(6000);
        d1.text = r"{\be2}Second line".to_string();
        file.events.push(d1);

        let mut d2 = AssDialogue::new();
        d2.start = Time::new(7000);
        d2.end = Time::new(9000);
        d2.text = "Third line".to_string();
        file.events.push(d2);

        file.reindex_rows();
        file
    }

    #[test]
    fn lua_assfile_indexing_mutations_extradata_and_selection() {
        let script_src = r#"
script_name = "Subs Mutation Test"
script_description = "Tests 1-based indexing, mutations, resolution, extradata, and selection"
script_author = "Test"
script_version = "1.0"

function run_test(subs, sel, active)
    assert(#subs == subs.n)
    local w, h = subs.script_resolution()
    assert(w == 1280 and h == 720, "unexpected resolution")

    -- Verify ipairs works on LuaAssFile under Lua 5.4
    local seen_styles = 0
    local first_diag_idx = nil
    for i, line in ipairs(subs) do
        if line.class == "style" then
            seen_styles = seen_styles + 1
            assert(line.color1 == "&H00FFFFFF&", "got color1=" .. tostring(line.color1))
        elseif line.class == "dialogue" and not first_diag_idx then
            first_diag_idx = i
        end
    end
    assert(seen_styles == 1)
    assert(first_diag_idx == sel[1])

    -- Mutate first dialogue line and attach extradata
    local l1 = subs[sel[1]]
    l1.text = "Modified 1"
    l1.extra = { tag = "alpha", meta = "123" }
    subs[sel[1]] = l1

    -- Append a new dialogue line using subs.append and subs[0]
    local copy1 = subs[sel[1]]
    copy1.text = "Appended A"
    copy1.extra = {}
    subs.append(copy1)

    local copy2 = subs[sel[1]]
    copy2.text = "Appended B"
    copy2.extra = {}
    subs[0] = copy2

    -- Insert before second dialogue line using subs[-idx]
    local ins = subs[sel[1]]
    ins.text = "Inserted"
    ins.extra = {}
    subs[-(first_diag_idx + 1)] = ins

    -- Delete the 4th dialogue line using subs.delete and deleterange
    -- Current dialogues: [Modified 1, Inserted, Second line, Third line, Appended A, Appended B]
    subs.delete(first_diag_idx + 3) -- deletes "Third line"
    -- Current dialogues: [Modified 1, Inserted, Second line, Appended A, Appended B]
    subs.deleterange(first_diag_idx + 3, first_diag_idx + 4) -- deletes "Appended A" and "Appended B"
    -- Wait: deleterange is inclusive 1-based [a, b], so first_diag_idx+3..first_diag_idx+4 deletes 2 lines!

    aegisub.set_undo_point("Mutate subs")
    return { first_diag_idx, first_diag_idx + 1 }, first_diag_idx + 1
end

aegisub.register_macro("Run Test", "Mutates subs", run_test)
"#;

        let script = LuaScript::from_source("test_subs.lua", script_src, Vec::new());
        assert!(script.is_loaded(), "load error: {:?}", script.info().error);
        let macros = script.macros();
        assert_eq!(macros.len(), 1);
        assert_eq!(macros[0].command_name, "automation/lua/test_subs/Run Test");

        let mut file = make_sample_file();
        let host = Arc::new(DefaultAutomationHost::new());
        let res = script
            .run_macro(0, &mut file, &[0], Some(0), host)
            .expect("macro should succeed");

        assert!(!res.cancelled);
        assert_eq!(res.undo_points, vec!["Mutate subs".to_string()]);
        assert_eq!(res.selected_rows, Some(vec![0, 1]));
        assert_eq!(res.active_row, Some(1));

        let texts: Vec<&str> = file.events.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, vec!["Modified 1", "Inserted", r"{\be2}Second line"]);

        // Extradata roundtrip check
        let extras = file.get_extradata(&file.events[0].extradata_ids);
        let map: HashMap<String, String> = extras.into_iter().map(|e| (e.key, e.value)).collect();
        assert_eq!(map.get("tag").map(String::as_str), Some("alpha"));
        assert_eq!(map.get("meta").map(String::as_str), Some("123"));
    }

    #[test]
    fn cancel_rolls_back_all_changes_and_extradata() {
        let script_src = r#"
script_name = "Cancel Rollback Test"

function run_cancel(subs, sel)
    local l = subs[sel[1]]
    l.text = "SHOULD BE ROLLED BACK"
    l.extra = { leaked = "nope" }
    subs[sel[1]] = l
    subs.append(l)
    aegisub.cancel()
end

function filter_cancel(subs, config)
    local idx = #subs
    local l = subs[idx]
    l.text = "FILTER ROLLED BACK"
    subs[idx] = l
    aegisub.cancel()
end

aegisub.register_macro("Cancel Macro", "", run_cancel)
aegisub.register_filter("Cancel Filter", "", 0, filter_cancel)
"#;

        let script = LuaScript::from_source("cancel_test.lua", script_src, Vec::new());
        assert!(script.is_loaded(), "err: {:?}", script.info().error);

        let mut file = make_sample_file();
        let original = file.clone();
        let host = Arc::new(DefaultAutomationHost::new());

        let macro_res = script
            .run_macro(0, &mut file, &[0], Some(0), host.clone())
            .expect("cancel should return Ok with cancelled=true");
        assert!(macro_res.cancelled);
        assert_eq!(file, original);

        let filter_ok = script
            .run_filter(0, &mut file, &HashMap::new(), host)
            .expect("filter cancel returns Ok(false)");
        assert!(!filter_ok);
        assert_eq!(file, original);
    }

    #[test]
    fn parse_karaoke_data_and_version_and_gettext() {
        let script_src = r#"
script_name = "Karaoke & API Test"

function test_api(subs, sel)
    assert(aegisub.lua_automation_version == 4)
    assert(aegisub.version.string == "3.5.1")
    assert(aegisub.version.major == 3)
    assert(aegisub.version.minor == 5)
    assert(aegisub.version.patch == 1)
    assert(type(aegisub.gettext("Language")) == "string")
    assert(dofile == nil and loadfile == nil)

    local line = subs[sel[1]]
    line.start_time = 1000
    line.end_time = 3000
    line.text = "{\\K50}He{\\i1}{\\kf100}llo {\\ko50}world"
    local kara = aegisub.parse_karaoke_data(line)

    assert(kara[0].duration == 0 and kara[0].text == "")
    assert(#kara == 3)
    assert(kara[1].tag == "\\kf" and kara[1].duration == 500 and kara[1].start_time == 0 and kara[1].end_time == 500)
    assert(kara[1].text_stripped == "He")
    assert(kara[2].tag == "\\kf" and kara[2].duration == 1000 and kara[2].start_time == 500 and kara[2].end_time == 1500)
    assert(kara[2].text_stripped == "llo ")
    assert(kara[3].tag == "\\ko" and kara[3].duration == 500 and kara[3].text_stripped == "world")

    local sty = nil
    for i = 1, #subs do
        if subs[i].class == "style" then sty = subs[i] break end
    end
    local w, h, desc, ext = aegisub.text_extents(sty, "Hello")
    assert(w > 0 and h > 0 and desc >= 0 and ext >= 0)
end

aegisub.register_macro("Test API", "", test_api)
"#;
        // Include a UTF-8 BOM to test BOM stripping too
        let with_bom = format!("\u{FEFF}{script_src}");
        let script = LuaScript::from_source("kara_api.lua", &with_bom, Vec::new());
        assert!(script.is_loaded(), "err: {:?}", script.info().error);

        let mut file = make_sample_file();
        let host = Arc::new(DefaultAutomationHost::new());
        let res = script
            .run_macro(0, &mut file, &[0], Some(0), host)
            .expect("API test should succeed");
        assert!(!res.cancelled);
    }

    #[test]
    fn preloaded_modules_re_unicode_lfs_util_clipboard() {
        let dir = tempfile::tempdir().expect("tempdir");
        let dir_path = dir.path().to_string_lossy().replace('\\', "/");

        let script_src = format!(
            r#"
local re = require 'aegisub.re'
local unicode = require 'aegisub.unicode'
local lfs = require 'aegisub.lfs'
local util = require 'aegisub.util'
local clipboard = require 'aegisub.clipboard'

-- Legacy shims resolve identically
assert(require('re') ~= nil)
assert(require('unicode') ~= nil)
assert(require('lfs') ~= nil)
assert(require('utils') ~= nil)
assert(require('clipboard') ~= nil)

function test_modules(subs, sel)
    -- 1. aegisub.re
    local parts = re.split("a,b,,c", ",", true)
    assert(#parts == 3 and parts[1] == "a" and parts[2] == "b" and parts[3] == "c")

    local found = re.find("foo 123 bar 456", "\\d+")
    assert(#found == 2 and found[1].str == "123" and found[1].first == 5 and found[1].last == 7)
    assert(found[2].str == "456")

    local m = re.match("Hello WORLD", "world", re.ICASE)
    assert(m ~= nil and m[1].str == "WORLD")

    local m_nosub = re.match("abc123", "(abc)(\\d+)", re.NOSUB)
    assert(#m_nosub == 1 and m_nosub[1].str == "abc123")

    local sub1 = re.sub("a1 b2 c3", "([a-z])(\\d)", "\\2\\1", 2)
    assert(sub1 == "1a 2b c3", "got " .. sub1)

    local sub2 = re.sub("hi there", "\\w+", function(s) return s:upper() end)
    assert(sub2 == "HI THERE", "got " .. sub2)

    local compiled = re.compile("a.b", re.MOD_S)
    assert(compiled:match("a\nb") ~= nil)

    -- 2. aegisub.unicode
    local s = "A日本語😀"
    assert(unicode.len(s) == 5)
    assert(unicode.charwidth(s, 1) == 1)
    assert(unicode.charwidth(s, 2) == 3)
    assert(unicode.codepoint("A") == 65)
    assert(unicode.codepoint("日") == 0x65E5)
    assert(unicode.to_upper_case("straße") == "STRASSE")
    assert(unicode.to_lower_case("ÄÖÜ") == "äöü")
    assert(unicode.to_fold_case("HELLO") == "hello")
    local chars = {{}}
    for ch, idx in unicode.chars(s) do
        chars[idx] = ch
    end
    assert(#chars == 5 and chars[1] == "A" and chars[5] == "😀")

    -- 3. aegisub.lfs
    local base = "{dir_path}"
    local sub_dir = base .. "/sub"
    assert(lfs.mkdir(sub_dir) == true)
    assert(lfs.attributes(sub_dir, "mode") == "directory")
    local fpath = sub_dir .. "/hello.txt"
    assert(lfs.touch(fpath) == true)
    local attrs = lfs.attributes(fpath)
    assert(attrs.mode == "file" and attrs.size == 0)
    local listed = {{}}
    for name in lfs.dir(sub_dir) do
        listed[name] = true
    end
    assert(listed["hello.txt"] == true)
    assert(type(lfs.currentdir()) == "string")

    -- 4. aegisub.util
    local orig = {{ a = 1, b = {{ c = 2 }} }}
    orig.self_ref = orig
    local dc = util.deep_copy(orig)
    assert(dc.b.c == 2 and dc.b ~= orig.b and dc.self_ref == dc)
    assert(util.ass_color(255, 128, 0) == "&H0080FF&")
    assert(util.ass_alpha(64) == "&H40&")
    assert(util.ass_style_color(255, 0, 128, 32) == "&H208000FF")
    local r, g, b, a = util.extract_color("&H208000FF")
    assert(r == 255 and g == 0 and b == 128 and a == 32)
    assert(util.alpha_from_style("&H208000FF") == "&H20&")
    assert(util.color_from_style("&H208000FF") == "&H8000FF&")
    assert(util.trim("  hi  ") == "hi")
    local hd, tl = util.headtail("one two three")
    assert(hd == "one" and tl == "two three")
    assert(util.clamp(150, 0, 100) == 100)
    -- Float interpolation (127.5) must not fail Lua 5.4 %02X formatting
    local mid = util.interpolate_color(0.5, "&H000000&", "&HFFFFFF&")
    assert(mid == "&H7F7F7F&", "got " .. mid)
    assert(util.interpolate_alpha(0.5, "&H00&", "&HFF&") == "&H7F&")
    local hr, hg, hb = util.HSV_to_RGB(0, 1, 1)
    assert(hr == 255 and hg == 0 and hb == 0)
    local lr, lg, lb = util.HSL_to_RGB(120, 1, 0.5)
    assert(lr == 0 and lg == 255 and lb == 0)

    -- 5. aegisub.clipboard
    assert(clipboard.set("hello clip") == true)
    assert(clipboard.get() == "hello clip")
end

aegisub.register_macro("Test Modules", "", test_modules)
"#
        );

        let script = LuaScript::from_source("modules_test.lua", &script_src, Vec::new());
        assert!(script.is_loaded(), "err: {:?}", script.info().error);

        let mut file = make_sample_file();
        let host = Arc::new(DefaultAutomationHost::new());
        let res = script
            .run_macro(0, &mut file, &[0], Some(0), host)
            .expect("modules test should succeed");
        assert!(!res.cancelled);
    }

    struct MockDialogHost {
        seen_spec: Mutex<Option<ConfigDialogSpec>>,
    }

    impl AutomationHost for MockDialogHost {
        fn display_dialog(&self, spec: &ConfigDialogSpec) -> DialogResponse {
            *self.seen_spec.lock() = Some(spec.clone());
            let mut values = HashMap::new();
            values.insert("text_in".to_string(), ConfigValue::String("custom".into()));
            values.insert("count".to_string(), ConfigValue::Int(42));
            values.insert("ratio".to_string(), ConfigValue::Float(2.5));
            values.insert("enabled".to_string(), ConfigValue::Bool(true));
            values.insert("choice".to_string(), ConfigValue::String("Two".into()));
            DialogResponse {
                button: Some("Apply".to_string()),
                values,
            }
        }

        fn open_dialog(
            &self,
            _message: &str,
            _dir: &str,
            _file: &str,
            _wildcard: &str,
            multiple: bool,
            _must_exist: bool,
        ) -> Option<Vec<String>> {
            if multiple {
                Some(vec!["/a.ass".into(), "/b.ass".into()])
            } else {
                Some(vec!["/single.ass".into()])
            }
        }

        fn save_dialog(
            &self,
            _message: &str,
            _dir: &str,
            _file: &str,
            _wildcard: &str,
            _prompt_overwrite: bool,
        ) -> Option<String> {
            Some("/out.ass".into())
        }

        fn video_size(&self) -> Option<VideoSize> {
            Some(VideoSize {
                width: 1920,
                height: 1080,
                aspect_ratio: 16.0 / 9.0,
                aspect_ratio_type: 0,
            })
        }

        fn keyframes(&self) -> Option<Vec<i32>> {
            Some(vec![0, 240, 480])
        }

        fn frame_from_ms(&self, ms: i32) -> Option<i32> {
            Some(ms / 40)
        }

        fn ms_from_frame(&self, frame: i32) -> Option<i32> {
            Some(frame * 40)
        }

        fn file_name(&self) -> Option<String> {
            Some("episode01.ass".into())
        }

        fn audio_selection(&self) -> Option<(i32, i32)> {
            Some((1200, 3400))
        }

        fn project_properties(&self) -> Option<ProjectProperties> {
            let mut p = ProjectProperties::default();
            p.video_file = "vid.mkv".into();
            p.active_row = 7;
            Some(p)
        }
    }

    #[test]
    fn dialog_display_all_controls_and_config_serialization() {
        let script_src = r##"
script_name = "Dialog & Host Test"

function run_dialog(subs, sel)
    local controls = {
        { class = "label", label = "Title:", x = 0, y = 0 },
        { class = "edit", name = "text_in", text = "init", x = 1, y = 0 },
        { class = "textbox", name = "notes", text = "multi\nline", x = 0, y = 1, width = 2, height = 3 },
        { class = "intedit", name = "count", value = 10, min = 0, max = 100, x = 0, y = 4 },
        { class = "floatedit", name = "ratio", value = 1.5, min = 0.0, max = 10.0, step = 0.5, x = 1, y = 4 },
        { class = "dropdown", name = "choice", items = { "One", "Two" }, value = "One", x = 0, y = 5 },
        { class = "checkbox", name = "enabled", label = "Enable", value = false, x = 1, y = 5 },
        { class = "color", name = "col", value = "#112233", x = 0, y = 6 },
        { class = "coloralpha", name = "cola", value = "#11223344", x = 1, y = 6 },
        { class = "alpha", name = "alp", value = "#80", x = 0, y = 7 },
    }
    local btn, res = aegisub.dialog.display(controls, { "Apply", "Cancel" }, { ok = "Apply", cancel = "Cancel" })
    assert(btn == "Apply", "unexpected btn: " .. tostring(btn))
    assert(res.text_in == "custom")
    assert(res.count == 42)
    assert(res.ratio == 2.5)
    assert(res.enabled == true)
    assert(res.choice == "Two")
    assert(res.col == "#112233")
    assert(res.cola == "#11223344")
    assert(res.alp == "#80")

    local f1 = aegisub.dialog.open("Open", "", "", "*.ass", false)
    assert(f1 == "/single.ass")
    local fm = aegisub.dialog.open("Open Multi", "", "", "*.ass", true)
    assert(#fm == 2 and fm[1] == "/a.ass" and fm[2] == "/b.ass")
    local fs = aegisub.dialog.save("Save", "", "", "*.ass")
    assert(fs == "/out.ass")

    local vw, vh, ar, ar_t = aegisub.video_size()
    assert(vw == 1920 and vh == 1080 and ar_t == 0 and ar > 1.7)
    local kfs = aegisub.keyframes()
    assert(#kfs == 3 and kfs[2] == 240)
    assert(aegisub.frame_from_ms(400) == 10)
    assert(aegisub.ms_from_frame(10) == 400)
    assert(aegisub.file_name() == "episode01.ass")
    local as_start, as_end = aegisub.get_audio_selection()
    assert(as_start == 1200 and as_end == 3400)
    local props = aegisub.project_properties()
    assert(props.video_file == "vid.mkv" and props.active_row == 7)

    aegisub.log("Hello %s %d", "log", 7)
    aegisub.debug.out(1, "Trace %d", 99)
    aegisub.debug.out(9, "Filtered out")
    aegisub.set_status_text("Done")
end

aegisub.register_macro("Dialog Test", "", run_dialog)
"##;

        let script = LuaScript::from_source("dialog_test.lua", script_src, Vec::new());
        assert!(script.is_loaded(), "err: {:?}", script.info().error);

        let host = Arc::new(MockDialogHost {
            seen_spec: Mutex::new(None),
        });
        let mut file = make_sample_file();
        let res = script
            .run_macro(0, &mut file, &[0], Some(0), host.clone())
            .expect("dialog test should succeed");
        assert!(!res.cancelled);
        assert_eq!(res.logs, vec!["Hello log 7", "Trace 99"]);

        // Test serialize_config / deserialize_config roundtrip on all 10 controls
        let mut controls = host.seen_spec.lock().clone().unwrap().controls;
        assert_eq!(controls.len(), 10);
        let serialized = serialize_config(&controls);
        assert!(serialized.contains("text_in:init"));
        assert!(serialized.contains("count:10"));
        assert!(serialized.contains("enabled:0"));

        // Mutate controls then deserialize back
        for c in &mut controls {
            match &mut c.kind {
                ConfigControlKind::Edit { text } => *text = "changed".into(),
                ConfigControlKind::IntEdit { value, .. } => *value = 999,
                ConfigControlKind::Checkbox { value, .. } => *value = true,
                _ => {}
            }
        }
        deserialize_config(&mut controls, &serialized);
        assert_eq!(
            controls[1].current_value(),
            ConfigValue::String("init".into())
        );
        assert_eq!(controls[3].current_value(), ConfigValue::Int(10));
        assert_eq!(controls[6].current_value(), ConfigValue::Bool(false));
    }

    #[test]
    fn bundled_upstream_scripts_load_and_execute() {
        let mgr = ScriptManager::with_bundled_defaults(Vec::new());
        assert_eq!(BUNDLED_AUTOLOAD_SCRIPTS.len(), 7);
        assert_eq!(mgr.autoload.scripts().len(), BUNDLED_AUTOLOAD_SCRIPTS.len());

        // Every single bundled upstream .lua & .moon autoload script must load cleanly on Lua 5.4!
        for script in mgr.autoload.scripts() {
            assert!(
                script.is_loaded(),
                "bundled script {:?} failed to load: {:?}",
                script.info().filename,
                script.info().error
            );
        }

        let host = Arc::new(DefaultAutomationHost::new());

        // 1. Run real bundled `assets/automation/autoload/strip-tags.lua`
        let mut file = make_sample_file();
        let res = mgr
            .run_macro_by_command(
                "automation/lua/strip-tags/Strip tags",
                &mut file,
                &[0, 1],
                Some(0),
                host.clone(),
            )
            .expect("strip-tags macro should succeed");
        assert!(!res.cancelled);
        assert_eq!(file.events[0].text, "Hello world!");
        assert_eq!(file.events[1].text, "Second line");
        assert_eq!(file.events[2].text, "Third line");

        // 2. Run real bundled `assets/automation/autoload/macro-1-edgeblur.lua`
        let res = mgr
            .run_macro_by_command(
                "automation/lua/macro-1-edgeblur/Add edgeblur",
                &mut file,
                &[0, 2],
                Some(0),
                host.clone(),
            )
            .expect("macro-1-edgeblur should succeed");
        assert!(!res.cancelled);
        assert_eq!(file.events[0].text, r"{\be1}Hello world!");
        assert_eq!(file.events[1].text, "Second line");
        assert_eq!(file.events[2].text, r"{\be1}Third line");

        // 3. Run real bundled `assets/automation/autoload/macro-2-mkfullwitdh.lua` (uses unicode.lua)
        let mut fw_file = make_sample_file();
        fw_file.events[2].text = r"{\i1}ABC".to_string();
        let res = mgr
            .run_macro_by_command(
                "automation/lua/macro-2-mkfullwitdh/Make fullwidth",
                &mut fw_file,
                &[2],
                Some(2),
                host.clone(),
            )
            .expect("make fullwidth should succeed");
        assert!(!res.cancelled);
        assert_eq!(fw_file.events[2].text, r"{\i1}ＡＢＣ");

        // 4. Run real bundled `assets/automation/autoload/cleantags-autoload.lua` export filter
        let mut clean_file = make_sample_file();
        clean_file.events[0].text = r"{\i1}{\b1}Hello".to_string();
        let ok = mgr
            .run_filter_by_name("Clean Tags", &mut clean_file, &HashMap::new(), host.clone())
            .expect("Clean Tags filter should succeed");
        assert!(ok);
        assert_eq!(clean_file.events[0].text, r"{\i1\b1}Hello");

        // 5. Validate & run `karaoke-auto-leadin.lua` (tests validation callback + Lua 5.4 float %d)
        let leadin_ref = mgr
            .find_macro_by_command("automation/lua/karaoke-auto-leadin/Automatic karaoke lead-in")
            .expect("karaoke-auto-leadin macro registered");
        let (valid_one, _) = mgr
            .validate_macro(&leadin_ref, &file, &[0], Some(0), host.clone())
            .expect("validate 1 line");
        assert!(!valid_one);
        let (valid_two, _) = mgr
            .validate_macro(&leadin_ref, &file, &[0, 1], Some(0), host.clone())
            .expect("validate 2 lines");
        assert!(valid_two);

        let mut kara_file = make_sample_file();
        kara_file.events[0].start = Time::new(0);
        kara_file.events[0].end = Time::new(1000);
        kara_file.events[1].start = Time::new(1500); // 500 ms gap -> 50 cs
        kara_file.events[1].end = Time::new(3000);
        kara_file.events[1].text = "Line 2".to_string();
        let res = mgr
            .run_macro(&leadin_ref, &mut kara_file, &[0, 1], Some(0), host)
            .expect("karaoke-auto-leadin should succeed");
        assert!(!res.cancelled);
        assert_eq!(kara_file.events[1].start.ms(), 1000);
        assert!(kara_file.events[1].text.starts_with(r"{\k50}"));

        // Verify Lua 5.1/5.4 compat shims (float formatting for %d/%X, unpack, loadstring, setfenv, bit32)
        let compat_script = LuaScript::from_source("compat.lua", "", Vec::new());
        let formatted: String = compat_script
            .eval_lua(r#"return string.format("%d-%02X", 50.5, 127.5)"#)
            .expect("float %d/%X compat shim");
        assert_eq!(formatted, "50-7F");
        let band_val: i64 = compat_script
            .eval_lua(r#"return bit32.band(0xFF, 0x0F)"#)
            .expect("bit32.band");
        assert_eq!(band_val, 0x0F);
        let env_val: i64 = compat_script
            .eval_lua(r#"local f = loadstring("return x + 1"); setfenv(f, { x = 41 }); return f()"#)
            .expect("loadstring + setfenv compat shim");
        assert_eq!(env_val, 42);
    }

    #[test]
    fn automation3_script_rejected_and_local_manager_scan() {
        let auto3 = LuaScript::from_source("old.lua", "version = 3\n", Vec::new());
        assert!(!auto3.is_loaded());
        assert!(auto3
            .info()
            .error
            .as_deref()
            .unwrap_or("")
            .contains("Automation 3"));

        let dir = tempfile::tempdir().expect("tempdir");
        let script_path = dir.path().join("disk_macro.lua");
        std::fs::write(
            &script_path,
            r#"
script_name = "Disk Macro"
aegisub.register_macro("Ping", "desc", function(subs, sel)
    local l = subs[sel[1]]
    l.text = "pong"
    subs[sel[1]] = l
end)
"#,
        )
        .unwrap();

        let mut mgr = ScriptManager::new(Vec::new());
        mgr.add_autoload_dir(dir.path());
        let loaded = mgr.scan_autoload_dirs();
        assert_eq!(loaded.len(), 1);

        let mut file = make_sample_file();
        let host = Arc::new(DefaultAutomationHost::new());
        mgr.run_macro_by_command(
            "automation/lua/disk_macro/Ping",
            &mut file,
            &[0],
            Some(0),
            host,
        )
        .expect("disk macro runs");
        assert_eq!(file.events[0].text, "pong");
    }

    #[test]
    fn bundled_select_overlaps_moon_executes_natively() {
        let mgr = ScriptManager::with_bundled_defaults(Vec::new());
        let macro_ref = mgr
            .find_macro_by_command("automation/lua/select-overlaps/Select overlaps")
            .expect("bundled select-overlaps.moon should register 'Select overlaps' macro");
        assert_eq!(macro_ref.feature.name, "Select overlaps");

        let mut file = AssFile::new();
        file.load_default_with_resolution(false, Some((1280, 720)));

        let lines_spec = [
            (1000, 4000, false, "Line 0 (base)"),
            (2000, 3000, false, "Line 1 (overlaps 0)"),
            (2500, 3500, true, "Line 2 (comment overlap ignored)"),
            (4000, 6000, false, "Line 3 (touches 0 at 4000, no overlap)"),
            (5500, 7000, false, "Line 4 (overlaps 3)"),
            (8000, 9000, false, "Line 5 (after gap)"),
        ];
        for (start, end, comment, text) in lines_spec {
            let mut d = AssDialogue::new();
            d.start = Time::new(start);
            d.end = Time::new(end);
            d.comment = comment;
            d.text = text.to_string();
            file.events.push(d);
        }
        file.reindex_rows();

        let host = Arc::new(DefaultAutomationHost::new());

        // Case 1: #selection <= 1 scans ALL dialogue lines in the file
        let res_all = mgr
            .run_macro(&macro_ref, &mut file, &[0], Some(0), host.clone())
            .expect("select-overlaps whole-file run");
        assert!(!res_all.cancelled);
        assert_eq!(res_all.selected_rows, Some(vec![1, 4]));

        // Case 2: #selection > 1 scans ONLY the selected lines
        let res_sub = mgr
            .run_macro(&macro_ref, &mut file, &[3, 4, 5], Some(3), host.clone())
            .expect("select-overlaps selection-scoped run");
        assert!(!res_sub.cancelled);
        assert_eq!(res_sub.selected_rows, Some(vec![4]));

        // Case 3: Out-of-order dialogue timestamps are sorted by start_time before overlap check
        let mut unsorted = AssFile::new();
        unsorted.load_default_with_resolution(false, Some((1280, 720)));
        let mut late = AssDialogue::new();
        late.start = Time::new(5000);
        late.end = Time::new(7000);
        late.text = "Late line".to_string();
        unsorted.events.push(late);

        let mut early = AssDialogue::new();
        early.start = Time::new(1000);
        early.end = Time::new(6000);
        early.text = "Early spanning line".to_string();
        unsorted.events.push(early);
        unsorted.reindex_rows();

        let res_sorted = mgr
            .run_macro(&macro_ref, &mut unsorted, &[], None, host)
            .expect("select-overlaps unsorted run");
        assert_eq!(res_sorted.selected_rows, Some(vec![0]));
    }

    #[test]
    fn moonscript_disk_scan_and_include_moon() {
        let dir = tempfile::tempdir().expect("tempdir");
        let inc_dir = dir.path().join("inc");
        let auto_dir = dir.path().join("auto");
        std::fs::create_dir_all(&inc_dir).unwrap();
        std::fs::create_dir_all(&auto_dir).unwrap();

        std::fs::write(
            inc_dir.join("helper.moon"),
            r#"
export wrap_italic = (txt) ->
    "{\\i1}#{txt}{\\i0}"
"#,
        )
        .unwrap();

        std::fs::write(
            auto_dir.join("moon_macro.moon"),
            r#"
include "helper.moon"

export script_name = "Moon Disk Macro"
export script_description = "Tests .moon scanning and .moon include"

apply_italic = (subs, sel) ->
    for i in *sel
        line = subs[i]
        line.text = wrap_italic line.text
        subs[i] = line
    aegisub.set_undo_point "Moon Italic"

aegisub.register_macro "Italicize Moon", script_description, apply_italic
"#,
        )
        .unwrap();

        let mut mgr = ScriptManager::new(vec![inc_dir]);
        mgr.add_autoload_dir(&auto_dir);
        let loaded = mgr.scan_autoload_dirs();
        assert_eq!(loaded.len(), 1);
        assert!(mgr.autoload.scripts()[0].is_loaded(), "err: {:?}", mgr.autoload.scripts()[0].info().error);

        let mut file = make_sample_file();
        let host = Arc::new(DefaultAutomationHost::new());
        let res = mgr
            .run_macro_by_command(
                "automation/lua/moon_macro/Italicize Moon",
                &mut file,
                &[2],
                Some(2),
                host,
            )
            .expect("disk .moon macro should succeed");
        assert!(!res.cancelled);
        assert_eq!(file.events[2].text, r"{\i1}Third line{\i0}");
        assert_eq!(res.undo_points, vec!["Moon Italic".to_string()]);
    }

    struct ProgressCancelHost {
        ticks: Mutex<usize>,
        events: Mutex<Vec<ProgressEvent>>,
    }

    impl AutomationHost for ProgressCancelHost {
        fn progress_callback(&self, event: ProgressEvent) {
            if matches!(event, ProgressEvent::Progress(_)) {
                *self.ticks.lock() += 1;
            }
            self.events.lock().push(event);
        }

        fn is_progress_cancelled(&self) -> bool {
            *self.ticks.lock() >= 5
        }
    }

    #[test]
    fn upstream_automation_fixtures_load_and_execute() {
        let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/automation");
        let host = Arc::new(DefaultAutomationHost::new());

        // 1. hello-world.lua
        {
            let script = LuaScript::from_file(fixtures.join("hello-world.lua"), Vec::new());
            assert!(script.is_loaded(), "hello-world err: {:?}", script.info().error);
            assert_eq!(script.macros()[0].name, "Hello");
            let mut file = make_sample_file();
            let res = script
                .run_macro(0, &mut file, &[0], Some(0), host.clone())
                .expect("hello-world run");
            assert!(!res.cancelled);
            assert_eq!(res.logs, vec!["Hello Automation 4 World!"]);
        }

        // 2. appended-lines.lua (loads cleanly; upstream 3.5.1 rejects legacy Aegisub 2.x "head" class,
        //    and modern info/style/dialogue interleaved append groups cleanly by section)
        {
            let script = LuaScript::from_file(fixtures.join("appended-lines.lua"), Vec::new());
            assert!(
                script.is_loaded(),
                "appended-lines err: {:?}",
                script.info().error
            );
            assert_eq!(script.macros()[0].name, "TEST append lines");
            let mut file = make_sample_file();
            let err = script
                .run_macro(0, &mut file, &[0], Some(0), host.clone())
                .expect_err("legacy 'head' class is rejected matching upstream 3.5.1");
            assert!(
                err.to_string().contains("unknown class: head"),
                "unexpected error: {err}"
            );

            // Verify modern section-grouped append behavior matches appended-lines.lua part 2
            let group_test = LuaScript::from_source(
                "append_groups.lua",
                r#"
function run(subs)
    subs.deleterange(1, #subs)
    subs[0] = { class = "info", key = "Title", value = "T" }
    subs[0] = { class = "style", name = "Default", fontname = "Arial", fontsize = 20,
        color1 = "&H000000&", color2 = "&H000000&", color3 = "&H000000&", color4 = "&H000000&",
        bold = false, italic = false, underline = false, strikeout = false,
        scale_x = 100, scale_y = 100, spacing = 0, angle = 0, borderstyle = 1,
        outline = 0, shadow = 0, align = 2, margin_l = 0, margin_r = 0, margin_t = 0, encoding = 1 }
    subs[0] = { class = "dialogue", comment = false, layer = 0, start_time = 0, end_time = 1000,
        style = "Default", actor = "", margin_l = 0, margin_r = 0, margin_t = 0, effect = "", text = "Foo" }
    subs[0] = { class = "style", name = "Alt", fontname = "Arial", fontsize = 20,
        color1 = "&H000000&", color2 = "&H000000&", color3 = "&H000000&", color4 = "&H000000&",
        bold = false, italic = false, underline = false, strikeout = false,
        scale_x = 100, scale_y = 100, spacing = 0, angle = 0, borderstyle = 1,
        outline = 0, shadow = 0, align = 2, margin_l = 0, margin_r = 0, margin_t = 0, encoding = 1 }
    subs[0] = { class = "info", key = "ScriptType", value = "v4.00+" }
    subs[0] = { class = "dialogue", comment = false, layer = 0, start_time = 1000, end_time = 2000,
        style = "Default", actor = "", margin_l = 0, margin_r = 0, margin_t = 0, effect = "", text = "Bar" }
    assert(subs[1].class == "info" and subs[2].class == "info")
    assert(subs[3].class == "style" and subs[4].class == "style")
    assert(subs[5].class == "dialogue" and subs[6].class == "dialogue")
end
aegisub.register_macro("Group Append", "", run)
"#,
                Vec::new(),
            );
            assert!(group_test.is_loaded(), "err: {:?}", group_test.info().error);
            let mut gfile = make_sample_file();
            group_test
                .run_macro(0, &mut gfile, &[0], Some(0), host.clone())
                .expect("group append succeeds");
            assert_eq!(gfile.info.len(), 2);
            assert_eq!(gfile.styles.len(), 2);
            assert_eq!(gfile.events.len(), 2);
        }

        // 3. selection-set-test.lua
        {
            let script = LuaScript::from_file(fixtures.join("selection-set-test.lua"), Vec::new());
            assert!(
                script.is_loaded(),
                "selection-set-test err: {:?}",
                script.info().error
            );
            let mut file = make_sample_file();
            let res = script
                .run_macro(0, &mut file, &[1], Some(1), host.clone())
                .expect("selection-set-test run");
            assert!(!res.cancelled);
            assert_eq!(file.events.len(), 5);
            assert_eq!(file.events[1].text, "A4 was here!");
            assert_eq!(res.selected_rows, Some(vec![0, 1, 2]));
            assert_eq!(res.undo_points, vec!["Insert+select Stuff".to_string()]);
        }

        // 4. progress-reporting-test.lua (terminates cleanly via host cancellation)
        {
            let script =
                LuaScript::from_file(fixtures.join("progress-reporting-test.lua"), Vec::new());
            assert!(
                script.is_loaded(),
                "progress-reporting-test err: {:?}",
                script.info().error
            );
            let prog_host = Arc::new(ProgressCancelHost {
                ticks: Mutex::new(0),
                events: Mutex::new(Vec::new()),
            });
            let mut file = make_sample_file();
            let res = script
                .run_macro(0, &mut file, &[0], Some(0), prog_host.clone())
                .expect("progress-reporting-test run");
            assert!(!res.cancelled);
            assert!(*prog_host.ticks.lock() >= 5);
            let events = prog_host.events.lock();
            assert!(events
                .iter()
                .any(|e| matches!(e, ProgressEvent::Task(t) if t == "Counting up...")));
        }

        // 5. karaoke-parse-test.lua
        {
            let script = LuaScript::from_file(fixtures.join("karaoke-parse-test.lua"), Vec::new());
            assert!(
                script.is_loaded(),
                "karaoke-parse-test err: {:?}",
                script.info().error
            );
            let mut file = make_sample_file();
            file.events.truncate(1);
            file.events[0].text = r"{\k50}A{\k75}B".to_string();
            file.reindex_rows();

            let res = script
                .run_macro(0, &mut file, &[0], Some(0), host.clone())
                .expect("karaoke-parse-test run");
            assert!(!res.cancelled);
            assert_eq!(file.events.len(), 3);
            assert_eq!(file.events[1].text, r"{\t(0,500,\fscx50)}A");
            assert_eq!(file.events[2].text, r"{\t(500,1250,\fscx50)}B");
            assert_eq!(res.undo_points, vec!["karaoke-like stuff".to_string()]);
        }

        // 6. unicode-test.lua
        {
            let script = LuaScript::from_file(fixtures.join("unicode-test.lua"), Vec::new());
            assert!(
                script.is_loaded(),
                "unicode-test err: {:?}",
                script.info().error
            );
            let mut file = make_sample_file();
            let res = script
                .run_macro(0, &mut file, &[0], Some(0), host.clone())
                .expect("unicode-test run");
            assert!(!res.cancelled);
            let joined = res.logs.join("");
            assert!(
                joined.contains("Unicode length is: 17\n"),
                "unexpected unicode logs: {joined}"
            );
            assert!(joined.contains("Done!"));
        }

        // 7. test-tablecopy-recursive.lua
        {
            let script =
                LuaScript::from_file(fixtures.join("test-tablecopy-recursive.lua"), Vec::new());
            assert!(
                script.is_loaded(),
                "test-tablecopy-recursive err: {:?}",
                script.info().error
            );
            let mut file = make_sample_file();
            let res = script
                .run_macro(0, &mut file, &[0], Some(0), host)
                .expect("test-tablecopy-recursive run");
            assert!(!res.cancelled);
            let joined = res.logs.join("");
            assert!(joined.contains("Original table"));
            assert!(joined.contains("Copied table"));
            assert_eq!(joined.matches("tab.c==tab.b ? 1").count(), 2);
            assert_eq!(joined.matches("tab.d.a == tab.d ? 1").count(), 2);
            assert_eq!(joined.matches("tab.e == tab ? 1").count(), 2);
        }
    }
}
