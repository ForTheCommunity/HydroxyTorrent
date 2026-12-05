package io.gitlab.ForTheCommunity.hydroxy_torrent

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.storage.StorageManager
import android.provider.Settings
import android.util.Log
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.documentfile.provider.DocumentFile
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

/**
 * Android host Activity for the standalone Hydroxide Flutter + Rust client.
 *
 * Exposes a [MethodChannel] (`io.gitlab.ForTheCommunity.hydroxy_torrent/storage`) used by Dart
 * (`AndroidStorageChannel`) to:
 *  1. Request & verify storage permissions (`MANAGE_EXTERNAL_STORAGE` on Android 11+,
 *     legacy `READ/WRITE_EXTERNAL_STORAGE` on Android <= 10).
 *  2. Discover Internal Storage and removable SD card roots and probe whether direct
 *     POSIX writes are permitted by the OS/kernel.
 *  3. Launch Android's Storage Access Framework (SAF) folder picker
 *     (`ACTION_OPEN_DOCUMENT_TREE`) and persist read/write URI grants across reboots.
 *  4. Serve SAF filesystem operations (`open`, `exists`, `mkdirs`, `list_dir`, `delete`)
 *     requested by the embedded Rust BitTorrent engine (`hydroxy_storage_io::saf`),
 *     transferring detached Unix file descriptors (`pfd.detachFd()`) to Rust for
 *     native-speed random-access piece I/O.
 */

class MainActivity : FlutterActivity() {
    companion object {
        private const val TAG = "HydroxyStorage"
        private const val CHANNEL = "io.gitlab.ForTheCommunity.hydroxy_torrent/storage"

        // Activity / runtime permission request codes.
        private const val REQ_MANAGE_ALL_FILES = 7001
        private const val REQ_LEGACY_STORAGE = 7002
        private const val REQ_PICK_SAF_TREE = 7003
    }

    // Pending MethodChannel callbacks awaiting an Android Activity or permission dialog result.
    private var pendingPermissionResult: MethodChannel.Result? = null
    private var pendingSafTreeResult: MethodChannel.Result? = null

    /**
     * Background thread pool for all SAF binder/ContentResolver calls so concurrent
     * torrent piece I/O never blocks Android's main UI thread.
     * Note: Flutter's `MethodChannel.Result` must still be completed on the UI thread
     * via `runOnUiThread`.
     */
    private val safExecutor = Executors.newFixedThreadPool(4)

    /**
     * Serializes SAF directory/file creation and deletion.
     * BitTorrent downloads write multiple pieces of the same file concurrently; without
     * this lock, two threads can both observe `findFile(name) == null` and call
     * `createFile(...)`, causing Android's ExternalStorageProvider to create duplicate
     * files like `movie (1).mkv`.
     */
    private val safCreateLock = Any()

    /**
     * Cache of resolved SAF directories keyed by `"$treeUriStr::seg1::seg2"`.
     * Avoids repeated O(N) `DocumentFile.findFile()` directory scans on every piece.
     */
    private val safDirCache = ConcurrentHashMap<String, DocumentFile>()

