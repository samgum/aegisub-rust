//! Export filter pipeline (`AssExportFilter`, `AssExportFilterRegistry`, `AssFixStylesFilter`,
//! `AssTransformFramerateFilter`, and `AssExporter`).
//!
//! Faithful port of `src/ass_export_filter.cpp`, `src/ass_exporter.cpp`,
//! `src/export_fixstyle.cpp`, and `src/export_framerate.cpp`.

use std::collections::HashSet;

use aegisub_core::time::Time;
use aegisub_core::vfr::{Framerate, TimeMode};

use crate::file::AssFile;
use crate::override_tag::{AssDialogueBlock, AssParameterClass, VariableDataType};
use crate::{Error, Result};

/// Trait implemented by ASS export filters.
pub trait AssExportFilter: Send + Sync {
    /// Human-readable filter name.
    fn name(&self) -> &str;
    /// Short description of what this filter does.
    fn description(&self) -> &str;
    /// Execution priority (higher priority runs earlier; e.g. `1000` before `-5000`).
    fn priority(&self) -> i32;
    /// Transform the subtitle file in place.
    fn process_subs(&mut self, subs: &mut AssFile) -> Result<()>;
}

struct RegisteredFilter {
    registered_name: String,
    filter: Box<dyn AssExportFilter>,
}

/// Priority-sorted registry of export filters with automatic duplicate-name disambiguation.
///
/// Matches upstream `AssExportFilterChain`.
#[derive(Default)]
pub struct AssExportFilterRegistry {
    filters: Vec<RegisteredFilter>,
}

impl AssExportFilterRegistry {
    /// Create an empty filter registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a registry pre-populated with the built-in export filters
    /// (`AssTransformFramerateFilter` and `AssFixStylesFilter`).
    pub fn with_builtins() -> Self {
        let mut reg = Self::new();
        reg.register(Box::new(AssFixStylesFilter::new()));
        reg.register(Box::new(AssTransformFramerateFilter::default()));
        reg
    }

    /// Register a filter, disambiguating duplicate names as `"Name (1)"`, `"Name (2)"`, etc.,
    /// and inserting in descending priority order (higher priority first, preserving registration
    /// order for equal priorities).
    ///
    /// Returns the final registered name.
    pub fn register(&mut self, filter: Box<dyn AssExportFilter>) -> String {
        let base_name = filter.name().to_string();
        let mut unique_name = base_name.clone();
        let mut copy_idx = 1usize;
        while self.filters.iter().any(|f| f.registered_name == unique_name) {
            unique_name = format!("{base_name} ({copy_idx})");
            copy_idx += 1;
        }

        let priority = filter.priority();
        let insert_pos = self
            .filters
            .iter()
            .position(|existing| existing.filter.priority() < priority)
            .unwrap_or(self.filters.len());

        self.filters.insert(
            insert_pos,
            RegisteredFilter {
                registered_name: unique_name.clone(),
                filter,
            },
        );
        unique_name
    }

    /// Look up a registered filter by its registered name.
    pub fn get(&self, name: &str) -> Option<&dyn AssExportFilter> {
        self.filters
            .iter()
            .find(|f| f.registered_name == name)
            .map(|f| f.filter.as_ref())
    }

    /// Look up a registered filter mutably by its registered name.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut (dyn AssExportFilter + 'static)> {
        self.filters
            .iter_mut()
            .find(|f| f.registered_name == name)
            .map(|f| f.filter.as_mut())
    }

    /// Return all registered filter names in priority order (highest priority first).
    pub fn filter_names(&self) -> Vec<&str> {
        self.filters
            .iter()
            .map(|f| f.registered_name.as_str())
            .collect()
    }

    /// Look up the description of a registered filter.
    pub fn description(&self, name: &str) -> Option<&str> {
        self.get(name).map(|f| f.description())
    }

    /// Remove all registered filters.
    pub fn clear(&mut self) {
        self.filters.clear();
    }

    /// Number of registered filters.
    #[inline]
    pub fn len(&self) -> usize {
        self.filters.len()
    }

    /// Whether the registry has no filters.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.filters.is_empty()
    }
}

