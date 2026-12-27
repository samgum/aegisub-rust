//! 10-page (+ subpages) Preferences treebook dialog.
//!
//! Covers `General`, `Default Styles`, `Audio`, `Video`, `Interface`, `Colors`,
//! `Hotkeys` (with live search filter), `Backup`, `Automation`, `Advanced Audio`,
//! and `Advanced Video`, reading and writing [`AppContext::options`] and [`AppContext::hotkeys`]
//! with `OK`, `Cancel`, `Apply`, and `Reset Defaults`.

use crate::ui::tr;
use aegisub_commands::{
    apply_hotkey_migrations, AppContext, CommandRegistry, DEFAULT_CONFIG_JSON, DEFAULT_HOTKEY_JSON,
};
use aegisub_core::{Color, Combo, HotkeyMap, OptionValue, Options};
use egui::{Color32, RichText, ScrollArea, Ui};

/// Preferences treebook pages matching upstream Aegisub `Preferences`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PrefPage {
    #[default]
    General,
    DefaultStyles,
    Audio,
    Video,
    Interface,
    Colors,
    Hotkeys,
    Backup,
    Automation,
    AdvancedAudio,
    AdvancedVideo,
}

impl PrefPage {
    pub const ALL: [Self; 11] = [
        Self::General,
        Self::DefaultStyles,
        Self::Audio,
        Self::Video,
        Self::Interface,
        Self::Colors,
        Self::Hotkeys,
        Self::Backup,
        Self::Automation,
        Self::AdvancedAudio,
        Self::AdvancedVideo,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::DefaultStyles => "Default Styles",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Interface => "Interface",
            Self::Colors => "Colors",
            Self::Hotkeys => "Hotkeys",
            Self::Backup => "Backup",
            Self::Automation => "Automation",
            Self::AdvancedAudio => "Advanced Audio",
            Self::AdvancedVideo => "Advanced Video",
        }
    }
}

/// Live dialog state for the Preferences window (edits staged snapshots until Apply / OK).
#[derive(Debug, Clone)]
pub struct PreferencesState {
    pub open: bool,
    pub page: PrefPage,
    pub staged_options: Options,
    pub staged_hotkeys: HotkeyMap,
    pub hotkey_filter: String,
    pub new_hk_context: String,
    pub new_hk_command: String,
    pub new_hk_key: String,
}

impl Default for PreferencesState {
    fn default() -> Self {
        Self {
            open: false,
            page: PrefPage::General,
            staged_options: Options::default(),
            staged_hotkeys: HotkeyMap::default(),
            hotkey_filter: String::new(),
            new_hk_context: "Default".to_string(),
            new_hk_command: "edit/undo".to_string(),
            new_hk_key: "Ctrl-Z".to_string(),
        }
    }
}

impl PreferencesState {
    /// Open the Preferences window with a fresh staged snapshot of live `options` and `hotkeys`.
    pub fn open_from(&mut self, ctx: &AppContext) {
        self.staged_options = ctx.options.clone();
        self.staged_hotkeys = ctx.hotkeys.clone();
        self.open = true;
    }
}

fn opt_bool(opts: &mut Options, key: &str, default: bool, ui: &mut Ui, label: &str) {
    let mut val = opts.get_bool(key).unwrap_or(default);
    if ui.checkbox(&mut val, tr(label)).changed() {
        opts.insert(key, OptionValue::Bool(val));
    }
}

fn opt_int(
    opts: &mut Options,
    key: &str,
    default: i64,
    range: std::ops::RangeInclusive<i64>,
    ui: &mut Ui,
    label: &str,
) {
    let mut val = opts.get_int(key).unwrap_or(default);
    ui.horizontal(|ui| {
        ui.label(tr(label));
        if ui
            .add(egui::DragValue::new(&mut val).range(range))
            .changed()
        {
            opts.insert(key, OptionValue::Int(val));
        }
    });
}

