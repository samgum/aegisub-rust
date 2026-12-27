//! All 7 Aegisub visual typesetting tools (`Cross`, `Drag`, `RotateZ`, `RotateXY`,
//! `Scale`, `Clip`, `VectorClip`) with platform-agnostic input handling, exact ASS
//! tag-edit emission, and renderer-independent overlay draw commands (for `egui` on
//! Windows, macOS, Linux, and Android).

use std::collections::HashSet;

use aegisub_core::{Framerate, TimeMode};
use serde::{Deserialize, Serialize};

use crate::spline::{CoordTransform, Spline, SplineCurve, SplineCurveType};
use crate::vector2d::{float_to_string, Vector2D};

const DEG2RAD: f32 = std::f32::consts::PI / 180.0;
const RAD2DEG: f32 = 180.0 / std::f32::consts::PI;

/// Format a floating-point number with up to 4 significant digits (matching C++ `%.4g`).
pub fn format_g4(val: f32) -> String {
    if !val.is_finite() || val.abs() < 1e-6 {
        return "0".to_string();
    }
    let abs = val.abs();
    let exp = abs.log10().floor() as i32;
    let decimals = (3 - exp).clamp(0, 6) as usize;
    float_to_string(val, decimals)
}

/// Which of the 7 visual typesetting tools is currently active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum VisualToolKind {
    #[default]
    Cross,
    Drag,
    RotateZ,
    RotateXY,
    Scale,
    Clip,
    VectorClip,
}

/// The 8 subtools of [`VisualToolKind::VectorClip`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum VectorClipSubtool {
    #[default]
    Drag = 0,
    Line = 1,
    Bicubic = 2,
    Convert = 3,
    Insert = 4,
    Remove = 5,
    Freehand = 6,
    FreehandSmooth = 7,
}

/// On-screen draggable handle shapes matching upstream `DraggableFeatureType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FeatureShape {
    #[default]
    None,
    BigSquare,
    BigCircle,
    BigTriangle,
    SmallSquare,
    SmallCircle,
}

impl FeatureShape {
    /// Exact hit-testing formulas ported from upstream `VisualDraggableFeature::IsMouseOver`.
    pub fn hit_test(self, center: Vector2D, mouse_pos: Vector2D) -> bool {
        if !center.is_valid() || !mouse_pos.is_valid() {
            return false;
        }
        let delta = mouse_pos - center;
        match self {
            Self::BigSquare => delta.x.abs() < 6.0 && delta.y.abs() < 6.0,
            Self::BigCircle => delta.square_len() < 36.0,
            Self::BigTriangle => {
                if delta.y < -10.0 || delta.y > 6.0 {
                    return false;
                }
                let dy = delta.y - 6.0;
                16.0 * delta.x + 9.0 * dy < 0.0 && 16.0 * delta.x - 9.0 * dy > 0.0
            }
            Self::SmallSquare => delta.x.abs() < 3.0 && delta.y.abs() < 3.0,
            Self::SmallCircle => delta.square_len() < 9.0,
            Self::None => false,
        }
    }
}

/// Keyboard modifier state accompanying pointer input events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct VisualModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

/// Pointer input events fed into [`VisualToolState::handle_event`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum VisualInputEvent {
    MouseMove {
        pos: Vector2D,
        modifiers: VisualModifiers,
    },
    MouseDown {
        pos: Vector2D,
        modifiers: VisualModifiers,
    },
    MouseUp {
        pos: Vector2D,
        modifiers: VisualModifiers,
    },
    DoubleClick {
        pos: Vector2D,
        modifiers: VisualModifiers,
    },
    MouseLeave,
}

/// Snapshot of an ASS dialogue line's typesetting properties visible to visual tools.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualLineState {
    pub line_id: usize,
    pub start_ms: i32,
    pub end_ms: i32,
    /// Current `\pos` (or `\move` start) in script coordinates.
    pub pos: Vector2D,
    /// Optional `\move` destination in script coordinates.
    pub move_end: Option<Vector2D>,
    /// `\move` start time offset in ms (`0` if unspecified).
    pub move_t1: i32,
    /// `\move` end time offset in ms (`0` if unspecified).
    pub move_t2: i32,
    /// Optional `\org` rotation origin in script coordinates.
    pub org: Option<Vector2D>,
    pub frx: f32,
    pub fry: f32,
    pub frz: f32,
    pub fscx: f32,
    pub fscy: f32,
    pub fax: f32,
    pub fay: f32,
    /// Rectangular `\clip` / `\iclip` corners `(p1, p2)` in script coordinates.
    pub clip_rect: Option<(Vector2D, Vector2D)>,
    /// Vector `\clip` / `\iclip` `(scale, ass_drawing_string)`.
    pub vector_clip: Option<(i32, String)>,
    /// `true` when the line uses `\iclip` instead of `\clip`.
    pub clip_inverse: bool,
    /// `true` if this line is part of the current selection set.
    pub selected: bool,
    /// `true` if this line is the primary active line.
    pub active: bool,
}

impl Default for VisualLineState {
    fn default() -> Self {
        Self {
            line_id: 0,
            start_ms: 0,
            end_ms: 5000,
            pos: Vector2D::new(320.0, 240.0),
            move_end: None,
            move_t1: 0,
            move_t2: 0,
            org: None,
            frx: 0.0,
            fry: 0.0,
            frz: 0.0,
            fscx: 100.0,
            fscy: 100.0,
            fax: 0.0,
            fay: 0.0,
            clip_rect: None,
            vector_clip: None,
            clip_inverse: false,
            selected: true,
            active: true,
        }
    }
}

/// A single ASS override tag modification emitted by a visual tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualTagEdit {
    pub line_id: usize,
    /// Override tag name including leading backslash (e.g. `"\\pos"`, `"\\frz"`, `"\\clip"`).
    pub tag: String,
    /// Formatted ASS tag argument (e.g. `"(320,240)"`, `"30"`, `"(0,0,640,360)"`).
    pub value: String,
}

/// Output of processing a [`VisualInputEvent`] or subtool command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VisualActionResult {
    pub edits: Vec<VisualTagEdit>,
    pub commit_message: Option<String>,
    pub needs_redraw: bool,
}

/// RGBA color for platform-agnostic overlay rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OverlayColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl OverlayColor {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const PRIMARY: Self = Self::rgba(0x5B, 0xB3, 0xFF, 255);
    pub const SECONDARY: Self = Self::rgba(0xFF, 0xA8, 0x33, 255);
    pub const HIGHLIGHT: Self = Self::rgba(0xFF, 0xFF, 0x66, 200);
    pub const WHITE: Self = Self::rgba(255, 255, 255, 255);
    pub const SHADE: Self = Self::rgba(0, 0, 0, 128);
}

