package org.sgmy.aegisub

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.util.Log
import com.google.androidgamesdk.GameActivity
import java.io.File
import java.lang.ref.WeakReference

/**
 * Main Android entry point for Aegisub-Rust (SGMY Fork v3.5.1), extending [GameActivity]
 * to host the Rust `winit` / `eframe` / `egui` native engine (`libaegisub_app.so`).
 *
 * Bridges Android platform services to Rust:
 * - [SafDocumentHelper] for Storage Access Framework document open/save & cache mirroring.
 * - [AudioTrackBridge] for low-latency 16-bit PCM streaming playback.
 * - Incoming `aegisub-sync://` collaboration deep links and `ACTION_VIEW` subtitle files
 *   persisted into `filesDir/pending_intent_uri.txt` for Rust startup/resume pickup.
 */
class MainActivity : GameActivity() {

    companion object {
        private const val TAG = "AegisubMainActivity"
        const val PENDING_INTENT_URI_FILENAME = "pending_intent_uri.txt"
        const val COLLAB_URI_SCHEME = "aegisub-sync"

        @Volatile
        private var activeActivityRef: WeakReference<MainActivity>? = null

        init {
            System.loadLibrary("aegisub_app")
        }

        /**
         * Returns the currently active [MainActivity] instance for JNI lookups from Rust.
         */
        @JvmStatic
        fun getInstance(): MainActivity? = activeActivityRef?.get()
    }

    lateinit var safDocumentHelper: SafDocumentHelper
        private set

    lateinit var audioTrackBridge: AudioTrackBridge
        private set

    override fun onCreate(savedInstanceState: Bundle?) {
        activeActivityRef = WeakReference(this)
        safDocumentHelper = SafDocumentHelper(this)
        audioTrackBridge = AudioTrackBridge(this)

        // Extract startup deep-link / ACTION_VIEW subtitle intent BEFORE super.onCreate()
        // spawns the native GameActivity thread so Rust can pick it up immediately on boot.
        handleIncomingIntent(intent)

        super.onCreate(savedInstanceState)

        // Register SAF ActivityResultLaunchers during onCreate (before STARTED).
        safDocumentHelper.register(this)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingIntent(intent)
    }

    override fun onDestroy() {
        if (::audioTrackBridge.isInitialized) {
            audioTrackBridge.release()
        }
        if (::safDocumentHelper.isInitialized) {
            safDocumentHelper.shutdown()
        }
        if (activeActivityRef?.get() === this) {
            activeActivityRef = null
        }
        super.onDestroy()
    }

    // -------------------------------------------------------------------------
    // Incoming Intent & Deep-Link Handling
    // -------------------------------------------------------------------------

    private fun handleIncomingIntent(incomingIntent: Intent?) {
        if (incomingIntent == null) return
        val action = incomingIntent.action ?: return
        if (action != Intent.ACTION_VIEW && action != Intent.ACTION_EDIT) return

        val uri: Uri = incomingIntent.data ?: return
        val scheme = uri.scheme ?: return

        when {
            scheme.equals(COLLAB_URI_SCHEME, ignoreCase = true) -> {
                val uriText = uri.toString()
                Log.i(TAG, "Received collaboration deep link: $uriText")
                writePendingIntentUri(uriText)
            }

            scheme.equals("file", ignoreCase = true) -> {
                val rawPath = uri.path
                if (!rawPath.isNullOrBlank() && File(rawPath).canRead()) {
                    Log.i(TAG, "Received readable file:// subtitle intent: $rawPath")
                    writePendingIntentUri(rawPath)
                } else {
                    Log.i(TAG, "Copying file:// URI into app cache: $uri")
                    safDocumentHelper.copyUriToCacheAsync(uri) { cachedFile ->
                        if (cachedFile != null) {
                            writePendingIntentUri(cachedFile.absolutePath)
                        }
                    }
                }
            }

            scheme.equals("content", ignoreCase = true) -> {
                Log.i(TAG, "Received content:// subtitle intent, copying to cache: $uri")
                safDocumentHelper.copyUriToCacheAsync(uri) { cachedFile ->
                    if (cachedFile != null) {
                        writePendingIntentUri(cachedFile.absolutePath)
                    } else {
                        Log.e(TAG, "Failed to cache content:// subtitle URI: $uri")
                    }
                }
            }

            else -> {
                Log.w(TAG, "Ignoring unsupported VIEW URI scheme: $scheme")
            }
        }
    }