fn opt_string(opts: &mut Options, key: &str, default: &str, ui: &mut Ui, label: &str) {
    let mut val = opts.get_string(key).unwrap_or(default).to_string();
    ui.horizontal(|ui| {
        ui.label(tr(label));
        if ui
            .add(egui::TextEdit::singleline(&mut val).desired_width(ui.available_width() - 12.0))
            .changed()
        {
            opts.insert(key, OptionValue::String(val));
        }
    });
}

fn opt_color(opts: &mut Options, key: &str, default: Color, ui: &mut Ui, label: &str) {
    let c = opts.get_color(key).unwrap_or(default);
    let mut rgb = [c.r, c.g, c.b];
    ui.horizontal(|ui| {
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            opts.insert(key, OptionValue::Color(Color::rgb(rgb[0], rgb[1], rgb[2])));
        }
        ui.label(tr(label));
    });
}

/// Apply staged preferences back into [`AppContext`].
pub fn apply_preferences(ctx: &mut AppContext, state: &PreferencesState) {
    ctx.options = state.staged_options.clone();
    ctx.hotkeys = state.staged_hotkeys.clone();

    // Sync cached fields in AppContext from updated options
    ctx.show_toolbar = ctx.options.get_bool("App/Show Toolbar").unwrap_or(true);
    ctx.audio_spectrum_mode = ctx.options.get_bool("Audio/Spectrum").unwrap_or(true);
    ctx.audio_autocommit = ctx.options.get_bool("Audio/Auto/Commit").unwrap_or(false);
    ctx.audio_autonext = ctx
        .options
        .get_bool("Audio/Next Line on Commit")
        .unwrap_or(true);
    ctx.audio_autoscroll = ctx.options.get_bool("Audio/Auto/Scroll").unwrap_or(true);
    ctx.audio_vertical_link = ctx.options.get_bool("Audio/Link").unwrap_or(true);
    ctx.video_overscan = ctx.options.get_bool("Video/Overscan Mask").unwrap_or(false);
    ctx.video_autoscroll = ctx.options.get_bool("Video/Subtitle Sync").unwrap_or(true);
    ctx.global_hotkeys = ctx
        .options
        .get_bool("Audio/Medusa Timing Hotkeys")
        .unwrap_or(false);

    let lead_in = ctx.options.get_int("Audio/Lead/IN").unwrap_or(100) as i32;
    let lead_out = ctx.options.get_int("Audio/Lead/OUT").unwrap_or(350) as i32;
    ctx.audio_dialogue_timing.set_lead_times(lead_in, lead_out);
    ctx.audio_karaoke_timing.set_lead_times(lead_in, lead_out);

    let fast_jump = ctx
        .options
        .get_int("Video/Slider/Fast Jump Step")
        .unwrap_or(10)
        .max(1) as i32;
    ctx.video.set_large_jump_frames(fast_jump);
    ctx.video.set_overscan_mask(ctx.video_overscan);

    let speed_pct = ctx.options.get_int("Audio/Playback Speed").unwrap_or(100);
    ctx.audio.set_playback_speed(speed_pct as f64 / 100.0);
    ctx.video.set_playback_speed(speed_pct as f64 / 100.0);
    ctx.mru.apply_option_limits(&ctx.options);

    let overflow_cfg = aegisub_render::OverflowConfig {
        enabled: ctx
            .options
            .get_bool("Subtitle/Overflow Highlight/Enabled")
            .unwrap_or(true),
        mode: if ctx
            .options
            .get_int("Subtitle/Overflow Highlight/Mode")
            .unwrap_or(0)
            == 1
        {
            aegisub_render::OverflowMode::CharacterLimit
        } else {
            aegisub_render::OverflowMode::RenderedWidth
        },
        character_limit: ctx
            .options
            .get_int("Subtitle/Overflow Highlight/Character Limit")
            .unwrap_or(40)
            .max(1) as usize,
    };
    ctx.overflow_checker.set_config(overflow_cfg);
    let provider = ctx
        .options
        .get_string("Subtitle/Provider")
        .unwrap_or(aegisub_commands::SUBTITLES_PROVIDERS[0])
        .to_owned();
    if ctx.select_subtitle_provider(&provider) {
        ctx.set_status(tr("Preferences applied"));
    } else {
        ctx.set_status("Requested renderer unavailable. Using PureRust (tiny-skia).");
    }
}

