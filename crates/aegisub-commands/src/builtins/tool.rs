//! Category `tool` — 30 commands (15 standard Aegisub tools + 15 SGMY Fork v3.5.1 tools).

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::{DialogRequest, TranslationAssistantOp};

pub fn register(reg: &mut CommandRegistry) {
    // 1. tool/lyrics_scroll
    reg_static(
        reg,
        "tool/lyrics_scroll",
        "Music Lyrics Scroll(&L)...",
        "Music Lyrics Scroll",
        "Generate music-player-style scrolling lyric subtitles",
        Some("timing_processor_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::LyricsScroll);
            Ok(())
        },
    );

    // 2. tool/export
    reg_static(
        reg,
        "tool/export",
        "&Export Subtitles...",
        "Export Subtitles",
        "Save a copy of subtitles in a different format or with processing applied to it",
        Some("export_menu"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::Export);
            Ok(())
        },
    );

    // 3. tool/font_collector
    reg_static(
        reg,
        "tool/font_collector",
        "&Fonts Collector...",
        "Fonts Collector",
        "Open fonts collector",
        Some("font_collector_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::FontsCollector);
            Ok(())
        },
    );

    // 4. tool/line/select
    reg_static(
        reg,
        "tool/line/select",
        "S&elect Lines...",
        "Select Lines",
        "Select lines based on defined criteria",
        Some("select_lines_button"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::SelectLines);
            Ok(())
        },
    );

    // 5. tool/resampleres
    reg_static(
        reg,
        "tool/resampleres",
        "&Resample Resolution...",
        "Resample Resolution",
        "Resample subtitles to maintain their current appearance at a different script resolution",
        Some("resample_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.push_dialog(DialogRequest::ResampleResolution);
            Ok(())
        },
    );

    // 6. tool/style/assistant
    reg_static(
        reg,
        "tool/style/assistant",
        "St&yling Assistant...",
        "Styling Assistant",
        "Open styling assistant",
        Some("styling_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.styling_assistant_open = true;
            ctx.push_dialog(DialogRequest::StylingAssistant);
            Ok(())
        },
    );

    // 7. tool/styling_assistant/commit
    reg_static(
        reg,
        "tool/styling_assistant/commit",
        "&Accept changes",
        "Accept changes",
        "Commit changes and move to the next line",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.styling_assistant_open),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::StylingAssistantAction {
                commit_and_next: true,
            });
            Ok(())
        },
    );

    // 8. tool/styling_assistant/preview
    reg_static(
        reg,
        "tool/styling_assistant/preview",
        "&Preview changes",
        "Preview changes",
        "Commit changes and stay on the current line",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.styling_assistant_open),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::StylingAssistantAction {
                commit_and_next: false,
            });
            Ok(())
        },
    );

    // 9. tool/style/manager
    reg_static(
        reg,
        "tool/style/manager",
        "&Styles Manager...",
        "Styles Manager",
        "Open the styles manager",
        Some("style_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::StyleManager);
            Ok(())
        },
    );

    // 10. tool/time/kanji
    reg_static(
        reg,
        "tool/time/kanji",
        "&Kanji Timer...",
        "Kanji Timer",
        "Open the Kanji timer copier",
        Some("kara_timing_copier"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::KanjiTimer);
            Ok(())
        },
    );

    // 11. tool/time/stitch
    reg_static(
        reg,
        "tool/time/stitch",
        "Stitch &Timings...",
        "Stitch Timings",
        "Stitch adjacent subtitle timing gaps",
        Some("shift_times_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::StitchTimings);
            Ok(())
        },
    );

    // 12. tool/style/overlap_check
    reg_static(
        reg,
        "tool/style/overlap_check",
        "Check &Style Overlaps...",
        "Check Style Overlaps",
        "Check overlapping subtitle lines within each style",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::StyleOverlapCheck);
            Ok(())
        },
    );

    // 13. tool/text/cleanup
    reg_static(
        reg,
        "tool/text/cleanup",
        "Subtitle &Text Cleanup...",
        "Subtitle Text Cleanup",
        "Clean Chinese punctuation and consecutive spaces in subtitle text",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::TextCleanup);
            Ok(())
        },
    );

    // 14. tool/text/chinese_convert
    reg_static(
        reg,
        "tool/text/chinese_convert",
        "Chinese &Simplified/Traditional Conversion...",
        "Chinese Simplified/Traditional Conversion",
        "Convert subtitle text between Simplified and Traditional Chinese",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::ChineseConvert);
            Ok(())
        },
    );

    // 15. tool/text/pair_check
    reg_static(
        reg,
        "tool/text/pair_check",
        "Check Paired &Punctuation...",
        "Check Paired Punctuation",
        "Check quotes, brackets and book-title marks for pairing problems",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::PairCheck);
            Ok(())
        },
    );

    // 16. tool/ai/analysis_settings
    reg_static(
        reg,
        "tool/ai/analysis_settings",
        "AI Grammar Analysis &Settings...",
        "AI Grammar Analysis Settings",
        "Configure OpenAI-compatible AI models for grammar analysis and translation",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::AiAnalysisSettings);
            Ok(())
        },
    );

    // 17. tool/ai/translate
    reg_static(
        reg,
        "tool/ai/translate",
        "AI Subtitle &Translation...",
        "AI Subtitle Translation",
        "Batch-translate subtitles or lyrics with OpenAI-compatible or local AI models",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::AiTranslate);
            Ok(())
        },
    );

    // 18. tool/ai/review
    reg_static(
        reg,
        "tool/ai/review",
        "AI Subtitle &Proofread && Polish...",
        "AI Subtitle Proofread & Polish",
        "Proofread and refine subtitle translations with context-aware AI review",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::AiReview);
            Ok(())
        },
    );

    // 19. tool/ai/timing
    reg_static(
        reg,
        "tool/ai/timing",
        "AI Auto-T&iming && Forced Alignment...",
        "AI Auto-Timing & Forced Alignment",
        "Transcribe audio to timed subtitles or force-align text/lyrics with automatic long-movie segmentation",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::AiTiming);
            Ok(())
        },
    );

    // 20. tool/lyrics/lrc_ttml_editor
    reg_static(
        reg,
        "tool/lyrics/lrc_ttml_editor",
        "&LRC / TTML Lyrics Editor...",
        "LRC / TTML Lyrics Editor",
        "Edit, clean, import and export LRC and Apple Music TTML timed lyrics",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::LrcTtmlEditor);
            Ok(())
        },
    );

    // 21. tool/control_bridge
    reg_static(
        reg,
        "tool/control_bridge",
        "Local Control &Bridge (CLI / MCP)...",
        "Local Control Bridge (CLI / MCP)",
        "Manage the loopback API bridge for aegisub-cli and AI MCP agents",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::ControlBridge);
            Ok(())
        },
    );

    // 22. tool/text/furigana
    reg_static(
        reg,
        "tool/text/furigana",
        "Japanese &Furigana Annotation...",
        "Japanese Furigana Annotation",
        "Add editable furigana annotations above or below Japanese kanji",
        None,
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::Furigana);
            Ok(())
        },
    );

    // 23. tool/time/fix_common_errors
    reg_static(
        reg,
        "tool/time/fix_common_errors",
        "Fix &Common Errors...",
        "Fix Common Errors",
        "Batch-fix overlapping times, short gaps, short/long durations, empty lines and trailing whitespace (modeled on Subtitle Edit)",
        Some("timing_processor_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::FixCommonErrors);
            Ok(())
        },
    );

    // 24. tool/time/postprocess
    reg_static(
        reg,
        "tool/time/postprocess",
        "&Timing Post-Processor...",
        "Timing Post-Processor",
        "Post-process the subtitle timing to add lead-ins and lead-outs, snap timing to scene changes, etc.",
        Some("timing_processor_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::TimingPostProcessor);
            Ok(())
        },
    );

    // 25. tool/translation_assistant
    reg_static(
        reg,
        "tool/translation_assistant",
        "&Translation Assistant...",
        "Translation Assistant",
        "Open translation assistant",
        Some("translation_toolbutton"),
        CommandFlags::NORMAL,
        None,
        None,
        |ctx| {
            ctx.video.stop();
            ctx.translation_assistant_open = true;
            ctx.push_dialog(DialogRequest::TranslationAssistant);
            Ok(())
        },
    );

    // 26. tool/translation_assistant/commit
    reg_static(
        reg,
        "tool/translation_assistant/commit",
        "&Accept changes",
        "Accept changes",
        "Commit changes and move to the next line",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.translation_assistant_open),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::TranslationAssistantAction(
                TranslationAssistantOp::CommitNext,
            ));
            Ok(())
        },
    );

    // 27. tool/translation_assistant/preview
    reg_static(
        reg,
        "tool/translation_assistant/preview",
        "&Preview changes",
        "Preview changes",
        "Commit changes and stay on the current line",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.translation_assistant_open),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::TranslationAssistantAction(
                TranslationAssistantOp::Preview,
            ));
            Ok(())
        },
    );

    // 28. tool/translation_assistant/next
    reg_static(
        reg,
        "tool/translation_assistant/next",
        "&Next Line",
        "Next Line",
        "Move to the next line without committing changes",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.translation_assistant_open),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::TranslationAssistantAction(
                TranslationAssistantOp::Next,
            ));
            Ok(())
        },
    );

    // 29. tool/translation_assistant/prev
    reg_static(
        reg,
        "tool/translation_assistant/prev",
        "&Previous Line",
        "Previous Line",
        "Move to the previous line without committing changes",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.translation_assistant_open),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::TranslationAssistantAction(
                TranslationAssistantOp::Prev,
            ));
            Ok(())
        },
    );

    // 30. tool/translation_assistant/insert_original
    reg_static(
        reg,
        "tool/translation_assistant/insert_original",
        "&Insert Original",
        "Insert Original",
        "Insert the untranslated text",
        None,
        CommandFlags::VALIDATE,
        Some(|ctx| ctx.translation_assistant_open),
        None,
        |ctx| {
            ctx.push_dialog(DialogRequest::TranslationAssistantAction(
                TranslationAssistantOp::InsertOriginal,
            ));
            Ok(())
        },
    );
}
