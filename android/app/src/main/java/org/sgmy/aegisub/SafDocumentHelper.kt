package org.sgmy.aegisub

import android.app.Activity
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Log
import android.webkit.MimeTypeMap
import androidx.activity.ComponentActivity
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.io.IOException
import java.io.OutputStream
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicReference

/**
 * Storage Access Framework (SAF) bridge for Android 7–15 (API 24–35).
 *
 * Copies selected `content://` documents into an app-private cache directory
 * while preserving the original filename and extension (`.ass`, `.ssa`, `.srt`,
 * `.lrc`, `.ttml`, `.mkv`, etc.) so Rust `std::fs` can read/write them directly,
 * and writes edited cache files back to their originating `content://` URI on save.
 */
class SafDocumentHelper(context: Context) {

    companion object {
        private const val TAG = "SafDocumentHelper"
        private const val SAF_CACHE_DIR = "saf_docs"
        private const val IO_BUFFER_BYTES = 64 * 1024
        const val PENDING_SAF_RESULT_FILENAME = "pending_saf_result.txt"

        val SUBTITLE_MIME_TYPES: Array<String> = arrayOf(
            "text/x-ssa",
            "text/x-ass",
            "application/x-subrip",
            "text/srt",
            "application/ttml+xml",
            "text/x-lrc",
            "text/plain",
            "application/octet-stream",
            "*/*"
        )

        val MEDIA_MIME_TYPES: Array<String> = arrayOf(
            "video/*",
            "audio/*",
            "application/x-matroska",
            "application/octet-stream"
        )
    }

    private data class PendingCreateRequest(
        val sourceCachePath: String?,
        val suggestedFileName: String,
        val onResult: ((String?) -> Unit)?
    )

    private val appContext: Context = context.applicationContext
    private val contentResolver: ContentResolver = appContext.contentResolver
    private val cachePathToUri = ConcurrentHashMap<String, Uri>()
    private val ioExecutor: ExecutorService = Executors.newSingleThreadExecutor { runnable ->
        Thread(runnable, "aegisub-saf-io").apply { isDaemon = true }
    }

    private var hostActivity: ComponentActivity? = null
    private var openDocumentLauncher: ActivityResultLauncher<Intent>? = null
    private var createDocumentLauncher: ActivityResultLauncher<Intent>? = null

    private val pendingOpenCallback = AtomicReference<((String?) -> Unit)?>(null)
    private val pendingCreateRequest = AtomicReference<PendingCreateRequest?>(null)

    /**
     * Registers SAF [ActivityResultLauncher] instances with the host [ComponentActivity].
     * Must be called during `Activity.onCreate()` before the activity reaches `STARTED`.
     */
    fun register(activity: ComponentActivity) {
        hostActivity = activity

        openDocumentLauncher = activity.registerForActivityResult(
            ActivityResultContracts.StartActivityForResult()
        ) { result ->
            val callback = pendingOpenCallback.getAndSet(null)
            if (result.resultCode != Activity.RESULT_OK) {
                callback?.invoke(null)
                return@registerForActivityResult
            }
            val uri = result.data?.data
            if (uri == null) {
                callback?.invoke(null)
                return@registerForActivityResult
            }
            takeBestEffortPersistablePermission(uri)
            copyUriToCacheAsync(uri) { cachedFile ->
                val path = cachedFile?.absolutePath
                if (path != null) {
                    writeAtomicTextFile(
                        File(appContext.filesDir, PENDING_SAF_RESULT_FILENAME),
                        "OPEN:$path"
                    )
                }
                callback?.invoke(path)
            }
        }

        createDocumentLauncher = activity.registerForActivityResult(
            ActivityResultContracts.StartActivityForResult()
        ) { result ->
            val request = pendingCreateRequest.getAndSet(null)
            if (result.resultCode != Activity.RESULT_OK) {
                request?.onResult?.invoke(null)
                return@registerForActivityResult
            }
            val uri = result.data?.data
            if (uri == null) {
                request?.onResult?.invoke(null)
                return@registerForActivityResult
            }
            takeBestEffortPersistablePermission(uri)
            ioExecutor.execute {
                val resolvedPath = handleCreatedDocumentUri(uri, request)
                if (resolvedPath != null) {
                    writeAtomicTextFile(
                        File(appContext.filesDir, PENDING_SAF_RESULT_FILENAME),
                        "SAVE:$resolvedPath"
                    )
                }
                request?.onResult?.invoke(resolvedPath)
            }
        }
    }