    /**
     * Cache of resolved SAF file `Uri`s keyed by `"$treeUriStr::$normalizedRelativePath"`.
     * Enables O(1) `openFileDescriptor()` calls on subsequent reads/writes to the same file.
     */
    private val safFileUriCache = ConcurrentHashMap<String, Uri>()

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)

        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, CHANNEL)
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "hasAllFilesAccess" -> result.success(hasAllFilesAccess())
                    "requestAllFilesAccess" -> requestAllFilesAccess(result)
                    "getStorageRoots" -> result.success(getStorageRoots())
                    "pickSafTree" -> pickSafTree(result)
                    "hasSafTreePermission" -> {
                        val treeUri = call.argument<String>("tree_uri")
                        result.success(hasSafTreePermission(treeUri))
                    }
                    "openSafFile" -> {
                        val treeUri = call.argument<String>("tree_uri")
                        val relativePath = call.argument<String>("relative_path")
                        val write = call.argument<Boolean>("write") ?: false
                        val create = call.argument<Boolean>("create") ?: false
                        val truncate = call.argument<Boolean>("truncate") ?: false
                        if (treeUri.isNullOrBlank() || relativePath.isNullOrBlank()) {
                            result.error("INVALID_ARGS", "tree_uri and relative_path are required", null)
                        } else {
                            openSafFileAsync(treeUri, relativePath, write, create, truncate, result)
                        }
                    }
                    "safExists" -> {
                        val treeUri = call.argument<String>("tree_uri")
                        val relativePath = call.argument<String>("relative_path") ?: ""
                        if (treeUri.isNullOrBlank()) {
                            result.error("INVALID_ARGS", "tree_uri is required", null)
                        } else {
                            safExistsAsync(treeUri, relativePath, result)
                        }
                    }
                    "safMkdirs" -> {
                        val treeUri = call.argument<String>("tree_uri")
                        val relativePath = call.argument<String>("relative_path") ?: ""
                        if (treeUri.isNullOrBlank()) {
                            result.error("INVALID_ARGS", "tree_uri is required", null)
                        } else {
                            safMkdirsAsync(treeUri, relativePath, result)
                        }
                    }
                    "safListDir" -> {
                        val treeUri = call.argument<String>("tree_uri")
                        val relativePath = call.argument<String>("relative_path") ?: ""
                        if (treeUri.isNullOrBlank()) {
                            result.error("INVALID_ARGS", "tree_uri is required", null)
                        } else {
                            safListDirAsync(treeUri, relativePath, result)
                        }
                    }
                    "safDelete" -> {
                        val treeUri = call.argument<String>("tree_uri")
                        val relativePath = call.argument<String>("relative_path") ?: ""
                        if (treeUri.isNullOrBlank() || relativePath.isBlank()) {
                            result.error("INVALID_ARGS", "tree_uri and relative_path are required", null)
                        } else {
                            safDeleteAsync(treeUri, relativePath, result)
                        }
                    }
                    else -> result.notImplemented()
                }
            }
    }

    override fun onDestroy() {
        safExecutor.shutdownNow()
        super.onDestroy()
    }

    // -------------------------------------------------------------------------
    // Storage Permissions (Android 11+ All Files Access & Legacy <= 10)
    // -------------------------------------------------------------------------

    /**
     * Returns `true` if the app currently holds broad external storage access:
     * - Android 11+ (API 30+): `MANAGE_EXTERNAL_STORAGE` via [Environment.isExternalStorageManager].
     * - Android 6..10 (API 23..29): `WRITE_EXTERNAL_STORAGE` runtime permission.
     * - Android < 6: install-time permission (always `true`).
     */
    private fun hasAllFilesAccess(): Boolean {
        return when {
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.R -> {
                Environment.isExternalStorageManager()
            }
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.M -> {
                ContextCompat.checkSelfPermission(
                    this,
                    Manifest.permission.WRITE_EXTERNAL_STORAGE
                ) == PackageManager.PERMISSION_GRANTED
            }
            else -> true
        }
    }

    /**
     * Launches the OS permission flow for external storage access and resolves [result]
     * with a boolean once the user returns from Settings or the permission prompt.
     */
    private fun requestAllFilesAccess(result: MethodChannel.Result) {
        if (hasAllFilesAccess()) {
            result.success(true)
            return
        }

        if (pendingPermissionResult != null) {
            result.error("ALREADY_PENDING", "A storage permission request is already in progress.", null)
            return
        }

        pendingPermissionResult = result

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                // Deep-link directly to this app's "All files access" toggle.
                val intent = Intent(
                    Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                    Uri.parse("package:$packageName")
                )
                startActivityForResult(intent, REQ_MANAGE_ALL_FILES)
            } catch (_: Exception) {
                // Fallback to the general All Files Access list on OEM ROMs that reject package URIs.
                val fallback = Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
                startActivityForResult(fallback, REQ_MANAGE_ALL_FILES)
            }
        } else {
            ActivityCompat.requestPermissions(
                this,
                arrayOf(
                    Manifest.permission.READ_EXTERNAL_STORAGE,
                    Manifest.permission.WRITE_EXTERNAL_STORAGE
                ),
                REQ_LEGACY_STORAGE
            )
        }
    }

    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQ_MANAGE_ALL_FILES) {
            pendingPermissionResult?.success(hasAllFilesAccess())
            pendingPermissionResult = null
        } else if (requestCode == REQ_PICK_SAF_TREE) {
            val callback = pendingSafTreeResult
            pendingSafTreeResult = null
            if (callback == null) return

            val treeUri = if (resultCode == Activity.RESULT_OK) data?.data else null
            if (treeUri == null) {
                Log.d(TAG, "pickSafTree cancelled by user")
                callback.success(null)
                return
            }

            try {
                // Persist read/write permission so access survives app restarts and device reboots.
                val takeFlags = Intent.FLAG_GRANT_READ_URI_PERMISSION or
                    Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                contentResolver.takePersistableUriPermission(treeUri, takeFlags)
                safDirCache.clear()
                safFileUriCache.clear()

                val docTree = DocumentFile.fromTreeUri(this, treeUri)
                val displayName = formatSafDisplayName(treeUri, docTree?.name)
                Log.d(TAG, "pickSafTree granted uri=$treeUri display=$displayName")
                callback.success(
                    mapOf(
                        "tree_uri" to treeUri.toString(),
                        "display_name" to displayName,
                    )
                )
            } catch (e: Exception) {
                Log.e(TAG, "pickSafTree failed to persist permission for $treeUri: ${e.message}", e)
                callback.error("SAF_PERSIST_FAILED", e.message ?: e.toString(), null)
            }
        }
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == REQ_LEGACY_STORAGE) {
            pendingPermissionResult?.success(hasAllFilesAccess())
            pendingPermissionResult = null
        }
    }

    // -------------------------------------------------------------------------
    // SAF Tree Picker & Persistent Permission Verification
    // -------------------------------------------------------------------------

    /**
     * Opens Android's system folder picker (`ACTION_OPEN_DOCUMENT_TREE`) so the user can
     * grant persistent read/write access to an SD card or custom folder.
     */
    private fun pickSafTree(result: MethodChannel.Result) {
        if (pendingSafTreeResult != null) {
            result.error("ALREADY_PENDING", "A SAF folder picker is already open.", null)
            return
        }
        pendingSafTreeResult = result
        try {
            val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
                addFlags(
                    Intent.FLAG_GRANT_READ_URI_PERMISSION or
                        Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                        Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or
                        Intent.FLAG_GRANT_PREFIX_URI_PERMISSION
                )
            }
            startActivityForResult(intent, REQ_PICK_SAF_TREE)
        } catch (e: Exception) {
            pendingSafTreeResult = null
            Log.e(TAG, "pickSafTree launch failed: ${e.message}", e)
            result.error("SAF_LAUNCH_FAILED", e.message ?: e.toString(), null)
        }
    }

    /**
     * Verifies both that Android still has a persisted read/write grant for [treeUriStr]
     * AND that the underlying volume is currently mounted and writable (returns `false`
     * if the SD card was ejected or permission was revoked).
     */
    private fun hasSafTreePermission(treeUriStr: String?): Boolean {
        if (treeUriStr.isNullOrBlank()) return false
        return try {
            val uri = Uri.parse(treeUriStr)
            val persisted = contentResolver.persistedUriPermissions.any {
                it.uri == uri && it.isReadPermission && it.isWritePermission
            }
            if (!persisted) {
                Log.d(TAG, "hasSafTreePermission: no persisted rw grant for $treeUriStr")
                return false
            }
            val tree = DocumentFile.fromTreeUri(this, uri)
            val writable = tree != null && tree.exists() && tree.canWrite()
            Log.d(TAG, "hasSafTreePermission($treeUriStr) => $writable")
            writable
        } catch (e: Exception) {
            Log.e(TAG, "hasSafTreePermission ERROR for $treeUriStr: ${e.message}", e)
            false
        }
    }

    /**
     * Converts an ExternalStorageProvider tree URI segment (e.g. `"34A2-10F6:Hydroxy Torrent"`
     * or `"primary:Hydroxy Torrent"`) into a human-readable path for the setup UI.
     */
    private fun formatSafDisplayName(treeUri: Uri, docName: String?): String {
        val rawSeg = treeUri.lastPathSegment ?: return docName ?: treeUri.toString()
        val colonIdx = rawSeg.indexOf(':')
        if (colonIdx > 0) {
            val vol = rawSeg.substring(0, colonIdx)
            val rel = rawSeg.substring(colonIdx + 1)
            val base = if (vol == "primary") "/storage/emulated/0" else "/storage/$vol"
            return if (rel.isEmpty()) base else "$base/$rel"
        }
        return docName ?: rawSeg
    }

    // -------------------------------------------------------------------------
    // SAF Path Normalization & Document Tree Resolution Helpers
    // -------------------------------------------------------------------------

    /**
     * Splits a relative SAF path into clean path segments and rejects any `".."` parent
     * traversal attempts for safety.
     */
    private fun normalizeSafParts(relativePath: String): List<String> {
        val parts = relativePath
            .replace('\\', '/')
            .split('/')
            .filter { it.isNotEmpty() && it != "." }
        if (parts.any { it == ".." }) {
            throw SecurityException("Parent traversal not allowed in SAF path: '$relativePath'")
        }
        return parts
    }

    /** Resolves (and caches) the root [DocumentFile] for a SAF tree URI. */
    private fun resolveSafRoot(treeUriStr: String): DocumentFile {
        return safDirCache[treeUriStr] ?: run {
            val treeUri = Uri.parse(treeUriStr)
            val root = DocumentFile.fromTreeUri(this, treeUri)
                ?: throw IllegalStateException("Cannot resolve SAF tree URI: $treeUriStr")
            safDirCache[treeUriStr] = root
            root
        }
    }

    /**
     * Walks from the SAF tree root down through [parts] without creating missing nodes.
     * Returns `null` if any intermediate directory or the target document does not exist.
     */
    private fun resolveSafDocument(treeUriStr: String, parts: List<String>): DocumentFile? {
        var current: DocumentFile = resolveSafRoot(treeUriStr)
        if (parts.isEmpty()) return current

        val prefixBuilder = StringBuilder(treeUriStr)
        for (i in parts.indices) {
            val seg = parts[i]
            prefixBuilder.append("::").append(seg)
            val key = prefixBuilder.toString()

            val cachedDir = safDirCache[key]
            if (cachedDir != null && cachedDir.exists()) {
                current = cachedDir
                continue
            }

            val next = current.findFile(seg) ?: return null
            if (next.isDirectory) {
                safDirCache[key] = next
            }
            current = next
        }
        return current
    }

    // -------------------------------------------------------------------------
    // Async SAF Filesystem Operations (Serving Rust via Flutter MethodChannel)
    // -------------------------------------------------------------------------

    /**
     * Opens (or creates) a SAF file on [safExecutor] and returns a detached Unix file
     * descriptor (`Int`) to Flutter/Rust.
     */
    private fun openSafFileAsync(
        treeUriStr: String,
        relativePath: String,
        write: Boolean,
        create: Boolean,
        truncate: Boolean,
        result: MethodChannel.Result,
    ) {
        safExecutor.execute {
            try {
                val fd = openSafFileInternal(treeUriStr, relativePath, write, create, truncate)
                runOnUiThread { result.success(fd) }
            } catch (e: Exception) {
                Log.e(
                    TAG,
                    "openSafFile failed (path=$relativePath, write=$write, create=$create, truncate=$truncate): ${e.javaClass.simpleName}: ${e.message}",
                    e,
                )
                runOnUiThread {
                    result.error(
                        "SAF_OPEN_FAILED",
                        "${e.javaClass.simpleName}: ${e.message}",
                        null,
                    )
                }
            }
        }
    }

    /**
     * Checks whether a file or directory exists at [relativePath] inside the SAF tree.
     * Uses [safFileUriCache] as a fast path before walking the tree.
     */
    private fun safExistsAsync(
        treeUriStr: String,
        relativePath: String,
        result: MethodChannel.Result,
    ) {
        safExecutor.execute {
            try {
                val parts = normalizeSafParts(relativePath)
                val normalized = parts.joinToString("/")
                val cacheKey = "$treeUriStr::$normalized"
                if (parts.isNotEmpty() && safFileUriCache.containsKey(cacheKey)) {
                    val uri = safFileUriCache[cacheKey]!!
                    val doc = DocumentFile.fromSingleUri(this, uri)
                    if (doc != null && doc.exists()) {
                        runOnUiThread { result.success(true) }
                        return@execute
                    } else {
                        safFileUriCache.remove(cacheKey)
                    }
                }
                val doc = resolveSafDocument(treeUriStr, parts)
                val exists = doc != null && doc.exists()
                runOnUiThread { result.success(exists) }
            } catch (e: Exception) {
                Log.e(TAG, "safExists failed for '$relativePath': ${e.message}", e)
                runOnUiThread { result.success(false) }
            }
        }
    }

    /** Creates [relativePath] and any missing parent directories under [safCreateLock]. */
    private fun safMkdirsAsync(
        treeUriStr: String,
        relativePath: String,
        result: MethodChannel.Result,
    ) {
        safExecutor.execute {
            try {
                val parts = normalizeSafParts(relativePath)
                synchronized(safCreateLock) {
                    var currentDir = resolveSafRoot(treeUriStr)
                    val prefixBuilder = StringBuilder(treeUriStr)
                    for (seg in parts) {
                        prefixBuilder.append("::").append(seg)
                        val dirKey = prefixBuilder.toString()
                        val cachedDir = safDirCache[dirKey]
                        if (cachedDir != null && cachedDir.exists()) {
                            currentDir = cachedDir
                            continue
                        }
                        var nextDir = currentDir.findFile(seg)
                        if (nextDir == null) {
                            nextDir = currentDir.createDirectory(seg)
                                ?: throw java.io.IOException("Failed to create SAF directory '$seg' in '$relativePath'")
                        }
                        safDirCache[dirKey] = nextDir
                        currentDir = nextDir
                    }
                }
                runOnUiThread { result.success(true) }
            } catch (e: Exception) {
                Log.e(TAG, "safMkdirs failed for '$relativePath': ${e.message}", e)
                runOnUiThread {
                    result.error("SAF_MKDIRS_FAILED", "${e.javaClass.simpleName}: ${e.message}", null)
                }
            }
        }
    }

    /**
     * Lists direct children of [relativePath] as `List<Map<String, Any>>` with keys
     * `"name"` and `"is_dir"`. Used by Rust's `dottorrents/` watch scanner and removal logic.
     */
    private fun safListDirAsync(
        treeUriStr: String,
        relativePath: String,
        result: MethodChannel.Result,
    ) {
        safExecutor.execute {
            try {
                val parts = normalizeSafParts(relativePath)
                val dir = resolveSafDocument(treeUriStr, parts)
                if (dir == null || !dir.exists() || !dir.isDirectory) {
                    runOnUiThread { result.success(emptyList<Map<String, Any>>()) }
                    return@execute
                }
                val entries = dir.listFiles().mapNotNull { child ->
                    val name = child.name ?: return@mapNotNull null
                    mapOf(
                        "name" to name,
                        "is_dir" to child.isDirectory,
                    )
                }
                runOnUiThread { result.success(entries) }
            } catch (e: Exception) {
                Log.e(TAG, "safListDir failed for '$relativePath': ${e.message}", e)
                runOnUiThread {
                    result.error("SAF_LIST_FAILED", "${e.javaClass.simpleName}: ${e.message}", null)
                }
            }
        }
    }

    /**
     * Deletes a file or directory (recursively via `DocumentFile.delete()`) and evicts
     * the deleted path and any nested descendants from [safFileUriCache] and [safDirCache].
     */
    private fun safDeleteAsync(
        treeUriStr: String,
        relativePath: String,
        result: MethodChannel.Result,
    ) {
        safExecutor.execute {
            try {
                val parts = normalizeSafParts(relativePath)
                if (parts.isEmpty()) {
                    runOnUiThread { result.success(false) }
                    return@execute
                }
                val deleted = synchronized(safCreateLock) {
                    val doc = resolveSafDocument(treeUriStr, parts)
                    val ok = doc?.delete() ?: false
                    val normalized = parts.joinToString("/")
                    val filePrefix = "$treeUriStr::$normalized"
                    safFileUriCache.keys.removeIf { it == filePrefix || it.startsWith("$filePrefix/") }
                    val dirKey = "$treeUriStr::${parts.joinToString("::")}"
                    safDirCache.keys.removeIf { it == dirKey || it.startsWith("$dirKey::") }
                    ok
                }
                runOnUiThread { result.success(deleted) }
            } catch (e: Exception) {
                Log.e(TAG, "safDelete failed for '$relativePath': ${e.message}", e)
                runOnUiThread {
                    result.error("SAF_DELETE_FAILED", "${e.javaClass.simpleName}: ${e.message}", null)
                }
            }
        }
    }

    /**
     * Core SAF file opener:
     *  - Mode `"r"`  : read-only (piece verification, peer uploads, reading config/state).
     *  - Mode `"rw"` : random-access read/write WITHOUT truncating (BitTorrent piece writes).
     *  - Mode `"wt"` : truncate & overwrite (writing config, `.hot_state`, `.torrent`, logs).
     *
     * Calls `ParcelFileDescriptor.detachFd()` to transfer kernel FD ownership directly to
     * Rust (`std::fs::File::from_raw_fd(fd)`). After `detachFd()`, Android will NOT close
     * the descriptor; Rust closes it when the `File` is dropped.
     */
    private fun openSafFileInternal(
        treeUriStr: String,
        relativePath: String,
        write: Boolean,
        create: Boolean,
        truncate: Boolean,
    ): Int {
        val parts = normalizeSafParts(relativePath)
        if (parts.isEmpty()) {
            throw IllegalArgumentException("Empty SAF relative path: '$relativePath'")
        }

        val normalized = parts.joinToString("/")
        val cacheKey = "$treeUriStr::$normalized"
        val mode = when {
            !write -> "r"
            truncate -> "wt"
            else -> "rw"
        }

        // Fast path: reuse cached Document Uri if the file was already resolved.
        safFileUriCache[cacheKey]?.let { cachedUri ->
            try {
                val pfd = contentResolver.openFileDescriptor(cachedUri, mode)
                if (pfd != null) {
                    return pfd.detachFd()
                }
            } catch (_: Exception) {
                // File may have been deleted or remounted; evict and re-resolve below.
                safFileUriCache.remove(cacheKey)
            }
        }

        // Slow path: synchronize directory/file lookup & creation to prevent duplicate files.
        val targetUri: Uri = synchronized(safCreateLock) {
            // Re-check cache after acquiring lock in case a sibling thread just created it.
            safFileUriCache[cacheKey]?.let { return@synchronized it }

            val treeUri = Uri.parse(treeUriStr)
            var currentDir = safDirCache[treeUriStr] ?: run {
                val root = DocumentFile.fromTreeUri(this, treeUri)
                    ?: throw IllegalStateException("Cannot resolve SAF tree URI: $treeUriStr")
                safDirCache[treeUriStr] = root
                root
            }

            // Walk or create parent directories.
            val dirParts = parts.subList(0, parts.size - 1)
            val prefixBuilder = StringBuilder(treeUriStr)
            for (seg in dirParts) {
                prefixBuilder.append("::").append(seg)
                val dirKey = prefixBuilder.toString()
                val cachedDir = safDirCache[dirKey]
                if (cachedDir != null && cachedDir.exists()) {
                    currentDir = cachedDir
                    continue
                }

                var nextDir = currentDir.findFile(seg)
                if (nextDir == null) {
                    if (!create) {
                        throw java.io.FileNotFoundException("SAF directory not found: $seg in $normalized")
                    }
                    nextDir = currentDir.createDirectory(seg)
                        ?: throw java.io.IOException("Failed to create SAF directory '$seg' in $normalized")
                }
                safDirCache[dirKey] = nextDir
                currentDir = nextDir
            }

            val fileName = parts.last()
            var targetDoc = currentDir.findFile(fileName)
            if (targetDoc == null) {
                if (!create) {
                    throw java.io.FileNotFoundException("SAF file not found: $normalized")
                }
                targetDoc = currentDir.createFile("application/octet-stream", fileName)
                    ?: throw java.io.IOException("Failed to create SAF file '$fileName' in $normalized")
            }

            val resolvedUri = targetDoc.uri
            safFileUriCache[cacheKey] = resolvedUri
            resolvedUri
        }

        val pfd = contentResolver.openFileDescriptor(targetUri, mode)
            ?: throw java.io.IOException("openFileDescriptor returned null for $targetUri (mode=$mode)")
        return pfd.detachFd()
    }

    // -------------------------------------------------------------------------
    // Storage Root Discovery & Direct-Write Probing
    // -------------------------------------------------------------------------

    /**
     * Discovers candidate `Hydroxy Torrent` roots on Internal Storage and any mounted
     * removable SD card, and probes whether the SD card root accepts direct POSIX writes.
     *
     * On most Android 11+ devices with `MANAGE_EXTERNAL_STORAGE`, `sd_card_root_writable`
     * is `"true"` (fast direct Rust `std::fs`). On Android 7..10 and restricted OEM ROMs,
     * it is `"false"`, prompting the Flutter setup UI to offer the SAF folder picker.
     */
    private fun getStorageRoots(): Map<String, String> {
        val roots = mutableMapOf<String, String>()

        val internalStorage = Environment.getExternalStorageDirectory()
        if (internalStorage != null) {
            roots["internal_root"] = File(internalStorage, "Hydroxy Torrent").absolutePath
        }

        val sdRoot = findRemovableSdCardRoot()
        if (sdRoot != null) {
            val target = File(sdRoot, "Hydroxy Torrent")
            val writable = canWriteToDir(target)
            roots["sd_card_root"] = target.absolutePath
            roots["sd_card_root_writable"] = writable.toString()
            Log.d(TAG, "SD card root=${target.absolutePath} writable=$writable")
        } else {
            Log.d(TAG, "No removable SD card root detected")
        }

        val sdAppDir = findRemovableSdCardAppDir()
        if (sdAppDir != null) {
            roots["sd_card_app_root"] = File(sdAppDir, "Hydroxy Torrent").absolutePath
            Log.d(TAG, "SD card app root=${roots["sd_card_app_root"]}")
        }

        Log.d(TAG, "getStorageRoots => $roots (hasAllFilesAccess=${hasAllFilesAccess()})")
        return roots
    }

    /**
     * Actually creates and deletes a temporary probe file inside [dir] to verify POSIX
     * writability (Android's `File.canWrite()` often reports misleading values on sdcardfs/FUSE).
     */
    private fun canWriteToDir(dir: File): Boolean {
        return try {
            val existed = dir.exists()
            if (!existed && !dir.mkdirs()) {
                Log.e(TAG, "canWriteToDir: mkdirs() returned false for ${dir.absolutePath}")
                return false
            }
            val probe = File(dir, ".hydroxy_write_probe")
            val ok = probe.createNewFile()
            if (ok) {
                probe.delete()
            } else {
                Log.e(TAG, "canWriteToDir: createNewFile() returned false for ${probe.absolutePath}")
            }
            if (!existed && dir.listFiles()?.isEmpty() == true) {
                dir.delete()
            }
            ok
        } catch (e: Exception) {
            Log.e(TAG, "canWriteToDir failed for ${dir.absolutePath}: ${e.javaClass.simpleName}: ${e.message}", e)
            false
        }
    }

    /**
     * Returns the app-scoped files directory on the first mounted removable SD card
     * (`/storage/<UUID>/Android/data/<pkg>/files`), if present.
     */
    private fun findRemovableSdCardAppDir(): File? {
        val externalDirs = getExternalFilesDirs(null)
        // Index 0 is primary internal storage; index >= 1 are removable secondary volumes.
        for (i in 1 until externalDirs.size) {
            val dir = externalDirs[i] ?: continue
            if (dir.exists() || dir.mkdirs()) {
                return dir
            }
        }
        return null
    }

    /**
     * Finds the mount root of the first mounted removable SD card (e.g. `/storage/34A2-10F6`).
     * Uses [StorageManager.getStorageVolumes] on Android 11+, and infers the volume root
     * from [getExternalFilesDirs] on Android <= 10.
     */
    private fun findRemovableSdCardRoot(): File? {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val storageManager = getSystemService(Context.STORAGE_SERVICE) as? StorageManager
            val volumes = storageManager?.storageVolumes.orEmpty()
            for (vol in volumes) {
                if (vol.isRemovable && vol.state == Environment.MEDIA_MOUNTED) {
                    val dir = vol.directory
                    if (dir != null) {
                        return dir
                    }
                }
            }
        }

        // Fallback for Android <= 10: strip "/Android/data/..." from the secondary external files dir.
        val externalDirs = getExternalFilesDirs(null)
        for (i in 1 until externalDirs.size) {
            val dir = externalDirs[i] ?: continue
            val path = dir.absolutePath
            val marker = "/Android/data/"
            val idx = path.indexOf(marker)
            if (idx > 0) {
                return File(path.substring(0, idx))
            }
        }

        return null
    }
}
