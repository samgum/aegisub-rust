//! Optional desktop libass ABI 9 backend.
//!
//! The dynamic library outlives all handles. Each provider owns an isolated
//! library, renderer and track; all calls on them are serialized by its mutex.
use std::ffi::{c_char, c_int, c_void, CString};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use aegisub_ass::{AssDialogue, AssFile};
use aegisub_video::VideoFrame;
use libloading::Library;

use super::{face::FontResolver, RenderedBounds};

type Handle = *mut c_void;

// Stable prefix of ASS_Image, up to and including the linked-list pointer.
#[repr(C)]
struct Image {
    w: c_int,
    h: c_int,
    stride: c_int,
    bitmap: *const u8,
    color: u32,
    x: c_int,
    y: c_int,
    next: *const Image,
}

struct Api {
    _library: Library,
    init: unsafe extern "C" fn() -> Handle,
    done: unsafe extern "C" fn(Handle),
    renderer_init: unsafe extern "C" fn(Handle) -> Handle,
    renderer_done: unsafe extern "C" fn(Handle),
    add_font: unsafe extern "C" fn(Handle, *const c_char, *const c_char, c_int),
    fonts: unsafe extern "C" fn(Handle, *const c_char, *const c_char, c_int, *const c_char, c_int),
    read: unsafe extern "C" fn(Handle, *mut c_char, usize, *const c_char) -> Handle,
    free: unsafe extern "C" fn(Handle),
    frame_size: unsafe extern "C" fn(Handle, c_int, c_int),
    storage_size: unsafe extern "C" fn(Handle, c_int, c_int),
    render: unsafe extern "C" fn(Handle, Handle, i64, *mut c_int) -> *const Image,
}

#[cfg(target_os = "windows")]
fn system_library() -> Option<Library> {
    use libloading::os::windows::{
        Library as Dll, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join("libass-9.dll");
    // SAFETY: only the installed application's directory and System32 are
    // searched. Never load DLLs relative to the subtitle working directory.
    unsafe {
        Dll::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .ok()
    .map(Into::into)
}

#[cfg(target_os = "macos")]
fn system_library() -> Option<Library> {
    let mut candidates = vec![
        std::path::PathBuf::from("/opt/homebrew/lib/libass.9.dylib"),
        std::path::PathBuf::from("/usr/local/lib/libass.9.dylib"),
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(contents) = exe.parent().and_then(|dir| dir.parent()) {
            candidates.insert(0, contents.join("Frameworks/libass.9.dylib"));
        }
    }
    // SAFETY: fixed system or application paths, versioned public libass ABI.
    candidates
        .iter()
        .find_map(|path| unsafe { Library::new(path) }.ok())
}

#[cfg(target_os = "linux")]
fn system_library() -> Option<Library> {
    // SAFETY: normal system loader resolution of the versioned SONAME.
    unsafe { Library::new("libass.so.9") }.ok()
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let lib = system_library()?;
        // SAFETY: all signatures follow libass/ass.h. Fail the entire backend
        // if a required symbol is absent. The retained library owns each symbol.
        unsafe {
            Some(Api {
                init: *lib.get(b"ass_library_init\0").ok()?,
                done: *lib.get(b"ass_library_done\0").ok()?,
                renderer_init: *lib.get(b"ass_renderer_init\0").ok()?,
                renderer_done: *lib.get(b"ass_renderer_done\0").ok()?,
                add_font: *lib.get(b"ass_add_font\0").ok()?,
                fonts: *lib.get(b"ass_set_fonts\0").ok()?,
                read: *lib.get(b"ass_read_memory\0").ok()?,
                free: *lib.get(b"ass_free_track\0").ok()?,
                frame_size: *lib.get(b"ass_set_frame_size\0").ok()?,
                storage_size: *lib.get(b"ass_set_storage_size\0").ok()?,
                render: *lib.get(b"ass_render_frame\0").ok()?,
                _library: lib,
            })
        }
    })
    .as_ref()
}

pub(super) fn available() -> bool {
    api().is_some()
}

pub(super) struct Renderer {
    api: &'static Api,
    library: Handle,
    renderer: Handle,
    track: Handle,
    header: String,
    nowrap: String,
}

// SAFETY: no thread affinity in the libass C API. Handles are private,
// never shared between providers and only accessed under exclusive ownership.
unsafe impl Send for Renderer {}

