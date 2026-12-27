//! Resolution resampling (`ResampleResolution`) including all 4 AR modes,
//! `LayoutResX/Y` scaling, style/dialogue/override/`\p` drawing transforms, and YCbCr
//! colorspace matrix conversion.
//!
//! Faithful port of `src/resolution_resampler.h` and `src/resolution_resampler.cpp`.

use aegisub_core::color::Color;
use aegisub_core::ycbcr::{HeaderColorspace, YCbCrConverter, YCbCrMatrix, YCbCrRange};
use serde::{Deserialize, Serialize};

use crate::dialogue::AssDialogue;
use crate::file::AssFile;
use crate::override_tag::{AssDialogueBlock, AssOverrideParameter, AssParameterClass, VariableDataType};
use crate::style::AssStyle;
use crate::{float_to_string, Error, Result};

const LEFT: usize = 0;
const RIGHT: usize = 1;
const TOP: usize = 2;
const BOTTOM: usize = 3;

/// Strategy to reconcile mismatched source and destination aspect ratios.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResampleARMode {
    Stretch,
    AddBorder,
    RemoveBorder,
    Manual,
}

impl Default for ResampleARMode {
    fn default() -> Self {
        Self::Stretch
    }
}

/// Configuration parameters for [`resample_resolution`].
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResampleSettings {
    /// Margin adjustments `[Left, Right, Top, Bottom]`.
    pub margin: [i32; 4],
    /// Source X resolution.
    pub source_x: i32,
    /// Source Y resolution.
    pub source_y: i32,
    /// Destination X resolution.
    pub dest_x: i32,
    /// Destination Y resolution.
    pub dest_y: i32,
    /// Aspect-ratio mismatch handling mode.
    pub ar_mode: ResampleARMode,
    /// Optional YCbCr `(source, destination)` colorspace conversion.
    pub matrix_conversion: Option<((YCbCrMatrix, YCbCrRange), (YCbCrMatrix, YCbCrRange))>,
}

struct ResampleState {
    margin: [i32; 4],
    rx: f64,
    ry: f64,
    rm: f64,
    ar: f64,
    conv: Option<YCbCrConverter>,
}

