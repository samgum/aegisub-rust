//! ASS vector drawing splines and cubic Bezier curves.
//!
//! Faithful port of upstream `src/spline_curve.h`, `src/spline_curve.cpp`,
//! `src/spline.h`, and `src/spline.cpp`.

use serde::{Deserialize, Serialize};

use crate::vector2d::Vector2D;

/// Primitive segment type inside an ASS vector drawing spline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SplineCurveType {
    /// Move-to origin point (`m x y`).
    Point,
    /// Straight line segment (`l x y`).
    Line,
    /// Cubic Bezier curve (`b x2 y2 x3 y3 x4 y4`).
    Bicubic,
}

/// Single segment of an ASS vector drawing spline (Point, Line, or Cubic Bezier).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SplineCurve {
    pub p1: Vector2D,
    pub p2: Vector2D,
    pub p3: Vector2D,
    pub p4: Vector2D,
    pub curve_type: SplineCurveType,
}

impl Default for SplineCurve {
    fn default() -> Self {
        Self::point(Vector2D::ZERO)
    }
}

impl SplineCurve {
    /// Construct a `Point` (`m`) segment.
    #[inline]
    pub const fn point(p1: Vector2D) -> Self {
        Self {
            p1,
            p2: Vector2D::INVALID,
            p3: Vector2D::INVALID,
            p4: Vector2D::INVALID,
            curve_type: SplineCurveType::Point,
        }
    }

    /// Construct a `Line` (`l`) segment from `p1` to `p2`.
    #[inline]
    pub const fn line(p1: Vector2D, p2: Vector2D) -> Self {
        Self {
            p1,
            p2,
            p3: Vector2D::INVALID,
            p4: Vector2D::INVALID,
            curve_type: SplineCurveType::Line,
        }
    }

    /// Construct a `Bicubic` (`b`) Bezier segment with control points `p1, p2, p3, p4`.
    #[inline]
    pub const fn bicubic(p1: Vector2D, p2: Vector2D, p3: Vector2D, p4: Vector2D) -> Self {
        Self {
            p1,
            p2,
            p3,
            p4,
            curve_type: SplineCurveType::Bicubic,
        }
    }

    /// Split the segment at parameter `t` in `[0, 1]` using linear interpolation or
    /// de Casteljau's algorithm for cubic Bezier curves.
    pub fn split(&self, t: f32) -> (Self, Self) {
        match self.curve_type {
            SplineCurveType::Line => {
                let m = self.p1 * (1.0 - t) + self.p2 * t;
                (Self::line(self.p1, m), Self::line(m, self.p2))
            }
            SplineCurveType::Bicubic => {
                let u = 1.0 - t;
                let p12 = self.p1 * u + self.p2 * t;
                let p23 = self.p2 * u + self.p3 * t;
                let p34 = self.p3 * u + self.p4 * t;
                let p123 = p12 * u + p23 * t;
                let p234 = p23 * u + p34 * t;
                let p1234 = p123 * u + p234 * t;

                (
                    Self::bicubic(self.p1, p12, p123, p1234),
                    Self::bicubic(p1234, p234, p34, self.p4),
                )
            }
            SplineCurveType::Point => (Self::point(self.p1), Self::point(self.p1)),
        }
    }

    /// Convert a `Line` segment into a smooth `Bicubic` curve using Anti-Grain Geometry
    /// Bezier interpolation (`http://antigrain.com/research/bezier_interpolation/index.html`).
    pub fn smooth(&mut self, p0: Vector2D, p5: Vector2D, smooth: f32) {
        if self.curve_type != SplineCurveType::Line || self.p1 == self.p2 {
            return;
        }
        let smooth = smooth.clamp(0.0, 1.0);

        let c1 = (p0 + self.p1) / 2.0;
        let c2 = (self.p1 + self.p2) / 2.0;
        let c3 = (self.p2 + p5) / 2.0;

        let len1 = (self.p1 - p0).len();
        let len2 = (self.p2 - self.p1).len();
        let len3 = (p5 - self.p2).len();

        let denom1 = len1 + len2;
        let denom2 = len2 + len3;
        let k1 = if denom1 > 0.0 { len1 / denom1 } else { 0.5 };
        let k2 = if denom2 > 0.0 { len2 / denom2 } else { 0.5 };

        let m1 = c1 + (c2 - c1) * k1;
        let m2 = c2 + (c3 - c2) * k2;

        let orig_p2 = self.p2;
        self.p4 = orig_p2;
        self.p3 = m2 + (c2 - m2) * smooth + orig_p2 - m2;
        self.p2 = m1 + (c2 - m1) * smooth + self.p1 - m1;
        self.curve_type = SplineCurveType::Bicubic;
    }