/// Platform-agnostic overlay draw command consumed by `egui` (Desktop & Android).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum VisualOverlayDraw {
    Line {
        start: Vector2D,
        end: Vector2D,
        color: OverlayColor,
        width: f32,
        dashed: bool,
        invert: bool,
    },
    Polyline {
        points: Vec<Vector2D>,
        color: OverlayColor,
        width: f32,
        closed: bool,
    },
    Circle {
        center: Vector2D,
        radius: f32,
        stroke: OverlayColor,
        fill: Option<OverlayColor>,
        stroke_width: f32,
    },
    Ring {
        center: Vector2D,
        outer_radius: f32,
        inner_radius: f32,
        start_deg: f32,
        end_deg: f32,
        stroke: OverlayColor,
        fill: Option<OverlayColor>,
    },
    Triangle {
        p1: Vector2D,
        p2: Vector2D,
        p3: Vector2D,
        stroke: OverlayColor,
        fill: Option<OverlayColor>,
    },
    Rect {
        min: Vector2D,
        max: Vector2D,
        stroke: Option<OverlayColor>,
        fill: Option<OverlayColor>,
        stroke_width: f32,
    },
    Text {
        pos: Vector2D,
        text: String,
        color: OverlayColor,
        font_size: f32,
    },
    PerspectiveGrid3D {
        origin: Vector2D,
        angle_x: f32,
        angle_y: f32,
        angle_z: f32,
        scale: Vector2D,
        fax: f32,
        fay: f32,
        /// Projected 2D grid line segments `(start, end, alpha)`.
        lines: Vec<(Vector2D, Vector2D, f32)>,
        /// Projected 2D X/Y/Z axis vectors `(start, end)`.
        axes: Vec<(Vector2D, Vector2D)>,
    },
    ClipShade {
        polygons: Vec<Vec<Vector2D>>,
        bounds_min: Vector2D,
        bounds_max: Vector2D,
        inverse: bool,
        fill: OverlayColor,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeatureRole {
    DragStart { line_idx: usize },
    DragEnd { line_idx: usize, start_feat_idx: usize },
    DragOrigin { line_idx: usize, start_feat_idx: usize },
    RotateOrigin,
    ClipCorner { corner: usize }, // 0=TL, 1=TR, 2=BL, 3=BR
    VectorPoint { curve_idx: usize, point: usize },
}

/// Interactive handle managed by [`VisualToolState`].
#[derive(Debug, Clone)]
pub struct VisualFeature {
    pub id: usize,
    pub shape: FeatureShape,
    pub pos: Vector2D,
    pub start_pos: Vector2D,
    pub layer: i32,
    pub time: i32,
    role: FeatureRole,
}

impl VisualFeature {
    fn start_drag(&mut self) {
        self.start_pos = self.pos;
    }

    fn update_drag(&mut self, delta: Vector2D, single_axis: bool) {
        let d = if single_axis {
            delta.single_axis()
        } else {
            delta
        };
        self.pos = self.start_pos + d;
    }
}

/// Stateful controller for all 7 visual typesetting tools.
#[derive(Debug, Clone)]
pub struct VisualToolState {
    tool: VisualToolKind,
    vclip_subtool: VectorClipSubtool,
    canvas_size: Vector2D,
    video_pos: Vector2D,
    video_size: Vector2D,
    script_res: Vector2D,
    layout_res: Vector2D,
    current_time_ms: i32,
    lines: Vec<VisualLineState>,

    mouse_pos: Vector2D,
    modifiers: VisualModifiers,
    drag_start: Vector2D,
    dragging_feature: Option<usize>,
    holding: bool,

    features: Vec<VisualFeature>,
    selected_features: HashSet<usize>,
    box_added_features: HashSet<usize>,
    primary_drag_feature: Option<usize>,

    // RotateZ state
    rz_pos: Vector2D,
    rz_angle: f32,
    rz_orig_angle: f32,

    // RotateXY state
    rxy_angle_x: f32,
    rxy_angle_y: f32,
    rxy_angle_z: f32,
    rxy_orig_x: f32,
    rxy_orig_y: f32,
    rxy_fax: f32,
    rxy_fay: f32,
    rxy_scale: Vector2D,

    // Scale state
    scale_pos: Vector2D,
    scale_val: Vector2D,
    scale_initial: Vector2D,
    scale_rz: f32,

    // Clip state
    clip_cur1: Vector2D,
    clip_cur2: Vector2D,
    clip_inverse: bool,

    // VectorClip state
    spline: Spline,
    vclip_inverse: bool,
}

impl VisualToolState {
    /// Construct a new visual tool state with the given video dimensions and ASS script resolution.
    pub fn new(tool: VisualToolKind, video_size: Vector2D, script_res: Vector2D) -> Self {
        let transform = CoordTransform::new(Vector2D::ZERO, video_size, script_res);
        Self {
            tool,
            vclip_subtool: VectorClipSubtool::Drag,
            canvas_size: video_size,
            video_pos: Vector2D::ZERO,
            video_size,
            script_res,
            layout_res: script_res,
            current_time_ms: 0,
            lines: Vec::new(),
            mouse_pos: Vector2D::INVALID,
            modifiers: VisualModifiers::default(),
            drag_start: Vector2D::INVALID,
            dragging_feature: None,
            holding: false,
            features: Vec::new(),
            selected_features: HashSet::new(),
            box_added_features: HashSet::new(),
            primary_drag_feature: None,
            rz_pos: Vector2D::ZERO,
            rz_angle: 0.0,
            rz_orig_angle: 0.0,
            rxy_angle_x: 0.0,
            rxy_angle_y: 0.0,
            rxy_angle_z: 0.0,
            rxy_orig_x: 0.0,
            rxy_orig_y: 0.0,
            rxy_fax: 0.0,
            rxy_fay: 0.0,
            rxy_scale: Vector2D::new(100.0, 100.0),
            scale_pos: Vector2D::ZERO,
            scale_val: Vector2D::new(100.0, 100.0),
            scale_initial: Vector2D::new(100.0, 100.0),
            scale_rz: 0.0,
            clip_cur1: Vector2D::ZERO,
            clip_cur2: video_size,
            clip_inverse: false,
            spline: Spline::new(transform),
            vclip_inverse: false,
        }
    }

    /// Currently active visual tool.
    #[inline]
    pub const fn tool(&self) -> VisualToolKind {
        self.tool
    }

    /// Switch the active visual tool and rebuild its handles from the current line state.
    pub fn set_tool(&mut self, tool: VisualToolKind) {
        self.tool = tool;
        self.dragging_feature = None;
        self.holding = false;
        self.refresh_features();
    }

    /// Currently active vector clip subtool.
    #[inline]
    pub const fn vector_clip_subtool(&self) -> VectorClipSubtool {
        self.vclip_subtool
    }

    /// Select one of the 8 vector clip subtools.
    pub fn set_vector_clip_subtool(&mut self, subtool: VectorClipSubtool) {
        self.vclip_subtool = subtool;
    }

    /// Access the active [`Spline`] used by [`VisualToolKind::VectorClip`].
    #[inline]
    pub fn spline(&self) -> &Spline {
        &self.spline
    }

    /// Access current draggable features (useful for inspection and tests).
    #[inline]
    pub fn features(&self) -> &[VisualFeature] {
        &self.features
    }

    /// Update viewport / script / layout geometry.
    pub fn set_viewport(
        &mut self,
        canvas_size: Vector2D,
        video_pos: Vector2D,
        video_size: Vector2D,
        script_res: Vector2D,
        layout_res: Vector2D,
    ) {
        self.canvas_size = canvas_size;
        self.video_pos = video_pos;
        self.video_size = video_size;
        self.script_res = script_res;
        self.layout_res = layout_res;
        self.spline
            .set_transform(CoordTransform::new(video_pos, video_size, script_res));
        self.refresh_features();
    }

    /// Update the visible/selected lines snapshot and current video timestamp in ms.
    pub fn set_lines(&mut self, lines: Vec<VisualLineState>, current_time_ms: i32) {
        self.lines = lines;
        self.current_time_ms = current_time_ms;
        self.refresh_features();
    }

    /// Convert canvas pixel coordinates to ASS script coordinates.
    #[inline]
    pub fn to_script_coords(&self, vec: Vector2D) -> Vector2D {
        CoordTransform::new(self.video_pos, self.video_size, self.script_res)
            .to_script_coords(vec)
    }

    /// Convert ASS script coordinates to canvas pixel coordinates.
    #[inline]
    pub fn from_script_coords(&self, vec: Vector2D) -> Vector2D {
        CoordTransform::new(self.video_pos, self.video_size, self.script_res)
            .from_script_coords(vec)
    }

    fn active_line(&self) -> Option<&VisualLineState> {
        self.lines
            .iter()
            .find(|l| l.active)
            .or_else(|| self.lines.iter().find(|l| l.selected))
            .or_else(|| self.lines.first())
    }

    fn selected_lines(&self) -> Vec<&VisualLineState> {
        let sel: Vec<&VisualLineState> = self.lines.iter().filter(|l| l.selected).collect();
        if sel.is_empty() {
            self.active_line().into_iter().collect()
        } else {
            sel
        }
    }

    fn cross_text(&self, v: Vector2D) -> String {
        if self.video_size.x > self.script_res.x {
            v.str_fmt(',', 3)
        } else {
            v.d_str(',')
        }
    }

    /// Rebuild tool-specific interactive handles from `self.lines`.
    pub fn refresh_features(&mut self) {
        self.features.clear();
        self.selected_features.clear();
        self.box_added_features.clear();
        self.dragging_feature = None;
        self.primary_drag_feature = None;

        match self.tool {
            VisualToolKind::Cross | VisualToolKind::Scale => {
                if let Some(active) = self.active_line().cloned() {
                    self.scale_val = Vector2D::new(active.fscx, active.fscy);
                    self.scale_rz = active.frz;
                    self.scale_pos = self.from_script_coords(active.pos);
                }
            }
            VisualToolKind::Drag => {
                let mut next_id = 0usize;
                for (line_idx, line) in self.lines.iter().enumerate() {
                    let start_idx = self.features.len();
                    let start_id = next_id;
                    next_id += 1;
                    let p1 = self.from_script_coords(line.pos);
                    self.features.push(VisualFeature {
                        id: start_id,
                        shape: FeatureShape::BigSquare,
                        pos: p1,
                        start_pos: p1,
                        layer: 0,
                        time: line.move_t1,
                        role: FeatureRole::DragStart { line_idx },
                    });
                    if line.selected {
                        self.selected_features.insert(start_id);
                    }

                    if let Some(p2_script) = line.move_end {
                        let end_id = next_id;
                        next_id += 1;
                        let p2 = self.from_script_coords(p2_script);
                        self.features.push(VisualFeature {
                            id: end_id,
                            shape: FeatureShape::BigCircle,
                            pos: p2,
                            start_pos: p2,
                            layer: 1,
                            time: line.move_t2,
                            role: FeatureRole::DragEnd {
                                line_idx,
                                start_feat_idx: start_idx,
                            },
                        });
                    }

                    if let Some(org_script) = line.org {
                        let org_id = next_id;
                        next_id += 1;
                        let org = self.from_script_coords(org_script);
                        self.features.push(VisualFeature {
                            id: org_id,
                            shape: FeatureShape::BigTriangle,
                            pos: org,
                            start_pos: org,
                            layer: -1,
                            time: 0,
                            role: FeatureRole::DragOrigin {
                                line_idx,
                                start_feat_idx: start_idx,
                            },
                        });
                    }
                }
            }
            VisualToolKind::RotateZ => {
                if let Some(active) = self.active_line().cloned() {
                    self.rz_pos = self.from_script_coords(active.pos);
                    let org = self.from_script_coords(active.org.unwrap_or(active.pos));
                    self.rz_angle = active.frz;
                    self.features.push(VisualFeature {
                        id: 0,
                        shape: FeatureShape::BigTriangle,
                        pos: org,
                        start_pos: org,
                        layer: 0,
                        time: 0,
                        role: FeatureRole::RotateOrigin,
                    });
                }
            }
            VisualToolKind::RotateXY => {
                if let Some(active) = self.active_line().cloned() {
                    let org = self.from_script_coords(active.org.unwrap_or(active.pos));
                    self.rxy_angle_x = active.frx;
                    self.rxy_angle_y = active.fry;
                    self.rxy_angle_z = active.frz;
                    self.rxy_fax = active.fax;
                    self.rxy_fay = active.fay;
                    self.rxy_scale = Vector2D::new(active.fscx, active.fscy);
                    self.features.push(VisualFeature {
                        id: 0,
                        shape: FeatureShape::BigTriangle,
                        pos: org,
                        start_pos: org,
                        layer: 0,
                        time: 0,
                        role: FeatureRole::RotateOrigin,
                    });
                }
            }
            VisualToolKind::Clip => {
                if let Some(active) = self.active_line().cloned() {
                    self.clip_inverse = active.clip_inverse;
                    let (p1, p2) = active
                        .clip_rect
                        .unwrap_or((Vector2D::ZERO, self.script_res));
                    self.clip_cur1 = self.from_script_coords(p1);
                    self.clip_cur2 = self.from_script_coords(p2);
                } else {
                    self.clip_cur1 = self.video_pos;
                    self.clip_cur2 = self.video_pos + self.video_size;
                    self.clip_inverse = false;
                }
                let corners = [
                    self.clip_cur1,
                    Vector2D::new(self.clip_cur2.x, self.clip_cur1.y),
                    Vector2D::new(self.clip_cur1.x, self.clip_cur2.y),
                    self.clip_cur2,
                ];
                for (corner, pos) in corners.into_iter().enumerate() {
                    self.features.push(VisualFeature {
                        id: corner,
                        shape: FeatureShape::SmallSquare,
                        pos,
                        start_pos: pos,
                        layer: 0,
                        time: 0,
                        role: FeatureRole::ClipCorner { corner },
                    });
                }
            }
            VisualToolKind::VectorClip => {
                self.spline.set_transform(CoordTransform::new(
                    self.video_pos,
                    self.video_size,
                    self.script_res,
                ));
                if let Some(active) = self.active_line().cloned() {
                    self.vclip_inverse = active.clip_inverse;
                    if let Some((scale, ref drawing)) = active.vector_clip {
                        self.spline.set_scale(scale);
                        self.spline.decode_from_ass(drawing);
                    } else {
                        self.spline.set_scale(1);
                        self.spline.clear();
                    }
                } else {
                    self.spline.set_scale(1);
                    self.spline.clear();
                }
                self.rebuild_vclip_features();
            }
        }
    }

    fn rebuild_vclip_features(&mut self) {
        self.features.clear();
        self.selected_features.clear();
        self.dragging_feature = None;
        let mut next_id = 0usize;
        for (curve_idx, curve) in self.spline.curves.iter().enumerate() {
            match curve.curve_type {
                SplineCurveType::Point => {
                    self.features.push(VisualFeature {
                        id: next_id,
                        shape: FeatureShape::SmallCircle,
                        pos: curve.p1,
                        start_pos: curve.p1,
                        layer: 0,
                        time: 0,
                        role: FeatureRole::VectorPoint {
                            curve_idx,
                            point: 0,
                        },
                    });
                    next_id += 1;
                }
                SplineCurveType::Line => {
                    self.features.push(VisualFeature {
                        id: next_id,
                        shape: FeatureShape::SmallCircle,
                        pos: curve.p2,
                        start_pos: curve.p2,
                        layer: 0,
                        time: 0,
                        role: FeatureRole::VectorPoint {
                            curve_idx,
                            point: 1,
                        },
                    });
                    next_id += 1;
                }
                SplineCurveType::Bicubic => {
                    for (point, shape, pos) in [
                        (1usize, FeatureShape::SmallSquare, curve.p2),
                        (2usize, FeatureShape::SmallSquare, curve.p3),
                        (3usize, FeatureShape::SmallCircle, curve.p4),
                    ] {
                        self.features.push(VisualFeature {
                            id: next_id,
                            shape,
                            pos,
                            start_pos: pos,
                            layer: 0,
                            time: 0,
                            role: FeatureRole::VectorPoint { curve_idx, point },
                        });
                        next_id += 1;
                    }
                }
            }
        }
    }

    /// Toggle between `\move` and `\pos` on all selected lines (Drag tool toolbar button).
    ///
    /// Exact port of `VisualToolDrag::OnSubTool`.
    pub fn toggle_drag_move_pos(&mut self, framerate: &Framerate) -> VisualActionResult {
        let mut result = VisualActionResult::default();
        let selected_indices: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.selected)
            .map(|(i, _)| i)
            .collect();

        for idx in selected_indices {
            let line = &mut self.lines[idx];
            if line.move_end.is_some() {
                line.move_end = None;
                line.move_t1 = 0;
                line.move_t2 = 0;
                result.edits.push(VisualTagEdit {
                    line_id: line.line_id,
                    tag: "\\pos".to_string(),
                    value: line.pos.p_str(','),
                });
            } else {
                let start = if framerate.is_loaded() {
                    framerate.time_at_frame(
                        framerate.frame_at_time(line.start_ms, TimeMode::Start),
                        TimeMode::Exact,
                    ) - line.start_ms
                } else {
                    0
                };
                let end = if framerate.is_loaded() {
                    framerate.time_at_frame(
                        framerate.frame_at_time(line.start_ms, TimeMode::End),
                        TimeMode::Exact,
                    ) - line.start_ms
                } else {
                    0
                };
                line.move_end = Some(line.pos);
                line.move_t1 = start;
                line.move_t2 = end;
                result.edits.push(VisualTagEdit {
                    line_id: line.line_id,
                    tag: "\\move".to_string(),
                    value: format!(
                        "({},{},{},{})",
                        line.pos.str_fmt(',', 2),
                        line.pos.str_fmt(',', 2),
                        start,
                        end
                    ),
                });
            }
        }

        if !result.edits.is_empty() {
            result.commit_message = Some("toggle move/pos".to_string());
            result.needs_redraw = true;
            self.refresh_features();
        }
        result
    }

    fn hit_test_feature(&self, pos: Vector2D) -> Option<usize> {
        let mut best: Option<(usize, i32)> = None;
        for (idx, feat) in self.features.iter().enumerate() {
            if feat.shape.hit_test(feat.pos, pos) {
                match best {
                    None => best = Some((idx, feat.layer)),
                    Some((_, best_layer)) if feat.layer >= best_layer => {
                        best = Some((idx, feat.layer));
                    }
                    _ => {}
                }
            }
        }
        best.map(|(idx, _)| idx)
    }

    /// Process a pointer input event and return any ASS tag edits + redraw flag.
    pub fn handle_event(&mut self, event: VisualInputEvent) -> VisualActionResult {
        let mut result = VisualActionResult::default();
        match event {
            VisualInputEvent::MouseLeave => {
                self.mouse_pos = Vector2D::INVALID;
                result.needs_redraw = true;
            }
            VisualInputEvent::DoubleClick { pos, modifiers } => {
                self.mouse_pos = pos;
                self.modifiers = modifiers;
                self.handle_double_click(&mut result);
            }
            VisualInputEvent::MouseDown { pos, modifiers } => {
                self.mouse_pos = pos;
                self.modifiers = modifiers;
                self.drag_start = pos;
                self.handle_mouse_down(&mut result);
            }
            VisualInputEvent::MouseMove { pos, modifiers } => {
                self.mouse_pos = pos;
                self.modifiers = modifiers;
                result.needs_redraw = true;
                self.handle_mouse_move(&mut result);
            }
            VisualInputEvent::MouseUp { pos, modifiers } => {
                self.mouse_pos = pos;
                self.modifiers = modifiers;
                self.handle_mouse_up(&mut result);
            }
        }
        result
    }

    fn handle_double_click(&mut self, result: &mut VisualActionResult) {
        match self.tool {
            VisualToolKind::Cross => {
                let Some(active) = self.active_line().cloned() else {
                    return;
                };
                let d = self.to_script_coords(self.mouse_pos) - active.pos;
                let selected_ids: Vec<usize> = self
                    .selected_lines()
                    .iter()
                    .map(|l| l.line_id)
                    .collect();

                for line in &mut self.lines {
                    if !selected_ids.contains(&line.line_id) {
                        continue;
                    }
                    if let Some(p2) = line.move_end {
                        let new_p1 = line.pos + d;
                        let new_p2 = p2 + d;
                        line.pos = new_p1;
                        line.move_end = Some(new_p2);
                        let p1_s = if self.video_size.x > self.script_res.x {
                            new_p1.str_fmt(',', 3)
                        } else {
                            new_p1.d_str(',')
                        };
                        let p2_s = if self.video_size.x > self.script_res.x {
                            new_p2.str_fmt(',', 3)
                        } else {
                            new_p2.d_str(',')
                        };
                        let val = if line.move_t1 > 0 || line.move_t2 > 0 {
                            format!("({p1_s},{p2_s},{},{})", line.move_t1, line.move_t2)
                        } else {
                            format!("({p1_s},{p2_s})")
                        };
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\move".to_string(),
                            value: val,
                        });
                    } else {
                        let new_pos = line.pos + d;
                        line.pos = new_pos;
                        let pos_s = if self.video_size.x > self.script_res.x {
                            new_pos.str_fmt(',', 3)
                        } else {
                            new_pos.d_str(',')
                        };
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\pos".to_string(),
                            value: format!("({pos_s})"),
                        });
                    }
                    if let Some(org) = line.org {
                        let new_org = org + d;
                        line.org = Some(new_org);
                        let org_s = if self.video_size.x > self.script_res.x {
                            new_org.str_fmt(',', 3)
                        } else {
                            new_org.d_str(',')
                        };
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\org".to_string(),
                            value: format!("({org_s})"),
                        });
                    }
                }
                result.commit_message = Some("positioning".to_string());
                result.needs_redraw = true;
            }
            VisualToolKind::Drag => {
                let Some(active) = self.active_line().cloned() else {
                    return;
                };
                let ref_script = self
                    .primary_drag_feature
                    .and_then(|idx| self.features.get(idx))
                    .map(|f| self.to_script_coords(f.pos))
                    .unwrap_or(active.pos);
                let d = self.to_script_coords(self.mouse_pos) - ref_script;
                let selected_ids: Vec<usize> = self
                    .selected_lines()
                    .iter()
                    .map(|l| l.line_id)
                    .collect();

                for line in &mut self.lines {
                    if !selected_ids.contains(&line.line_id) {
                        continue;
                    }
                    if let Some(p2) = line.move_end {
                        let new_p1 = line.pos + d;
                        let new_p2 = p2 + d;
                        line.pos = new_p1;
                        line.move_end = Some(new_p2);
                        let val = if line.move_t1 > 0 || line.move_t2 > 0 {
                            format!(
                                "({},{},{},{})",
                                new_p1.str_fmt(',', 2),
                                new_p2.str_fmt(',', 2),
                                line.move_t1,
                                line.move_t2
                            )
                        } else {
                            format!(
                                "({},{})",
                                new_p1.str_fmt(',', 2),
                                new_p2.str_fmt(',', 2)
                            )
                        };
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\move".to_string(),
                            value: val,
                        });
                    } else {
                        let new_pos = line.pos + d;
                        line.pos = new_pos;
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\pos".to_string(),
                            value: new_pos.p_str(','),
                        });
                    }
                    if let Some(org) = line.org {
                        let new_org = org + d;
                        line.org = Some(new_org);
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\org".to_string(),
                            value: new_org.p_str(','),
                        });
                    }
                }
                self.refresh_features();
                result.commit_message = Some("positioning".to_string());
                result.needs_redraw = true;
            }
            _ => {}
        }
    }

    fn handle_mouse_down(&mut self, result: &mut VisualActionResult) {
        result.needs_redraw = true;

        // Check draggable feature hit first (except Cross/Scale, and VectorClip non-drag/remove modes)
        let allow_feature_hit = match self.tool {
            VisualToolKind::Cross | VisualToolKind::Scale => false,
            VisualToolKind::VectorClip => matches!(
                self.vclip_subtool,
                VectorClipSubtool::Drag | VectorClipSubtool::Remove
            ),
            _ => true,
        };

        if allow_feature_hit {
            if let Some(feat_idx) = self.hit_test_feature(self.mouse_pos) {
                let feat_id = self.features[feat_idx].id;

                // Special case: VectorClip Remove subtool deletes the clicked point/handle
                if self.tool == VisualToolKind::VectorClip
                    && self.vclip_subtool == VectorClipSubtool::Remove
                {
                    if let FeatureRole::VectorPoint { curve_idx, point } =
                        self.features[feat_idx].role
                    {
                        self.vclip_remove_point(curve_idx, point, result);
                    }
                    return;
                }

                if self.modifiers.ctrl {
                    if !self.selected_features.insert(feat_id) {
                        self.selected_features.remove(&feat_id);
                    }
                } else if !self.selected_features.contains(&feat_id) {
                    self.selected_features.clear();
                    self.selected_features.insert(feat_id);
                }

                for feat in &mut self.features {
                    feat.start_drag();
                }

                // Drag tool initializes move timestamps on click
                if self.tool == VisualToolKind::Drag {
                    self.primary_drag_feature = Some(feat_idx);
                    let role = self.features[feat_idx].role;
                    if let FeatureRole::DragStart { line_idx }
                    | FeatureRole::DragEnd { line_idx, .. } = role
                    {
                        let line_start = self.lines[line_idx].start_ms;
                        let rel_time = self.current_time_ms - line_start;
                        let change = rel_time - self.features[feat_idx].time;
                        for feat in &mut self.features {
                            if self.selected_features.contains(&feat.id) {
                                feat.time += change;
                            }
                        }
                    }
                }

                self.dragging_feature = Some(feat_idx);
                return;
            }
        }

        // Otherwise initialize canvas hold action
        match self.tool {
            VisualToolKind::Cross | VisualToolKind::Drag => {}
            VisualToolKind::RotateZ => {
                if let Some(org_feat) = self.features.first() {
                    self.rz_orig_angle =
                        self.rz_angle + (org_feat.pos - self.mouse_pos).angle() * RAD2DEG;
                    self.holding = true;
                }
            }
            VisualToolKind::RotateXY => {
                self.rxy_orig_x = self.rxy_angle_x;
                self.rxy_orig_y = self.rxy_angle_y;
                self.holding = true;
            }
            VisualToolKind::Scale => {
                self.scale_initial = self.scale_val;
                self.holding = true;
            }
            VisualToolKind::Clip => {
                self.holding = true;
            }
            VisualToolKind::VectorClip => {
                self.vclip_init_hold(result);
            }
        }
    }

    fn handle_mouse_move(&mut self, result: &mut VisualActionResult) {
        if let Some(feat_idx) = self.dragging_feature {
            let delta = self.mouse_pos - self.drag_start;
            let single_axis = self.modifiers.shift;

            match self.tool {
                VisualToolKind::Drag => {
                    let selected_ids: Vec<usize> = self.selected_features.iter().copied().collect();
                    for feat in &mut self.features {
                        if selected_ids.contains(&feat.id) {
                            feat.update_drag(delta, single_axis);
                        }
                    }
                    // Emit edits for each moved selected feature
                    let feat_indices: Vec<usize> = self
                        .features
                        .iter()
                        .enumerate()
                        .filter(|(_, f)| selected_ids.contains(&f.id))
                        .map(|(i, _)| i)
                        .collect();
                    for i in feat_indices {
                        self.emit_drag_feature_edit(i, result);
                    }
                }
                VisualToolKind::RotateZ | VisualToolKind::RotateXY => {
                    self.features[feat_idx].update_drag(delta, single_axis);
                    let new_org_script = self.to_script_coords(self.features[feat_idx].pos);
                    self.emit_rotate_origin_edit(new_org_script, result);
                }
                VisualToolKind::Clip => {
                    self.features[feat_idx].update_drag(delta, single_axis);
                    let new_pos = self.features[feat_idx].pos;
                    if let FeatureRole::ClipCorner { corner } = self.features[feat_idx].role {
                        let (horiz, vert) = match corner {
                            0 => (1, 2),
                            1 => (0, 3),
                            2 => (3, 0),
                            _ => (2, 1),
                        };
                        self.features[horiz].pos.y = new_pos.y;
                        self.features[vert].pos.x = new_pos.x;
                        self.clip_cur1 = self.features[0].pos;
                        self.clip_cur2 = self.features[3].pos;
                        self.emit_clip_edit(result);
                    }
                }
                VisualToolKind::VectorClip => {
                    let selected_ids: Vec<usize> = self.selected_features.iter().copied().collect();
                    for feat in &mut self.features {
                        if selected_ids.contains(&feat.id) {
                            feat.update_drag(delta, single_axis);
                            if let FeatureRole::VectorPoint { curve_idx, point } = feat.role {
                                self.spline.move_point(curve_idx, point, feat.pos);
                            }
                        }
                    }
                    self.emit_vclip_edit(result);
                }
                _ => {}
            }
            return;
        }

        if !self.holding {
            return;
        }

        match self.tool {
            VisualToolKind::RotateZ => {
                if let Some(org_feat) = self.features.first() {
                    let mut angle =
                        self.rz_orig_angle - (org_feat.pos - self.mouse_pos).angle() * RAD2DEG;
                    if self.modifiers.ctrl {
                        angle = (angle / 30.0 + 0.5).floor() * 30.0;
                    }
                    angle = angle.rem_euclid(360.0);
                    if angle >= 360.0 {
                        angle = 0.0;
                    }
                    self.rz_angle = angle;
                    let formatted = format_g4(angle);
                    let sel_ids: Vec<usize> =
                        self.selected_lines().iter().map(|l| l.line_id).collect();
                    for line in &mut self.lines {
                        if sel_ids.contains(&line.line_id) {
                            line.frz = angle;
                            result.edits.push(VisualTagEdit {
                                line_id: line.line_id,
                                tag: "\\frz".to_string(),
                                value: formatted.clone(),
                            });
                        }
                    }
                }
            }
            VisualToolKind::RotateXY => {
                let mut delta = (self.mouse_pos - self.drag_start) * 2.0;
                if self.modifiers.shift {
                    delta = delta.single_axis();
                }
                let mut ax = self.rxy_orig_x - delta.y;
                let mut ay = self.rxy_orig_y + delta.x;
                if self.modifiers.ctrl {
                    ax = (ax / 30.0 + 0.5).floor() * 30.0;
                    ay = (ay / 30.0 + 0.5).floor() * 30.0;
                }
                ax = ax.rem_euclid(360.0);
                ay = ay.rem_euclid(360.0);
                if ax >= 360.0 {
                    ax = 0.0;
                }
                if ay >= 360.0 {
                    ay = 0.0;
                }
                self.rxy_angle_x = ax;
                self.rxy_angle_y = ay;
                let ax_s = format_g4(ax);
                let ay_s = format_g4(ay);
                let sel_ids: Vec<usize> =
                    self.selected_lines().iter().map(|l| l.line_id).collect();
                for line in &mut self.lines {
                    if sel_ids.contains(&line.line_id) {
                        line.frx = ax;
                        line.fry = ay;
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\frx".to_string(),
                            value: ax_s.clone(),
                        });
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\fry".to_string(),
                            value: ay_s.clone(),
                        });
                    }
                }
            }
            VisualToolKind::Scale => {
                let mut delta = (self.mouse_pos - self.drag_start) * Vector2D::new(1.0, -1.0);
                if self.modifiers.shift {
                    delta = delta.single_axis();
                }
                if self.modifiers.alt {
                    if delta.x.abs() > delta.y.abs() {
                        let ratio = if self.scale_initial.x.abs() > 1e-6 {
                            self.scale_initial.y / self.scale_initial.x
                        } else {
                            1.0
                        };
                        delta = Vector2D::new(delta.x, delta.x * ratio);
                    } else {
                        let ratio = if self.scale_initial.y.abs() > 1e-6 {
                            self.scale_initial.x / self.scale_initial.y
                        } else {
                            1.0
                        };
                        delta = Vector2D::new(delta.y * ratio, delta.y);
                    }
                }

                let mut scale = Vector2D::ZERO.max(delta * 1.25 + self.scale_initial);
                if self.modifiers.ctrl {
                    scale = scale.round(25.0);
                }
                self.scale_val = scale;
                let sx = (scale.x as i32).to_string();
                let sy = (scale.y as i32).to_string();
                let sel_ids: Vec<usize> =
                    self.selected_lines().iter().map(|l| l.line_id).collect();
                for line in &mut self.lines {
                    if sel_ids.contains(&line.line_id) {
                        line.fscx = scale.x;
                        line.fscy = scale.y;
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\fscx".to_string(),
                            value: sx.clone(),
                        });
                        result.edits.push(VisualTagEdit {
                            line_id: line.line_id,
                            tag: "\\fscy".to_string(),
                            value: sy.clone(),
                        });
                    }
                }
            }
            VisualToolKind::Clip => {
                let v_min = self.video_pos;
                let v_max = self.video_pos + self.video_size;
                self.clip_cur1 = v_min.max(v_max.min(self.drag_start));
                self.clip_cur2 = v_min.max(v_max.min(self.mouse_pos));
                self.sync_clip_feature_positions();
                self.emit_clip_edit(result);
            }
            VisualToolKind::VectorClip => {
                self.vclip_update_hold(true, result);
            }
            _ => {}
        }
    }

    fn handle_mouse_up(&mut self, result: &mut VisualActionResult) {
        if self.dragging_feature.is_some() {
            self.dragging_feature = None;
            result.commit_message = Some(
                match self.tool {
                    VisualToolKind::Drag => "positioning",
                    VisualToolKind::RotateZ | VisualToolKind::RotateXY => "origin",
                    VisualToolKind::Clip => "clip",
                    VisualToolKind::VectorClip => "vector clip",
                    _ => "visual edit",
                }
                .to_string(),
            );
            result.needs_redraw = true;
            return;
        }

        if self.holding {
            self.holding = false;
            if self.tool == VisualToolKind::VectorClip {
                self.vclip_update_hold(false, result);
            }
            result.commit_message = Some(
                match self.tool {
                    VisualToolKind::RotateZ => "rotation",
                    VisualToolKind::RotateXY => "rotation",
                    VisualToolKind::Scale => "scale",
                    VisualToolKind::Clip => "clip",
                    VisualToolKind::VectorClip => "vector clip",
                    _ => "visual edit",
                }
                .to_string(),
            );
            result.needs_redraw = true;
        }
    }

    fn emit_drag_feature_edit(&mut self, feat_idx: usize, result: &mut VisualActionResult) {
        let role = self.features[feat_idx].role;
        match role {
            FeatureRole::DragOrigin { line_idx, .. } => {
                let org_script = self.to_script_coords(self.features[feat_idx].pos);
                let line = &mut self.lines[line_idx];
                line.org = Some(org_script);
                result.edits.push(VisualTagEdit {
                    line_id: line.line_id,
                    tag: "\\org".to_string(),
                    value: org_script.p_str(','),
                });
            }
            FeatureRole::DragStart { line_idx } => {
                let p1_script = self.to_script_coords(self.features[feat_idx].pos);
                let t1 = self.features[feat_idx].time;
                // Find associated DragEnd if present
                let end_feat = self.features.iter().find(|f| {
                    matches!(
                        f.role,
                        FeatureRole::DragEnd {
                            start_feat_idx,
                            ..
                        } if start_feat_idx == feat_idx
                    )
                });
                if let Some(ef) = end_feat {
                    let p2_script = self.to_script_coords(ef.pos);
                    let t2 = ef.time;
                    let line = &mut self.lines[line_idx];
                    line.pos = p1_script;
                    line.move_end = Some(p2_script);
                    line.move_t1 = t1;
                    line.move_t2 = t2;
                    result.edits.push(VisualTagEdit {
                        line_id: line.line_id,
                        tag: "\\move".to_string(),
                        value: format!(
                            "({},{},{},{})",
                            p1_script.str_fmt(',', 2),
                            p2_script.str_fmt(',', 2),
                            t1,
                            t2
                        ),
                    });
                } else {
                    let line = &mut self.lines[line_idx];
                    line.pos = p1_script;
                    result.edits.push(VisualTagEdit {
                        line_id: line.line_id,
                        tag: "\\pos".to_string(),
                        value: p1_script.p_str(','),
                    });
                }
            }
            FeatureRole::DragEnd {
                line_idx,
                start_feat_idx,
            } => {
                let p1_script = self.to_script_coords(self.features[start_feat_idx].pos);
                let t1 = self.features[start_feat_idx].time;
                let p2_script = self.to_script_coords(self.features[feat_idx].pos);
                let t2 = self.features[feat_idx].time;
                let line = &mut self.lines[line_idx];
                line.pos = p1_script;
                line.move_end = Some(p2_script);
                line.move_t1 = t1;
                line.move_t2 = t2;
                result.edits.push(VisualTagEdit {
                    line_id: line.line_id,
                    tag: "\\move".to_string(),
                    value: format!(
                        "({},{},{},{})",
                        p1_script.str_fmt(',', 2),
                        p2_script.str_fmt(',', 2),
                        t1,
                        t2
                    ),
                });
            }
            _ => {}
        }
    }

    fn emit_rotate_origin_edit(&mut self, new_org_script: Vector2D, result: &mut VisualActionResult) {
        let Some(active) = self.active_line().cloned() else {
            return;
        };
        let old_active_org = active.org.unwrap_or(active.pos);
        let d = new_org_script - old_active_org;
        let sel_ids: Vec<usize> = self.selected_lines().iter().map(|l| l.line_id).collect();
        for line in &mut self.lines {
            if sel_ids.contains(&line.line_id) {
                let base = line.org.unwrap_or(line.pos);
                let updated = base + d;
                line.org = Some(updated);
                result.edits.push(VisualTagEdit {
                    line_id: line.line_id,
                    tag: "\\org".to_string(),
                    value: updated.p_str(','),
                });
            }
        }
    }

    fn sync_clip_feature_positions(&mut self) {
        if self.features.len() == 4 {
            self.features[0].pos = self.clip_cur1;
            self.features[1].pos = Vector2D::new(self.clip_cur2.x, self.clip_cur1.y);
            self.features[2].pos = Vector2D::new(self.clip_cur1.x, self.clip_cur2.y);
            self.features[3].pos = self.clip_cur2;
        }
    }

    fn emit_clip_edit(&mut self, result: &mut VisualActionResult) {
        let min_s = self.to_script_coords(self.clip_cur1.min(self.clip_cur2));
        let max_s = self.to_script_coords(self.clip_cur1.max(self.clip_cur2));
        let val = format!("({},{})", min_s.str_fmt(',', 2), max_s.str_fmt(',', 2));
        let sel_ids: Vec<usize> = self.selected_lines().iter().map(|l| l.line_id).collect();
        for line in &mut self.lines {
            if sel_ids.contains(&line.line_id) {
                line.clip_rect = Some((min_s, max_s));
                let tag = if line.clip_inverse {
                    "\\iclip"
                } else {
                    "\\clip"
                };
                result.edits.push(VisualTagEdit {
                    line_id: line.line_id,
                    tag: tag.to_string(),
                    value: val.clone(),
                });
            }
        }
    }

    fn emit_vclip_edit(&mut self, result: &mut VisualActionResult) {
        let mut val = String::from("(");
        if self.spline.scale() != 1 {
            val.push_str(&self.spline.scale().to_string());
            val.push(',');
        }
        let encoded = self.spline.encode_to_ass();
        val.push_str(&encoded);
        val.push(')');

        let scale = self.spline.scale();
        let sel_ids: Vec<usize> = self.selected_lines().iter().map(|l| l.line_id).collect();
        for line in &mut self.lines {
            if sel_ids.contains(&line.line_id) {
                line.vector_clip = Some((scale, encoded.clone()));
                let tag = if line.clip_inverse {
                    "\\iclip"
                } else {
                    "\\clip"
                };
                result.edits.push(VisualTagEdit {
                    line_id: line.line_id,
                    tag: tag.to_string(),
                    value: val.clone(),
                });
            }
        }
    }

    fn vclip_remove_point(
        &mut self,
        curve_idx: usize,
        point: usize,
        result: &mut VisualActionResult,
    ) {
        if curve_idx >= self.spline.curves.len() {
            return;
        }
        let curve_type = self.spline.curves[curve_idx].curve_type;
        if curve_type == SplineCurveType::Bicubic && (point == 1 || point == 2) {
            let p4 = self.spline.curves[curve_idx].p4;
            self.spline.curves[curve_idx].curve_type = SplineCurveType::Line;
            self.spline.curves[curve_idx].p2 = p4;
        } else {
            let removed_p1 = self.spline.curves[curve_idx].p1;
            if curve_idx + 1 < self.spline.curves.len() {
                if curve_type == SplineCurveType::Point {
                    let end = self.spline.curves[curve_idx + 1].end_point();
                    self.spline.curves[curve_idx + 1].p1 = end;
                    self.spline.curves[curve_idx + 1].curve_type = SplineCurveType::Point;
                } else {
                    self.spline.curves[curve_idx + 1].p1 = removed_p1;
                }
            }
            self.spline.curves.remove(curve_idx);
        }
        self.rebuild_vclip_features();
        self.emit_vclip_edit(result);
        result.commit_message = Some("delete control point".to_string());
        result.needs_redraw = true;
    }

    fn vclip_init_hold(&mut self, result: &mut VisualActionResult) {
        match self.vclip_subtool {
            VectorClipSubtool::Drag => {
                self.box_added_features.clear();
                self.holding = true;
            }
            VectorClipSubtool::Line | VectorClipSubtool::Bicubic => {
                let curve = if self.spline.is_empty() {
                    SplineCurve::point(self.mouse_pos)
                } else {
                    let prev_end = self.spline.curves.last().unwrap().end_point();
                    if self.vclip_subtool == VectorClipSubtool::Line {
                        SplineCurve::line(prev_end, self.mouse_pos)
                    } else {
                        SplineCurve::bicubic(
                            prev_end,
                            prev_end * 0.75 + self.mouse_pos * 0.25,
                            prev_end * 0.25 + self.mouse_pos * 0.75,
                            self.mouse_pos,
                        )
                    }
                };
                self.spline.curves.push(curve);
                self.rebuild_vclip_features();
                self.holding = true;
                self.vclip_update_hold(true, result);
            }
            VectorClipSubtool::Convert => {
                if let Some((curve_idx, _, _)) =
                    self.spline.get_closest_parametric_point(self.mouse_pos)
                {
                    if let Some(curve) = self.spline.curves.get_mut(curve_idx) {
                        match curve.curve_type {
                            SplineCurveType::Line => {
                                let p1 = curve.p1;
                                let p4 = curve.p2;
                                curve.curve_type = SplineCurveType::Bicubic;
                                curve.p4 = p4;
                                curve.p2 = p1 * 0.75 + p4 * 0.25;
                                curve.p3 = p1 * 0.25 + p4 * 0.75;
                            }
                            SplineCurveType::Bicubic => {
                                curve.curve_type = SplineCurveType::Line;
                                curve.p2 = curve.p4;
                            }
                            SplineCurveType::Point => {}
                        }
                        self.rebuild_vclip_features();
                        self.emit_vclip_edit(result);
                        result.commit_message = Some("convert curve".to_string());
                    }
                }
            }
            VectorClipSubtool::Insert => {
                if let Some((curve_idx, t, _)) =
                    self.spline.get_closest_parametric_point(self.mouse_pos)
                {
                    if curve_idx >= self.spline.curves.len() {
                        // Split closing edge
                        let start = self.spline.curves.last().unwrap().end_point();
                        let end = self.spline.curves.first().unwrap().p1;
                        let mid = start * (1.0 - t) + end * t;
                        self.spline.curves.push(SplineCurve::line(start, mid));
                    } else {
                        let (first, second) = self.spline.curves[curve_idx].split(t);
                        self.spline.curves[curve_idx] = first;
                        self.spline.curves.insert(curve_idx + 1, second);
                    }
                    self.rebuild_vclip_features();
                    self.emit_vclip_edit(result);
                    result.commit_message = Some("insert point".to_string());
                }
            }
            VectorClipSubtool::Remove => {}
            VectorClipSubtool::Freehand | VectorClipSubtool::FreehandSmooth => {
                self.spline.clear();
                self.spline.curves.push(SplineCurve::point(self.mouse_pos));
                self.rebuild_vclip_features();
                self.holding = true;
            }
        }
    }

    fn vclip_update_hold(&mut self, still_holding: bool, result: &mut VisualActionResult) {
        match self.vclip_subtool {
            VectorClipSubtool::Drag => {
                let p1 = self.drag_start.min(self.mouse_pos);
                let p2 = self.drag_start.max(self.mouse_pos);
                let mut boxed = HashSet::new();
                for feat in &self.features {
                    if feat.pos.x >= p1.x
                        && feat.pos.x <= p2.x
                        && feat.pos.y >= p1.y
                        && feat.pos.y <= p2.y
                    {
                        boxed.insert(feat.id);
                    }
                }
                for &id in &boxed {
                    if !self.selected_features.contains(&id) {
                        self.box_added_features.insert(id);
                    }
                    self.selected_features.insert(id);
                }
                let to_deselect: Vec<usize> = self
                    .box_added_features
                    .iter()
                    .copied()
                    .filter(|id| !boxed.contains(id))
                    .collect();
                for id in to_deselect {
                    self.selected_features.remove(&id);
                }
                return;
            }
            VectorClipSubtool::Line => {
                if let Some(last) = self.spline.curves.last_mut() {
                    *last.end_point_mut() = self.mouse_pos;
                }
                if let Some(last_feat) = self.features.last_mut() {
                    last_feat.pos = self.mouse_pos;
                }
            }
            VectorClipSubtool::Bicubic => {
                let len_curves = self.spline.curves.len();
                if len_curves > 0 {
                    let prev_tangent = if len_curves > 1 {
                        let prev = self.spline.curves[len_curves - 2];
                        match prev.curve_type {
                            SplineCurveType::Line => Some((prev.p2 - prev.p1).unit()),
                            SplineCurveType::Bicubic => Some((prev.p4 - prev.p3).unit()),
                            SplineCurveType::Point => None,
                        }
                    } else {
                        None
                    };
                    let curve = self.spline.curves.last_mut().unwrap();
                    if curve.curve_type == SplineCurveType::Bicubic {
                        curve.p4 = self.mouse_pos;
                        let seg_len = (curve.p4 - curve.p1).len();
                        curve.p2 = match prev_tangent {
                            Some(t) if t.square_len() > 0.0 => curve.p1 + t * (0.25 * seg_len),
                            _ => curve.p1 * 0.75 + curve.p4 * 0.25,
                        };
                        curve.p3 = curve.p1 * 0.25 + curve.p4 * 0.75;
                    } else {
                        *curve.end_point_mut() = self.mouse_pos;
                    }
                    self.rebuild_vclip_features();
                }
            }
            VectorClipSubtool::Freehand | VectorClipSubtool::FreehandSmooth => {
                if let Some(last_end) = self.spline.curves.last().map(|c| c.end_point()) {
                    let sq_dist = (last_end - self.mouse_pos).square_len();
                    let thresh = if self.vclip_subtool == VectorClipSubtool::Freehand {
                        900.0
                    } else {
                        3600.0
                    };
                    if sq_dist >= thresh {
                        self.spline
                            .curves
                            .push(SplineCurve::line(last_end, self.mouse_pos));
                        self.rebuild_vclip_features();
                    }
                }
                if !still_holding {
                    if self.vclip_subtool == VectorClipSubtool::FreehandSmooth {
                        self.spline.smooth(1.0);
                    }
                    self.vclip_subtool = VectorClipSubtool::Drag;
                    self.rebuild_vclip_features();
                }
            }
            VectorClipSubtool::Convert | VectorClipSubtool::Insert | VectorClipSubtool::Remove => {
                return;
            }
        }

        self.emit_vclip_edit(result);
    }

    /// Generate platform-agnostic overlay draw commands for the current tool state.
    pub fn build_overlay(&self) -> Vec<VisualOverlayDraw> {
        let mut cmds = Vec::new();
        match self.tool {
            VisualToolKind::Cross => self.build_cross_overlay(&mut cmds),
            VisualToolKind::Drag => self.build_drag_overlay(&mut cmds),
            VisualToolKind::RotateZ => self.build_rotatez_overlay(&mut cmds),
            VisualToolKind::RotateXY => self.build_rotatexy_overlay(&mut cmds),
            VisualToolKind::Scale => self.build_scale_overlay(&mut cmds),
            VisualToolKind::Clip => self.build_clip_overlay(&mut cmds),
            VisualToolKind::VectorClip => self.build_vclip_overlay(&mut cmds),
        }
        cmds
    }

    fn draw_feature_cmds(
        feat: &VisualFeature,
        stroke: OverlayColor,
        fill: Option<OverlayColor>,
        cmds: &mut Vec<VisualOverlayDraw>,
    ) {
        let p = feat.pos;
        if !p.is_valid() {
            return;
        }
        match feat.shape {
            FeatureShape::BigSquare => {
                cmds.push(VisualOverlayDraw::Rect {
                    min: p - 6.0,
                    max: p + 6.0,
                    stroke: Some(stroke),
                    fill,
                    stroke_width: 1.0,
                });
                cmds.push(VisualOverlayDraw::Line {
                    start: p - Vector2D::new(0.0, 12.0),
                    end: p + Vector2D::new(0.0, 12.0),
                    color: stroke,
                    width: 1.0,
                    dashed: false,
                    invert: false,
                });
                cmds.push(VisualOverlayDraw::Line {
                    start: p - Vector2D::new(12.0, 0.0),
                    end: p + Vector2D::new(12.0, 0.0),
                    color: stroke,
                    width: 1.0,
                    dashed: false,
                    invert: false,
                });
            }
            FeatureShape::BigCircle => {
                cmds.push(VisualOverlayDraw::Circle {
                    center: p,
                    radius: 6.0,
                    stroke,
                    fill,
                    stroke_width: 1.0,
                });
                cmds.push(VisualOverlayDraw::Line {
                    start: p - Vector2D::new(0.0, 12.0),
                    end: p + Vector2D::new(0.0, 12.0),
                    color: stroke,
                    width: 1.0,
                    dashed: false,
                    invert: false,
                });
                cmds.push(VisualOverlayDraw::Line {
                    start: p - Vector2D::new(12.0, 0.0),
                    end: p + Vector2D::new(12.0, 0.0),
                    color: stroke,
                    width: 1.0,
                    dashed: false,
                    invert: false,
                });
            }
            FeatureShape::BigTriangle => {
                cmds.push(VisualOverlayDraw::Triangle {
                    p1: p - Vector2D::new(9.0, 6.0),
                    p2: p + Vector2D::new(9.0, -6.0),
                    p3: p + Vector2D::new(0.0, 10.0),
                    stroke,
                    fill,
                });
                for offset in [
                    Vector2D::new(0.0, -16.0),
                    Vector2D::new(-14.0, 8.0),
                    Vector2D::new(14.0, 8.0),
                ] {
                    cmds.push(VisualOverlayDraw::Line {
                        start: p,
                        end: p + offset,
                        color: stroke,
                        width: 1.0,
                        dashed: false,
                        invert: false,
                    });
                }
            }
            FeatureShape::SmallSquare => {
                cmds.push(VisualOverlayDraw::Rect {
                    min: p - 3.0,
                    max: p + 3.0,
                    stroke: Some(stroke),
                    fill,
                    stroke_width: 1.0,
                });
            }
            FeatureShape::SmallCircle => {
                cmds.push(VisualOverlayDraw::Circle {
                    center: p,
                    radius: 3.0,
                    stroke,
                    fill,
                    stroke_width: 1.0,
                });
            }
            FeatureShape::None => {}
        }
    }

    fn build_cross_overlay(&self, cmds: &mut Vec<VisualOverlayDraw>) {
        if !self.mouse_pos.is_valid() {
            return;
        }
        cmds.push(VisualOverlayDraw::Line {
            start: Vector2D::new(0.0, self.mouse_pos.y),
            end: Vector2D::new(self.canvas_size.x, self.mouse_pos.y),
            color: OverlayColor::WHITE,
            width: 1.0,
            dashed: false,
            invert: true,
        });
        cmds.push(VisualOverlayDraw::Line {
            start: Vector2D::new(self.mouse_pos.x, 0.0),
            end: Vector2D::new(self.mouse_pos.x, self.canvas_size.y),
            color: OverlayColor::WHITE,
            width: 1.0,
            dashed: false,
            invert: true,
        });

        let coord_pt = if self.modifiers.shift {
            self.video_pos * 2.0 + self.video_size - self.mouse_pos
        } else {
            self.mouse_pos
        };
        let label = self.cross_text(self.to_script_coords(coord_pt));
        let dx = if self.mouse_pos.x > self.canvas_size.x / 2.0 {
            self.mouse_pos.x - 64.0
        } else {
            self.mouse_pos.x + 4.0
        };
        let dy = if self.mouse_pos.y < self.canvas_size.y / 2.0 {
            self.mouse_pos.y + 3.0
        } else {
            self.mouse_pos.y - 18.0
        };
        cmds.push(VisualOverlayDraw::Text {
            pos: Vector2D::new(dx, dy),
            text: label,
            color: OverlayColor::WHITE,
            font_size: 12.0,
        });
    }

    fn build_drag_overlay(&self, cmds: &mut Vec<VisualOverlayDraw>) {
        for feat in &self.features {
            let color = if self.selected_features.contains(&feat.id) {
                OverlayColor::HIGHLIGHT
            } else {
                OverlayColor::PRIMARY
            };
            Self::draw_feature_cmds(feat, color, Some(OverlayColor::rgba(color.r, color.g, color.b, 80)), cmds);
        }

        for feat in &self.features {
            let (start_idx, has_arrow) = match feat.role {
                FeatureRole::DragEnd { start_feat_idx, .. } => (start_feat_idx, true),
                FeatureRole::DragOrigin { start_feat_idx, .. } => (start_feat_idx, false),
                _ => continue,
            };
            let p1 = self.features[start_idx].pos;
            let p2 = feat.pos;
            let arrow_len = if has_arrow { 10.0 } else { 0.0 };
            let diff = p2 - p1;
            let min_dist = 20.0 + arrow_len;
            if diff.square_len() < min_dist * min_dist {
                continue;
            }
            let dir = diff.unit();
            let start = p1 + dir * 10.0;
            let end = p2 - dir * (10.0 + arrow_len);
            cmds.push(VisualOverlayDraw::Line {
                start,
                end,
                color: OverlayColor::PRIMARY,
                width: 2.0,
                dashed: !has_arrow,
                invert: false,
            });
            if has_arrow {
                let half_base = dir.perpendicular() * 4.0;
                cmds.push(VisualOverlayDraw::Triangle {
                    p1: end + dir * arrow_len,
                    p2: end + half_base,
                    p3: end - half_base,
                    stroke: OverlayColor::PRIMARY,
                    fill: Some(OverlayColor::PRIMARY),
                });
            }
        }
    }

    fn build_rotatez_overlay(&self, cmds: &mut Vec<VisualOverlayDraw>) {
        let Some(org_feat) = self.features.first() else {
            return;
        };
        Self::draw_feature_cmds(
            org_feat,
            OverlayColor::PRIMARY,
            Some(OverlayColor::rgba(0x5B, 0xB3, 0xFF, 80)),
            cmds,
        );

        let org = org_feat.pos;
        let orig_radius = (self.rz_pos - org).len();
        let radius = orig_radius.max(50.0);

        cmds.push(VisualOverlayDraw::Ring {
            center: org,
            outer_radius: radius + 4.0,
            inner_radius: radius - 4.0,
            start_deg: 0.0,
            end_deg: 360.0,
            stroke: OverlayColor::SECONDARY,
            fill: Some(OverlayColor::rgba(0xFF, 0xFF, 0x66, 76)),
        });

        let markers = 6;
        let mark_start = -90.0 / markers as f32;
        let mark_end = mark_start + 180.0 / markers as f32;
        for i in 0..markers {
            let a = i as f32 * (360.0 / markers as f32);
            cmds.push(VisualOverlayDraw::Ring {
                center: org,
                outer_radius: radius + 30.0,
                inner_radius: radius + 12.0,
                start_deg: a + mark_start,
                end_deg: a + mark_end,
                stroke: OverlayColor::SECONDARY,
                fill: Some(OverlayColor::rgba(0xFF, 0xFF, 0x66, 76)),
            });
        }

        let angle_vec = Vector2D::from_angle(self.rz_angle * DEG2RAD);
        cmds.push(VisualOverlayDraw::Line {
            start: org - angle_vec * radius,
            end: org + angle_vec * radius,
            color: OverlayColor::PRIMARY,
            width: 2.0,
            dashed: false,
            invert: false,
        });
        cmds.push(VisualOverlayDraw::Circle {
            center: org + angle_vec * radius,
            radius: 4.0,
            stroke: OverlayColor::SECONDARY,
            fill: Some(OverlayColor::rgba(0xFF, 0xFF, 0x66, 76)),
            stroke_width: 1.0,
        });
        cmds.push(VisualOverlayDraw::Circle {
            center: org - angle_vec * radius,
            radius: 4.0,
            stroke: OverlayColor::SECONDARY,
            fill: Some(OverlayColor::rgba(0xFF, 0xFF, 0x66, 76)),
            stroke_width: 1.0,
        });

        if self.mouse_pos.is_valid() && (self.mouse_pos - org).square_len() > 100.0 {
            cmds.push(VisualOverlayDraw::Line {
                start: org,
                end: self.mouse_pos,
                color: OverlayColor::SECONDARY,
                width: 1.0,
                dashed: false,
                invert: false,
            });
        }
    }

    fn project_3d_point(&self, origin: Vector2D, x: f32, y: f32, z: f32) -> Vector2D {
        // Apply shear, scale, Z/Y/X rotation, and perspective projection matching ASS 3D transforms.
        let sx = (x + self.rxy_fax * y) * (self.rxy_scale.x / 100.0);
        let sy = (y + self.rxy_fay * x) * (self.rxy_scale.y / 100.0);
        let sz = z;

        let rz = -self.rxy_angle_z * DEG2RAD;
        let ry = self.rxy_angle_y * DEG2RAD;
        let rx = -self.rxy_angle_x * DEG2RAD;

        // Rotate Z
        let (sz_s, sz_c) = rz.sin_cos();
        let x1 = sx * sz_c - sy * sz_s;
        let y1 = sx * sz_s + sy * sz_c;
        let z1 = sz;

        // Rotate Y
        let (sy_s, sy_c) = ry.sin_cos();
        let x2 = x1 * sy_c + z1 * sy_s;
        let y2 = y1;
        let z2 = -x1 * sy_s + z1 * sy_c;

        // Rotate X
        let (sx_s, sx_c) = rx.sin_cos();
        let x3 = x2;
        let y3 = y2 * sx_c - z2 * sx_s;
        let z3 = y2 * sx_s + z2 * sx_c;

        let layout_ratio = if self.layout_res.y > 0.0 {
            self.script_res.y / self.layout_res.y
        } else {
            1.0
        };
        let dist = 312.5 * layout_ratio.max(0.1);
        let denom = (dist + z3).max(10.0);
        let persp = dist / denom;

        let scale_x = if self.script_res.x > 0.0 {
            self.video_size.x / self.script_res.x
        } else {
            1.0
        };
        let scale_y = if self.script_res.y > 0.0 {
            self.video_size.y / self.script_res.y
        } else {
            1.0
        };

        Vector2D::new(
            origin.x + x3 * persp * scale_x,
            origin.y + y3 * persp * scale_y,
        )
    }

    fn build_rotatexy_overlay(&self, cmds: &mut Vec<VisualOverlayDraw>) {
        let Some(org_feat) = self.features.first() else {
            return;
        };
        Self::draw_feature_cmds(
            org_feat,
            OverlayColor::PRIMARY,
            Some(OverlayColor::rgba(0x5B, 0xB3, 0xFF, 80)),
            cmds,
        );

        let origin = org_feat.pos;
        const RADIUS: i32 = 15;
        const SPACING: f32 = 20.0;
        const HALF_LEN: f32 = SPACING * (RADIUS as f32 + 1.0);
        const FADE_FACTOR: f32 = 0.9 / RADIUS as f32;

        let mut lines = Vec::with_capacity(((RADIUS * 2 + 1) * 4) as usize);
        for i in -RADIUS..=RADIUS {
            let pos = SPACING * i as f32;
            let alpha = (1.0 - (i.abs() as f32) * FADE_FACTOR).clamp(0.0, 1.0);

            let p_top = self.project_3d_point(origin, pos, HALF_LEN, 0.0);
            let p_mid_v = self.project_3d_point(origin, pos, 0.0, 0.0);
            let p_bot = self.project_3d_point(origin, pos, -HALF_LEN, 0.0);
            lines.push((p_top, p_mid_v, alpha));
            lines.push((p_mid_v, p_bot, alpha));

            let p_right = self.project_3d_point(origin, HALF_LEN, pos, 0.0);
            let p_mid_h = self.project_3d_point(origin, 0.0, pos, 0.0);
            let p_left = self.project_3d_point(origin, -HALF_LEN, pos, 0.0);
            lines.push((p_right, p_mid_h, alpha));
            lines.push((p_mid_h, p_left, alpha));
        }

        let o = self.project_3d_point(origin, 0.0, 0.0, 0.0);
        let axes = vec![
            (o, self.project_3d_point(origin, 50.0, 0.0, 0.0)),
            (o, self.project_3d_point(origin, 0.0, 50.0, 0.0)),
            (o, self.project_3d_point(origin, 0.0, 0.0, 50.0)),
        ];

        cmds.push(VisualOverlayDraw::PerspectiveGrid3D {
            origin,
            angle_x: self.rxy_angle_x,
            angle_y: self.rxy_angle_y,
            angle_z: self.rxy_angle_z,
            scale: self.rxy_scale,
            fax: self.rxy_fax,
            fay: self.rxy_fay,
            lines,
            axes,
        });
    }

    fn build_scale_overlay(&self, cmds: &mut Vec<VisualOverlayDraw>) {
        if self.active_line().is_none() {
            return;
        }
        const BASE_LEN: f32 = 160.0;
        const GUIDE_SIZE: f32 = 10.0;
        const HALF_LEN: f32 = BASE_LEN / 2.0;

        let min_pt = Vector2D::new(HALF_LEN + GUIDE_SIZE, HALF_LEN + GUIDE_SIZE);
        let max_pt = self.canvas_size - (HALF_LEN + GUIDE_SIZE * 3.0);
        let base_point = self.scale_pos.max(min_pt).min(max_pt.max(min_pt));

        let rz = -self.scale_rz * DEG2RAD;
        let (s, c) = rz.sin_cos();
        let xform = |local: Vector2D| -> Vector2D {
            Vector2D::new(
                base_point.x + local.x * c - local.y * s,
                base_point.y + local.x * s + local.y * c,
            )
        };

        let scale_half = self.scale_val * (BASE_LEN / 200.0);
        let minor_offset = HALF_LEN + GUIDE_SIZE * 1.5;

        let x_p1 = xform(Vector2D::new(minor_offset, -scale_half.y));
        let x_p2 = xform(Vector2D::new(minor_offset, scale_half.y));
        let y_p1 = xform(Vector2D::new(-scale_half.x, minor_offset));
        let y_p2 = xform(Vector2D::new(scale_half.x, minor_offset));

        cmds.push(VisualOverlayDraw::Line {
            start: x_p1,
            end: x_p2,
            color: OverlayColor::PRIMARY,
            width: 2.0,
            dashed: false,
            invert: false,
        });
        cmds.push(VisualOverlayDraw::Line {
            start: y_p1,
            end: y_p2,
            color: OverlayColor::PRIMARY,
            width: 2.0,
            dashed: false,
            invert: false,
        });

        for pt in [x_p1, x_p2, y_p1, y_p2] {
            cmds.push(VisualOverlayDraw::Circle {
                center: pt,
                radius: 4.0,
                stroke: OverlayColor::SECONDARY,
                fill: Some(OverlayColor::rgba(0xFF, 0xFF, 0x66, 76)),
                stroke_width: 1.0,
            });
        }

        // Rotated guide boxes as closed polylines
        let v_guide = vec![
            xform(Vector2D::new(HALF_LEN, -HALF_LEN)),
            xform(Vector2D::new(HALF_LEN + GUIDE_SIZE, -HALF_LEN)),
            xform(Vector2D::new(HALF_LEN + GUIDE_SIZE, HALF_LEN)),
            xform(Vector2D::new(HALF_LEN, HALF_LEN)),
        ];
        let h_guide = vec![
            xform(Vector2D::new(-HALF_LEN, HALF_LEN)),
            xform(Vector2D::new(HALF_LEN, HALF_LEN)),
            xform(Vector2D::new(HALF_LEN, HALF_LEN + GUIDE_SIZE)),
            xform(Vector2D::new(-HALF_LEN, HALF_LEN + GUIDE_SIZE)),
        ];
        cmds.push(VisualOverlayDraw::Polyline {
            points: v_guide,
            color: OverlayColor::SECONDARY,
            width: 1.0,
            closed: true,
        });
        cmds.push(VisualOverlayDraw::Polyline {
            points: h_guide,
            color: OverlayColor::SECONDARY,
            width: 1.0,
            closed: true,
        });
    }

    fn build_clip_overlay(&self, cmds: &mut Vec<VisualOverlayDraw>) {
        if self.active_line().is_none() {
            return;
        }
        let c_min = self.clip_cur1.min(self.clip_cur2);
        let c_max = self.clip_cur1.max(self.clip_cur2);

        cmds.push(VisualOverlayDraw::Rect {
            min: c_min,
            max: c_max,
            stroke: Some(OverlayColor::PRIMARY),
            fill: if self.clip_inverse {
                Some(OverlayColor::SHADE)
            } else {
                None
            },
            stroke_width: 2.0,
        });

        if !self.clip_inverse {
            let v_min = self.video_pos;
            let v_max = self.video_pos + self.video_size;
            for (r_min, r_max) in [
                (v_min, Vector2D::new(v_max.x, c_min.y)),
                (Vector2D::new(v_min.x, c_max.y), v_max),
                (Vector2D::new(v_min.x, c_min.y), Vector2D::new(c_min.x, c_max.y)),
                (Vector2D::new(c_max.x, c_min.y), Vector2D::new(v_max.x, c_max.y)),
            ] {
                cmds.push(VisualOverlayDraw::Rect {
                    min: r_min,
                    max: r_max,
                    stroke: None,
                    fill: Some(OverlayColor::SHADE),
                    stroke_width: 0.0,
                });
            }
        }

        for feat in &self.features {
            Self::draw_feature_cmds(
                feat,
                OverlayColor::PRIMARY,
                Some(OverlayColor::HIGHLIGHT),
                cmds,
            );
        }
    }

    fn build_vclip_overlay(&self, cmds: &mut Vec<VisualOverlayDraw>) {
        if self.spline.is_empty() {
            return;
        }

        let (pts, first, count) = self.spline.get_point_list();
        let mut polygons = Vec::with_capacity(first.len());
        for (&start, &cnt) in first.iter().zip(count.iter()) {
            let mut poly = Vec::with_capacity(cnt);
            for k in 0..cnt {
                let idx = (start + k) * 2;
                if idx + 1 < pts.len() {
                    poly.push(Vector2D::new(pts[idx], pts[idx + 1]));
                }
            }
            if !poly.is_empty() {
                cmds.push(VisualOverlayDraw::Polyline {
                    points: poly.clone(),
                    color: OverlayColor::PRIMARY,
                    width: 2.0,
                    closed: true,
                });
                polygons.push(poly);
            }
        }

        cmds.push(VisualOverlayDraw::ClipShade {
            polygons,
            bounds_min: self.video_pos,
            bounds_max: self.video_pos + self.video_size,
            inverse: self.vclip_inverse,
            fill: OverlayColor::SHADE,
        });

        // Box selection marquee in Drag subtool
        if self.vclip_subtool == VectorClipSubtool::Drag
            && self.holding
            && self.drag_start.is_valid()
            && self.mouse_pos.is_valid()
        {
            let tl = self.drag_start.min(self.mouse_pos);
            let br = self.drag_start.max(self.mouse_pos);
            let tr = Vector2D::new(br.x, tl.y);
            let bl = Vector2D::new(tl.x, br.y);
            for (a, b) in [(tl, bl), (bl, br), (br, tr), (tr, tl)] {
                cmds.push(VisualOverlayDraw::Line {
                    start: a,
                    end: b,
                    color: OverlayColor::PRIMARY,
                    width: 1.0,
                    dashed: true,
                    invert: false,
                });
            }
        }

        // Control handle dashed lines for bicubic curves
        for curve in &self.spline.curves {
            if curve.curve_type == SplineCurveType::Bicubic {
                cmds.push(VisualOverlayDraw::Line {
                    start: curve.p1,
                    end: curve.p2,
                    color: OverlayColor::PRIMARY,
                    width: 1.0,
                    dashed: true,
                    invert: false,
                });
                cmds.push(VisualOverlayDraw::Line {
                    start: curve.p3,
                    end: curve.p4,
                    color: OverlayColor::PRIMARY,
                    width: 1.0,
                    dashed: true,
                    invert: false,
                });
            }
        }

        // Draw control points
        for feat in &self.features {
            let color = if self.selected_features.contains(&feat.id) {
                OverlayColor::SECONDARY
            } else {
                OverlayColor::PRIMARY
            };
            Self::draw_feature_cmds(
                feat,
                color,
                Some(OverlayColor::rgba(color.r, color.g, color.b, 153)),
                cmds,
            );
        }

        // Insert preview dot or Line/Bicubic preview rubberband
        if self.mouse_pos.is_valid() {
            if matches!(
                self.vclip_subtool,
                VectorClipSubtool::Line | VectorClipSubtool::Bicubic
            ) {
                if let (Some(c0), Some(c1)) = (
                    self.spline
                        .curves
                        .iter()
                        .rev()
                        .find(|c| c.curve_type == SplineCurveType::Point),
                    self.spline.curves.last(),
                ) {
                    cmds.push(VisualOverlayDraw::Line {
                        start: self.mouse_pos,
                        end: c0.p1,
                        color: OverlayColor::PRIMARY,
                        width: 1.0,
                        dashed: true,
                        invert: false,
                    });
                    cmds.push(VisualOverlayDraw::Line {
                        start: self.mouse_pos,
                        end: c1.end_point(),
                        color: OverlayColor::PRIMARY,
                        width: 1.0,
                        dashed: true,
                        invert: false,
                    });
                }
            } else if self.vclip_subtool == VectorClipSubtool::Insert {
                if let Some((_, _, pt)) = self.spline.get_closest_parametric_point(self.mouse_pos) {
                    cmds.push(VisualOverlayDraw::Circle {
                        center: pt,
                        radius: 4.0,
                        stroke: OverlayColor::SECONDARY,
                        fill: Some(OverlayColor::HIGHLIGHT),
                        stroke_width: 1.0,
                    });
                }
            }
        }
    }
}
