//! Map egui key events onto the active Aegisub command context.
use crate::AegisubAppState;
use egui::{Context, Event, Id, ImeEvent, Key, Modifiers};

fn binding(key: Key, modifiers: Modifiers) -> String {
    let mut name = String::new();
    if modifiers.ctrl || modifiers.command {
        name.push_str("Ctrl-");
    }
    if modifiers.alt {
        name.push_str("Alt-");
    }
    if modifiers.shift {
        name.push_str("Shift-");
    }
    name.push_str(key.name());
    name
}

pub(crate) fn capture(ui: &Context, state: &mut AegisubAppState) -> Option<String> {
    let focused = ui.memory(|m| m.focused());
    let editing = focused == Some(Id::new("subs_text_edit_ctrl"));
    let seeking = focused == Some(Id::new("video-seek"));
    let dlg = &state.dialogs.standard;
    let scope = if dlg.translation_assistant_open {
        "Translation Assistant"
    } else if dlg.styling_assistant_open {
        "Styling Assistant"
    } else if editing {
        "Subtitle Edit Box"
    } else if seeking {
        "Video"
    } else if focused.is_some() {
        return None;
    } else {
        ui.data(|d| d.get_temp::<&'static str>(Id::new("active-hotkeys")))
            .unwrap_or("Subtitle Grid")
    };

    let preedit = Id::new("ime-preedit-active");
    let mut composing = ui.data(|d| d.get_temp::<bool>(preedit)).unwrap_or(false);
    let events = ui.input(|i| i.events.clone());
    let mut ime_frame = false;
    for e in &events {
        if let Event::Ime(ime) = e {
            ime_frame = true;
            composing = matches!(ime,ImeEvent::Preedit(s) if !s.is_empty());
        }
    }
    ui.data_mut(|d| d.insert_temp(preedit, composing));
    if ime_frame || (composing && focused.is_some()) {
        return None;
    }
    for event in &events {
        let (name, key) = match event {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => (binding(*key, *modifiers), Some((*key, *modifiers))),
            Event::Copy if focused.is_none() => ("Ctrl-C".to_string(), None),
            Event::Cut if focused.is_none() => ("Ctrl-X".to_string(), None),
            Event::Paste(text) if focused.is_none() => {
                state.ctx.clipboard_text = text.clone();
                (
                    if ui.input(|i| i.modifiers.shift) {
                        "Ctrl-Shift-V"
                    } else {
                        "Ctrl-V"
                    }
                    .to_string(),
                    None,
                )
            }
            _ => continue,
        };
        // Leave text selection, navigation and local undo with the text widget.
        if focused.is_some()
            && !seeking
            && !state.ctx.hotkeys.has_hotkey(scope, &name)
            && !matches!(
                name.as_str(),
                "Ctrl-S"
                    | "Ctrl-Shift-S"
                    | "Ctrl-O"
                    | "Ctrl-N"
                    | "Ctrl-F"
                    | "Ctrl-H"
                    | "Ctrl-G"
                    | "F2"
                    | "F3"
            )
        {
            continue;
        }
        let Some(cmd) = state
            .ctx
            .hotkeys
            .scan(scope, &name, state.ctx.global_hotkeys)
        else {
            continue;
        };
        if let Some((key, mods)) = key {
            ui.input_mut(|i| i.consume_key(mods, key));
        }
        return Some(cmd.to_owned());
    }
    None
}

#[test]
fn shortcut_modifiers_and_non_letter_keys_match_configuration() {
    assert_eq!(binding(Key::ArrowRight, Modifiers::NONE), "Right");
    assert_eq!(binding(Key::Num2, Modifiers::CTRL), "Ctrl-2");
    assert_eq!(binding(Key::F3, Modifiers::NONE), "F3");
    assert_eq!(
        binding(Key::S, Modifiers::CTRL | Modifiers::SHIFT),
        "Ctrl-Shift-S"
    );
}