/// Scale and shift all coordinate pairs in an ASS vector drawing string.
///
/// Exact port of `transform_drawing` in `src/resolution_resampler.cpp`.
pub fn transform_drawing(
    drawing: &str,
    shift_x: i32,
    shift_y: i32,
    scale_x: f64,
    scale_y: f64,
) -> String {
    let mut is_x = true;
    let mut out = String::with_capacity(drawing.len());

    for cur in drawing.split(' ') {
        if let Ok(mut val) = cur.parse::<f64>() {
            if val.is_finite() {
                if is_x {
                    val = (val + shift_x as f64) * scale_x;
                } else {
                    val = (val + shift_y as f64) * scale_y;
                }
                out.push_str(&float_to_string(val, 3));
                out.push(' ');
                is_x = !is_x;
                continue;
            }
        }
        if cur.len() == 1 {
            let c = cur.as_bytes()[0].to_ascii_lowercase() as char;
            if matches!(c, 'm' | 'n' | 'l' | 'b' | 's' | 'p' | 'c') {
                is_x = true;
                out.push(c);
                out.push(' ');
            }
        }
    }

    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn resample_tag_param(state: &ResampleState, cur: &mut AssOverrideParameter) {
    let mut resizer = 1.0_f64;
    let mut shift = 0_i32;

    match cur.classification {
        AssParameterClass::AbsoluteSizeX => resizer = state.rx,
        AssParameterClass::AbsoluteSizeY => resizer = state.ry,
        AssParameterClass::AbsoluteSizeXY => resizer = state.rm,
        AssParameterClass::AbsolutePosX => {
            resizer = state.rx;
            shift = state.margin[LEFT];
        }
        AssParameterClass::AbsolutePosY => {
            resizer = state.ry;
            shift = state.margin[TOP];
        }
        AssParameterClass::RelativeSizeX => resizer = state.ar,
        AssParameterClass::RelativeSizeY => {}
        AssParameterClass::Drawing => {
            if let Some(s) = cur.get_str() {
                let transformed = transform_drawing(
                    &s,
                    state.margin[LEFT],
                    state.margin[TOP],
                    state.rx,
                    state.ry,
                );
                cur.set_str(transformed);
            }
            return;
        }
        AssParameterClass::Color => {
            if let Some(ref conv) = state.conv {
                let c = cur.get_color(Color::default());
                let converted = conv.color_rgb_to_rgb(c);
                cur.set_str(converted.ass_override_formatted());
            }
            return;
        }
        _ => return,
    }

    match cur.param_type() {
        VariableDataType::Float => {
            cur.set_float((cur.get_float(0.0) + shift as f64) * resizer);
        }
        VariableDataType::Int => {
            cur.set_int(((cur.get_int(0) + shift) as f64 * resizer + 0.5) as i32);
        }
        _ => {}
    }
}

fn resample_line(state: &ResampleState, diag: &mut AssDialogue) {
    if diag.comment
        && (diag.effect.starts_with("template") || diag.effect.starts_with("code"))
    {
        return;
    }

    let mut blocks = diag.parse_tags();
    for block in &mut blocks {
        match block {
            AssDialogueBlock::Override(ref mut ovr) => {
                ovr.process_parameters(&mut |_name, param| {
                    resample_tag_param(state, param);
                });
            }
            AssDialogueBlock::Drawing { ref mut text, .. } => {
                *text = transform_drawing(text, 0, 0, state.rx / state.ar, state.ry);
            }
            _ => {}
        }
    }

    for i in 0..3 {
        if diag.margin[i] != 0 {
            let scale = if i < 2 { state.rx } else { state.ry };
            diag.margin[i] = ((diag.margin[i] + state.margin[i]) as f64 * scale + 0.5) as i32;
        }
    }

    diag.update_text(&blocks);
}

fn resample_style(state: &ResampleState, style: &mut AssStyle) {
    style.fontsize = ((style.fontsize * state.ry + 0.5) as i32) as f64;
    style.outline_w *= state.ry;
    style.shadow_w *= state.ry;
    style.spacing *= state.ry;
    style.scalex *= state.ar;
    for i in 0..3 {
        let scale = if i < 2 { state.rx } else { state.ry };
        style.margin[i] = ((style.margin[i] + state.margin[i]) as f64 * scale + 0.5) as i32;
    }
    if let Some(ref conv) = state.conv {
        style.primary = conv.color_rgb_to_rgb(style.primary);
        style.secondary = conv.color_rgb_to_rgb(style.secondary);
        style.outline = conv.color_rgb_to_rgb(style.outline);
        style.shadow = conv.color_rgb_to_rgb(style.shadow);
    }
    style.update_data();
}

/// Resample all styles, dialogue events, override tags, drawings, `PlayResX/Y`, `LayoutResX/Y`,
/// and optional `YCbCr Matrix` in `ass` according to `settings`.
///
/// Exact port of `ResampleResolution` in `src/resolution_resampler.cpp`.
pub fn resample_resolution(ass: &mut AssFile, mut settings: ResampleSettings) -> Result<()> {
    if settings.source_x <= 0 || settings.source_y <= 0 || settings.dest_x <= 0 || settings.dest_y <= 0 {
        return Err(Error::Internal(
            "Source and destination resolutions must be positive".into(),
        ));
    }

    let mut horizontal_stretch = 1.0_f64;
    let mut old_ar = settings.source_x as f64 / settings.source_y as f64;
    let new_ar = settings.dest_x as f64 / settings.dest_y as f64;
    let mut border_horizontally = new_ar > old_ar;

    // Don't convert aspect ratio if it's within 1% (e.g. 848x480 <-> 1280x720 is 0.006)
    if (old_ar - new_ar).abs() / new_ar > 0.01 {
        match settings.ar_mode {
            ResampleARMode::RemoveBorder => {
                border_horizontally = !border_horizontally;
                if border_horizontally {
                    let m = ((settings.source_y as f64 * new_ar - settings.source_x as f64) / 2.0)
                        as i32;
                    settings.margin[LEFT] = m;
                    settings.margin[RIGHT] = m;
                } else {
                    let m = ((settings.source_x as f64 / new_ar - settings.source_y as f64) / 2.0)
                        as i32;
                    settings.margin[TOP] = m;
                    settings.margin[BOTTOM] = m;
                }
            }
            ResampleARMode::AddBorder => {
                if border_horizontally {
                    let m = ((settings.source_y as f64 * new_ar - settings.source_x as f64) / 2.0)
                        as i32;
                    settings.margin[LEFT] = m;
                    settings.margin[RIGHT] = m;
                } else {
                    let m = ((settings.source_x as f64 / new_ar - settings.source_y as f64) / 2.0)
                        as i32;
                    settings.margin[TOP] = m;
                    settings.margin[BOTTOM] = m;
                }
            }
            ResampleARMode::Stretch => {
                horizontal_stretch = new_ar / old_ar;
            }
            ResampleARMode::Manual => {
                let adj_x = (settings.source_x + settings.margin[LEFT] + settings.margin[RIGHT])
                    as f64;
                let adj_y = (settings.source_y + settings.margin[TOP] + settings.margin[BOTTOM])
                    as f64;
                if adj_y != 0.0 {
                    old_ar = adj_x / adj_y;
                    if (old_ar - new_ar).abs() / new_ar > 0.01 {
                        horizontal_stretch = new_ar / old_ar;
                    }
                }
            }
        }
    }

    // Update LayoutResX/Y before adding margins to source_x/source_y
    let (lrx, lry) = ass.get_layout_resolution();
    let mut new_lrx = 0_i32;
    let mut new_lry = 0_i32;
    if lrx != 0 && lry != 0 {
        new_lry = lry
            + ((lry as f64 * (settings.margin[TOP] + settings.margin[BOTTOM]) as f64)
                / settings.source_y as f64)
                .round() as i32;
        new_lrx = (lrx as f64
            * (new_lry as f64 / lry as f64)
            * (settings.dest_x as f64 / settings.dest_y as f64)
            / (settings.source_x as f64 / settings.source_y as f64))
            .round() as i32;
    }

    settings.source_x += settings.margin[LEFT] + settings.margin[RIGHT];
    settings.source_y += settings.margin[TOP] + settings.margin[BOTTOM];

    if settings.source_x <= 0 || settings.source_y <= 0 {
        return Err(Error::Internal(
            "Effective source resolution after margin adjustment must be positive".into(),
        ));
    }

    let rx = settings.dest_x as f64 / settings.source_x as f64;
    let ry = settings.dest_y as f64 / settings.source_y as f64;
    let rm = if rx == ry { rx } else { (rx * ry).sqrt() };

    let conv = match settings.matrix_conversion {
        Some((src, dst)) if src != dst => Some(YCbCrConverter::between(src, dst)?),
        _ => None,
    };

    let state = ResampleState {
        margin: settings.margin,
        rx,
        ry,
        rm,
        ar: horizontal_stretch,
        conv,
    };

    for style in &mut ass.styles {
        resample_style(&state, style);
    }
    for diag in &mut ass.events {
        resample_line(&state, diag);
    }

    ass.set_script_info("PlayResX", &settings.dest_x.to_string());
    ass.set_script_info("PlayResY", &settings.dest_y.to_string());

    if let Some((_, (dst_mat, dst_range))) = settings.matrix_conversion {
        let hdr_str = HeaderColorspace::new(dst_mat, dst_range)
            .to_best_practice()
            .to_header_string()
            .unwrap_or("");
        ass.set_script_info("YCbCr Matrix", hdr_str);
    }

    if lrx != 0 && lry != 0 {
        ass.set_script_info("LayoutResX", &new_lrx.to_string());
        ass.set_script_info("LayoutResY", &new_lry.to_string());
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_file_640x480() -> AssFile {
        let mut f = AssFile::new();
        f.load_default_with_resolution(false, Some((640, 480)));
        f.set_script_info("LayoutResX", "640");
        f.set_script_info("LayoutResY", "480");

        let mut d = AssDialogue::new();
        d.margin = [20, 20, 10];
        d.text = r"{\pos(320,240)\fs40\bord2\clip(m 0 0 l 100 0 100 100)\p1}m 0 0 l 10 20{\p0}"
            .to_string();
        f.events.push(d);

        // Template comment must be skipped!
        let mut tmpl = AssDialogue::new();
        tmpl.comment = true;
        tmpl.effect = "template line".into();
        tmpl.text = r"{\pos(100,100)}!line.text!".into();
        f.events.push(tmpl);

        // Code comment must also be skipped!
        let mut code = AssDialogue::new();
        code.comment = true;
        code.effect = "code once".into();
        code.text = r"{\pos(50,50)}x = 1".into();
        f.events.push(code);

        f
    }

    #[test]
    fn resample_add_border_4_3_to_16_9() {
        let mut f = sample_file_640x480();
        let settings = ResampleSettings {
            margin: [0; 4],
            source_x: 640,
            source_y: 480,
            dest_x: 1280,
            dest_y: 720,
            ar_mode: ResampleARMode::AddBorder,
            matrix_conversion: None,
        };
        resample_resolution(&mut f, settings).unwrap();

        assert_eq!(f.get_resolution(), (1280, 720));
        // AddBorder pillarboxes 640x480 -> effective width 853.33 -> margin L=R=106, source_x=852, rx~1.502, ry=1.5
        // Style scalex remains 100.0 (no stretch)
        assert!((f.styles[0].scalex - 100.0).abs() < 1e-6);
        assert_eq!(f.styles[0].fontsize, 72.0); // 48 * 1.5
        // LayoutRes updated: new_lry = 480, new_lrx = round(640 * 1.0 * (16/9) / (4/3)) = 853
        assert_eq!(f.get_layout_resolution(), (853, 480));
        // Template & code comments untouched
        assert_eq!(f.events[1].text, r"{\pos(100,100)}!line.text!");
        assert_eq!(f.events[2].text, r"{\pos(50,50)}x = 1");
    }

    #[test]
    fn resample_stretch_remove_border_manual_and_ycbcr() {
        // Stretch 640x480 -> 1280x720 (ar = (16/9)/(4/3) = 4/3 = 1.333...)
        let mut f_stretch = sample_file_640x480();
        resample_resolution(
            &mut f_stretch,
            ResampleSettings {
                margin: [0; 4],
                source_x: 640,
                source_y: 480,
                dest_x: 1280,
                dest_y: 720,
                ar_mode: ResampleARMode::Stretch,
                matrix_conversion: Some((
                    (YCbCrMatrix::Smpte170M, YCbCrRange::Mpeg),
                    (YCbCrMatrix::Bt709, YCbCrRange::Mpeg),
                )),
            },
        )
        .unwrap();
        assert!((f_stretch.styles[0].scalex - 133.333333).abs() < 0.01);
        assert_eq!(f_stretch.get_script_info("YCbCr Matrix"), "TV.709");
        // Drawing scaled by rx/ar = 2.0 / (4/3) = 1.5 in X and ry = 1.5 in Y -> (10,20) -> (15,30)
        assert!(f_stretch.events[0].text.contains("m 0 0 l 15 30"));

        // RemoveBorder 640x480 -> 1280x720 crops top & bottom (negative top/bottom margins = -60 each)
        let mut f_crop = sample_file_640x480();
        resample_resolution(
            &mut f_crop,
            ResampleSettings {
                margin: [0; 4],
                source_x: 640,
                source_y: 480,
                dest_x: 1280,
                dest_y: 720,
                ar_mode: ResampleARMode::RemoveBorder,
                matrix_conversion: None,
            },
        )
        .unwrap();
        // Effective source_y = 480 - 120 = 360 -> ry = 720/360 = 2.0 -> fontsize 48*2 = 96
        assert_eq!(f_crop.styles[0].fontsize, 96.0);
        // LayoutResY = 480 + round(480 * -120 / 480) = 360
        assert_eq!(f_crop.get_layout_resolution().1, 360);

        // Manual mode with explicit margins [106, 106, 0, 0] -> AR matches 16:9 within 1% -> no stretch
        let mut f_manual = sample_file_640x480();
        resample_resolution(
            &mut f_manual,
            ResampleSettings {
                margin: [106, 106, 0, 0],
                source_x: 640,
                source_y: 480,
                dest_x: 1280,
                dest_y: 720,
                ar_mode: ResampleARMode::Manual,
                matrix_conversion: None,
            },
        )
        .unwrap();
        assert!((f_manual.styles[0].scalex - 100.0).abs() < 1e-6);
    }
}