/// Built-in export filter (priority `-5000`) that replaces any dialogue line style not
/// defined in `[V4+ Styles]` with `"Default"`.
///
/// Faithful port of `src/export_fixstyle.cpp`.
#[derive(Debug, Default, Clone)]
pub struct AssFixStylesFilter;

impl AssFixStylesFilter {
    pub const PRIORITY: i32 = -5000;

    pub fn new() -> Self {
        Self
    }
}

impl AssExportFilter for AssFixStylesFilter {
    fn name(&self) -> &str {
        "Fix Styles"
    }

    fn description(&self) -> &str {
        "Fixes styles by replacing any style that isn't available on file with Default."
    }

    fn priority(&self) -> i32 {
        Self::PRIORITY
    }

    fn process_subs(&mut self, subs: &mut AssFile) -> Result<()> {
        let styles: HashSet<String> = subs
            .get_styles()
            .into_iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();

        for diag in &mut subs.events {
            if !styles.contains(&diag.style.to_ascii_lowercase()) {
                diag.style = "Default".to_string();
            }
        }
        Ok(())
    }
}

/// Truncate a millisecond timestamp down to centisecond precision (matching upstream `trunc_cs`).
#[inline]
fn trunc_cs(time: i32) -> i32 {
    (time / 10) * 10
}

/// Built-in export filter (priority `1000`) that transforms dialogue timestamps and timing-
/// sensitive override tags (`\fad`, `\fade`, `\move`, `\t`, `\k`/`\kf`/`\ko`/`\K`)
/// between two framerates (CFR or VFR).
///
/// Faithful port of `src/export_framerate.cpp`.
#[derive(Debug, Default, Clone)]
pub struct AssTransformFramerateFilter {
    pub input: Framerate,
    pub output: Framerate,
}

impl AssTransformFramerateFilter {
    pub const PRIORITY: i32 = 1000;

    /// Create a framerate transformation filter from `input` to `output`.
    pub fn new(input: Framerate, output: Framerate) -> Self {
        Self { input, output }
    }

    /// Convert a millisecond timestamp via exact fractional frame interpolation from `output`
    /// frame domain into `input` time domain (matching upstream `ConvertTime`).
    pub fn convert_time(&self, time: i32) -> i32 {
        let frame = self.output.frame_at_time(time, TimeMode::Exact);
        let frame_start = self.output.time_at_frame(frame, TimeMode::Exact);
        let frame_end = self.output.time_at_frame(frame + 1, TimeMode::Exact);
        let frame_dur = frame_end - frame_start;
        let dist = if frame_dur != 0 {
            (time - frame_start) as f64 / frame_dur as f64
        } else {
            0.0
        };

        let new_start = self.input.time_at_frame(frame, TimeMode::Exact);
        let new_end = self.input.time_at_frame(frame + 1, TimeMode::Exact);
        let new_dur = new_end - new_start;

        (new_start as f64 + new_dur as f64 * dist).round() as i32
    }

