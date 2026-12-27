package org.sgmy.aegisub

import android.graphics.Bitmap
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
import android.media.MediaMetadataRetriever.*
import android.os.Build
import kotlin.math.max
import kotlin.math.roundToInt

/** Native Android video preview. Rust's AsyncVideoProvider owns this instance. */
class VideoDecoder(path: String) {
    companion object {
        /** The Rust worker owns a separate extractor so scrubbing stays interactive. */
        fun keyframes(path: String): IntArray {
            val media = MediaExtractor()
            try {
                media.setDataSource(path)
                val stream = (0 until media.trackCount).firstOrNull {
                    media.getTrackFormat(it).getString(MediaFormat.KEY_MIME)?.startsWith("video/") == true
                } ?: return intArrayOf()
                media.selectTrack(stream)
                var samples = LongArray(4096)
                var count = 0
                var syncCount = 0
                while (media.sampleTrackIndex >= 0) {
                    if (count == samples.size) samples = samples.copyOf(count * 2)
                    val sync = media.sampleFlags and MediaExtractor.SAMPLE_FLAG_SYNC != 0
                    if (sync) syncCount++
                    // Preserve the sync bit while ordering by presentation timestamp.
                    samples[count++] = (media.sampleTime shl 1) or (if (sync) 1L else 0L)
                    if (!media.advance()) break
                }
                java.util.Arrays.sort(samples, 0, count)
                val keys = IntArray(syncCount)
                var next = 0
                for (i in 0 until count) {
                    if (samples[i] and 1L != 0L) keys[next++] = i
                }
                return keys
            } finally {
                media.release()
            }
        }
    }

    private val reader = MediaMetadataRetriever()
    private val width: Int
    private val height: Int
    private val info: LongArray

    init {
        try {
            reader.setDataSource(path)
            val duration = reader.extractMetadata(METADATA_KEY_DURATION)?.toLongOrNull() ?: 0
            val rawWidth = reader.extractMetadata(METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0
            val rawHeight = reader.extractMetadata(METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0
            require(rawWidth > 0 && rawHeight > 0 && duration > 0)
            val rotation = reader.extractMetadata(METADATA_KEY_VIDEO_ROTATION)?.toIntOrNull() ?: 0
            val swapped = rotation == 90 || rotation == 270
            // Bound JVM and native allocations even for high-resolution inputs.
            val scale = minOf(1.0, 1920.0 / max(rawWidth, rawHeight))
            width = ((if (swapped) rawHeight else rawWidth) * scale).roundToInt().coerceAtLeast(1)
            height = ((if (swapped) rawWidth else rawHeight) * scale).roundToInt().coerceAtLeast(1)
            val frames = if (Build.VERSION.SDK_INT >= 28) {
                reader.extractMetadata(METADATA_KEY_VIDEO_FRAME_COUNT)?.toIntOrNull() ?: 0
            } else 0
            val rate = if (frames > 0) 1000.0 * frames / duration else readFrameRate(path)
            require(rate > 0.0 && rate.isFinite())
            info = longArrayOf(
                width.toLong(), height.toLong(), (rate * 1000).roundToInt().toLong(),
                if (frames > 0) frames.toLong() else (rate * duration / 1000).roundToInt().coerceAtLeast(1).toLong(),
                if (reader.extractMetadata(METADATA_KEY_HAS_AUDIO) == "yes") 1L else 0L
            )
        } catch (e: Exception) {
            reader.release()
            throw e
        }
    }

    private fun readFrameRate(path: String): Double {
        val extractor = MediaExtractor()
        try {
            extractor.setDataSource(path)
            for (track in 0 until extractor.trackCount) {
                val format = extractor.getTrackFormat(track)
                if (format.getString(MediaFormat.KEY_MIME)?.startsWith("video/") != true) continue
                if (format.containsKey(MediaFormat.KEY_FRAME_RATE)) {
                    return runCatching { format.getInteger(MediaFormat.KEY_FRAME_RATE).toDouble() }
                        .getOrElse { format.getFloat(MediaFormat.KEY_FRAME_RATE).toDouble() }
                }
            }
            return reader.extractMetadata(METADATA_KEY_CAPTURE_FRAMERATE)?.toDoubleOrNull() ?: 0.0
        } finally {
            extractor.release()
        }
    }

    fun metadata(): LongArray = info

    @Synchronized
    fun frame(timeUs: Long): IntArray {
        val decoded = requireNotNull(if (Build.VERSION.SDK_INT >= 27) {
            reader.getScaledFrameAtTime(timeUs, OPTION_CLOSEST, width, height)
        } else {
            reader.getFrameAtTime(timeUs, OPTION_CLOSEST)
        })
        try {
            val bitmap = Bitmap.createScaledBitmap(decoded, width, height, true)
            try {
                return IntArray(width * height).also {
                    bitmap.getPixels(it, 0, width, 0, 0, width, height)
                }
            } finally {
                if (bitmap !== decoded) bitmap.recycle()
            }
        } finally {
            decoded.recycle()
        }
    }

    @Synchronized
    fun close() = reader.release()
}