impl Drop for Renderer {
    fn drop(&mut self) {
        // SAFETY: handles are created in order and destroyed in reverse order,
        // including the partially initialized case.
        unsafe {
            if !self.track.is_null() {
                (self.api.free)(self.track);
            }
            if !self.renderer.is_null() {
                (self.api.renderer_done)(self.renderer);
            }
            (self.api.done)(self.library);
        }
    }
}

impl Renderer {
    pub(super) fn new(fonts: &FontResolver) -> Option<Self> {
        let api = api()?;
        // SAFETY: creates one independent library context.
        let library = unsafe { (api.init)() };
        if library.is_null() {
            return None;
        }
        let mut result = Self {
            api,
            library,
            renderer: null_mut(),
            track: null_mut(),
            header: String::new(),
            nowrap: String::new(),
        };
        fonts.visit_fonts(|name, bytes| result.add_font(name, bytes));
        result.add_font("NotoSansCJKsc-Regular.otf", crate::BUNDLED_CJK_FONT);
        // SAFETY: library stays valid until the renderer has been destroyed.
        result.renderer = unsafe { (api.renderer_init)(library) };
        if result.renderer.is_null() {
            return None;
        }
        result.set_fonts();
        Some(result)
    }

    fn add_font(&self, name: &str, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let (Ok(name), Ok(len)) = (CString::new(name), c_int::try_from(bytes.len())) else {
            return;
        };
        // SAFETY: libass copies both the nul-terminated name and the font data.
        unsafe { (self.api.add_font)(self.library, name.as_ptr(), bytes.as_ptr().cast(), len) }
    }

    fn set_fonts(&self) {
        // SAFETY: the string literal has static lifetime. Autodetect provider
        // plus the registered memory font works without installed CJK fonts.
        unsafe {
            (self.api.fonts)(
                self.renderer,
                null(),
                c"Noto Sans CJK SC".as_ptr(),
                1,
                null(),
                1,
            )
        }
    }

    pub(super) fn register_font(&mut self, bytes: &[u8]) {
        self.add_font("registered.ttf", bytes);
        self.set_fonts();
    }

    fn read(&self, mut text: String) -> Option<Handle> {
        // SAFETY: ass_read_memory parses the supplied mutable byte buffer
        // synchronously and owns the resulting track data.
        let track =
            unsafe { (self.api.read)(self.library, text.as_mut_ptr().cast(), text.len(), null()) };
        (!track.is_null()).then_some(track)
    }

    pub(super) fn reload(&mut self, file: &AssFile, events: &[AssDialogue]) -> bool {
        // Encode only ASS rendering data. Fonts are registered separately and
        // project metadata, graphics and other attachments are never copied.
        let mut meta = AssFile::new();
        meta.info.clone_from(&file.info);
        meta.styles.clone_from(&file.styles);
        for style in &mut meta.styles {
            style.update_data();
        }
        self.header = header(&meta);
        meta.set_script_info("WrapStyle", "2");
        self.nowrap = header(&meta);
        let mut text = self.header.clone();
        for line in events {
            text.push_str(&line.get_entry_data());
            text.push('\n');
        }
        let Some(next) = self.read(text) else {
            return false;
        };
        if !self.track.is_null() {
            // SAFETY: this is the previously owned track, no outstanding images.
            unsafe {
                (self.api.free)(self.track);
            }
        }
        self.track = next;
        true
    }

    pub(super) fn render(&mut self, frame: &mut VideoFrame, time_ms: i32) {
        let pitch = frame.pitch;
        let height = frame.height;
        let flipped = frame.flipped;
        self.rows(
            self.track,
            time_ms,
            (frame.width, height),
            |x, y, mask, color| {
                let row = if flipped { height as usize - 1 - y } else { y };
                let offset = row * pitch + 4 * x;
                if let Some(dst) = frame.data.get_mut(offset..offset + 4 * mask.len()) {
                    blend(dst, mask, color, true);
                }
            },
        );
    }

