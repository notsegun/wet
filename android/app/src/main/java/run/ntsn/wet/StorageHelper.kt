package run.ntsn.wet

import android.content.Context
import android.content.Intent
import android.media.MediaScannerConnection
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.documentfile.provider.DocumentFile
import java.io.File
import java.io.FileOutputStream
import java.util.UUID

data class StagedBatch(
    val paths: List<String>,
    val stagingDir: File?,
)

object StorageHelper {
    private const val PREFS = "wet_prefs"
    private const val KEY_TREE_URI = "destination_tree_uri"
    private const val KEY_DEST_LABEL = "destination_label"

    fun hasAllFilesAccess(): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Environment.isExternalStorageManager()
        } else {
            true
        }
    }

    fun publicWetDownloadsDir(): File {
        val publicDownloads =
            Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS)
        return File(publicDownloads, "wet")
    }

    fun defaultDestinationDir(context: Context): File {
        if (hasAllFilesAccess()) {
            val wetDir = publicWetDownloadsDir()
            if (wetDir.exists() || wetDir.mkdirs()) {
                return wetDir
            }
        }
        // Internal receiving buffer used only until All Files Access is granted;
        // finalized files are published into public Download/wet via MediaStore.
        val staging = File(context.filesDir, "incoming")
        staging.mkdirs()
        return staging
    }

    fun isInternalStagingPath(context: Context, path: String): Boolean {
        if (path.isBlank()) return true
        val filesBase = context.filesDir.absolutePath
        val extBase = context.getExternalFilesDir(null)?.absolutePath
        return path.startsWith(filesBase) ||
            (extBase != null && path.startsWith(extBase)) ||
            path.contains("/Android/data/${context.packageName}/")
    }

    fun saveTreeUri(context: Context, uri: Uri): Pair<String, String> {
        val flags = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
        runCatching {
            context.contentResolver.takePersistableUriPermission(uri, flags)
        }
        val resolvedPath = resolveTreeUriToFilesystemPath(uri)
        val label = friendlyTreeLabel(uri, resolvedPath)
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString(KEY_TREE_URI, uri.toString())
            .putString(KEY_DEST_LABEL, label)
            .apply()
        val effectiveDir = if (resolvedPath != null && hasAllFilesAccess()) {
            File(resolvedPath).apply { mkdirs() }.absolutePath
        } else {
            defaultDestinationDir(context).absolutePath
        }
        return effectiveDir to label
    }

    fun getSavedTreeUri(context: Context): Uri? {
        val raw = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getString(KEY_TREE_URI, null) ?: return null
        return runCatching { Uri.parse(raw) }.getOrNull()
    }

    fun getDestinationLabel(context: Context, fallbackDir: String): String {
        val saved = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getString(KEY_DEST_LABEL, null)
        if (!saved.isNullOrBlank()) return saved
        if (isInternalStagingPath(context, fallbackDir)) {
            return "downloads/wet"
        }
        val primary = Environment.getExternalStorageDirectory().absolutePath
        return if (fallbackDir.startsWith(primary)) {
            val rel = fallbackDir.removePrefix(primary).trimStart('/')
            when {
                rel.equals("Download/wet", ignoreCase = true) -> "downloads/wet"
                rel.equals("Download", ignoreCase = true) -> "downloads"
                rel.isEmpty() -> "internal storage"
                else -> rel.lowercase()
            }
        } else {
            "downloads/wet"
        }
    }

    /**
     * Converts a standard ExternalStorageDocuments tree URI (e.g. primary:Download/wet)
     * into its real filesystem path so wet-core can write directly at full native speed.
     */
    fun resolveTreeUriToFilesystemPath(treeUri: Uri): String? {
        if (treeUri.authority != "com.android.externalstorage.documents") return null
        val docId = runCatching { DocumentsContract.getTreeDocumentId(treeUri) }.getOrNull()
            ?: return null
        val parts = docId.split(":", limit = 2)
        if (parts.isEmpty()) return null
        val volume = parts[0]
        val rel = parts.getOrNull(1).orEmpty().trimStart('/')
        if (volume.equals("primary", ignoreCase = true)) {
            val base = Environment.getExternalStorageDirectory()
            return if (rel.isEmpty()) base.absolutePath else File(base, rel).absolutePath
        }
        return null
    }

    private fun friendlyTreeLabel(uri: Uri, resolvedPath: String?): String {
        if (resolvedPath != null) {
            val primary = Environment.getExternalStorageDirectory().absolutePath
            if (resolvedPath.startsWith(primary)) {
                return resolvedPath.removePrefix(primary).trimStart('/').ifEmpty { "internal storage" }.lowercase()
            }
            return resolvedPath.lowercase()
        }
        return runCatching { DocumentsContract.getTreeDocumentId(uri) }
            .getOrNull()
            ?.substringAfter(":")
            ?.ifBlank { "selected folder" }
            ?.lowercase()
            ?: "selected folder"
    }

    /**
     * After wet-core saves a verified file on disk:
     * 1. If the user selected a SAF tree URI without All Files Access, mirror the file
     *    into that persisted SAF folder and remove the internal copy.
     * 2. Trigger MediaScannerConnection so received photos/videos appear immediately in Gallery!
     */
    fun finalizeSavedFile(context: Context, filePath: String, relPath: String) {
        val file = File(filePath)
        if (!file.exists()) return

        val treeUri = getSavedTreeUri(context)
        if (treeUri != null && !hasAllFilesAccess()) {
            if (mirrorIntoSafTree(context, treeUri, file, relPath)) {
                file.delete()
                return
            }
        }

        // If received into internal staging (no All Files Access yet), publish straight
        // into public Downloads/wet via MediaStore so files never stay trapped in app data.
        if (isInternalStagingPath(context, filePath) && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            if (publishToPublicDownloads(context, file, relPath)) {
                file.delete()
                return
            }
        }

        // Index in Android MediaStore so Gallery & Files show it immediately
        val ext = file.extension.lowercase()
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
        MediaScannerConnection.scanFile(
            context,
            arrayOf(file.absolutePath),
            if (mime != null) arrayOf(mime) else null,
            null,
        )
    }

    private fun publishToPublicDownloads(
        context: Context,
        source: File,
        relPath: String,
    ): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return false
        return runCatching {
            val parts = relPath.split("/").filter { it.isNotBlank() && it != "." && it != ".." }
            val fileName = parts.lastOrNull() ?: source.name
            val subDir = parts.dropLast(1).joinToString("/")
            val relativePath = if (subDir.isEmpty()) {
                "${Environment.DIRECTORY_DOWNLOADS}/wet"
            } else {
                "${Environment.DIRECTORY_DOWNLOADS}/wet/$subDir"
            }
            val ext = source.extension.lowercase()
            val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
                ?: "application/octet-stream"

            val values = android.content.ContentValues().apply {
                put(android.provider.MediaStore.Downloads.DISPLAY_NAME, fileName)
                put(android.provider.MediaStore.Downloads.MIME_TYPE, mime)
                put(android.provider.MediaStore.Downloads.RELATIVE_PATH, relativePath)
                put(android.provider.MediaStore.Downloads.IS_PENDING, 1)
            }
            val resolver = context.contentResolver
            val uri = resolver.insert(
                android.provider.MediaStore.Downloads.EXTERNAL_CONTENT_URI,
                values,
            ) ?: return false

            resolver.openOutputStream(uri)?.use { out ->
                source.inputStream().use { inp -> inp.copyTo(out, 256 * 1024) }
            } ?: run {
                resolver.delete(uri, null, null)
                return false
            }

            values.clear()
            values.put(android.provider.MediaStore.Downloads.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
            true
        }.getOrDefault(false)
    }

    private fun mirrorIntoSafTree(
        context: Context,
        treeUri: Uri,
        source: File,
        relPath: String,
    ): Boolean {
        return runCatching {
            var dir = DocumentFile.fromTreeUri(context, treeUri) ?: return false
            val parts = relPath.split("/").filter { it.isNotBlank() && it != "." && it != ".." }
            if (parts.isEmpty()) return false
            for (folderName in parts.dropLast(1)) {
                dir = dir.findFile(folderName)?.takeIf { it.isDirectory }
                    ?: dir.createDirectory(folderName)
                    ?: return false
            }
            val fileName = parts.last()
            val ext = source.extension.lowercase()
            val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)
                ?: "application/octet-stream"
            val target = dir.createFile(mime, fileName) ?: return false
            context.contentResolver.openOutputStream(target.uri)?.use { out ->
                source.inputStream().use { inp -> inp.copyTo(out, 256 * 1024) }
            } ?: return false
            true
        }.getOrDefault(false)
    }

    /**
     * Resolve a content:// URI directly to its real filesystem path when All Files Access
     * is granted, avoiding slow staging copies for large gallery videos and files.
     */
    fun resolveContentUriToPath(context: Context, uri: Uri): String? {
        if (uri.scheme == "file") {
            return uri.path?.takeIf { File(it).isFile && File(it).canRead() }
        }
        if (!hasAllFilesAccess()) return null

        // 1. Primary external storage document URIs (Files app, file managers)
        if (uri.authority == "com.android.externalstorage.documents") {
            val docId = runCatching { DocumentsContract.getDocumentId(uri) }.getOrNull()
            if (docId != null) {
                val parts = docId.split(":", limit = 2)
                if (parts.size == 2 && parts[0].equals("primary", ignoreCase = true)) {
                    val f = File(Environment.getExternalStorageDirectory(), parts[1])
                    if (f.isFile && f.canRead()) return f.absolutePath
                }
            }
        }

        // 2. MediaStore URIs (Gallery, Photos, Camera, Downloads)
        runCatching {
            context.contentResolver.query(
                uri,
                arrayOf(android.provider.MediaStore.MediaColumns.DATA),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val idx = cursor.getColumnIndex(android.provider.MediaStore.MediaColumns.DATA)
                    if (idx >= 0) {
                        val p = cursor.getString(idx)
                        if (!p.isNullOrBlank() && File(p).isFile && File(p).canRead()) {
                            return p
                        }
                    }
                }
            }
        }
        return null
    }

    /**
     * Stage one or more shared/picked content:// URIs for transfer.
     * Uses direct zero-copy filesystem paths whenever readable, falling back to
     * fast private staging only for virtual/scoped providers.
     */
    fun stageUris(context: Context, uris: List<Uri>): StagedBatch {
        val directPaths = mutableListOf<String>()
        val needStaging = mutableListOf<Uri>()

        for (uri in uris) {
            val direct = resolveContentUriToPath(context, uri)
            if (direct != null) {
                directPaths.add(direct)
            } else {
                needStaging.add(uri)
            }
        }

        if (needStaging.isEmpty()) {
            return StagedBatch(directPaths, null)
        }

        val stageDir = File(context.cacheDir, "staging/${UUID.randomUUID()}").apply { mkdirs() }
        val usedNames = mutableSetOf<String>()
        val stagedPaths = mutableListOf<String>()
        stagedPaths.addAll(directPaths)

        for ((idx, uri) in needStaging.withIndex()) {
            val rawName = queryDisplayName(context, uri) ?: "file_${idx + 1}"
            val safeName = uniqueName(sanitizeName(rawName), usedNames)
            val outFile = File(stageDir, safeName)
            context.contentResolver.openInputStream(uri)?.use { input ->
                FileOutputStream(outFile).use { output ->
                    input.copyTo(output, 256 * 1024)
                }
            }
            if (outFile.exists()) {
                stagedPaths.add(outFile.absolutePath)
            }
        }

        return StagedBatch(stagedPaths, stageDir)
    }

    /**
     * Stage an entire folder selected via ACTION_OPEN_DOCUMENT_TREE,
     * preserving its full subfolder hierarchy.
     */
    fun stageFolderTree(context: Context, treeUri: Uri): StagedBatch {
        // Fast zero-copy path if we have direct filesystem access!
        if (hasAllFilesAccess()) {
            val direct = resolveTreeUriToFilesystemPath(treeUri)
            if (direct != null && File(direct).isDirectory && File(direct).canRead()) {
                return StagedBatch(listOf(direct), null)
            }
        }

        val rootDoc = DocumentFile.fromTreeUri(context, treeUri)
            ?: return StagedBatch(emptyList(), null)
        val folderName = sanitizeName(rootDoc.name ?: "folder")
        val stageParent = File(context.cacheDir, "staging/${UUID.randomUUID()}").apply { mkdirs() }
        val rootDir = File(stageParent, folderName).apply { mkdirs() }
        copyDocumentTree(context, rootDoc, rootDir)
        return StagedBatch(listOf(rootDir.absolutePath), stageParent)
    }

    private fun copyDocumentTree(context: Context, src: DocumentFile, dst: File) {
        for (child in src.listFiles()) {
            val name = sanitizeName(child.name ?: continue)
            if (child.isDirectory) {
                val sub = File(dst, name).apply { mkdirs() }
                copyDocumentTree(context, child, sub)
            } else if (child.isFile) {
                val outFile = File(dst, name)
                runCatching {
                    context.contentResolver.openInputStream(child.uri)?.use { input ->
                        FileOutputStream(outFile).use { output ->
                            input.copyTo(output, 256 * 1024)
                        }
                    }
                }
            }
        }
    }

    fun summarizeUris(context: Context, uris: List<Uri>): Pair<String, Long> {
        var totalSize = 0L
        var photos = 0
        var videos = 0
        var firstName: String? = null

        for (uri in uris) {
            val mime = context.contentResolver.getType(uri).orEmpty()
            if (mime.startsWith("image/")) photos++
            else if (mime.startsWith("video/")) videos++

            context.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE),
                null,
                null,
                null,
            )?.use { c ->
                if (c.moveToFirst()) {
                    val nameIdx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    val sizeIdx = c.getColumnIndex(OpenableColumns.SIZE)
                    if (firstName == null && nameIdx >= 0) firstName = c.getString(nameIdx)
                    if (sizeIdx >= 0 && !c.isNull(sizeIdx)) totalSize += c.getLong(sizeIdx)
                }
            }
        }

        val count = uris.size
        val label = when {
            count == 1 -> firstName ?: "1 file"
            photos == count -> "$count photos"
            videos == count -> "$count videos"
            photos + videos == count -> "$count items"
            else -> "$count files"
        }
        return label to totalSize
    }

    private fun queryDisplayName(context: Context, uri: Uri): String? {
        context.contentResolver.query(
            uri,
            arrayOf(OpenableColumns.DISPLAY_NAME),
            null,
            null,
            null,
        )?.use { c ->
            if (c.moveToFirst()) {
                val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) return c.getString(idx)
            }
        }
        return uri.lastPathSegment?.substringAfterLast('/')
    }

    private fun sanitizeName(name: String): String {
        return name.replace('/', '_').replace('\\', '_').replace('\u0000', '_').trim()
            .ifEmpty { "file" }
    }

    private fun uniqueName(name: String, used: MutableSet<String>): String {
        if (used.add(name)) return name
        val dot = name.lastIndexOf('.')
        val stem = if (dot > 0) name.substring(0, dot) else name
        val ext = if (dot > 0) name.substring(dot) else ""
        for (i in 1..9999) {
            val cand = "$stem ($i)$ext"
            if (used.add(cand)) return cand
        }
        return "${UUID.randomUUID()}_$name"
    }
}