    /// Evaluate the curve at parameter `t` in `[0, 1]`.
    pub fn get_point(&self, t: f32) -> Vector2D {
        let u = 1.0 - t;
        match self.curve_type {
            SplineCurveType::Point => self.p1,
            SplineCurveType::Line => self.p1 * u + self.p2 * t,
            SplineCurveType::Bicubic => {
                self.p1 * (u * u * u)
                    + self.p2 * (3.0 * t * u * u)
                    + self.p3 * (3.0 * t * t * u)
                    + self.p4 * (t * t * t)
            }
        }
    }

    /// Return the endpoint of this segment (`p1` for Point, `p2` for Line, `p4` for Bicubic).
    #[inline]
    pub const fn end_point(&self) -> Vector2D {
        match self.curve_type {
            SplineCurveType::Point => self.p1,
            SplineCurveType::Line => self.p2,
            SplineCurveType::Bicubic => self.p4,
        }
    }

    /// Mutable reference to the endpoint of this segment.
    #[inline]
    pub fn end_point_mut(&mut self) -> &mut Vector2D {
        match self.curve_type {
            SplineCurveType::Point => &mut self.p1,
            SplineCurveType::Line => &mut self.p2,
            SplineCurveType::Bicubic => &mut self.p4,
        }
    }

    #[inline]
    fn closest_segment_part(pt1: Vector2D, pt2: Vector2D, pt3: Vector2D) -> f32 {
        let seg = pt2 - pt1;
        let sq_len = seg.square_len();
        if sq_len <= 1e-12 {
            return 0.0;
        }
        ((pt3 - pt1).dot(seg) / sq_len).clamp(0.0, 1.0)
    }

    #[inline]
    fn closest_segment_distance(pt1: Vector2D, pt2: Vector2D, pt3: Vector2D) -> f32 {
        let t = Self::closest_segment_part(pt1, pt2, pt3);
        (pt1 * (1.0 - t) + pt2 * t - pt3).len()
    }

    /// Return parameter `t` in `[0, 1]` for the point on the curve closest to `reference`.
    pub fn get_closest_param(&self, reference: Vector2D) -> f32 {
        match self.curve_type {
            SplineCurveType::Line => Self::closest_segment_part(self.p1, self.p2, reference),
            SplineCurveType::Bicubic => {
                const STEPS: usize = 100;
                let mut best_dist = f32::MAX;
                let mut best_t = 0.0_f32;
                for i in 0..=STEPS {
                    let t = i as f32 / STEPS as f32;
                    let dist = (self.get_point(t) - reference).square_len();
                    if dist < best_dist {
                        best_dist = dist;
                        best_t = t;
                    }
                }
                best_t
            }
            SplineCurveType::Point => 0.0,
        }
    }

    /// Return the closest point on the curve to `reference`.
    #[inline]
    pub fn get_closest_point(&self, reference: Vector2D) -> Vector2D {
        self.get_point(self.get_closest_param(reference))
    }

    /// Fast approximate distance from `reference` to this curve's convex hull / segment.
    pub fn get_quick_distance(&self, reference: Vector2D) -> f32 {
        if self.curve_type == SplineCurveType::Bicubic {
            let lens = [
                Self::closest_segment_distance(self.p1, self.p2, reference),
                Self::closest_segment_distance(self.p2, self.p3, reference),
                Self::closest_segment_distance(self.p3, self.p4, reference),
                Self::closest_segment_distance(self.p4, self.p1, reference),
                Self::closest_segment_distance(self.p1, self.p3, reference),
                Self::closest_segment_distance(self.p2, self.p4, reference),
            ];
            lens.into_iter().fold(f32::INFINITY, f32::min)
        } else {
            (self.get_closest_point(reference) - reference).len()
        }
    }