    /**
     * Launches Android's system document picker (`ACTION_OPEN_DOCUMENT`).
     * Safe to invoke from any thread (including native Rust JNI worker threads).
     */
    fun openDocument(
        mimeTypes: Array<String> = arrayOf("*/*"),
        onResult: ((String?) -> Unit)? = null
    ) {
        val activity = hostActivity
        val launcher = openDocumentLauncher
        if (activity == null || launcher == null) {
            Log.w(TAG, "openDocument called before register()")
            onResult?.invoke(null)
            return
        }

        pendingOpenCallback.set(onResult)

        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = if (mimeTypes.size == 1) mimeTypes[0] else "*/*"
            if (mimeTypes.size > 1) {
                putExtra(Intent.EXTRA_MIME_TYPES, mimeTypes)
            }
            addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
            )
        }

        activity.runOnUiThread {
            try {
                launcher.launch(intent)
            } catch (e: Exception) {
                Log.e(TAG, "Failed to launch ACTION_OPEN_DOCUMENT", e)
                pendingOpenCallback.getAndSet(null)?.invoke(null)
            }
        }
    }

    /** Convenience wrapper for opening `.ass`, `.ssa`, `.srt`, `.lrc`, `.ttml` files. */
    fun openSubtitleDocument(onResult: ((String?) -> Unit)? = null) {
        openDocument(SUBTITLE_MIME_TYPES, onResult)
    }

    /** Convenience wrapper for opening video/audio media files (`.mkv`, `.mp4`, `.wav`, etc.). */
    fun openMediaDocument(onResult: ((String?) -> Unit)? = null) {
        openDocument(MEDIA_MIME_TYPES, onResult)
    }

    /**
     * Launches Android's system save-as picker (`ACTION_CREATE_DOCUMENT`).
     *
     * If [sourceCachePath] points to an existing local file, its contents are immediately
     * streamed into the created `content://` URI once the user confirms the destination.
     */
    fun createDocument(
        suggestedFileName: String,
        mimeType: String? = null,
        sourceCachePath: String? = null,
        onResult: ((String?) -> Unit)? = null
    ) {
        val activity = hostActivity
        val launcher = createDocumentLauncher
        if (activity == null || launcher == null) {
            Log.w(TAG, "createDocument called before register()")
            onResult?.invoke(null)
            return
        }

        val cleanName = sanitizeFileName(suggestedFileName.ifBlank { "untitled.ass" })
        val resolvedMime = mimeType?.takeIf { it.isNotBlank() } ?: guessMimeType(cleanName)
        pendingCreateRequest.set(PendingCreateRequest(sourceCachePath, cleanName, onResult))

        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = resolvedMime
            putExtra(Intent.EXTRA_TITLE, cleanName)
            addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
            )
        }

        activity.runOnUiThread {
            try {
                launcher.launch(intent)
            } catch (e: Exception) {
                Log.e(TAG, "Failed to launch ACTION_CREATE_DOCUMENT", e)
                pendingCreateRequest.getAndSet(null)?.onResult?.invoke(null)
            }
        }
    }

    /**
     * Copies a `content://` (or `file://`) [uri] into app-private cache asynchronously
     * on the dedicated SAF I/O thread so the UI thread is never blocked.
     */
    fun copyUriToCacheAsync(uri: Uri, onComplete: (File?) -> Unit) {
        ioExecutor.execute {
            val file = copyUriToCache(uri)
            onComplete(file)
        }
    }

    /**
     * Synchronously copies [uri] into `<cacheDir>/saf_docs/<hash>/<displayName>` using
     * a 64 KiB streaming buffer (safe for large media files) and records the URI mapping
     * for subsequent [writeCacheToUri] saves.
     */
    fun copyUriToCache(uri: Uri): File? {
        val displayName = sanitizeFileName(resolveDisplayName(uri))
        val targetDir = ensureCacheSubdir(uri)
        val destFile = File(targetDir, displayName)
        val tempFile = File(targetDir, "$displayName.tmp")

        return try {
            val input = contentResolver.openInputStream(uri)
            if (input == null) {
                Log.e(TAG, "openInputStream returned null for URI: $uri")
                return null
            }

            BufferedInputStream(input, IO_BUFFER_BYTES).use { bufferedIn ->
                BufferedOutputStream(FileOutputStream(tempFile), IO_BUFFER_BYTES).use { bufferedOut ->
                    val buffer = ByteArray(IO_BUFFER_BYTES)
                    while (true) {
                        val read = bufferedIn.read(buffer)
                        if (read <= 0) break
                        bufferedOut.write(buffer, 0, read)
                    }
                    bufferedOut.flush()
                }
            }

            if (destFile.exists() && !destFile.delete()) {
                Log.w(TAG, "Could not delete existing cached file before replace: ${destFile.absolutePath}")
            }
            if (!tempFile.renameTo(destFile)) {
                tempFile.copyTo(destFile, overwrite = true)
                tempFile.delete()
            }

            cachePathToUri[destFile.absolutePath] = uri
            Log.i(TAG, "Cached SAF document: $uri -> ${destFile.absolutePath}")
            destFile
        } catch (e: Exception) {
            Log.e(TAG, "Failed to copy URI to cache: $uri", e)
            tempFile.delete()
            null
        }
    }

    /**
     * Writes an edited local cache file back to its mapped `content://` URI (or an explicit [targetUri]).
     * Returns `true` if all bytes were flushed successfully.
     */
    fun writeCacheToUri(cacheFilePath: String, targetUri: Uri? = null): Boolean {
        val uri = targetUri ?: cachePathToUri[cacheFilePath]
        if (uri == null) {
            Log.w(TAG, "No mapped SAF URI found for cache path: $cacheFilePath")
            return false
        }
        val sourceFile = File(cacheFilePath)
        if (!sourceFile.isFile) {
            Log.e(TAG, "Source cache file does not exist: $cacheFilePath")
            return false
        }

        return try {
            val output = openWritableOutputStream(uri)
            if (output == null) {
                Log.e(TAG, "openOutputStream returned null for URI: $uri")
                return false
            }

            BufferedInputStream(FileInputStream(sourceFile), IO_BUFFER_BYTES).use { bufferedIn ->
                BufferedOutputStream(output, IO_BUFFER_BYTES).use { bufferedOut ->
                    val buffer = ByteArray(IO_BUFFER_BYTES)
                    while (true) {
                        val read = bufferedIn.read(buffer)
                        if (read <= 0) break
                        bufferedOut.write(buffer, 0, read)
                    }
                    bufferedOut.flush()
                }
            }

            cachePathToUri[sourceFile.absolutePath] = uri
            Log.i(TAG, "Saved cached document back to SAF URI: ${sourceFile.absolutePath} -> $uri")
            true
        } catch (e: Exception) {
            Log.e(TAG, "Failed to write cache file back to URI: $uri", e)
            false
        }
    }

    /** Returns the string form of the mapped `content://` URI for [cacheFilePath], or `null`. */
    fun getMappedUriString(cacheFilePath: String): String? =
        cachePathToUri[cacheFilePath]?.toString()

    /**
     * Atomically writes UTF-8 text to [targetFile] using a sibling temporary file and rename
     * so native Rust readers never observe partially written IPC files.
     */
    fun writeAtomicTextFile(targetFile: File, content: String): Boolean {
        val parent = targetFile.parentFile
        if (parent != null && !parent.exists()) {
            parent.mkdirs()
        }
        val tempFile = File(targetFile.parentFile, "${targetFile.name}.tmp")
        return try {
            FileOutputStream(tempFile).use { fos ->
                fos.write(content.toByteArray(Charsets.UTF_8))
                fos.fd.sync()
            }
            if (targetFile.exists()) {
                targetFile.delete()
            }
            if (!tempFile.renameTo(targetFile)) {
                tempFile.copyTo(targetFile, overwrite = true)
                tempFile.delete()
            }
            true
        } catch (e: IOException) {
            Log.e(TAG, "Atomic file write failed for ${targetFile.absolutePath}", e)
            tempFile.delete()
            false
        }
    }

    /** Resolves a human-readable display name (preserving extension) for a SAF [uri]. */
    fun resolveDisplayName(uri: Uri): String {
        if (ContentResolver.SCHEME_CONTENT.equals(uri.scheme, ignoreCase = true)) {
            try {
                contentResolver.query(
                    uri,
                    arrayOf(OpenableColumns.DISPLAY_NAME),
                    null,
                    null,
                    null
                )?.use { cursor ->
                    val nameIndex = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (nameIndex >= 0 && cursor.moveToFirst()) {
                        val queried = cursor.getString(nameIndex)
                        if (!queried.isNullOrBlank()) {
                            return queried
                        }
                    }
                }
            } catch (e: Exception) {
                Log.w(TAG, "Unable to query OpenableColumns.DISPLAY_NAME for $uri", e)
            }
        }

        val lastSegment = uri.lastPathSegment
        if (!lastSegment.isNullOrBlank()) {
            val tail = lastSegment.substringAfterLast('/').substringAfterLast(':')
            if (tail.isNotBlank()) {
                return tail
            }
        }

        val mime = contentResolver.getType(uri)
        val ext = if (mime != null) {
            MimeTypeMap.getSingleton().getExtensionFromMimeType(mime)
        } else {
            null
        }
        return if (!ext.isNullOrBlank()) "document.$ext" else "document.ass"
    }

    /** Guesses an appropriate MIME type for common subtitle and media extensions. */
    fun guessMimeType(fileName: String): String {
        val ext = fileName.substringAfterLast('.', "").lowercase(Locale.ROOT)
        return when (ext) {
            "ass", "ssa" -> "text/x-ssa"
            "srt" -> "application/x-subrip"
            "lrc" -> "text/plain"
            "ttml", "dfxp" -> "application/ttml+xml"
            "vtt" -> "text/vtt"
            "txt" -> "text/plain"
            "mkv", "mka" -> "video/x-matroska"
            "mp4" -> "video/mp4"
            "webm" -> "video/webm"
            "wav" -> "audio/wav"
            "flac" -> "audio/flac"
            "mp3" -> "audio/mpeg"
            "ogg", "opus" -> "audio/ogg"
            else -> MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
                ?: "application/octet-stream"
        }
    }

    /** Clears all cached SAF copies and resets URI mappings. Returns number of deleted files. */
    fun clearCache(): Int {
        cachePathToUri.clear()
        val root = File(appContext.cacheDir, SAF_CACHE_DIR)
        if (!root.exists()) return 0
        var deleted = 0
        root.walkBottomUp().forEach { f ->
            if (f != root && f.delete()) {
                deleted++
            }
        }
        return deleted
    }

    /** Shuts down the background SAF I/O executor. Call from `Activity.onDestroy()`. */
    fun shutdown() {
        hostActivity = null
        openDocumentLauncher = null
        createDocumentLauncher = null
        ioExecutor.shutdown()
    }

    private fun handleCreatedDocumentUri(uri: Uri, request: PendingCreateRequest?): String? {
        val sourcePath = request?.sourceCachePath
        if (!sourcePath.isNullOrBlank() && File(sourcePath).isFile) {
            cachePathToUri[sourcePath] = uri
            return if (writeCacheToUri(sourcePath, uri)) sourcePath else null
        }

        val name = sanitizeFileName(
            request?.suggestedFileName?.takeIf { it.isNotBlank() } ?: resolveDisplayName(uri)
        )
        val targetDir = ensureCacheSubdir(uri)
        val cacheFile = File(targetDir, name)
        return try {
            if (!cacheFile.exists()) {
                cacheFile.createNewFile()
            }
            cachePathToUri[cacheFile.absolutePath] = uri
            cacheFile.absolutePath
        } catch (e: IOException) {
            Log.e(TAG, "Failed to create mapped cache file for $uri", e)
            null
        }
    }

    private fun openWritableOutputStream(uri: Uri): OutputStream? {
        return try {
            contentResolver.openOutputStream(uri, "wt")
        } catch (e: Exception) {
            Log.w(TAG, "Provider rejected 'wt' mode for $uri, retrying with 'w'", e)
            contentResolver.openOutputStream(uri, "w")
        }
    }

    private fun takeBestEffortPersistablePermission(uri: Uri) {
        val rwFlags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        try {
            contentResolver.takePersistableUriPermission(uri, rwFlags)
            return
        } catch (_: SecurityException) {
            // Some document providers only grant read-only persistable permissions.
        }
        try {
            contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        } catch (_: SecurityException) {
            // Non-persistable transient grant; still valid for the current session.
        }
    }

    private fun ensureCacheSubdir(uri: Uri): File {
        val hash = sha256Prefix(uri.toString(), 12)
        val dir = File(File(appContext.cacheDir, SAF_CACHE_DIR), hash)
        if (!dir.exists()) {
            dir.mkdirs()
        }
        return dir
    }

    private fun sanitizeFileName(rawName: String): String {
        val stripped = rawName
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .replace(Regex("[\\u0000-\\u001F<>:\"|?*]"), "_")
            .trim()
        return if (stripped.isEmpty() || stripped == "." || stripped == "..") {
            "subtitle.ass"
        } else {
            stripped
        }
    }

    private fun sha256Prefix(input: String, hexChars: Int): String {
        val digest = MessageDigest.getInstance("SHA-256")
            .digest(input.toByteArray(Charsets.UTF_8))
        return digest.joinToString("") { "%02x".format(Locale.ROOT, it) }.take(hexChars)
    }
}