    private fun writePendingIntentUri(value: String) {
        val target = File(filesDir, PENDING_INTENT_URI_FILENAME)
        safDocumentHelper.writeAtomicTextFile(target, value)
    }

    // -------------------------------------------------------------------------
    // JNI-Ready Storage Access Framework (SAF) & Intent IPC Entry Points
    // -------------------------------------------------------------------------

    fun openSubtitlePicker() {
        safDocumentHelper.openSubtitleDocument()
    }

    fun openMediaPicker() {
        safDocumentHelper.openMediaDocument()
    }

    fun saveSubtitlePicker(suggestedName: String, sourceCachePath: String?) {
        safDocumentHelper.createDocument(
            suggestedFileName = suggestedName,
            mimeType = null,
            sourceCachePath = sourceCachePath
        )
    }

    fun writeBackCachedDocument(cachePath: String): Boolean {
        return safDocumentHelper.writeCacheToUri(cachePath)
    }

    fun getPendingIntentUriPath(): String {
        return File(filesDir, PENDING_INTENT_URI_FILENAME).absolutePath
    }

    fun consumePendingIntentUri(): String? {
        val file = File(filesDir, PENDING_INTENT_URI_FILENAME)
        if (!file.isFile) return null
        return try {
            val text = file.readText(Charsets.UTF_8).trim()
            file.delete()
            text.takeIf { it.isNotEmpty() }
        } catch (e: Exception) {
            Log.e(TAG, "Failed to read pending intent URI file", e)
            null
        }
    }

    fun getPendingSafResultPath(): String {
        return File(filesDir, SafDocumentHelper.PENDING_SAF_RESULT_FILENAME).absolutePath
    }

    fun consumePendingSafResult(): String? {
        val file = File(filesDir, SafDocumentHelper.PENDING_SAF_RESULT_FILENAME)
        if (!file.isFile) return null
        return try {
            val text = file.readText(Charsets.UTF_8).trim()
            file.delete()
            text.takeIf { it.isNotEmpty() }
        } catch (e: Exception) {
            Log.e(TAG, "Failed to read pending SAF result file", e)
            null
        }
    }

    // -------------------------------------------------------------------------
    // JNI-Ready Low-Latency AudioTrack Entry Points
    // -------------------------------------------------------------------------

    fun audioStart(sampleRate: Int, channels: Int): Boolean {
        return audioTrackBridge.start(sampleRate, channels)
    }

    fun audioPause(): Boolean {
        return audioTrackBridge.pause()
    }

    fun audioStop() {
        audioTrackBridge.stop()
    }

    fun audioWritePcm16(pcm: ShortArray, offset: Int, count: Int): Int {
        return audioTrackBridge.writePcm16(pcm, offset, count)
    }

    fun audioWritePcm16Bytes(pcmBytes: ByteArray, offset: Int, count: Int): Int {
        return audioTrackBridge.writePcm16Bytes(pcmBytes, offset, count)
    }

    fun audioGetPlaybackHeadPosition(): Long {
        return audioTrackBridge.getPlaybackHeadPosition()
    }

    fun audioGetPlaybackPositionMs(): Long {
        return audioTrackBridge.getPlaybackPositionMs()
    }

    fun audioSetVolume(volume: Float): Boolean {
        return audioTrackBridge.setVolume(volume)
    }

    fun audioIsPlaying(): Boolean {
        return audioTrackBridge.isPlaying()
    }

    fun audioGetNativeSampleRate(): Int {
        return audioTrackBridge.getNativeOutputSampleRate()
    }

    fun audioGetNativeFramesPerBuffer(): Int {
        return audioTrackBridge.getNativeFramesPerBuffer()
    }
}