    /// Tessellate this curve into interleaved `[x, y, ...]` coordinates appended to `points`.
    ///
    /// Returns the number of 2D vertices appended.
    pub fn get_points(&self, points: &mut Vec<f32>) -> usize {
        match self.curve_type {
            SplineCurveType::Point => {
                points.push(self.p1.x);
                points.push(self.p1.y);
                1
            }
            SplineCurveType::Line => {
                points.push(self.p2.x);
                points.push(self.p2.y);
                1
            }
            SplineCurveType::Bicubic => {
                let approx_len = ((self.p2 - self.p1).len()
                    + (self.p3 - self.p2).len()
                    + (self.p4 - self.p3).len()) as usize;
                let steps = (approx_len / 8).max(1);
                for i in 0..=steps {
                    let t = i as f32 / steps as f32;
                    let p = self.get_point(t);
                    points.push(p.x);
                    points.push(p.y);
                }
                steps + 1
            }
        }
    }
}

/// Linear coordinate mapping between video canvas pixels and ASS script coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CoordTransform {
    pub video_pos: Vector2D,
    pub video_size: Vector2D,
    pub script_res: Vector2D,
}

impl Default for CoordTransform {
    fn default() -> Self {
        Self::identity()
    }
}

impl CoordTransform {
    /// Identity 1:1 coordinate transform (`video == script`).
    pub const fn identity() -> Self {
        Self {
            video_pos: Vector2D::ZERO,
            video_size: Vector2D::new(1.0, 1.0),
            script_res: Vector2D::new(1.0, 1.0),
        }
    }

    /// Construct a coordinate transform for a video viewport and script resolution.
    pub const fn new(video_pos: Vector2D, video_size: Vector2D, script_res: Vector2D) -> Self {
        Self {
            video_pos,
            video_size,
            script_res,
        }
    }

    /// Convert canvas/video pixel coordinates into ASS script coordinates.
    #[inline]
    pub fn to_script_coords(&self, vec: Vector2D) -> Vector2D {
        if self.video_size.x == 0.0 || self.video_size.y == 0.0 {
            return vec;
        }
        (vec - self.video_pos) * self.script_res / self.video_size
    }

    /// Convert ASS script coordinates into canvas/video pixel coordinates.
    #[inline]
    pub fn from_script_coords(&self, vec: Vector2D) -> Vector2D {
        if self.script_res.x == 0.0 || self.script_res.y == 0.0 {
            return vec;
        }
        vec * self.video_size / self.script_res + self.video_pos
    }
}

/// ASS vector drawing spline consisting of `m`, `l`, and `b` segments with power-of-two scaling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spline {
    pub curves: Vec<SplineCurve>,
    raw_scale: i32,
    scale: i32,
    transform: CoordTransform,
}

impl Default for Spline {
    fn default() -> Self {
        Self::new(CoordTransform::identity())
    }
}

impl Spline {
    /// Create an empty spline with default scale `1` (`scale_multiplier == 1`).
    pub fn new(transform: CoordTransform) -> Self {
        Self {
            curves: Vec::new(),
            raw_scale: 1,
            scale: 1,
            transform,
        }
    }

    /// Update the viewport <-> script coordinate transform.
    pub fn set_transform(&mut self, transform: CoordTransform) {
        self.transform = transform;
    }

    /// Current coordinate transform.
    #[inline]
    pub const fn transform(&self) -> CoordTransform {
        self.transform
    }

    /// Set the ASS vector clip scale parameter (`new_scale >= 1`).
    ///
    /// Coordinates are multiplied by `1 << (raw_scale - 1)` matching ASS `\clip(scale, ...)`.
    pub fn set_scale(&mut self, new_scale: i32) {
        self.raw_scale = new_scale.max(1);
        let shift = (self.raw_scale - 1).clamp(0, 30) as u32;
        self.scale = 1_i32 << shift;
    }

    /// Raw ASS scale exponent (`1` means `1x`, `2` means `2x`, `3` means `4x`, etc.).
    #[inline]
    pub const fn scale(&self) -> i32 {
        self.raw_scale
    }

    /// Power-of-two coordinate multiplier (`1 << (raw_scale - 1)`).
    #[inline]
    pub const fn scale_multiplier(&self) -> i32 {
        self.scale
    }

