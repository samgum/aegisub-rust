package org.sgmy.aegisub

import android.app.Activity
import android.content.ContentResolver
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

/**
 * The Rust format registry needs filenames with extensions. The URI remains here,
 * not in logs or on disk. Each picker result has a unique private staging directory.
 */
class SafDocumentHelper(
    private val activity: ComponentActivity,
    private val emit: (String) -> Unit
) {
    private val resolver = activity.applicationContext.contentResolver
    private val root = File(activity.cacheDir, "saf_docs")
    private val io = Executors.newSingleThreadExecutor()
    private val destinations = ConcurrentHashMap<String, Uri>()
    private var suggestedName = "subtitles.ass"

    private val opener = activity.registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) { result ->
        val uri = result.data?.data
        if (result.resultCode == Activity.RESULT_OK && uri != null) {
            importDocument(uri, "OPEN")
        } else emit("CANCEL")
    }

    private val creator = activity.registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) { result ->
        val uri = result.data?.data
        if (result.resultCode != Activity.RESULT_OK || uri == null) {
            emit("CANCEL")
            return@registerForActivityResult
        }
        val name = suggestedName
        io.execute {
            try {
                val display = displayName(uri) ?: name
                // Some providers append a MIME-derived suffix to e.g. .lrc files.
                val outputName = if (display.endsWith(".lrc.txt", ignoreCase = true)) {
                    display.dropLast(4)
                } else if ('.' !in display) {
                    display + "." + name.substringAfterLast('.')
                } else display
                val path = stage(outputName).absolutePath
                destinations[path] = uri
                emit("READY:$path")
            } catch (_: Exception) {
                emit("ERROR")
            }
        }
    }

    fun open(media: Boolean) = activity.runOnUiThread {
        try {
            opener.launch(Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "*/*"
                if (media) {
                    putExtra(Intent.EXTRA_MIME_TYPES, arrayOf(
                        "video/*", "audio/*", "application/x-matroska", "application/octet-stream"
                    ))
                }
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
            })
        } catch (_: Exception) {
            emit("ERROR")
        }
    }

    fun create(name: String) = activity.runOnUiThread {
        try {
            suggestedName = name
            creator.launch(Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                putExtra(Intent.EXTRA_TITLE, name)
                type = when (name.substringAfterLast('.').lowercase()) {
                    "ass", "ssa" -> "text/x-ssa"
                    "srt" -> "application/x-subrip"
                    "ttml" -> "application/ttml+xml"
                    "wav" -> "audio/wav"
                    "png" -> "image/png"
                    "txt", "lrc" -> "text/plain"
                    else -> "application/octet-stream"
                }
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
            })
        } catch (_: Exception) {
            emit("ERROR")
        }
    }

    fun importDocument(uri: Uri, action: String) {
        io.execute {
            try {
                require(uri.scheme == ContentResolver.SCHEME_CONTENT)
                val file = stage(displayName(uri) ?: "subtitles.ass")
                try {
                    requireNotNull(resolver.openInputStream(uri)).use { input ->
                        file.outputStream().use { output -> input.copyTo(output, 64 * 1024) }
                    }
                } catch (failure: Exception) {
                    file.delete()
                    throw failure
                }
                destinations[file.absolutePath] = uri
                emit("$action:${file.absolutePath}")
            } catch (_: Exception) {
                emit(if (action == "INTENT") "INTENT_ERROR" else "ERROR")
            }
        }
    }

    fun hasDestination(path: String): Boolean = destinations.containsKey(path)

    /** Only read snapshots staged by Rust. Do not modify the source mirror before success. */
    fun write(path: String, snapshot: String) {
        io.execute {
            try {
                val target = File(path)
                val source = File(snapshot)
                val uri = requireNotNull(destinations[path])
                require(source.parentFile == target.parentFile && source != target)
                source.inputStream().buffered().use { input ->
                    // A provider may not truncate with plain "w", leaving old trailing cues.
                    requireNotNull(resolver.openOutputStream(uri, "wt")).use { output ->
                        input.copyTo(output, 64 * 1024)
                        output.flush()
                    }
                }
                check(source.renameTo(target))
                emit("SAVED:$path")
            } catch (_: Exception) {
                // The editor still has unsaved changes and can retry via Save As.
                emit("ERROR")
            }
        }
    }

    fun shutdown() = io.shutdown()

    private fun stage(name: String): File {
        val dir = File(root, UUID.randomUUID().toString())
        check(dir.mkdirs())
        val safe = name.substringAfterLast('/').substringAfterLast('\\')
            .replace(Regex("[\\u0000-\\u001F]"), "_").trim()
        require(safe.isNotEmpty() && safe != "." && safe != "..")
        return File(dir, safe)
    }

    private fun displayName(uri: Uri): String? = runCatching {
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }
    }.getOrNull()
}
