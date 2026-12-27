//! Script management and ASS/Lua export filters for the standard dialogs.
use super::{tr, AppContext, AssFile, CommandRegistry, StandardDialogsState};
use aegisub_ass::AssTransformFramerateFilter;
use aegisub_automation::{
    deserialize_config, serialize_config, ConfigControlKind, ConfigDialogSpec, ManagedFilterRef,
};
use aegisub_core::{inline_string_encode, Framerate};
use egui::{Color32, RichText, ScrollArea, Ui};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

enum ScriptAction {
    Run(String),
    Add(PathBuf),
    Reload(bool, usize),
    Remove(usize),
    ReloadAll,
}

pub(super) fn show_automation_dialog(
    egui_ctx: &egui::Context,
    ctx: &mut AppContext,
    registry: &mut CommandRegistry,
    st: &mut StandardDialogsState,
) {
    if !st.automation_open {
        return;
    }
    let mut open = true;
    let mut action = None;
    egui::Window::new(tr("Automation Manager"))
        .open(&mut open)
        .default_size([650.0, 490.0])
        .show(egui_ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut st.automation_script_path)
                        .hint_text("*.lua / *.moon")
                        .desired_width((ui.available_width() - 295.0).max(155.0)),
                );
                #[cfg(feature = "desktop")]
                if ui.button(tr("Browse...")).clicked() {
                    if let Some(path) = super::native_open_file(
                        &tr("Add Script"),
                        "Lua / MoonScript",
                        &["lua", "moon"],
                    ) {
                        st.automation_script_path = path.to_string_lossy().into_owned();
                    }
                }
                let path = st.automation_script_path.trim();
                if ui
                    .add_enabled(!path.is_empty(), egui::Button::new(tr("Add")))
                    .clicked()
                {
                    action = Some(ScriptAction::Add(PathBuf::from(path)));
                }
                if ui.button(tr("Reload All")).clicked() {
                    action = Some(ScriptAction::ReloadAll);
                }
            });
            ui.separator();
            if !st.automation_status.is_empty() {
                ui.label(&st.automation_status);
            }
            ScrollArea::vertical().show(ui, |ui| {
                ui.strong(tr("Loaded Scripts:"));
                for (auto, scripts) in [
                    (true, ctx.automation.autoload.scripts()),
                    (false, ctx.automation.local.scripts()),
                ] {
                    for (idx, script) in scripts.iter().enumerate() {
                        let info = script.info();
                        ui.push_id((auto, idx), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.weak(tr(if auto { "Autoload" } else { "Local" }));
                                if ui.small_button(tr("Reload")).clicked() {
                                    action = Some(ScriptAction::Reload(auto, idx));
                                }
                                if !auto && ui.small_button(tr("Remove")).clicked() {
                                    action = Some(ScriptAction::Remove(idx));
                                }
                                ui.label(&info.name).on_hover_text(format!(
                                    "{}   {}\n{}\n{}",
                                    info.author,
                                    info.version,
                                    info.description,
                                    info.filename.display()
                                ));
                                ui.weak(
                                    info.filename
                                        .file_name()
                                        .unwrap_or_default()
                                        .to_string_lossy()
                                        .into_owned(),
                                );
                            });
                            if let Some(error) = &info.error {
                                ui.colored_label(Color32::LIGHT_RED, error);
                            }
                        });
                    }
                }
                ui.separator();
                ui.strong(tr("Registered Macros:"));
                for command in registry.lua_macro_names() {
                    if let Some(cmd) = registry.get(command) {
                        ui.horizontal_wrapped(|ui| {
                            let enabled = registry.validate(command, ctx);
                            if ui
                                .add_enabled(enabled, egui::Button::new(tr("Run")).small())
                                .clicked()
                            {
                                action = Some(ScriptAction::Run(command.clone()));
                            }
                            ui.label(cmd.display_name(ctx));
                            ui.label(RichText::new(cmd.help(ctx)).small().weak());
                        });
                    }
                }
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.strong(tr("Export Filters:"));
                    if ui.button(tr("Export...")).clicked() {
                        st.export_open = true;
                        st.export_chain = None;
                    }
                });
                for filter in ctx.automation.all_filters() {
                    ui.label(filter.feature.name)
                        .on_hover_text(filter.feature.description);
                }
            });
        });
    if let Some(action) = action {
        st.automation_status = manage_script(ctx, registry, action);
        st.export_chain = None;
    }
    st.automation_open = open;
}

