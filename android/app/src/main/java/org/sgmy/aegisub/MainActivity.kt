package org.sgmy.aegisub

import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.view.View
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.google.androidgamesdk.GameActivity
import com.google.androidgamesdk.gametextinput.State as TextState
import java.util.concurrent.ConcurrentLinkedQueue

class MainActivity : GameActivity() {
    companion object {
        init {
            System.loadLibrary("aegisub_app")
        }
    }

    private val events = ConcurrentLinkedQueue<String>()
    private val input = ConcurrentLinkedQueue<String>()
    private lateinit var documents: SafDocumentHelper
    private lateinit var audio: AudioTrackBridge
    @Volatile private var resumed = false

    override fun onCreate(savedInstanceState: Bundle?) {
        // Register before GameActivity starts the Rust thread. This also ensures
        // both result launchers always register in the same order on recreation.
        documents = SafDocumentHelper(this) { events.add(it) }
        audio = AudioTrackBridge(this)
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= 35) {
            // Target SDK 35 draws edge-to-edge. Inset the parent so the native
            // surface, touch coordinates and IME all use the same visible area.
            val root = requireNotNull(findViewById<View>(contentViewId))
            ViewCompat.setOnApplyWindowInsetsListener(root) { view, insets ->
                val safe = insets.getInsets(
                    WindowInsetsCompat.Type.systemBars() or
                        WindowInsetsCompat.Type.displayCutout() or
                        WindowInsetsCompat.Type.ime()
                )
                view.setPadding(safe.left, safe.top, safe.right, safe.bottom)
                insets
            }
            ViewCompat.requestApplyInsets(root)
        }
        if (savedInstanceState == null) receive(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        receive(intent)
    }

    private fun receive(intent: Intent) {
        if (intent.action != Intent.ACTION_VIEW && intent.action != Intent.ACTION_EDIT) return
        val uri = intent.data ?: return
        when (uri.scheme) {
            "aegisub-sync" -> events.add("INTENT:$uri")
            "content" -> documents.importDocument(uri, "INTENT")
        }
    }

    override fun onResume() {
        super.onResume()
        resumed = true
    }

    override fun onPause() {
        resumed = false
        audio.stop()
        events.add("PAUSE")
        super.onPause()
    }

    override fun onDestroy() {
        resumed = false
        documents.shutdown()
        super.onDestroy()
        audio.release()
    }

    // Invoked via JNI on the Rust event loop thread.
    fun consumeEvent(): String? = events.poll()
    fun deviceLanguage(): String = resources.configuration.locales[0].toLanguageTag()
    fun audioCacheDirectory(): String = cacheDir.absolutePath
    fun openDocument(media: Boolean) = documents.open(media)
    fun createDocument(name: String) = documents.create(name)
    fun hasDestination(path: String) = documents.hasDestination(path)
    fun writeDocument(path: String, snapshot: String) = documents.write(path, snapshot)

    // winit 0.30 handles hardware keys but drops GameTextInput text events.
    // Keep composition in the IME and send each committed edit exactly once.
    private var committed = ""
    fun resetInput() = runOnUiThread {
        input.clear()
        resetBuffer()
    }

    private fun resetBuffer() {
        // A preceding character lets IMEs delete text already present in egui.
        committed = "\u200b"
        setTextInputState(TextState(committed, 1, 1, -1, -1))
    }

    override fun stateChanged(state: TextState, fromIme: Boolean) {
        if (state.composingRegionStart >= 0 && state.composingRegionEnd > state.composingRegionStart) {
            return
        }
        val text = state.text
        if (text == committed) return
        val common = text.commonPrefixWith(committed).length
        val deleted = committed.codePointCount(common, committed.length)
        input.add("$deleted:" + text.substring(common))
        committed = text
        if (text.isEmpty()) resetBuffer()
    }

    fun consumeInput(): String? = input.poll()

    fun audioStart(rate: Int, channels: Int) = resumed && audio.start(rate, channels)
    fun audioStop() = audio.stop()
    fun audioWritePcm16(samples: ShortArray, offset: Int, count: Int): Int =
        if (resumed) audio.writePcm16(samples, offset, count) else -1
    fun audioGetPlaybackHeadPosition() = audio.getPlaybackHeadPosition()

    fun openVideo(path: String): VideoDecoder = VideoDecoder(path)
    fun keyframes(path: String): IntArray = VideoDecoder.keyframes(path)
}
