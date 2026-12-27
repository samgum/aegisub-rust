//! Screen-space transforms and edge filters used by the ASS rasterizer.
use tiny_skia::{Path, PathBuilder, PathSegment, Pixmap, Point, Transform};

use super::{compute_pixmap_bounds, RunState};

/// tiny-skia transforms are affine. For X/Y rotations, first apply the
/// ordinary shear/Z rotation, then project each contour around the ASS origin.
pub(super) fn project(
    path: Path,
    state: &RunState,
    affine: Transform,
    origin: (f64, f64),
    scale_y: f64,
) -> Option<Path> {
    let (ox, oy) = origin;
    let (sx, cx) = (-state.frx).to_radians().sin_cos();
    let (sy, cy) = state.fry.to_radians().sin_cos();
    // The reference distance is specified in 26.6 fixed-point units.
    let distance = (20000.0 / 64.0) * scale_y;
    let map = |mut p: Point| {
        affine.map_point(&mut p);
        let x = f64::from(p.x) - ox;
        let y = f64::from(p.y) - oy;
        let depth = x * sy + y * sx * cy;
        let factor = distance / (distance + depth).max(distance / 100.0);
        Point::from_xy(
            (ox + factor * (x * cy - y * sx * sy)) as f32,
            (oy + factor * y * cx) as f32,
        )
    };
    let mut result = PathBuilder::new();
    for segment in path.segments() {
        match segment {
            PathSegment::MoveTo(a) => {
                let a = map(a);
                result.move_to(a.x, a.y);
            }
            PathSegment::LineTo(a) => {
                let a = map(a);
                result.line_to(a.x, a.y);
            }
            PathSegment::QuadTo(a, b) => {
                let (a, b) = (map(a), map(b));
                result.quad_to(a.x, a.y, b.x, b.y);
            }
            PathSegment::CubicTo(a, b, c) => {
                let (a, b, c) = (map(a), map(b), map(c));
                result.cubic_to(a.x, a.y, b.x, b.y, c.x, c.y);
            }
            PathSegment::Close => result.close(),
        }
    }
    result.finish()
}

/// Blur premultiplied colors and alpha together. Restrict scratch storage
/// and both passes to the ink rectangle plus the finite kernel support.
pub(super) fn filter(layer: &mut Pixmap, sigma: f64, edge_passes: usize) {
    let bounds = compute_pixmap_bounds(layer);
    if !bounds.has_pixels {
        return;
    }
    let sigma = sigma.clamp(0.0, 24.0);
    let edge_passes = edge_passes.min(32);
    let radius = (3.0 * sigma).ceil() as usize;
    let padding = (radius + edge_passes) as i32;
    let x = (bounds.left - padding).max(0) as usize;
    let y = (bounds.top - padding).max(0) as usize;
    let w = (bounds.right + padding).min(layer.width() as i32) as usize - x;
    let h = (bounds.bottom + padding).min(layer.height() as i32) as usize - y;
    let pitch = layer.width() as usize * 4;
    let mut tmp = vec![0; w * h * 4];
    let data = &mut layer.data_mut()[y * pitch + x * 4..];
    let mut convolve = |kernel: &[u32]| {
        for row in 0..h {
            let src = &data[row * pitch..][..w * 4];
            let dst = &mut tmp[row * w * 4..][..w * 4];
            filter_strip(src, dst, w, 4, 4, kernel);
        }
        for column in 0..w {
            filter_strip(
                &tmp[column * 4..],
                &mut data[column * 4..],
                h,
                w * 4,
                pitch,
                kernel,
            );
        }
    };
    if sigma > 0.05 {
        let mut kernel: Vec<f64> = (0..=radius)
            .map(|k| (-0.5 * (k as f64 / sigma).powi(2)).exp())
            .collect();
        let sum = kernel[0] + 2.0 * kernel[1..].iter().sum::<f64>();
        for value in &mut kernel {
            *value = (*value * 65536.0 / sum).round();
        }
        let mut weights: Vec<u32> = kernel.iter().map(|k| *k as u32).collect();
        weights[0] = 65536 - 2 * weights[1..].iter().sum::<u32>();
        convolve(&weights);
    }
    for _ in 0..edge_passes {
        // \be repeats a separable 1:2:1 low-pass filter.
        convolve(&[32768, 16384]);
    }
}

// Use fixed-point weights. Pixels past the frame edges are transparent.
fn filter_strip(
    src: &[u8],
    dst: &mut [u8],
    len: usize,
    step: usize,
    out_step: usize,
    kernel: &[u32],
) {
    let radius = kernel.len() - 1;
    for index in 0..len {
        let mut channels = [32768u32; 4];
        for sample in index.saturating_sub(radius)..=(index + radius).min(len - 1) {
            let pixel = &src[sample * step..][..4];
            if pixel[3] == 0 {
                continue;
            }
            let weight = kernel[index.abs_diff(sample)];
            for channel in 0..4 {
                channels[channel] += u32::from(pixel[channel]) * weight;
            }
        }
        for channel in 0..4 {
            dst[index * out_step + channel] = (channels[channel] >> 16) as u8;
        }
    }
}
