use std::path::Path;
use std::sync::Arc;

use aegisub_commands::AppContext;
use aegisub_core::Framerate;
use aegisub_video::{
    ExternalFrameDecoder, ExternalFrameVideoProvider, ExternalVideoMetadata, VideoError, VideoFrame,
};
use jni::objects::{GlobalRef, JIntArray, JLongArray, JValue};

use super::Bridge;

struct Decoder {
    bridge: Bridge,
    object: GlobalRef,
    width: u32,
    height: u32,
    fps: f64,
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.bridge.call(|env, _| {
            env.call_method(self.object.as_obj(), "close", "()V", &[])?
                .v()
        });
    }
}

impl ExternalFrameDecoder for Decoder {
    fn decode_frame(&self, frame_index: i32) -> aegisub_video::Result<VideoFrame> {
        let us = (f64::from(frame_index) * 1_000_000.0 / self.fps).round() as i64;
        self.bridge
            .call(|env, _| {
                let obj = env
                    .call_method(self.object.as_obj(), "frame", "(J)[I", &[JValue::Long(us)])?
                    .l()?;
                let array = JIntArray::from(obj);
                let mut pixels = vec![0; (self.width * self.height) as usize];
                env.get_int_array_region(&array, 0, &mut pixels)?;
                let mut frame = VideoFrame::new(self.width, self.height);
                for (dst, pixel) in frame.data.chunks_exact_mut(4).zip(pixels) {
                    // Android Bitmap.getPixels returns packed ARGB, VideoFrame uses byte BGRA.
                    dst.copy_from_slice(&pixel.to_le_bytes());
                }
                Ok(frame)
            })
            .map_err(|e| VideoError::DecodeError(format!("Android frame {frame_index}: {e}")))
    }
}

pub(super) fn open(ctx: &mut AppContext, path: &Path, bridge: Bridge) -> Result<(), String> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("y4m"))
    {
        return ctx
            .load_video(&path.to_string_lossy())
            .map_err(|e| e.to_string());
    }
    let (object, data) = bridge
        .call(|env, a| {
            let source = env.new_string(path.to_string_lossy().as_ref())?;
            let obj = env
                .call_method(
                    a,
                    "openVideo",
                    "(Ljava/lang/String;)Lorg/sgmy/aegisub/VideoDecoder;",
                    &[JValue::Object(&source)],
                )?
                .l()?;
            let meta = JLongArray::from(env.call_method(&obj, "metadata", "()[J", &[])?.l()?);
            let mut info = [0_i64; 5];
            env.get_long_array_region(&meta, 0, &mut info)?;
            Ok((env.new_global_ref(&obj)?, info))
        })
        .map_err(|e| format!("Android video decoder: {e}"))?;
    let [width, height, milli_fps, frames, audio] = data;
    let fps = milli_fps as f64 / 1000.0;
    let decoder = Decoder {
        bridge,
        object,
        width: width as u32,
        height: height as u32,
        fps,
    };
    let metadata = ExternalVideoMetadata {
        width: decoder.width,
        height: decoder.height,
        frame_count: frames as i32,
        fps: Framerate::from_fps(fps).map_err(|e| e.to_string())?,
        dar: width as f64 / height as f64,
        has_audio: audio != 0,
        decoder_name: "Android MediaMetadataRetriever".into(),
        wants_caching: true,
        color_space: aegisub_core::HeaderColorspace::Missing,
        color_space_info: Default::default(),
        keyframes: Vec::new(),
        warnings: vec![
            "Android preview uses average frame rate and platform color conversion.".into(),
        ],
    };
    let provider =
        ExternalFrameVideoProvider::new(metadata, Arc::new(decoder)).map_err(|e| e.to_string())?;
    ctx.attach_video_provider(Arc::new(provider), Some(path.to_owned()));
    ctx.set_status(crate::ui::tr("Loaded Android video preview"));
    Ok(())
}