/// Render the Preferences treebook window when open.
pub fn show_preferences_window(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    registry: &CommandRegistry,
    state: &mut PreferencesState,
) {
    if !state.open {
        return;
    }

    let mut open = state.open;
    let mut do_apply = false;
    let mut do_ok = false;
    let mut do_cancel = false;
    let mut do_reset = false;

    egui::Window::new(tr("Preferences"))
        .open(&mut open)
        .default_size([780.0, 500.0])
        .default_pos(egui_ctx.screen_rect().center() - egui::vec2(390.0, 250.0))
        .resizable(true)
        .show(egui_ctx, |ui| {
            let body_h = (egui_ctx.screen_rect().height() - 165.0).clamp(175.0, 445.0);
            if ui.available_width() < 570.0 {
                egui::ComboBox::from_id_salt("preferences_page")
                    .selected_text(tr(state.page.title()))
                    .show_ui(ui, |ui| {
                        for page in PrefPage::ALL {
                            ui.selectable_value(&mut state.page, page, tr(page.title()));
                        }
                    });
                ScrollArea::both()
                    .max_height(body_h)
                    .auto_shrink([false, false])
                    .id_salt(("pref_body", state.page))
                    .show(ui, |ui| show_pref_page(ui, state, registry));
            } else {
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), body_h),
                    egui::Layout::left_to_right(egui::Align::Min),
                    |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(156.0);
                            ui.set_height(body_h);
                            ScrollArea::vertical()
                                .id_salt("pref_tree_scroll")
                                .show(ui, |ui| {
                                    for page in PrefPage::ALL {
                                        ui.selectable_value(
                                            &mut state.page,
                                            page,
                                            tr(page.title()),
                                        );
                                    }
                                });
                        });
                        ui.separator();
                        ui.vertical(|ui| {
                            ui.set_height(body_h);
                            ui.heading(tr(state.page.title()));
                            ui.separator();
                            ScrollArea::vertical()
                                .id_salt(("pref_body", state.page))
                                .auto_shrink([false, false])
                                .show(ui, |ui| show_pref_page(ui, state, registry));
                        });
                    },
                );
            }
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("Reset Defaults")).clicked() {
                    do_reset = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr("Cancel")).clicked() {
                        do_cancel = true;
                    }
                    if ui.button(tr("Apply")).clicked() {
                        do_apply = true;
                    }
                    if ui.button(tr("OK")).clicked() {
                        do_ok = true;
                    }
                });
            });
        });

    if do_reset {
        state.staged_options =
            Options::load_defaults(None, DEFAULT_CONFIG_JSON).unwrap_or_default();
        state.staged_hotkeys = HotkeyMap::from_json(DEFAULT_HOTKEY_JSON).unwrap_or_default();
        apply_hotkey_migrations(&mut state.staged_hotkeys, &mut state.staged_options);
    }
    if do_apply || do_ok {
        apply_preferences(ctx, state);
    }
    if do_ok || do_cancel {
        open = false;
    }
    state.open = open;
}

