//! Exercise actual upstream macro and export callbacks through the public manager.

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_automation::{DefaultAutomationHost, ScriptManager};
use aegisub_core::time::Time;
use std::{collections::HashMap, sync::Arc};

fn line(effect: &str, text: &str, comment: bool) -> AssDialogue {
    let mut event = AssDialogue::new();
    event.start = Time::new(1_000);
    event.end = Time::new(2_000);
    event.effect = effect.to_string();
    event.text = text.to_string();
    event.comment = comment;
    event
}

fn subtitles(events: Vec<AssDialogue>) -> AssFile {
    let mut file = AssFile::new();
    file.load_default_with_resolution(false, Some((1280, 720)));
    file.events = events;
    file.reindex_rows();
    file
}

#[test]
fn clean_tags_macro_processes_dialogue_beyond_selection_and_skips_comments() {
    let manager = ScriptManager::with_bundled_defaults(vec![]);
    let mut file = subtitles(vec![
        line("", r"{\i1}{\b1}甲", false),
        line("", r"{\i1}{\b1}乙", false),
        line("", r"{\i1}{\b1}丙", true),
    ]);
    let result = manager
        .run_macro_by_command(
            "automation/lua/cleantags-autoload/Clean Tags",
            &mut file,
            &[0],
            Some(0),
            Arc::new(DefaultAutomationHost::new()),
        )
        .expect("run the Clean Tags macro");
    assert!(!result.cancelled);
    assert_eq!(result.undo_points, ["Clean Tags"]);
    assert_eq!(file.events[0].text, r"{\i1\b1}甲");
    assert_eq!(file.events[1].text, r"{\i1\b1}乙");
    assert_eq!(file.events[2].text, r"{\i1}{\b1}丙");
}

#[test]
fn karaoke_templater_executes_code_retimes_syllables_and_regenerates_furigana() {
    let manager = ScriptManager::with_bundled_defaults(vec![]);
    let host = Arc::new(DefaultAutomationHost::new());
    let mut file = subtitles(vec![line("", r"{\k40}字|じ{\kf60}幕｜まく", false)]);
    let apply = manager
        .find_macro_by_command("automation/lua/kara-templater/Apply karaoke template")
        .expect("karaoke macro");
    let (can_apply, _) = manager
        .validate_macro(&apply, &file, &[0], Some(0), host.clone())
        .expect("validate without templates");
    assert!(!can_apply);

    file.events.extend([
        line("code once", "base_layer = 3", true),
        line(
            "template syl noblank",
            r#"!retime("syl",0,0)!!relayer(base_layer + $si)!{\bord$si}"#,
            true,
        ),
        line(
            "template furi noblank",
            r#"!retime("syl",0,0)!{\an8}"#,
            true,
        ),
        line("fx", "obsolete", false),
    ]);
    file.reindex_rows();
    let (can_apply, _) = manager
        .validate_macro(&apply, &file, &[0], Some(0), host.clone())
        .expect("validate with templates");
    assert!(can_apply);
    let result = manager
        .run_macro(&apply, &mut file, &[0], Some(0), host.clone())
        .expect("run actual karaoke macro");
    assert!(!result.cancelled, "logs: {:?}", result.logs);
    assert_eq!(result.undo_points, ["apply karaoke template"]);
    assert!(file.events[0].comment);
    assert_eq!(file.events[0].effect, "karaoke");
    assert_eq!(file.events[0].text, r"{\k40}字|じ{\kf60}幕｜まく");

    let check_output = |file: &AssFile| {
        assert_eq!(file.styles.len(), 2);
        assert!(file.styles.iter().any(|s| s.name == "Default-furigana"));
        assert_eq!(file.events.len(), 8);
        let generated = file
            .events
            .iter()
            .filter(|event| !event.comment && event.effect == "fx")
            .map(|event| {
                (
                    event.start.ms(),
                    event.end.ms(),
                    event.layer,
                    event.style.as_str(),
                    event.text.as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            generated,
            [
                (1000, 1400, 4, "Default", r"{\bord1}字"),
                (1400, 2000, 5, "Default", r"{\bord2}幕"),
                (1000, 1400, 0, "Default-furigana", r"{\an8}じ"),
                (1400, 2000, 0, "Default-furigana", r"{\an8}まく"),
            ]
        );
    };
    check_output(&file);

    // Re-exporting the result must replace generated fx lines and reuse the style.
    assert!(manager
        .run_filter_by_name("Karaoke template", &mut file, &HashMap::new(), host)
        .expect("run actual karaoke export filter"));
    check_output(&file);
}

#[test]
fn karaoke_templater_cancellation_restores_deleted_fx_and_generated_styles() {
    let manager = ScriptManager::with_bundled_defaults(vec![]);
    let mut file = subtitles(vec![
        line("template syl noblank", "!missing_function()!", true),
        line("", r"{\k100}字", false),
        line("fx", "previous effect", false),
    ]);
    let before = file.to_ass_string(true);
    let result = manager
        .run_macro_by_command(
            "automation/lua/kara-templater/Apply karaoke template",
            &mut file,
            &[1],
            Some(1),
            Arc::new(DefaultAutomationHost::new()),
        )
        .expect("a failing expression calls aegisub.cancel()");
    assert!(result.cancelled);
    assert!(result
        .logs
        .iter()
        .any(|log| log.contains("missing_function")));
    assert!(result.undo_points.is_empty());
    assert_eq!(file.to_ass_string(true), before);
}
