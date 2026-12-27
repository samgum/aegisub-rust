//! Execute the two reviewed, hash-pinned scripts fetched by the Linux CI step.
//! No script source is distributed in the application or its test fixtures.
use aegisub_ass::AssFile;
use aegisub_automation::{DefaultAutomationHost, LuaScript};
use aegisub_core::time::Time;
use std::{path::PathBuf, sync::Arc};

fn main() {
    let directory = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .expect("verified script directory"),
    );
    let host = Arc::new(DefaultAutomationHost::new());
    let mut file = AssFile::new();
    file.load_default_with_resolution(true, Some((1280, 720)));
    file.events[0].text = "字幕".into();
    file.events[0].start = Time::new(0);
    file.events[0].end = Time::new(1_000);
    let mut untouched = file.events[0].duplicate();
    untouched.style = "Signs".into();
    file.events.push(untouched);
    file.reindex_rows();

    let ibus = LuaScript::from_file(directory.join("ua.iBus.lua"), vec![]);
    assert!(ibus.is_loaded(), "{:?}", ibus.info().error);
    assert_eq!(ibus.macros().len(), 4);
    for (idx, tag) in ["i", "b", "u", "s"].iter().enumerate() {
        file.events[0].text = "字幕".into();
        for enabled in [1, 0] {
            let result = ibus
                .run_macro(idx, &mut file, &[0], Some(0), host.clone())
                .unwrap();
            assert!(!result.cancelled);
            assert_eq!(file.events[0].text, format!("{{\\{tag}{enabled}}}字幕"));
            assert_eq!(file.events[1].text, "字幕");
        }
    }
    println!("unanimated iBus: four formatting macros toggled on and off");

    let cps = LuaScript::from_file(directory.join("cpscalc.lua"), vec![]);
    assert!(cps.is_loaded(), "{:?}", cps.info().error);
    file.events[0].text = r"{\i1}1234567890\N1234567890!".into();
    let result = cps
        .run_macro(0, &mut file, &[0], Some(0), host.clone())
        .unwrap();
    assert_eq!(file.events[0].effect, "(20) (**)");
    assert!(file.events[1].effect.is_empty());
    assert_eq!(result.undo_points, ["CPS Calculator"]);
    let clean = cps.run_macro(1, &mut file, &[0], Some(0), host).unwrap();
    assert!(file.events[0].effect.is_empty());
    assert_eq!(clean.undo_points, ["Clean effect field"]);
    println!("Daiz CPS Calculator: CPS warning and effect cleanup verified");
}
