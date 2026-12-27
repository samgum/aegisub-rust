//! Keep the range and output mode that were selected when the audio job started.
use aegisub_ai::{AlignedLine, TimingOutputMode, TimingTaskMode};
use aegisub_ass::{AssDialogue, CommitType};
use aegisub_commands::AppContext;
use aegisub_core::Time;

#[derive(Clone, Copy)]
pub(super) struct TimingPlan {
    pub revision: i32,
    pub range: (i64, i64),
    pub output: TimingOutputMode,
    pub task: TimingTaskMode,
}

pub(super) fn selection_bounds(ctx: &AppContext, duration: i64) -> Option<(i64, i64)> {
    let mut bounds = (duration, 0i64);
    for &idx in &ctx.selection.selected_indices {
        let line = ctx.subs.file().events.get(idx)?;
        bounds.0 = bounds.0.min(i64::from(line.start.raw_ms()).max(0));
        bounds.1 = bounds.1.max(i64::from(line.end.raw_ms()).min(duration));
    }
    (bounds.0 < bounds.1).then_some(bounds)
}

impl TimingPlan {
    pub(super) fn apply(
        self,
        ctx: &mut AppContext,
        lines: &[AlignedLine],
    ) -> Result<usize, &'static str> {
        if ctx.subs.commit_id() != self.revision {
            return Err("The document changed. Run timing again.");
        }
        let (start, end) = self.range;
        if lines.is_empty()
            || start >= end
            || lines.iter().any(|line| {
                line.start_ms < 0
                    || line.end_ms <= line.start_ms
                    || line.end_ms > i64::from(i32::MAX)
            })
        {
            return Err("Invalid timing result");
        }
        let events = &mut ctx.subs.file_mut().events;
        match self.output {
            TimingOutputMode::UpdateInPlace => {
                let keyed: std::collections::BTreeMap<_, _> =
                    lines.iter().map(|l| (l.source_line_id, l)).collect();
                if keyed.len() != lines.len()
                    || keyed.contains_key(&0)
                    || events
                        .iter()
                        .filter(|e| !e.comment && keyed.contains_key(&i64::from(e.id)))
                        .count()
                        != lines.len()
                {
                    return Err("No matching source lines");
                }
                for ev in events {
                    if let Some(l) = keyed.get(&i64::from(ev.id)) {
                        ev.start = Time::new(l.start_ms as i32);
                        ev.end = Time::new(l.end_ms as i32);
                        if self.task == TimingTaskMode::WordKaraoke && !l.text.is_empty() {
                            ev.text.clone_from(&l.text);
                        }
                    }
                }
            }
            mode => {
                let mut new_lines = Vec::with_capacity(lines.len());
                for l in lines {
                    let mut ev = AssDialogue::new();
                    ev.start = Time::new(l.start_ms as i32);
                    ev.end = Time::new(l.end_ms as i32);
                    ev.text.clone_from(&l.text);
                    new_lines.push(ev);
                }
                match mode {
                    TimingOutputMode::ReplaceAll => *events = new_lines,
                    TimingOutputMode::ReplaceInRange => {
                        // As in dialog_ai_timing.cpp, comments survive and the midpoint limits are inclusive.
                        // Use the input timestamp before ASS display rounding, to preserve sub-centisecond TTML boundaries.
                        events.retain(|ev| {
                            let mid =
                                (i64::from(ev.start.raw_ms()) + i64::from(ev.end.raw_ms())) / 2;
                            ev.comment || !(start..=end).contains(&mid)
                        });
                        let at = events
                            .iter()
                            .position(|ev| i64::from(ev.start.raw_ms()) >= start)
                            .unwrap_or(events.len());
                        events.splice(at..at, new_lines);
                    }
                    TimingOutputMode::Append => events.extend(new_lines),
                    TimingOutputMode::UpdateInPlace => unreachable!(),
                }
            }
        }
        ctx.subs.commit(
            "AI timing",
            CommitType::DIAG_FULL | CommitType::DIAG_ADDREM,
            None,
        );
        ctx.clamp_selection();
        ctx.refresh_original_text();
        ctx.sync_subtitles_provider();
        ctx.sync_audio_timing_from_selection();
        Ok(lines.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> AppContext {
        let mut ctx = AppContext::new_headless();
        let events = &mut ctx.subs.file_mut().events;
        events.clear();
        for (n, mid) in [999, 1000, 1250, 1500, 2000, 2001].into_iter().enumerate() {
            let mut ev = AssDialogue::new();
            ev.text = format!("line {n}");
            ev.start = Time::new(mid - 100);
            ev.end = Time::new(mid + 100);
            ev.comment = n == 2;
            events.push(ev);
        }
        ctx.subs.commit("initial", CommitType::DIAG_FULL, None);
        ctx.selection
            .set_selection([1, 4].into_iter().collect(), Some(1));
        ctx
    }

    #[test]
    fn range_replacement_preserves_comments_and_outside_lines_in_one_undo() {
        let mut ctx = sample();
        assert_eq!(selection_bounds(&ctx, 3000), Some((900, 2100)));
        let plan = TimingPlan {
            revision: ctx.subs.commit_id(),
            range: (1000, 2000),
            output: TimingOutputMode::ReplaceInRange,
            task: TimingTaskMode::SpeechToSubtitles,
        };
        let lines = [AlignedLine {
            source_line_id: 0,
            start_ms: 1000,
            end_ms: 2000,
            text: "新行".into(),
        }];
        assert_eq!(plan.apply(&mut ctx, &lines), Ok(1));
        assert_eq!(
            ctx.subs
                .file()
                .events
                .iter()
                .map(|d| d.text.as_str())
                .collect::<Vec<_>>(),
            ["line 0", "新行", "line 2", "line 5"]
        );
        assert!(ctx.subs.file().events[2].comment);
        assert!(plan.apply(&mut ctx, &lines).is_err());
        assert!(ctx.subs.undo());
        assert_eq!(ctx.subs.file().events.len(), 6);
    }

    #[test]
    fn updating_times_keeps_formatting_and_refuses_unmapped_results() {
        let mut ctx = sample();
        let id = ctx.subs.file().events[1].id;
        let plan = TimingPlan {
            revision: ctx.subs.commit_id(),
            range: (0, 3000),
            output: TimingOutputMode::UpdateInPlace,
            task: TimingTaskMode::LineForcedAlignment,
        };
        let mut result = AlignedLine {
            source_line_id: 0,
            start_ms: 500,
            end_ms: 800,
            text: "stripped".into(),
        };
        assert!(plan.apply(&mut ctx, std::slice::from_ref(&result)).is_err());
        result.source_line_id = i64::from(id);
        plan.apply(&mut ctx, &[result]).unwrap();
        assert_eq!(ctx.subs.file().events[1].start.raw_ms(), 500);
        assert_eq!(ctx.subs.file().events[1].text, "line 1");
    }
}
