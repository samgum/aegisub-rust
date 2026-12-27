package org.sgmy.aegisub

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Build
import android.util.Log
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max

/**
 * Low-latency Android [AudioTrack] PCM 16-bit streaming bridge designed for JNI
 * integration with `aegisub_audio::PullAudioPlayer`.
 *
 * - Supports mono and stereo signed 16-bit interleaved PCM streaming (`ENCODING_PCM_16BIT`).
 * - Enables `AudioTrack.PERFORMANCE_MODE_LOW_LATENCY` on Android 8.0+ (API 26+).
 * - Tracks 64-bit wrap-safe playback head frame positions for tight A/V subtitle timing sync.
 * - Avoids holding locks across blocking [AudioTrack.write] calls so [stop] never deadlocks.
 */
class AudioTrackBridge(context: Context) {

    companion object {
        private const val TAG = "AudioTrackBridge"
        const val DEFAULT_SAMPLE_RATE = 48000
        const val DEFAULT_CHANNELS = 2
        private const val MIN_SAMPLE_RATE = 8000
        private const val MAX_SAMPLE_RATE = 192000
        private const val UNSIGNED_INT_MASK = 0xFFFFFFFFL
        private const val WRAP_EPOCH_STEP = 1L shl 32
    }

    private val appContext: Context = context.applicationContext
    private val stateLock = Any()
    private val headLock = Any()

    @Volatile
    private var audioTrack: AudioTrack? = null

    @Volatile
    private var currentSampleRate: Int = DEFAULT_SAMPLE_RATE

    @Volatile
    private var currentChannels: Int = DEFAULT_CHANNELS

    @Volatile
    private var currentVolume: Float = 1.0f

    private val framesWritten = AtomicLong(0L)
    private var lastRawHeadPos: Long = 0L
    private var headWrapEpoch: Long = 0L

    /**
     * Queries the device's native mixer sample rate via [AudioManager] (typically 48000 Hz).
     */
    fun getNativeOutputSampleRate(): Int {
        val manager = appContext.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
        val rate = manager?.getProperty(AudioManager.PROPERTY_OUTPUT_SAMPLE_RATE)?.toIntOrNull()
        return if (rate != null && rate in MIN_SAMPLE_RATE..MAX_SAMPLE_RATE) {
            rate
        } else {
            DEFAULT_SAMPLE_RATE
        }
    }

    /**
     * Queries the device's native low-latency burst size in frames per buffer.
     */
    fun getNativeFramesPerBuffer(): Int {
        val manager = appContext.getSystemService(Context.AUDIO_SERVICE) as? AudioManager
        val frames = manager?.getProperty(AudioManager.PROPERTY_OUTPUT_FRAMES_PER_BUFFER)?.toIntOrNull()
        return if (frames != null && frames > 0) frames else 256
    }

    /**
     * Configures and allocates an [AudioTrack] for signed 16-bit interleaved PCM streaming.
     *
     * @param sampleRateHz Output sample rate in Hz (clamped to `[8000, 192000]`).
     * @param channelCount Number of audio channels (`1` = mono, `2` = stereo).
     * @param requestedBufferFrames Optional minimum buffer size in sample frames (`0` = auto).
     */
    fun configure(
        sampleRateHz: Int = DEFAULT_SAMPLE_RATE,
        channelCount: Int = DEFAULT_CHANNELS,
        requestedBufferFrames: Int = 0
    ): Boolean {
        synchronized(stateLock) {
            return configureLocked(sampleRateHz, channelCount, requestedBufferFrames)
        }
    }

    /**
     * Starts PCM streaming playback, (re)configuring the underlying [AudioTrack] if needed.
     */
    fun start(
        sampleRateHz: Int = currentSampleRate,
        channelCount: Int = currentChannels
    ): Boolean {
        synchronized(stateLock) {
            val clampedRate = sampleRateHz.coerceIn(MIN_SAMPLE_RATE, MAX_SAMPLE_RATE)
            val clampedChannels = if (channelCount <= 1) 1 else 2

            if (audioTrack == null ||
                currentSampleRate != clampedRate ||
                currentChannels != clampedChannels
            ) {
                if (!configureLocked(clampedRate, clampedChannels, 0)) {
                    return false
                }
            }

            val track = audioTrack ?: return false
            return try {
                track.setVolume(currentVolume)
                if (track.playState != AudioTrack.PLAYSTATE_PLAYING) {
                    track.play()
                }
                true
            } catch (e: IllegalStateException) {
                Log.e(TAG, "Failed to start AudioTrack playback", e)
                false
            }
        }
    }

