//! Resolve faces once per style, then fall back per code point. Use the very
//! same glyph for measuring, wrapping and drawing, including in headless CI.
use std::num::NonZeroUsize;
use std::sync::{Arc, LazyLock};

use ab_glyph::{Font, FontArc, FontVec, GlyphId, OutlineCurve, PxScale, ScaleFont};
use aegisub_ass::{AssAttachment, AssEntryGroup};
use fontdb::{Database, Family, Query, Stretch, Style, Weight};
use lru::LruCache;
use parking_lot::Mutex;
use tiny_skia::{Path, PathBuilder, Transform};

use super::RunState;

static BUNDLED: LazyLock<Arc<Face>> = LazyLock::new(|| {
    let font = FontArc::try_from_slice(crate::BUNDLED_CJK_FONT)
        .expect("bundled Noto Sans CJK SC is invalid");
    Face::new(font, false, false)
});

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    family: String,
    bold: bool,
    italic: bool,
}

pub(super) struct FontResolver {
    system: Database,
    extra: Database,
    embedded: Database,
    attachments: Vec<AssAttachment>,
    // Bound both the number of loaded TTCs and the per-face outline cache.
    resolved: Mutex<LruCache<Key, Arc<Face>>>,
}

// A measurement snapshot shares the same resolver. Detach only when
// the set of registered fonts changes while a snapshot is still in use.
impl Clone for FontResolver {
    fn clone(&self) -> Self {
        Self {
            extra: self.extra.clone(),
            embedded: self.embedded.clone(),
            attachments: self.attachments.clone(),
            ..Self::new(self.system.clone())
        }
    }
}

impl FontResolver {
    pub(super) fn new(system: Database) -> Self {
        Self {
            system,
            extra: Database::new(),
            embedded: Database::new(),
            attachments: Vec::new(),
            resolved: Mutex::new(LruCache::new(NonZeroUsize::new(12).unwrap())),
        }
    }

    pub(super) fn add_font(&mut self, data: Vec<u8>) {
        self.extra.load_font_data(data);
        self.resolved.get_mut().clear();
    }

    pub(super) fn sync(current: &mut Arc<Self>, attachments: &[AssAttachment]) -> bool {
        let fonts = attachments
            .iter()
            .filter(|a| a.group() == AssEntryGroup::Font);
        if fonts.clone().eq(&current.attachments) {
            return false;
        }
        let resolver = Arc::make_mut(current);
        resolver.attachments = fonts.cloned().collect();
        resolver.embedded = Database::new();
        for attachment in &resolver.attachments {
            resolver.embedded.load_font_data(attachment.decode_bytes());
        }
        resolver.resolved.get_mut().clear();
        true
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    pub(super) fn visit_fonts(&self, mut add: impl FnMut(&str, &[u8])) {
        for attachment in &self.attachments {
            add(&attachment.filename, &attachment.decode_bytes());
        }
        // Pass a collection once; libass enumerates TTC face indices.
        for face in self.extra.faces().filter(|face| face.index == 0) {
            self.extra
                .with_face_data(face.id, |data, _| add("registered.ttf", data));
        }
    }

    pub(super) fn resolve(&self, state: &RunState) -> Arc<Face> {
        let key = Key {
            family: state
                .font
                .trim()
                .trim_start_matches('@')
                .to_ascii_lowercase(),
            bold: state.bold,
            italic: state.italic,
        };
        if let Some(face) = self.resolved.lock().get(&key) {
            return face.clone();
        }

        let load = |db: &Database| -> Option<Arc<Face>> {
            // fontdb family matching is case sensitive. Match localized names
            // as well as the PostScript name used by some ASS generators.
            let mut names = db.faces().flat_map(|face| &face.families);
            let id = if let Some((name, _)) =
                names.find(|(name, _)| name.eq_ignore_ascii_case(&key.family))
            {
                db.query(&Query {
                    families: &[Family::Name(name)],
                    weight: if key.bold {
                        Weight::BOLD
                    } else {
                        Weight::NORMAL
                    },
                    stretch: Stretch::Normal,
                    style: if key.italic {
                        Style::Italic
                    } else {
                        Style::Normal
                    },
                })?
            } else {
                db.faces()
                    .find(|f| f.post_script_name.eq_ignore_ascii_case(&key.family))?
                    .id
            };
            let info = db.face(id)?;
            db.with_face_data(id, |bytes, index| {
                let font = FontVec::try_from_vec_and_index(bytes.to_vec(), index).ok()?;
                Some(Face::new(
                    font.into(),
                    info.weight.0 >= 600,
                    info.style != Style::Normal,
                ))
            })?
        };
        let face = load(&self.embedded)
            .or_else(|| load(&self.extra))
            .or_else(|| load(&self.system))
            .unwrap_or_else(|| BUNDLED.clone());
        self.resolved.lock().put(key, face.clone());
        face
    }
}

pub(super) struct Face {
    font: FontArc,
    bold: bool,
    italic: bool,
    paths: Mutex<LruCache<GlyphId, Option<Path>>>,
}

impl Face {
    fn new(font: FontArc, bold: bool, italic: bool) -> Arc<Self> {
        Arc::new(Self {
            font,
            bold,
            italic,
            paths: Mutex::new(LruCache::new(NonZeroUsize::new(1024).unwrap())),
        })
    }