fn manage_script(
    ctx: &mut AppContext,
    registry: &mut CommandRegistry,
    action: ScriptAction,
) -> String {
    match action {
        ScriptAction::Run(command) => {
            if !registry.validate(&command, ctx) {
                return tr("Macro is unavailable for this selection.");
            }
            return match registry.execute(&command, ctx) {
                Ok(()) => ctx.status_message.clone(),
                Err(error) => error.to_string(),
            };
        }
        ScriptAction::Add(path) => {
            if !path.is_file()
                || !path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("lua") || ext.eq_ignore_ascii_case("moon")
                    })
            {
                return tr("Choose an existing Lua or MoonScript file.");
            }
            if let Some(index) = ctx.automation.local.scripts().iter().position(|script| {
                let current = &script.info().filename;
                current == &path
                    || path
                        .canonicalize()
                        .is_ok_and(|p| current.canonicalize().is_ok_and(|s| s == p))
            }) {
                ctx.automation.reload_script(false, index);
            } else {
                ctx.automation.add_local_script(path);
            }
        }
        ScriptAction::Remove(index) => {
            ctx.automation.remove_local_script(index);
        }
        ScriptAction::Reload(auto, index) => {
            ctx.automation.reload_script(auto, index);
        }
        ScriptAction::ReloadAll => {
            ctx.automation.reload_autoload();
            ctx.automation.local.reload_all();
        }
    }
    let count = registry.register_lua_macros(&ctx.automation);
    let failures = ctx
        .automation
        .all_scripts()
        .iter()
        .filter(|s| !s.is_loaded())
        .count();
    format!(
        "{} {count}   {} {failures}",
        tr("Registered Macros:"),
        tr("Load errors:")
    )
}

struct Filter {
    name: String,
    description: String,
    priority: i32,
    lua: Option<ManagedFilterRef>,
    config: Result<Option<ConfigDialogSpec>, String>,
}

pub(super) struct ExportChain {
    filters: Vec<Filter>,
    input_fps: f64,
    output_fps: f64,
    use_vfr: bool,
    reverse: bool,
}

pub(super) fn open_export(ctx: &AppContext, st: &mut StandardDialogsState) {
    let properties = &ctx.subs.file().properties;
    let mut filters = Vec::new();
    for name in ctx.export_filters.filter_names() {
        if let Some(filter) = ctx.export_filters.get(name) {
            filters.push(Filter {
                name: name.to_string(),
                description: filter.description().to_string(),
                priority: filter.priority(),
                lua: None,
                config: Ok(None),
            });
        }
    }
    for reference in ctx.automation.all_filters() {
        let base = &reference.feature.name;
        let mut name = base.clone();
        let mut duplicate = 0;
        while filters.iter().any(|f| f.name == name) {
            duplicate += 1;
            name = format!("{base} ({duplicate})");
        }
        let mut config = if reference.feature.has_config_dialog {
            ctx.automation
                .filter_config_dialog(
                    &reference,
                    ctx.subs.file(),
                    &HashMap::new(),
                    ctx.make_automation_host(),
                )
                .map_err(|err| err.to_string())
        } else {
            Ok(None)
        };
        if let (Ok(Some(dialog)), Some(settings)) = (
            &mut config,
            properties
                .automation_settings
                .get(&inline_string_encode(&name)),
        ) {
            deserialize_config(&mut dialog.controls, settings);
        }
        filters.push(Filter {
            name,
            description: reference.feature.description.clone(),
            priority: reference.feature.priority,
            lua: Some(reference),
            config,
        });
    }
    filters.sort_by_key(|filter| std::cmp::Reverse(filter.priority));
    st.export_selected_filters.clear();
    let mut selected_order = 0;
    for name in properties.export_filters.split('|') {
        if let Some(idx) = filters.iter().position(|filter| filter.name == name) {
            if st.export_selected_filters.insert(name.to_string()) {
                filters[selected_order..=idx].rotate_right(1);
                selected_order += 1;
            }
        }
    }
    let fps = ctx.active_framerate();
    st.export_encoding = match properties.export_encoding.as_str() {
        "" | "Unicode (UTF-8)" => "UTF-8".to_string(),
        other => other.to_string(),
    };
    st.export_chain = Some(ExportChain {
        filters,
        input_fps: fps.fps(),
        output_fps: fps.fps(),
        use_vfr: fps.is_vfr(),
        reverse: false,
    });
}