    pub(super) fn preview(&mut self, file: &AssFile, size: (u32, u32)) -> Option<Vec<u8>> {
        let mut result = vec![
            0;
            (size.0 as usize)
                .checked_mul(size.1 as usize)?
                .checked_mul(4)?
        ];
        let temporary = self.read(file.to_ass_string(false))?;
        self.rows(temporary, 100, size, |x, y, mask, color| {
            let offset = 4 * (y * size.0 as usize + x);
            blend(
                &mut result[offset..offset + 4 * mask.len()],
                mask,
                color,
                false,
            );
        });
        // SAFETY: bitmap processing completed before the temporary track is freed.
        unsafe {
            (self.api.free)(temporary);
        }
        Some(result)
    }

    pub(super) fn bounds(
        &mut self,
        time_ms: i32,
        size: (u32, u32),
        isolated: Option<(&AssDialogue, bool)>,
    ) -> Option<RenderedBounds> {
        let track = if let Some((line, nowrap)) = isolated {
            let prefix = if nowrap { &self.nowrap } else { &self.header };
            self.read(format!("{prefix}{}\n", line.get_entry_data()))?
        } else {
            self.track
        };
        let mut bounds = RenderedBounds::default();
        let mut bands = Vec::new();
        self.rows(track, time_ms, size, |x, y, mask, color| {
            if color[3] == 255 {
                return;
            }
            let Some(left) = mask.iter().position(|&v| v > 0) else {
                return;
            };
            let right = mask.iter().rposition(|&v| v > 0).unwrap() + 1;
            let (l, r, y) = ((x + left) as i32, (x + right) as i32, y as i32);
            if !bounds.has_pixels {
                bounds.has_pixels = true;
                bounds.left = l;
                bounds.top = y;
            }
            bounds.left = bounds.left.min(l);
            bounds.top = bounds.top.min(y);
            bounds.right = bounds.right.max(r);
            bounds.bottom = bounds.bottom.max(y + 1);
            bands.push((y, y + 1));
        });
        if isolated.is_some() {
            // SAFETY: the borrowed frame has been fully consumed.
            unsafe {
                (self.api.free)(track);
            }
        }
        bounds.bands = RenderedBounds::merge_vertical_bands(bands);
        Some(bounds)
    }

    fn rows(
        &mut self,
        track: Handle,
        time_ms: i32,
        size: (u32, u32),
        mut visit: impl FnMut(usize, usize, &[u8], [u8; 4]),
    ) {
        let (Ok(w), Ok(h)) = (c_int::try_from(size.0), c_int::try_from(size.1)) else {
            return;
        };
        if w <= 0 || h <= 0 || track.is_null() {
            return;
        }
        // SAFETY: all renderer and track handles belong to this library, and
        // no other render can invalidate the returned list during traversal.
        unsafe {
            (self.api.frame_size)(self.renderer, w, h);
            (self.api.storage_size)(self.renderer, w, h);
            let mut node = (self.api.render)(self.renderer, track, time_ms.into(), null_mut());
            while let Some(image) = node.as_ref() {
                node = image.next;
                if image.w <= 0
                    || image.h <= 0
                    || image.stride < image.w
                    || image.bitmap.is_null()
                    || image.x < 0
                    || image.y < 0
                    || image.x > w - image.w
                    || image.y > h - image.h
                {
                    continue;
                }
                for row in 0..image.h as usize {
                    // The final row may not include the stride padding.
                    let start = image.bitmap.add(row * image.stride as usize);
                    let mask = std::slice::from_raw_parts(start, image.w as usize);
                    visit(
                        image.x as usize,
                        image.y as usize + row,
                        mask,
                        image.color.to_be_bytes(),
                    );
                }
            }
        }
    }
}

fn header(file: &AssFile) -> String {
    let mut text = file.to_ass_string(false);
    text.push_str("\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
    text
}

fn blend(dst: &mut [u8], mask: &[u8], color: [u8; 4], bgra: bool) {
    let [r, g, b, transparency] = color.map(u32::from);
    let rgb = if bgra { [b, g, r] } else { [r, g, b] };
    for (px, &coverage) in dst.chunks_exact_mut(4).zip(mask) {
        let alpha = u32::from(coverage) * (255 - transparency) / 255;
        if alpha == 0 {
            continue;
        }
        let remaining = 255 - alpha;
        for i in 0..3 {
            px[i] = ((alpha * rgb[i] + remaining * u32::from(px[i])) / 255) as u8;
        }
        px[3] = (alpha + remaining * u32::from(px[3]) / 255) as u8;
    }
}
