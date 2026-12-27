//! Category `vis_tool` — 15 commands (7 primary visual typesetting tools + 8 vector clip subtools).

use aegisub_video::{VectorClipSubtool, VisualToolKind};

use crate::builtins::reg_static;
use crate::command::{CommandFlags, CommandRegistry};
use crate::context::AppContext;

fn video_loaded(ctx: &AppContext) -> bool {
    ctx.video.is_loaded()
}

pub fn register(reg: &mut CommandRegistry) {
    // --- 7 primary visual typesetting tools ---

    // 1. video/tool/cross
    reg_static(
        reg,
        "video/tool/cross",
        "Standard",
        "Standard",
        "Standard mode, double click sets position",
        Some("visual_standard"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.visual_tool.tool() == VisualToolKind::Cross),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::Cross);
            Ok(())
        },
    );

    // 2. video/tool/drag
    reg_static(
        reg,
        "video/tool/drag",
        "Drag",
        "Drag",
        "Drag subtitles",
        Some("visual_move"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.visual_tool.tool() == VisualToolKind::Drag),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::Drag);
            Ok(())
        },
    );

    // 3. video/tool/rotate/z
    reg_static(
        reg,
        "video/tool/rotate/z",
        "Rotate Z",
        "Rotate Z",
        "Rotate subtitles on their Z axis",
        Some("visual_rotatez"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.visual_tool.tool() == VisualToolKind::RotateZ),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::RotateZ);
            Ok(())
        },
    );

    // 4. video/tool/rotate/xy
    reg_static(
        reg,
        "video/tool/rotate/xy",
        "Rotate XY",
        "Rotate XY",
        "Rotate subtitles on their X and Y axes",
        Some("visual_rotatexy"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.visual_tool.tool() == VisualToolKind::RotateXY),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::RotateXY);
            Ok(())
        },
    );

    // 5. video/tool/scale
    reg_static(
        reg,
        "video/tool/scale",
        "Scale",
        "Scale",
        "Scale subtitles on X and Y axes",
        Some("visual_scale"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.visual_tool.tool() == VisualToolKind::Scale),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::Scale);
            Ok(())
        },
    );

    // 6. video/tool/clip
    reg_static(
        reg,
        "video/tool/clip",
        "Clip",
        "Clip",
        "Clip subtitles to a rectangle",
        Some("visual_clip"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.visual_tool.tool() == VisualToolKind::Clip),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::Clip);
            Ok(())
        },
    );

    // 7. video/tool/vector_clip
    reg_static(
        reg,
        "video/tool/vector_clip",
        "Vector Clip",
        "Vector Clip",
        "Clip subtitles to a vectorial area",
        Some("visual_vector_clip"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| ctx.visual_tool.tool() == VisualToolKind::VectorClip),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            Ok(())
        },
    );

    // --- 8 vector clip subtools ---

    // 8. video/tool/vclip/drag
    reg_static(
        reg,
        "video/tool/vclip/drag",
        "Drag",
        "Drag",
        "Drag control points",
        Some("visual_vector_clip_drag"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| {
            ctx.visual_tool.tool() == VisualToolKind::VectorClip
                && ctx.visual_tool.vector_clip_subtool() == VectorClipSubtool::Drag
        }),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            ctx.visual_tool
                .set_vector_clip_subtool(VectorClipSubtool::Drag);
            Ok(())
        },
    );

    // 9. video/tool/vclip/line
    reg_static(
        reg,
        "video/tool/vclip/line",
        "Line",
        "Line",
        "Append a line",
        Some("visual_vector_clip_line"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| {
            ctx.visual_tool.tool() == VisualToolKind::VectorClip
                && ctx.visual_tool.vector_clip_subtool() == VectorClipSubtool::Line
        }),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            ctx.visual_tool
                .set_vector_clip_subtool(VectorClipSubtool::Line);
            Ok(())
        },
    );

    // 10. video/tool/vclip/bicubic
    reg_static(
        reg,
        "video/tool/vclip/bicubic",
        "Bicubic",
        "Bicubic",
        "Append a bezier bicubic curve",
        Some("visual_vector_clip_bicubic"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| {
            ctx.visual_tool.tool() == VisualToolKind::VectorClip
                && ctx.visual_tool.vector_clip_subtool() == VectorClipSubtool::Bicubic
        }),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            ctx.visual_tool
                .set_vector_clip_subtool(VectorClipSubtool::Bicubic);
            Ok(())
        },
    );

    // 11. video/tool/vclip/convert
    reg_static(
        reg,
        "video/tool/vclip/convert",
        "Convert",
        "Convert",
        "Convert a segment between line and bicubic",
        Some("visual_vector_clip_convert"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| {
            ctx.visual_tool.tool() == VisualToolKind::VectorClip
                && ctx.visual_tool.vector_clip_subtool() == VectorClipSubtool::Convert
        }),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            ctx.visual_tool
                .set_vector_clip_subtool(VectorClipSubtool::Convert);
            Ok(())
        },
    );

    // 12. video/tool/vclip/insert
    reg_static(
        reg,
        "video/tool/vclip/insert",
        "Insert",
        "Insert",
        "Insert a control point",
        Some("visual_vector_clip_insert"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| {
            ctx.visual_tool.tool() == VisualToolKind::VectorClip
                && ctx.visual_tool.vector_clip_subtool() == VectorClipSubtool::Insert
        }),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            ctx.visual_tool
                .set_vector_clip_subtool(VectorClipSubtool::Insert);
            Ok(())
        },
    );

    // 13. video/tool/vclip/remove
    reg_static(
        reg,
        "video/tool/vclip/remove",
        "Remove",
        "Remove",
        "Remove a control point",
        Some("visual_vector_clip_remove"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| {
            ctx.visual_tool.tool() == VisualToolKind::VectorClip
                && ctx.visual_tool.vector_clip_subtool() == VectorClipSubtool::Remove
        }),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            ctx.visual_tool
                .set_vector_clip_subtool(VectorClipSubtool::Remove);
            Ok(())
        },
    );

    // 14. video/tool/vclip/freehand
    reg_static(
        reg,
        "video/tool/vclip/freehand",
        "Freehand",
        "Freehand",
        "Draw a freehand shape",
        Some("visual_vector_clip_freehand"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| {
            ctx.visual_tool.tool() == VisualToolKind::VectorClip
                && ctx.visual_tool.vector_clip_subtool() == VectorClipSubtool::Freehand
        }),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            ctx.visual_tool
                .set_vector_clip_subtool(VectorClipSubtool::Freehand);
            Ok(())
        },
    );

    // 15. video/tool/vclip/freehand_smooth
    reg_static(
        reg,
        "video/tool/vclip/freehand_smooth",
        "Freehand smooth",
        "Freehand smooth",
        "Draw a smoothed freehand shape",
        Some("visual_vector_clip_freehand_smooth"),
        CommandFlags::VALIDATE | CommandFlags::RADIO,
        Some(video_loaded),
        Some(|ctx| {
            ctx.visual_tool.tool() == VisualToolKind::VectorClip
                && ctx.visual_tool.vector_clip_subtool() == VectorClipSubtool::FreehandSmooth
        }),
        |ctx| {
            ctx.visual_tool.set_tool(VisualToolKind::VectorClip);
            ctx.visual_tool
                .set_vector_clip_subtool(VectorClipSubtool::FreehandSmooth);
            Ok(())
        },
    );
}