    /// Transform all dialogue lines and timing override tags in `subs`.
    pub fn transform_framerate(&self, subs: &mut AssFile) {
        if !self.input.is_loaded() || !self.output.is_loaded() {
            return;
        }

        for cur in &mut subs.events {
            let old_start = cur.start.ms();
            let old_end = cur.end.ms();
            let new_start = trunc_cs(self.convert_time(old_start));
            let new_end = trunc_cs(self.convert_time(old_end) + 9);

            let mut old_k: i32 = 0;
            let mut new_k: i32 = 0;

            let mut blocks = cur.parse_tags();
            for block in &mut blocks {
                if let AssDialogueBlock::Override(ref mut ovr) = block {
                    ovr.process_parameters(&mut |_tag_name, param| {
                        let ty = param.param_type();
                        if ty != VariableDataType::Int && ty != VariableDataType::Float {
                            return;
                        }
                        let par_val = param.get_int(0);
                        match param.classification {
                            AssParameterClass::RelativeTimeStart => {
                                let mut value =
                                    self.convert_time(trunc_cs(old_start) + par_val) - new_start;
                                // An end time of 0 means line end in ASS, so never convert non-zero to 0
                                if value == 0 && par_val != 0 {
                                    value = 1;
                                }
                                param.set_int(value);
                            }
                            AssParameterClass::RelativeTimeEnd => {
                                let value =
                                    new_end - self.convert_time(trunc_cs(old_end) - par_val);
                                param.set_int(value);
                            }
                            AssParameterClass::Karaoke => {
                                let start_cs = old_start / 10 + old_k + par_val;
                                let value =
                                    (self.convert_time(start_cs * 10) - new_start) / 10 - new_k;
                                old_k += par_val;
                                new_k += value;
                                param.set_int(value);
                            }
                            _ => {}
                        }
                    });
                }
            }

            cur.start = Time::new(new_start);
            cur.end = Time::new(new_end);
            cur.update_text(&blocks);
        }
    }
}

impl AssExportFilter for AssTransformFramerateFilter {
    fn name(&self) -> &str {
        "Transform Framerate"
    }

    fn description(&self) -> &str {
        "Transform subtitle times, including those in override tags, from an input framerate to an output framerate."
    }

    fn priority(&self) -> i32 {
        Self::PRIORITY
    }

    fn process_subs(&mut self, subs: &mut AssFile) -> Result<()> {
        self.transform_framerate(subs);
        Ok(())
    }
}

/// High-level export orchestrator that clones an [`AssFile`] and runs a selected chain of
/// registered export filters.
///
/// Faithful port of `src/ass_exporter.cpp`.
pub struct AssExporter {
    registry: AssExportFilterRegistry,
    selected_filters: Vec<String>,
}

impl Default for AssExporter {
    fn default() -> Self {
        Self::new(AssExportFilterRegistry::with_builtins())
    }
}

impl AssExporter {
    /// Create a new `AssExporter` backed by `registry`.
    pub fn new(registry: AssExportFilterRegistry) -> Self {
        Self {
            registry,
            selected_filters: Vec::new(),
        }
    }

    /// Borrow the underlying filter registry.
    pub fn registry(&self) -> &AssExportFilterRegistry {
        &self.registry
    }

    /// Mutably borrow the underlying filter registry.
    pub fn registry_mut(&mut self) -> &mut AssExportFilterRegistry {
        &mut self.registry
    }

    /// Add a registered filter by name to the active export chain.
    pub fn add_filter(&mut self, name: &str) -> Result<()> {
        if self.registry.get(name).is_none() {
            return Err(Error::ExportFilter(format!("Filter not found: {name}")));
        }
        self.selected_filters.push(name.to_string());
        Ok(())
    }

    /// Clear all selected filters from the active export chain.
    pub fn clear_selected_filters(&mut self) {
        self.selected_filters.clear();
    }

    /// Return all available filter names from the registry in priority order.
    pub fn get_all_filter_names(&self) -> Vec<&str> {
        self.registry.filter_names()
    }

    /// Return the description of a registered filter.
    pub fn get_description(&self, name: &str) -> Result<&str> {
        self.registry
            .description(name)
            .ok_or_else(|| Error::ExportFilter(format!("Filter not found: {name}")))
    }

    /// Clone `source`, run all selected filters in sequence, and return the exported `AssFile`.
    pub fn export(&mut self, source: &AssFile) -> Result<AssFile> {
        let mut subs = source.clone();
        for filter_name in &self.selected_filters {
            let filter = self
                .registry
                .get_mut(filter_name)
                .ok_or_else(|| Error::ExportFilter(format!("Filter not found: {filter_name}")))?;
            filter.process_subs(&mut subs)?;
        }
        Ok(subs)
    }