impl ExportChain {
    pub(super) fn show(&mut self, ui: &mut Ui, ctx: &AppContext, selected: &mut BTreeSet<String>) {
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("Export Filters:"));
            if ui.small_button(tr("Select All")).clicked() {
                selected.extend(self.filters.iter().map(|f| f.name.clone()));
            }
            if ui.small_button(tr("Select None")).clicked() {
                selected.clear();
            }
        });
        let mut swap = None;
        let count = self.filters.len();
        for (idx, filter) in self.filters.iter_mut().enumerate() {
            ui.push_id(&filter.name, |ui| {
                let mut checked = selected.contains(&filter.name);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(idx > 0, egui::Button::new("↑").small())
                        .on_hover_text(tr("Move Up"))
                        .clicked()
                    {
                        swap = Some((idx, idx - 1));
                    }
                    if ui
                        .add_enabled(idx + 1 < count, egui::Button::new("↓").small())
                        .on_hover_text(tr("Move Down"))
                        .clicked()
                    {
                        swap = Some((idx, idx + 1));
                    }
                    if ui
                        .checkbox(&mut checked, tr(&filter.name))
                        .on_hover_text(&filter.description)
                        .changed()
                    {
                        if checked {
                            selected.insert(filter.name.clone());
                        } else {
                            selected.remove(&filter.name);
                        }
                    }
                    if let Some(reference) = &filter.lua {
                        ui.weak(&reference.script_name);
                    }
                });
                if !checked {
                    return;
                }
                if filter.name == "Transform Framerate" && filter.lua.is_none() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Input FPS"));
                        ui.add(
                            egui::DragValue::new(&mut self.input_fps)
                                .speed(0.001)
                                .range(0.001..=1000.0),
                        );
                        if ui
                            .add_enabled(ctx.video.is_loaded(), egui::Button::new(tr("From video")))
                            .clicked()
                        {
                            self.input_fps = ctx.video.timecodes().fps();
                        }
                        ui.label(tr("Output FPS"));
                        ui.add_enabled(
                            !self.use_vfr,
                            egui::DragValue::new(&mut self.output_fps)
                                .speed(0.001)
                                .range(0.001..=1000.0),
                        );
                        if ctx.timecodes.as_ref().is_some_and(Framerate::is_vfr)
                            || ctx.video.timecodes().is_vfr()
                        {
                            ui.checkbox(&mut self.use_vfr, tr("Variable"));
                        }
                        ui.checkbox(&mut self.reverse, tr("Reverse"));
                    });
                }
                match &mut filter.config {
                    Ok(Some(spec)) => show_config(ui, spec),
                    Err(error) => {
                        ui.colored_label(Color32::LIGHT_RED, error.as_str());
                    }
                    _ => {}
                }
            });
        }
        if let Some((from, to)) = swap {
            self.filters.swap(from, to);
        }
    }

    pub(super) fn store(&self, ctx: &mut AppContext, selected: &BTreeSet<String>, encoding: &str) {
        let properties = &mut ctx.subs.file_mut().properties;
        properties.export_filters = self
            .filters
            .iter()
            .filter(|f| selected.contains(&f.name))
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join("|");
        properties.export_encoding = encoding.to_string();
        for filter in &self.filters {
            if selected.contains(&filter.name) {
                if let Ok(Some(spec)) = &filter.config {
                    properties.automation_settings.insert(
                        inline_string_encode(&filter.name),
                        serialize_config(&spec.controls),
                    );
                }
            }
        }
    }

    pub(super) fn apply(
        &self,
        ctx: &mut AppContext,
        selected: &BTreeSet<String>,
    ) -> Result<AssFile, String> {
        let mut file = ctx.subs.file().clone();
        for filter in &self.filters {
            if !selected.contains(&filter.name) {
                continue;
            }
            if let Some(reference) = &filter.lua {
                let values = filter
                    .config
                    .as_ref()
                    .map_err(Clone::clone)?
                    .as_ref()
                    .map(|dialog| dialog.default_response().values)
                    .unwrap_or_default();
                let ok = ctx
                    .automation
                    .run_filter(reference, &mut file, &values, ctx.make_automation_host())
                    .map_err(|err| format!("{}: {err}", filter.name))?;
                if !ok {
                    return Err(format!("{} · {}", filter.name, tr("Cancelled")));
                }
            } else if filter.name == "Transform Framerate" {
                let mut input = Framerate::from_fps(self.input_fps).map_err(|e| e.to_string())?;
                let mut output = if self.use_vfr {
                    ctx.active_framerate()
                } else {
                    Framerate::from_fps(self.output_fps).map_err(|e| e.to_string())?
                };
                if self.reverse {
                    std::mem::swap(&mut input, &mut output);
                }
                AssTransformFramerateFilter::new(input, output).transform_framerate(&mut file);
            } else {
                let native = ctx
                    .export_filters
                    .get_mut(&filter.name)
                    .ok_or_else(|| filter.name.clone())?;
                native.process_subs(&mut file).map_err(|e| e.to_string())?;
            }
        }
        Ok(file)
    }
}