    pub(super) fn glyph(self: &Arc<Self>, ch: char, state: &RunState, sx: f64, sy: f64) -> Glyph {
        let mut face = self;
        let mut id = face.font.glyph_id(ch);
        if id == GlyphId(0) {
            face = &BUNDLED;
            id = face.font.glyph_id(ch);
        }
        if id == GlyphId(0) {
            id = face.font.glyph_id('\u{fffd}');
            if id == GlyphId(0) {
                id = face.font.glyph_id('?');
            }
        }
        let scale = PxScale {
            x: (state.fontsize * sx * state.scalex / 100.0) as f32,
            y: (state.fontsize * sy * state.scaley / 100.0) as f32,
        };
        let scaled = face.font.as_scaled(scale);
        let invisible = ch.is_control()
            || matches!(ch, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{e0100}'..='\u{e01ef}');
        let advance = if invisible {
            0.0
        } else {
            scaled.h_advance(id) as f64 + state.spacing * sx * state.scalex / 100.0
        };
        Glyph {
            face: face.clone(),
            id,
            scale,
            visible: !invisible && !ch.is_whitespace() && scale.x > 0.0 && scale.y > 0.0,
            advance,
            ascent: scaled.ascent() as f64,
            descent: -scaled.descent() as f64,
            line_gap: scaled.line_gap().max(0.0) as f64,
        }
    }

    fn path(&self, id: GlyphId) -> Option<Path> {
        if let Some(path) = self.paths.lock().get(&id) {
            return path.clone();
        }
        let path = self.font.outline(id).and_then(|outline| {
            let mut builder = PathBuilder::new();
            let mut last = None;
            for curve in outline.curves {
                let from = match curve {
                    OutlineCurve::Line(p, _)
                    | OutlineCurve::Quad(p, _, _)
                    | OutlineCurve::Cubic(p, _, _, _) => p,
                };
                if last != Some(from) {
                    if last.is_some() {
                        builder.close();
                    }
                    builder.move_to(from.x, from.y);
                }
                last = Some(match curve {
                    OutlineCurve::Line(_, p) => {
                        builder.line_to(p.x, p.y);
                        p
                    }
                    OutlineCurve::Quad(_, a, p) => {
                        builder.quad_to(a.x, a.y, p.x, p.y);
                        p
                    }
                    OutlineCurve::Cubic(_, a, b, p) => {
                        builder.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y);
                        p
                    }
                });
            }
            builder.close();
            builder.finish()
        });
        self.paths.lock().put(id, path.clone());
        path
    }
}

pub(super) struct Glyph {
    face: Arc<Face>,
    id: GlyphId,
    scale: PxScale,
    visible: bool,
    pub(super) advance: f64,
    pub(super) ascent: f64,
    pub(super) descent: f64,
    pub(super) line_gap: f64,
}

impl Glyph {
    pub(super) fn path(&self, state: &RunState, x: f64, baseline: f64) -> Option<Path> {
        if !self.visible {
            return None;
        }
        let font = &self.face.font;
        let h = (font.ascent_unscaled() - font.descent_unscaled()).max(1.0);
        let sx = self.scale.x / h;
        let sy = self.scale.y / h;
        let slant = if state.italic && !self.face.italic {
            0.20 * sx
        } else {
            0.0
        };
        self.face.path(self.id)?.transform(Transform::from_row(
            sx,
            0.0,
            slant,
            -sy,
            x as f32,
            baseline as f32,
        ))
    }

    pub(super) fn bold_stroke(&self, state: &RunState) -> f32 {
        if state.bold && !self.face.bold {
            self.scale.y * 0.03125
        } else {
            0.0
        }
    }
}
