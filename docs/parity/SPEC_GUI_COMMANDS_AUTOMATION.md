# Aegisub-Rust Parity Blueprint — Part 3: Commands, Configs, GUI/Dialogs & Automation 4

> Derived directly from upstream `samgum/Aegisub` (SGMY Fork v3.5.1).

## 1. Registered Commands (259 static + 80 MRU = 339 builtins + dynamic Lua macros)
- `app` (19): about, display modes (subs/video_subs/audio_subs/full), exit, language, log, new_window, options, global_hotkeys, toolbar, window ops, updates.
- `audio` (35): open/close/video/blank/noise, save/clip, commit variants, go_to, scroll, play variants, playback speed inc/dec, karaoke, option toggles, spectrum/waveform radio.
- `automation` (4): manager, meta, reload, reload/autoload.
- `collab` (8): host, join, panel, voice, leave, lock_selected, unlock_selected, save_copy.
- `edit` (32): undo/redo, find_replace, 4 colors, font, bold/italic/underline/strikeout, line copy/cut/delete/dup/paste/paste_over, join (concat/keep_first/karaoke), recombine, split (before/after/karaoke/estimate/preserve/video), revert/insert_original/clear/clear_text.
- `grid` (22): line next/next_create/prev, move up/down, swap, sort (all & selected by start/end/style/actor/effect/layer), tag hiding modes.
- `help` (5), `keyframe` (3), `timecode` (3), `recent` (5 groups x 16 MRU = 80).
- `subtitle` (19): new/close/open/open_charset/open_video/open_autosave/save/save_as, properties, attachment, spellcheck, find/find_next, insert (before/after x normal/videotime), select (all/visible).
- `time` (18): shift, snap (start/end/scene/frame), continuous (start/end), lead (in/out/both), next/prev, start/length inc/dec/shift.
- `tool` (30): 15 standard (export, font_collector, line/select, resampleres, style manager/assistant, timing postprocess, kanji timer, translation assistant + actions) + 15 fork extensions (lyrics_scroll, lrc_ttml_editor, fix_common_errors, stitch, overlap_check, text cleanup, chinese_convert, pair_check, furigana, ai analysis_settings/translate/review/timing, control_bridge).
- `video` (41): open/close/dummy/details, detach, overscan, autoscroll, reset_pan, focus_seek, copy_coords, subs_provider cycle, play/play_line/stop, jump, frame nav, frame save/copy (normal/raw/subs), aspect (5), zoom (5).
- `vis_tool` (15): 7 primary tools + 8 vector clip subtools.

## 2. Configs & Resources
- `default_config.json` (+ `win/`, `osx/`), `default_hotkey.json` (8 contexts + versioned migrations), `default_menu.json` & `default_menu_platform.json` (11 top menus + 2 context menus), `default_toolbar.json` (4 toolbars), `default_mru.json` (7 lists).

## 3. Main GUI & All 40+ Dialogs
- `FrameMain`: Menu bar, main toolbar, 3-pane status bar, responsive layout (4-quadrant on Desktop + touch-friendly tabbed/split panes on Android).
- `BaseGrid`: 12 columns (`#`, `L`, `Start`, `End`, `CPS`, `Style`, `Actor`, `Effect`, `Left`, `Right`, `Vert`, `Text`), virtual scrolling, overflow/collision/in-frame/comment/collab indicators.
- `SubsEditBox` + `SubsTextEditCtrl`: Comment/Style/Actor/Effect/CharCount, Layer/Start/End/Dur/Margins, quick format buttons, Time/Frame toggle, Show Original + secondary editor, optional AI button, 13-token ASS syntax highlighting, calltips, spellcheck, thesaurus, overflow highlights.
- `VideoBox` + `AudioBox` + `Preferences` (10 pages/subpages).
- 31 Standard Dialogs + 9 Fork Dialog groups (AI Analysis/Translate/Review/Timing, Collab Host/Join/Panel/Perms/Invite/History/Images, LRC/TTML Editor, 7 Timing/Text/Furigana tools, Lyric Scroll, Control Bridge).

## 4. Automation 4 (Lua)
- `aegisub.*` full API (`register_macro`, `register_filter`, `text_extents`, `frame_from_ms`, `ms_from_frame`, `video_size`, `keyframes`, `decode_path`, `cancel`, `lua_automation_version=4`, `version`, `file_name`, `gettext`, `project_properties`, `get_audio_selection`, `set_status_text`, `parse_karaoke_data`, `set_undo_point`, `progress.*`, `debug.out`/`log`, `dialog.display/open/save`).
- `LuaAssFile` 1-based userdata (`#subs`, `subs[i]`, `subs[-i]`, `subs[0]`, `delete`, `deleterange`, `insert`, `append`, `script_resolution`).
- 10 Config Dialog widget classes (`label`, `edit`, `textbox`, `intedit`, `floatedit`, `dropdown`, `checkbox`, `color`, `coloralpha`, `alpha`).
- Preloaded modules (`aegisub.re`, `aegisub.unicode`, `aegisub.lfs`, `lpeg`, `aegisub.clipboard`, `aegisub.util`) + bundled `automation/include/*` & `automation/autoload/*` (7 scripts).