fn show_config(ui: &mut Ui, spec: &mut ConfigDialogSpec) {
    use ConfigControlKind::*;
    let mut controls: Vec<_> = spec.controls.iter_mut().collect();
    controls.sort_by_key(|c| (c.y, c.x));
    for (index, control) in controls.into_iter().enumerate() {
        ui.push_id(index, |ui| {
            ui.horizontal_wrapped(|ui| {
                if !control.name.is_empty()
                    && !matches!(&control.kind, Checkbox { .. } | Label { .. })
                {
                    ui.label(&control.name).on_hover_text(&control.hint);
                }
                match &mut control.kind {
                    Label { label } => {
                        ui.label(label.as_str());
                    }
                    Edit { text } | Alpha { value: text } => {
                        ui.text_edit_singleline(text);
                    }
                    Textbox { text } => {
                        ui.text_edit_multiline(text);
                    }
                    IntEdit { value, min, max } => {
                        ui.add(egui::DragValue::new(value).range(*min..=*max));
                    }
                    FloatEdit {
                        value,
                        min,
                        max,
                        step,
                    } => {
                        ui.add(
                            egui::DragValue::new(value)
                                .range(*min..=*max)
                                .speed(if *step > 0.0 { *step } else { 0.01 }),
                        );
                    }
                    Dropdown { items, value } => {
                        egui::ComboBox::from_id_salt("options")
                            .selected_text(value.as_str())
                            .show_ui(ui, |ui| {
                                for item in items.iter() {
                                    ui.selectable_value(value, item.clone(), item);
                                }
                            });
                    }
                    Checkbox { label, value } => {
                        ui.checkbox(value, label.as_str());
                    }
                    Color { value } | ColorAlpha { value } => {
                        let mut color = aegisub_core::Color::parse(value).unwrap_or_default();
                        let mut rgb = [color.r, color.g, color.b];
                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                            [color.r, color.g, color.b] = rgb;
                            *value = color.hex_formatted(value.len() == 9);
                        }
                        ui.text_edit_singleline(value);
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_manager_deduplicates_reloads_and_unregisters_local_scripts() {
        let mut ctx = AppContext::new_headless();
        let mut registry = CommandRegistry::with_builtins();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/automation/hello-world.lua");
        let command = "automation/lua/hello-world/Hello";
        for action in [
            ScriptAction::Add(path.clone()),
            ScriptAction::Add(path),
            ScriptAction::Reload(false, 0),
        ] {
            manage_script(&mut ctx, &mut registry, action);
            assert_eq!(ctx.automation.local.scripts().len(), 1);
            assert!(registry.get(command).is_some());
        }
        manage_script(&mut ctx, &mut registry, ScriptAction::Remove(0));
        assert!(registry.get(command).is_none());
    }

    #[test]
    fn filters_apply_in_selected_order_on_a_copy_and_round_trip_settings() {
        let mut ctx = AppContext::new_headless();
        let mut state = StandardDialogsState::default();
        ctx.automation.add_local_script_source(
            "test.lua",
            r#"
            local function config()
                return {{class="edit", name="prefix", value="Prefix"}}
            end
            aegisub.register_filter("Inject", "", 1, function(subs, opts)
                local row = subs[#subs]
                row.text = opts.prefix .. row.text
                subs[#subs] = row
            end, config)
            aegisub.register_filter("Inject", "", 0, function(subs)
                local row = subs[#subs]
                row.text = row.text .. "!"
                subs[#subs] = row
            end)
            aegisub.register_filter("Stop", "", 0, function() aegisub.cancel() end)
        "#,
        );
        ctx.subs.file_mut().events[0].text = "字".into();
        open_export(&ctx, &mut state);
        let mut chain = state.export_chain.take().unwrap();
        let config = chain
            .filters
            .iter_mut()
            .find(|f| f.name == "Inject")
            .unwrap()
            .config
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap();
        config.controls[0].kind = ConfigControlKind::Edit {
            text: r"{\i1}{\b1}".into(),
        };
        let selected = BTreeSet::from([
            "Clean Tags".to_string(),
            "Inject".into(),
            "Inject (1)".into(),
        ]);
        let exported = chain.apply(&mut ctx, &selected).unwrap();
        assert_eq!(exported.events[0].text, r"{\i1\b1}字!");
        assert_eq!(ctx.subs.file().events[0].text, "字");
        chain.store(&mut ctx, &selected, "Big5");
        open_export(&ctx, &mut state);
        assert_eq!(state.export_selected_filters, selected);
        assert_eq!(state.export_encoding, "Big5");
        let mut restored = state.export_chain.take().unwrap();
        restored.filters.swap(0, 1);
        let second = restored.apply(&mut ctx, &selected).unwrap();
        assert_eq!(second.events[0].text, r"{\i1}{\b1}字!");
        let mut cancelled = selected;
        cancelled.insert("Stop".into());
        assert!(restored.apply(&mut ctx, &cancelled).is_err());
        assert_eq!(ctx.subs.file().events[0].text, "字");
    }
}