    /** Pauses playback while retaining buffered frames and playback head position. */
    fun pause(): Boolean {
        synchronized(stateLock) {
            val track = audioTrack ?: return false
            return try {
                if (track.playState == AudioTrack.PLAYSTATE_PLAYING) {
                    track.pause()
                }
                true
            } catch (e: IllegalStateException) {
                Log.e(TAG, "Failed to pause AudioTrack", e)
                false
            }
        }
    }

    /**
     * Immediately stops playback, flushes queued PCM data, and resets frame counters.
     * Safe to invoke from another thread while a writer thread is inside [writePcm16].
     */
    fun stop() {
        synchronized(stateLock) {
            val track = audioTrack ?: return
            try {
                if (track.playState == AudioTrack.PLAYSTATE_PLAYING) {
                    track.pause()
                }
                track.flush()
                if (track.playState != AudioTrack.PLAYSTATE_STOPPED) {
                    track.stop()
                }
            } catch (e: IllegalStateException) {
                Log.w(TAG, "AudioTrack stop/flush ignored in current state", e)
            } finally {
                resetCounters()
            }
        }
    }

    /** Flushes any queued PCM samples without releasing the track. */
    fun flush() {
        synchronized(stateLock) {
            val track = audioTrack ?: return
            try {
                track.flush()
            } catch (e: IllegalStateException) {
                Log.w(TAG, "AudioTrack flush failed", e)
            }
        }
    }

    /**
     * Writes signed 16-bit interleaved PCM samples to the active [AudioTrack].
     *
     * @return Number of 16-bit samples written, or a negative [AudioTrack] error code.
     */
    fun writePcm16(
        pcm: ShortArray,
        offsetShorts: Int = 0,
        countShorts: Int = pcm.size
    ): Int {
        if (offsetShorts < 0 || countShorts <= 0 || offsetShorts + countShorts > pcm.size) {
            return 0
        }
        val track = audioTrack ?: return 0
        val channels = currentChannels.coerceAtLeast(1)

        val written = try {
            track.write(pcm, offsetShorts, countShorts, AudioTrack.WRITE_BLOCKING)
        } catch (e: IllegalStateException) {
            Log.e(TAG, "AudioTrack.write(ShortArray) failed", e)
            return AudioTrack.ERROR_INVALID_OPERATION
        }

        if (written > 0) {
            framesWritten.addAndGet((written / channels).toLong())
        }
        return written
    }

    /**
     * Writes little-endian signed 16-bit interleaved PCM bytes to the active [AudioTrack].
     * Convenient for JNI `jbyteArray` transfers directly from Rust `i16` sample buffers.
     *
     * @return Number of bytes written, or a negative [AudioTrack] error code.
     */
    fun writePcm16Bytes(
        pcmBytes: ByteArray,
        offsetBytes: Int = 0,
        countBytes: Int = pcmBytes.size
    ): Int {
        if (offsetBytes < 0 || countBytes <= 0 || offsetBytes + countBytes > pcmBytes.size) {
            return 0
        }
        val track = audioTrack ?: return 0
        val bytesPerFrame = currentChannels.coerceAtLeast(1) * 2

        val written = try {
            track.write(pcmBytes, offsetBytes, countBytes, AudioTrack.WRITE_BLOCKING)
        } catch (e: IllegalStateException) {
            Log.e(TAG, "AudioTrack.write(ByteArray) failed", e)
            return AudioTrack.ERROR_INVALID_OPERATION
        }

        if (written > 0) {
            framesWritten.addAndGet((written / bytesPerFrame).toLong())
        }
        return written
    }

    /**
     * Returns the monotonic 64-bit playback head position in sample frames (handling Android's
     * unsigned 32-bit `playbackHeadPosition` counter cleanly).
     */
    fun getPlaybackHeadPosition(): Long {
        val track = audioTrack ?: return 0L
        if (track.state != AudioTrack.STATE_INITIALIZED) {
            return 0L
        }
        val rawUnsigned = track.playbackHeadPosition.toLong() and UNSIGNED_INT_MASK
        synchronized(headLock) {
            if (rawUnsigned < lastRawHeadPos && (lastRawHeadPos - rawUnsigned) > (1L shl 31)) {
                headWrapEpoch += WRAP_EPOCH_STEP
            }
            lastRawHeadPos = rawUnsigned
            return headWrapEpoch + rawUnsigned
        }
    }