fn show_pref_page(ui: &mut Ui, state: &mut PreferencesState, registry: &CommandRegistry) {
    let opts = &mut state.staged_options;
    match state.page {
        PrefPage::General => {
            opt_bool(
                opts,
                "App/Auto/Check For Updates",
                true,
                ui,
                "Check for updates on startup",
            );
            opt_bool(
                opts,
                "App/Save UI State",
                true,
                ui,
                "Save UI state (active line, scroll position) in ASS files",
            );
            opt_bool(opts, "App/Show Toolbar", true, ui, "Show main toolbar");
            opt_int(
                opts,
                "Limits/Undo Levels",
                50,
                2..=500,
                ui,
                "Undo stack levels:",
            );
            opt_int(opts, "Limits/MRU", 16, 1..=32, ui, "Recent files limit:");
            opt_int(
                opts,
                "Timing/Default Duration",
                3000,
                100..=30000,
                ui,
                "Default new line duration (ms):",
            );
            opt_string(
                opts,
                "App/Save Charset",
                "UTF-8",
                ui,
                "Default save charset:",
            );
        }
        PrefPage::DefaultStyles => {
            opt_int(
                opts,
                "Subtitle/Default Resolution/Width",
                1280,
                320..=7680,
                ui,
                "Default Script PlayResX:",
            );
            opt_int(
                opts,
                "Subtitle/Default Resolution/Height",
                720,
                240..=4320,
                ui,
                "Default Script PlayResY:",
            );
            opt_string(
                opts,
                "Subtitle/Edit Box/Font Face",
                "Arial",
                ui,
                "Edit box font face:",
            );
            opt_int(
                opts,
                "Subtitle/Edit Box/Font Size",
                11,
                8..=36,
                ui,
                "Edit box font size:",
            );
            opt_bool(
                opts,
                "Subtitle/Overflow Highlight/Enabled",
                true,
                ui,
                "Enable Subtitle Overflow Highlighting",
            );
            let mut mode = opts
                .get_int("Subtitle/Overflow Highlight/Mode")
                .unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Overflow detection"));
                ui.selectable_value(&mut mode, 0, tr("Rendered width"));
                ui.selectable_value(&mut mode, 1, tr("Character count"));
            });
            opts.insert("Subtitle/Overflow Highlight/Mode", OptionValue::Int(mode));
            opt_int(
                opts,
                "Subtitle/Overflow Highlight/Character Limit",
                40,
                10..=200,
                ui,
                "Overflow character limit (Mode 1):",
            );
        }
        PrefPage::Audio => {
            opt_bool(opts, "Audio/Spectrum", true, ui, "Show spectrum by default");
            opt_bool(
                opts,
                "Audio/Auto/Commit",
                false,
                ui,
                "Auto-commit timing changes",
            );
            opt_bool(
                opts,
                "Audio/Next Line on Commit",
                true,
                ui,
                "Advance to next line on commit",
            );
            opt_bool(
                opts,
                "Audio/Auto/Scroll",
                true,
                ui,
                "Auto-scroll audio display to active line",
            );
            opt_bool(
                opts,
                "Audio/Link",
                true,
                ui,
                "Link vertical zoom and playback volume sliders",
            );
            opt_int(
                opts,
                "Audio/Lead/IN",
                100,
                0..=5000,
                ui,
                "Default Lead-In (ms):",
            );
            opt_int(
                opts,
                "Audio/Lead/OUT",
                350,
                0..=5000,
                ui,
                "Default Lead-Out (ms):",
            );
            opt_int(
                opts,
                "Audio/Playback Speed",
                100,
                25..=400,
                ui,
                "Default playback speed (%):",
            );
        }
        PrefPage::Video => {
            opt_bool(
                opts,
                "Video/Subtitle Sync",
                true,
                ui,
                "Sync video frame to selected subtitle line",
            );
            opt_bool(
                opts,
                "Video/Overscan Mask",
                false,
                ui,
                "Show overscan safe-area mask",
            );
            opt_int(
                opts,
                "Video/Slider/Fast Jump Step",
                10,
                1..=500,
                ui,
                "Fast jump step (frames):",
            );
            let [rust, native] = aegisub_commands::SUBTITLES_PROVIDERS;
            let available = aegisub_render::PureRustSubtitlesProvider::libass_available();
            let current = opts.get_string("Subtitle/Provider").unwrap_or(rust);
            let mut choice = if available && current == native {
                native
            } else {
                rust
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Subtitle Renderer Provider:"));
                egui::ComboBox::from_id_salt("subtitle-renderer")
                    .selected_text(choice)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut choice, rust, rust);
                        ui.add_enabled_ui(available, |ui| {
                            ui.selectable_value(&mut choice, native, native);
                        });
                    });
            });
            if current != choice {
                opts.insert("Subtitle/Provider", OptionValue::String(choice.to_owned()));
            }
        }
        PrefPage::Interface => {
            opt_int(
                opts,
                "Subtitle/Grid/CPS Warn Threshold",
                15,
                5..=60,
                ui,
                "Grid CPS Warn Threshold:",
            );
            opt_int(
                opts,
                "Subtitle/Grid/CPS Error Threshold",
                20,
                10..=80,
                ui,
                "Grid CPS Error Threshold:",
            );
            opt_string(
                opts,
                "Subtitle/Grid/Hide Overrides Char",
                "☀",
                ui,
                "Simplified override tag symbol:",
            );
            opt_bool(
                opts,
                "Subtitle/Highlight/Syntax",
                true,
                ui,
                "Enable ASS syntax highlighting in edit box",
            );
            opt_bool(
                opts,
                "App/Call Tips",
                true,
                ui,
                "Show ASS override tag calltips",
            );
        }
        PrefPage::Colors => {
            opt_color(
                opts,
                "Colour/Subtitle Grid/Standard",
                Color::rgb(0, 0, 0),
                ui,
                "Grid Standard Text",
            );
            opt_color(
                opts,
                "Colour/Subtitle Grid/Background/Selection",
                Color::rgb(206, 255, 231),
                ui,
                "Grid Selection Background",
            );
            opt_color(
                opts,
                "Colour/Subtitle Grid/Collision",
                Color::rgb(255, 0, 0),
                ui,
                "Grid Collision Highlight",
            );
            opt_color(
                opts,
                "Colour/Subtitle Grid/Background/Comment",
                Color::rgb(216, 222, 245),
                ui,
                "Grid Comment Background",
            );
            opt_color(
                opts,
                "Colour/Audio Display/Line boundary Start",
                Color::rgb(216, 0, 0),
                ui,
                "Audio Start Boundary",
            );
            opt_color(
                opts,
                "Colour/Audio Display/Line boundary End",
                Color::rgb(0, 0, 216),
                ui,
                "Audio End Boundary",
            );
            opt_color(
                opts,
                "Colour/Audio Display/Keyframe",
                Color::rgb(255, 0, 255),
                ui,
                "Audio/Video Keyframe Marker",
            );
        }
        PrefPage::Hotkeys => {
            ui.horizontal(|ui| {
                ui.label(tr("Filter:"));
                ui.text_edit_singleline(&mut state.hotkey_filter);
                if ui.small_button(tr("Clear")).clicked() {
                    state.hotkey_filter.clear();
                }
            });
            ui.separator();

            // Add new hotkey row
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("Context:"));
                egui::ComboBox::from_id_salt("pref_hk_ctx")
                    .selected_text(&state.new_hk_context)
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for c in [
                            "Always",
                            "Default",
                            "Audio",
                            "Video",
                            "Subtitle Grid",
                            "Subtitle Edit Box",
                            "Translation Assistant",
                            "Styling Assistant",
                        ] {
                            ui.selectable_value(&mut state.new_hk_context, c.to_string(), c);
                        }
                    });
                ui.label(tr("Cmd:"));
                ui.add(egui::TextEdit::singleline(&mut state.new_hk_command).desired_width(145.0));
                ui.label(tr("Key:"));
                ui.add(egui::TextEdit::singleline(&mut state.new_hk_key).desired_width(85.0));
                if ui.button(tr("+ Add")).clicked()
                    && !state.new_hk_command.trim().is_empty()
                    && !state.new_hk_key.trim().is_empty()
                {
                    state.staged_hotkeys.insert(Combo::new(
                        state.new_hk_context.trim(),
                        state.new_hk_command.trim(),
                        state.new_hk_key.trim(),
                    ));
                }
            });

            ui.separator();
            let filter_lower = state.hotkey_filter.to_ascii_lowercase();
            let combos: Vec<Combo> = state.staged_hotkeys.combos().to_vec();
            let mut to_remove: Option<(String, String, String)> = None;

            for combo in &combos {
                if !filter_lower.is_empty()
                    && !combo
                        .cmd_name()
                        .to_ascii_lowercase()
                        .contains(&filter_lower)
                    && !combo.key_str().to_ascii_lowercase().contains(&filter_lower)
                    && !combo.context().to_ascii_lowercase().contains(&filter_lower)
                {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("[{}]", combo.context()))
                            .monospace()
                            .small()
                            .color(Color32::GRAY),
                    );
                    ui.label(RichText::new(combo.key_str()).strong().monospace());
                    let known = registry.get(combo.cmd_name()).is_some();
                    ui.label(RichText::new(combo.cmd_name()).color(if known {
                        ui.visuals().text_color()
                    } else {
                        Color32::from_rgb(240, 140, 80)
                    }));
                    if ui.small_button("×").clicked() {
                        to_remove = Some((
                            combo.context().to_string(),
                            combo.cmd_name().to_string(),
                            combo.key_str().to_string(),
                        ));
                    }
                });
            }

            if let Some((c, cmd, key)) = to_remove {
                state.staged_hotkeys.remove(&c, &cmd, &key);
            }
        }
        PrefPage::Backup => {
            opt_bool(opts, "App/Auto/Save", true, ui, "Enable periodic autosave");
            opt_int(
                opts,
                "App/Auto/Save Every Seconds",
                60,
                10..=3600,
                ui,
                "Autosave interval (seconds):",
            );
            opt_bool(
                opts,
                "App/Auto/Backup",
                true,
                ui,
                "Create autobackup on open",
            );
            opt_string(
                opts,
                "Path/Auto/Save",
                "?user/autosave",
                ui,
                "Autosave directory:",
            );
            opt_string(
                opts,
                "Path/Auto/Backup",
                "?user/autoback",
                ui,
                "Autobackup directory:",
            );
        }
        PrefPage::Automation => {
            opt_string(
                opts,
                "Path/Automation/Base",
                "?data/automation/",
                ui,
                "Base automation path:",
            );
            opt_string(
                opts,
                "Path/Automation/Include",
                "?user/automation/include/|?data/automation/include/",
                ui,
                "Include path:",
            );
            opt_string(
                opts,
                "Path/Automation/Autoload",
                "?user/automation/autoload/|?data/automation/autoload/",
                ui,
                "Autoload path:",
            );
            opt_int(
                opts,
                "Automation/Trace Level",
                3,
                0..=5,
                ui,
                "Lua debug trace level (0-5):",
            );
        }
        PrefPage::AdvancedAudio => {
            opt_string(
                opts,
                "Audio/Colour Schemes/Waveform",
                "Green",
                ui,
                "Waveform color scheme:",
            );
            opt_string(
                opts,
                "Audio/Colour Schemes/Spectrum",
                "Icy Blue",
                ui,
                "Spectrum color scheme:",
            );
            opt_int(
                opts,
                "Audio/Spectrum/Quality",
                1,
                0..=5,
                ui,
                "Spectrum FFT quality (0..5):",
            );
            opt_int(
                opts,
                "Audio/Cache/HD/Max Size",
                512,
                32..=8192,
                ui,
                "Audio cache size (MB):",
            );
            opt_bool(
                opts,
                "Audio/Medusa Timing Hotkeys",
                false,
                ui,
                "Enable Medusa timing hotkeys",
            );
        }
        PrefPage::AdvancedVideo => {
            opt_int(
                opts,
                "Provider/Video/Cache/Size",
                256,
                16..=4096,
                ui,
                "Video frame LRU cache budget (MB):",
            );
            opt_bool(
                opts,
                "Video/HDR/Tonemap",
                true,
                ui,
                "Enable 16-bit HDR10/HLG CPU tonemapping",
            );
            opt_bool(
                opts,
                "Video/HDR/Preview Cap 1080p",
                true,
                ui,
                "Cap 4K HDR preview resolution to 1920x1080",
            );
            let index = opts.get_int("Video/Default Zoom").unwrap_or(7);
            let mut percent = (index + 1) as f64 * 12.5;
            ui.horizontal(|ui| {
                ui.label(tr("Default video zoom (%):"));
                if ui
                    .add(
                        egui::DragValue::new(&mut percent)
                            .range(12.5..=800.0)
                            .speed(12.5),
                    )
                    .changed()
                {
                    opts.insert(
                        "Video/Default Zoom",
                        OptionValue::Int((percent / 12.5).round() as i64 - 1),
                    );
                }
            });
        }
    }
}