    /// Export `source` through the active filter chain and serialize to clean ASS text
    /// (without `[Aegisub Project Garbage]` or `[Aegisub Extradata]`).
    pub fn export_to_ass_string(&mut self, source: &AssFile) -> Result<String> {
        let exported = self.export(source)?;
        Ok(exported.to_ass_string(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dialogue::AssDialogue;

    #[test]
    fn registry_priority_sorting_and_duplicate_disambiguation() {
        let mut reg = AssExportFilterRegistry::new();
        let n1 = reg.register(Box::new(AssFixStylesFilter::new()));
        let n2 = reg.register(Box::new(AssTransformFramerateFilter::default()));
        let n3 = reg.register(Box::new(AssFixStylesFilter::new()));
        let n4 = reg.register(Box::new(AssFixStylesFilter::new()));

        assert_eq!(n1, "Fix Styles");
        assert_eq!(n2, "Transform Framerate");
        assert_eq!(n3, "Fix Styles (1)");
        assert_eq!(n4, "Fix Styles (2)");

        // Priority 1000 must come before -5000
        assert_eq!(
            reg.filter_names(),
            vec![
                "Transform Framerate",
                "Fix Styles",
                "Fix Styles (1)",
                "Fix Styles (2)"
            ]
        );
    }

    #[test]
    fn fix_styles_replaces_unknown_styles_with_default() {
        let mut file = AssFile::new();
        file.load_default(false);

        let mut d1 = AssDialogue::new();
        d1.style = "default".into(); // case-insensitive match -> preserved
        let mut d2 = AssDialogue::new();
        d2.style = "MissingStyle".into(); // missing -> replaced with "Default"
        file.events.push(d1);
        file.events.push(d2);

        let mut exporter = AssExporter::default();
        exporter.add_filter("Fix Styles").unwrap();
        let exported = exporter.export(&file).unwrap();

        assert_eq!(exported.events[0].style, "default");
        assert_eq!(exported.events[1].style, "Default");
    }

    #[test]
    fn transform_framerate_2x_speedup_with_fad_t_and_karaoke() {
        // Output is 24 fps, Input is 48 fps -> each frame takes half the time -> times halve!
        let input = Framerate::from_fps(48.0).unwrap();
        let output = Framerate::from_fps(24.0).unwrap();

        let mut file = AssFile::new();
        file.load_default(false);

        let mut d = AssDialogue::new();
        d.start = Time::new(2000);
        d.end = Time::new(6000);
        d.text = r"{\fad(400,600)\t(200,800,\fscx120)\k100}Hi {\k100}there".to_string();
        file.events.push(d);

        let mut filter = AssTransformFramerateFilter::new(input, output);
        filter.process_subs(&mut file).unwrap();

        let ev = &file.events[0];
        assert_eq!(ev.start.ms(), 1000);
        assert_eq!(ev.end.ms(), 3000);
        // \fad(400,600) -> \fad(200,300), \t(200,800,...) -> \t(100,400,...), \k100 \k100 -> \k50 \k50
        assert_eq!(
            ev.text,
            r"{\fad(200,300)\t(100,400,\fscx120)\k50}Hi {\k50}there"
        );
    }

    #[test]
    fn transform_framerate_nonzero_relative_time_never_becomes_zero() {
        // Extreme speedup: 1000 fps input vs 1 fps output
        let input = Framerate::from_fps(1000.0).unwrap();
        let output = Framerate::from_fps(1.0).unwrap();

        let mut file = AssFile::new();
        file.load_default(false);

        let mut d = AssDialogue::new();
        d.start = Time::new(0);
        d.end = Time::new(5000);
        d.text = r"{\t(1,5,\alpha&HFF&)}text".to_string();
        file.events.push(d);

        let mut filter = AssTransformFramerateFilter::new(input, output);
        filter.process_subs(&mut file).unwrap();

        // Both t1=1 and t2=5 map to 0 ms, so they must be clamped to 1 (never 0)
        assert!(file.events[0].text.contains(r"\t(1,1,"));
    }
}