    #[inline]
    fn to_script(&self, vec: Vector2D) -> Vector2D {
        self.transform.to_script_coords(vec) * (self.scale as f32)
    }

    #[inline]
    fn from_script(&self, vec: Vector2D) -> Vector2D {
        self.transform.from_script_coords(vec / (self.scale as f32))
    }

    /// Returns `true` when the spline has no segments.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.curves.is_empty()
    }

    /// Number of segments in the spline.
    #[inline]
    pub fn len(&self) -> usize {
        self.curves.len()
    }

    /// Remove all segments.
    pub fn clear(&mut self) {
        self.curves.clear();
    }

    /// Encode this spline into an ASS vector drawing string, omitting repeated commands.
    pub fn encode_to_ass(&self) -> String {
        let mut result = String::with_capacity(self.curves.len() * 12);
        let mut last: char = '\0';

        for pt in &self.curves {
            match pt.curve_type {
                SplineCurveType::Point => {
                    if last != 'm' {
                        result.push_str("m ");
                        last = 'm';
                    }
                    result.push_str(&self.to_script(pt.p1).str_fmt(' ', 2));
                }
                SplineCurveType::Line => {
                    if last != 'l' {
                        result.push_str("l ");
                        last = 'l';
                    }
                    result.push_str(&self.to_script(pt.p2).str_fmt(' ', 2));
                }
                SplineCurveType::Bicubic => {
                    if last != 'b' {
                        result.push_str("b ");
                        last = 'b';
                    }
                    result.push_str(&self.to_script(pt.p2).str_fmt(' ', 2));
                    result.push(' ');
                    result.push_str(&self.to_script(pt.p3).str_fmt(' ', 2));
                    result.push(' ');
                    result.push_str(&self.to_script(pt.p4).str_fmt(' ', 2));
                }
            }
            result.push(' ');
        }
        result
    }

    /// Parse an ASS vector drawing string (`m`, `l`, `b` commands) into this spline.
    pub fn decode_from_ass(&mut self, s: &str) {
        self.curves.clear();
        let mut stack: Vec<f32> = Vec::with_capacity(6);
        let mut command = 'm';
        let mut pt = Vector2D::ZERO;

        for token in s.split_whitespace() {
            if let Ok(n) = token.parse::<f64>() {
                stack.push(n as f32);

                if stack.len() == 2 && command == 'm' {
                    pt = self.from_script(Vector2D::new(stack[0], stack[1]));
                    stack.clear();
                    self.curves.push(SplineCurve::point(pt));
                } else if stack.len() == 2 && command == 'l' {
                    if self.curves.is_empty() {
                        self.curves.push(SplineCurve::point(pt));
                    }
                    let end = self.from_script(Vector2D::new(stack[0], stack[1]));
                    self.curves.push(SplineCurve::line(pt, end));
                    pt = end;
                    stack.clear();
                } else if stack.len() == 6 && command == 'b' {
                    if self.curves.is_empty() {
                        self.curves.push(SplineCurve::point(pt));
                    }
                    let p2 = self.from_script(Vector2D::new(stack[0], stack[1]));
                    let p3 = self.from_script(Vector2D::new(stack[2], stack[3]));
                    let p4 = self.from_script(Vector2D::new(stack[4], stack[5]));
                    self.curves.push(SplineCurve::bicubic(pt, p2, p3, p4));
                    pt = p4;
                    stack.clear();
                }
            } else if token.len() == 1 {
                if let Some(ch) = token.chars().next() {
                    command = ch;
                    stack.clear();
                }
            }
        }
    }

    /// Move a control point (`point` in `0..=3`) of segment `curve_idx`, keeping adjacent
    /// connected segments synchronized.
    pub fn move_point(&mut self, curve_idx: usize, point: usize, pos: Vector2D) {
        if curve_idx >= self.curves.len() {
            return;
        }
        let next_idx = if curve_idx + 1 < self.curves.len()
            && self.curves[curve_idx + 1].curve_type != SplineCurveType::Point
        {
            Some(curve_idx + 1)
        } else {
            None
        };

        let curve_type = self.curves[curve_idx].curve_type;
        match point {
            0 => {
                self.curves[curve_idx].p1 = pos;
                if curve_idx > 0 && curve_type != SplineCurveType::Point {
                    *self.curves[curve_idx - 1].end_point_mut() = pos;
                }
                if let Some(n) = next_idx {
                    if curve_type == SplineCurveType::Point {
                        self.curves[n].p1 = pos;
                    }
                }
            }
            1 => {
                self.curves[curve_idx].p2 = pos;
                if let Some(n) = next_idx {
                    if curve_type == SplineCurveType::Line {
                        self.curves[n].p1 = pos;
                    }
                }
            }
            2 => {
                self.curves[curve_idx].p3 = pos;
            }
            3 => {
                self.curves[curve_idx].p4 = pos;
                if let Some(n) = next_idx {
                    self.curves[n].p1 = pos;
                }
            }
            _ => {}
        }
    }

    /// Smooth all `Line` segments in the spline into `Bicubic` curves.
    pub fn smooth(&mut self, smooth: f32) {
        let n = self.curves.len();
        if n < 3 {
            return;
        }
        // Snapshot neighbor positions matching upstream in-place iteration order.
        for i in 0..n {
            let prev_idx = if i > 0 { i - 1 } else { n - 1 };
            let next_idx = if i + 1 < n { i + 1 } else { 0 };
            let prev_p1 = self.curves[prev_idx].p1;
            let next_end = self.curves[next_idx].end_point();
            self.curves[i].smooth(prev_p1, next_end, smooth);
        }
    }

    /// Tessellate the entire spline into `(points, contour_first, contour_count)`.
    pub fn get_point_list(&self) -> (Vec<f32>, Vec<usize>, Vec<usize>) {
        let mut first = Vec::new();
        let mut count = Vec::new();
        let mut points = Vec::with_capacity((self.curves.len() + 1) * 2);
        let mut cur_count = 0usize;

        for elem in &self.curves {
            if elem.curve_type == SplineCurveType::Point {
                if cur_count > 0 {
                    count.push(cur_count);
                }
                first.push(points.len() / 2);
                cur_count = 0;
            }
            cur_count += elem.get_points(&mut points);
        }

        if !first.is_empty() || cur_count > 0 {
            count.push(cur_count);
        }
        (points, first, count)
    }

    /// Tessellate a single segment into `[x, y, ...]` coordinates.
    pub fn get_curve_points(&self, curve_idx: usize) -> Vec<f32> {
        let mut points = Vec::new();
        let Some(curve) = self.curves.get(curve_idx) else {
            return points;
        };
        match curve.curve_type {
            SplineCurveType::Line => {
                points.push(curve.p1.x);
                points.push(curve.p1.y);
                points.push(curve.p2.x);
                points.push(curve.p2.y);
            }
            SplineCurveType::Bicubic => {
                curve.get_points(&mut points);
            }
            SplineCurveType::Point => {}
        }
        points
    }

    /// Find the closest parametric point `(curve_idx, t, point)` to `reference`,
    /// including the implicit closing edge from `last.end_point()` back to `first.p1`.
    ///
    /// When the closest point lies on the closing edge, returns `curve_idx == self.curves.len()`.
    pub fn get_closest_parametric_point(&self, reference: Vector2D) -> Option<(usize, f32, Vector2D)> {
        if self.curves.is_empty() {
            return None;
        }
        let closing = SplineCurve::line(
            self.curves.last()?.end_point(),
            self.curves.first()?.p1,
        );

        let mut closest_sq = f32::INFINITY;
        let mut best_idx = 0usize;
        let mut best_t = 0.0_f32;
        let mut best_pt = self.curves[0].p1;

        for (i, cur) in self
            .curves
            .iter()
            .chain(std::iter::once(&closing))
            .enumerate()
        {
            let param = cur.get_closest_param(reference);
            let p = cur.get_point(param);
            let dist_sq = (p - reference).square_len();
            if dist_sq < closest_sq {
                closest_sq = dist_sq;
                best_t = param;
                best_idx = i;
                best_pt = p;
            }
        }

        Some((best_idx, best_t, best_pt))
    }

    /// Return the closest point on the spline (or its closing edge) to `reference`.
    pub fn get_closest_point(&self, reference: Vector2D) -> Option<Vector2D> {
        self.get_closest_parametric_point(reference)
            .map(|(_, _, pt)| pt)
    }
}
