package org.sgmy.aegisub

import android.inputmethodservice.InputMethodService
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.inputmethod.EditorInfo

/** Installed and enabled solely on the ephemeral CI emulator. */
class SmokeIme : InputMethodService() {
    private var completed = false
    override fun onStartInput(info: EditorInfo?, restarting: Boolean) {
        super.onStartInput(info, restarting)
        if (info?.packageName != packageName || completed) return
        Handler(Looper.getMainLooper()).postDelayed({
            if (completed || currentInputEditorInfo?.packageName != packageName) return@postDelayed
            val connection = currentInputConnection ?: return@postDelayed
            connection.setComposingText("shuru", 1)
            completed = connection.commitText("输入成功", 1)
            Log.i("AegisubSmoke", "IME_SENT $completed")
        }, 1000)
    }
}
