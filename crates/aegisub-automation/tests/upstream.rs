//! End-to-end Automation 4 tests using the unchanged upstream Lua and ASS fixtures.

use aegisub_ass::{AssDialogue, AssFile, AssParser};
use aegisub_automation::{ConfigValue, DefaultAutomationHost, LuaScript, ScriptManager};
use std::{collections::HashMap, path::Path, sync::Arc};

fn fixture(name: &str) -> LuaScript {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/automation")
        .join(name);
    let script = LuaScript::from_file(path, vec![]);
    assert!(script.is_loaded(), "{:?}", script.info().error);
    script
}

#[test]
fn all_nine_retiming_modes_in_upstream_ass_generate_distinct_times() {
    let mut file = AssParser::parse_str(
        include_str!("../../../tests/fixtures/automation/kara-templater-retime.ass"),
        false,
    )
    .unwrap();
    let manager = ScriptManager::with_bundled_defaults(vec![]);
    let result = manager
        .run_macro_by_command(
            "automation/lua/kara-templater/Apply karaoke template",
            &mut file,
            &[],
            None,
            Arc::new(DefaultAutomationHost::new()),
        )
        .unwrap();
    assert!(!result.cancelled, "{:?}", result.logs);
    let effects = file
        .events
        .iter()
        .filter(|event| event.effect == "fx")
        .collect::<Vec<_>>();
    assert_eq!(effects.len(), 27);
    for (syllable, start, end) in [
        ("ha", 10000, 10300),
        ("hi", 10300, 10500),
        ("ho", 10500, 11000),
    ] {
        let mut actual = effects
            .iter()
            .filter(|event| event.text.ends_with(syllable))
            .map(|event| {
                assert!(event.text.starts_with(r"{\pos("));
                assert!(!event.text.contains('$'));
                (event.start.ms(), event.end.ms())
            })
            .collect::<Vec<_>>();
        let mut expected = [
            (1000, 2000),
            (9900, 10000),
            (10000, start),
            (start - 200, start),
            (start, end),
            (end, end + 200),
            (end + 200, 11000),
            (11000, 11100),
            ((start + end) / 2, end),
        ];
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected, "{syllable}");
    }
}

#[test]
fn upstream_furigana_script_parses_multihighlights_and_places_readings() {
    let mut file = AssParser::parse_str(
        include_str!("../../../tests/fixtures/automation/furi-test.ass"),
        false,
    )
    .unwrap();
    let originals = file.events.len();
    let readings: usize = file
        .events
        .iter()
        .map(|event| event.text.matches(['|', '｜']).count())
        .sum();
    let script = fixture("test-furi.lua");
    let mut host = DefaultAutomationHost::new();
    host.trace_level_val = 4;
    let host = Arc::new(host);
    let parsed = script
        .run_macro(0, &mut file, &[], None, host.clone())
        .expect("parse upstream furi-test.ass");
    let log = parsed.logs.join("");
    assert!(log.contains("highlights=3"));
    assert!(log.contains("flags=bs"));
    assert_eq!(log.matches("Furigana: text=").count(), readings);
    assert_eq!(file.events.len(), originals);

    let layout = script
        .run_macro(1, &mut file, &[], None, host)
        .expect("layout upstream furi-test.ass");
    assert_eq!(layout.undo_points, ["Furigana layout test"]);
    let positioned = &file.events[originals..];
    assert!(positioned
        .iter()
        .all(|event| event.text.starts_with(r"{\pos(")));
    assert_eq!(
        positioned
            .iter()
            .filter(|event| event.style == "Default-furigana")
            .count(),
        readings
    );
    assert_eq!(file.styles.len(), 2);
}

#[test]
fn upstream_export_filters_respect_style_and_karaoke_boundaries() {
    let host = Arc::new(DefaultAutomationHost::new());
    let mut file = AssFile::new();
    file.load_default_with_resolution(true, Some((640, 480)));
    file.events[0].text = r"{\k25}测{\k75}试".to_string();
    let script = fixture("basic-export-test.lua");
    assert!(script
        .run_filter(0, &mut file, &HashMap::new(), host.clone())
        .unwrap());
    assert_eq!(file.events.len(), 2);
    assert_eq!(file.events[0].text, r"{\t(0,250,\fscx50)\pos(0,20)}测");
    assert!(file.events[1]
        .text
        .starts_with(r"{\t(250,1000,\fscx50)\pos("));
    assert!(file.events[1].text.ends_with("}试"));

    let mut comment = AssDialogue::new();
    comment.comment = true;
    comment.text = "note".into();
    file.events.push(comment);
    file.events[1].style = "Other".into();
    file.reindex_rows();

    let config = fixture("config-dialog-test.lua");
    let controls = config
        .filter_config_dialog(0, &file, &HashMap::new(), host.clone())
        .unwrap()
        .unwrap();
    assert_eq!(controls.controls.len(), 5);
    let values = HashMap::from([
        ("style".into(), ConfigValue::String("Default".into())),
        ("text".into(), ConfigValue::String("前缀".into())),
    ]);
    assert!(config.run_filter(0, &mut file, &values, host).unwrap());
    assert!(file.events[0].text.starts_with("前缀"));
    assert!(!file.events[1].text.starts_with("前缀"));
    assert_eq!(file.events[2].text, "note");
}