    /** Returns the current playback head position converted to milliseconds. */
    fun getPlaybackPositionMs(): Long {
        val rate = currentSampleRate.coerceAtLeast(1).toLong()
        return (getPlaybackHeadPosition() * 1000L) / rate
    }

    /** Returns total sample frames submitted since the last [start]/[stop] cycle. */
    fun getFramesWritten(): Long = framesWritten.get()

    /**
     * Sets hardware output gain in `[0.0f, 1.0f]`.
     *
     * Note: Software amplification above 1.0 (up to 8.0x in `PullAudioPlayer`) is applied
     * inside Rust DSP prior to writing PCM samples.
     */
    fun setVolume(volume: Float): Boolean {
        val clamped = if (volume.isNaN()) 0.0f else volume.coerceIn(0.0f, 1.0f)
        currentVolume = clamped
        val track = audioTrack ?: return true
        return track.setVolume(clamped) == AudioTrack.SUCCESS
    }

    fun getVolume(): Float = currentVolume

    fun isPlaying(): Boolean = audioTrack?.playState == AudioTrack.PLAYSTATE_PLAYING

    fun getSampleRate(): Int = currentSampleRate

    fun getChannels(): Int = currentChannels

    fun getBufferSizeInFrames(): Int = audioTrack?.bufferSizeInFrames ?: 0

    fun getUnderrunCount(): Int = audioTrack?.underrunCount ?: 0

    /** Releases all native Android audio resources. Call from `Activity.onDestroy()`. */
    fun release() {
        synchronized(stateLock) {
            releaseLocked()
        }
    }

    private fun configureLocked(
        sampleRateHz: Int,
        channelCount: Int,
        requestedBufferFrames: Int
    ): Boolean {
        val clampedRate = sampleRateHz.coerceIn(MIN_SAMPLE_RATE, MAX_SAMPLE_RATE)
        val clampedChannels = if (channelCount <= 1) 1 else 2
        val channelMask = if (clampedChannels == 1) {
            AudioFormat.CHANNEL_OUT_MONO
        } else {
            AudioFormat.CHANNEL_OUT_STEREO
        }

        val minBufferBytes = AudioTrack.getMinBufferSize(
            clampedRate,
            channelMask,
            AudioFormat.ENCODING_PCM_16BIT
        )
        if (minBufferBytes <= 0) {
            Log.e(
                TAG,
                "Invalid AudioTrack minBufferBytes=$minBufferBytes for rate=$clampedRate ch=$clampedChannels"
            )
            return false
        }

        val frameBytes = clampedChannels * 2
        val requestedBytes = if (requestedBufferFrames > 0) {
            requestedBufferFrames * frameBytes
        } else {
            minBufferBytes * 2
        }
        val unalignedBytes = max(minBufferBytes, requestedBytes)
        val bufferBytes = ((unalignedBytes + frameBytes - 1) / frameBytes) * frameBytes

        releaseLocked()

        val attributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .build()

        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setSampleRate(clampedRate)
            .setChannelMask(channelMask)
            .build()

        val builder = AudioTrack.Builder()
            .setAudioAttributes(attributes)
            .setAudioFormat(format)
            .setTransferMode(AudioTrack.MODE_STREAM)
            .setBufferSizeInBytes(bufferBytes)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            builder.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
        }

        val track = try {
            builder.build()
        } catch (e: Exception) {
            Log.e(TAG, "Failed to build AudioTrack", e)
            return false
        }

        if (track.state != AudioTrack.STATE_INITIALIZED) {
            Log.e(TAG, "AudioTrack failed to initialize (state=${track.state})")
            track.release()
            return false
        }

        track.setVolume(currentVolume)
        audioTrack = track
        currentSampleRate = clampedRate
        currentChannels = clampedChannels
        resetCounters()
        Log.i(
            TAG,
            "Initialized AudioTrack: rate=$clampedRate Hz, channels=$clampedChannels, bufferBytes=$bufferBytes"
        )
        return true
    }

    private fun releaseLocked() {
        val track = audioTrack
        audioTrack = null
        if (track != null) {
            try {
                if (track.playState == AudioTrack.PLAYSTATE_PLAYING) {
                    track.pause()
                }
                track.flush()
                if (track.playState != AudioTrack.PLAYSTATE_STOPPED) {
                    track.stop()
                }
            } catch (_: IllegalStateException) {
                // Ignore state errors during teardown.
            } finally {
                track.release()
            }
        }
        resetCounters()
    }

    private fun resetCounters() {
        framesWritten.set(0L)
        synchronized(headLock) {
            lastRawHeadPos = 0L
            headWrapEpoch = 0L
        }
    }
}
