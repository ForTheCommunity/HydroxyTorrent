package io.gitlab.ForTheCommunity.hydroxy_torrent

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.os.storage.StorageManager
import android.provider.DocumentsContract
import android.provider.Settings
import android.util.Log
import dev.rune.RuneActivity
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * Android host Activity for the standalone Hydroxide Rune client.
 *
 * Subclasses [RuneActivity] with zero AndroidX dependencies and exposes direct
 * `@JvmStatic` JNI entry points called by `hydroxide::android_jni`:
 *  - Storage permission verification and request (`MANAGE_EXTERNAL_STORAGE` / legacy storage)
 *  - Internal & removable SD card root discovery + POSIX writability probe
 *  - Storage Access Framework (`ACTION_OPEN_DOCUMENT_TREE`) picker & persisted grants
 *  - Pure `DocumentsContract` SAF file I/O returning detached Unix FDs (`pfd.detachFd()`)
 */
class HydroxideActivity : RuneActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        appContext = applicationContext
        activeActivity = this
        // Load native library and register JavaVM BEFORE super.onCreate constructs RuneView
        // and runs `rune::android_main!(android_start)`.
        try {
            System.loadLibrary("hydroxide")
            nativeRegisterJvm()
        } catch (t: Throwable) {
            Log.e(TAG, "Failed to register Hydroxide JNI bridge: ${t.message}", t)
        }
        super.onCreate(savedInstanceState)
    }

    override fun onResume() {
        super.onResume()
        activeActivity = this
    }

    override fun onDestroy() {
        if (activeActivity === this) {
            activeActivity = null
        }
        // Release any waiters if the Activity is being torn down permanently.
        if (!isChangingConfigurations) {
            pendingPermissionLatch.getAndSet(null)?.countDown()
            pendingSafLatch.getAndSet(null)?.countDown()
        }
        super.onDestroy()
    }

    @Suppress("DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == REQ_MANAGE_ALL_FILES) {
            pendingPermissionResult.set(hasAllFilesAccessInternal(this))
            pendingPermissionLatch.getAndSet(null)?.countDown()
            return
        }
        if (requestCode == REQ_PICK_SAF_TREE) {
            val treeUri = if (resultCode == Activity.RESULT_OK) data?.data else null
            if (treeUri != null) {
                try {
                    val takeFlags = Intent.FLAG_GRANT_READ_URI_PERMISSION or
                        Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                    contentResolver.takePersistableUriPermission(treeUri, takeFlags)
                    safDirDocIdCache.clear()
                    safFileUriCache.clear()
                    val displayName = formatSafDisplayName(treeUri)
                    pendingSafResult.set("$treeUri|$displayName")
                } catch (e: Exception) {
                    Log.e(TAG, "Failed to persist SAF tree permission for $treeUri: ${e.message}", e)
                    pendingSafResult.set(null)
                }
            } else {
                pendingSafResult.set(null)
            }
            pendingSafLatch.getAndSet(null)?.countDown()
            return
        }
        super.onActivityResult(requestCode, resultCode, data)
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        if (requestCode == REQ_LEGACY_STORAGE) {
            pendingPermissionResult.set(hasAllFilesAccessInternal(this))
            pendingPermissionLatch.getAndSet(null)?.countDown()
            return
        }
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    }

    companion object {
        private const val TAG = "HydroxideStorage"
        private const val PREFS_NAME = "hydroxy_storage_prefs"
        private const val PREF_INTERNAL_ROOT = "internal_root"
        private const val PREF_EXTERNAL_ROOT = "external_root"
        private const val PREF_SAF_URI = "saf_tree_uri"

        private const val REQ_MANAGE_ALL_FILES = 7001
        private const val REQ_LEGACY_STORAGE = 7002
        private const val REQ_PICK_SAF_TREE = 7003

        @Volatile
        private var appContext: Context? = null

        @Volatile
        private var activeActivity: HydroxideActivity? = null

        private val pendingPermissionLatch = AtomicReference<CountDownLatch?>(null)
        private val pendingPermissionResult = AtomicBoolean(false)

        private val pendingSafLatch = AtomicReference<CountDownLatch?>(null)
        private val pendingSafResult = AtomicReference<String?>(null)

        private val safCreateLock = Any()
        private val safDirDocIdCache = ConcurrentHashMap<String, String>()
        private val safFileUriCache = ConcurrentHashMap<String, Uri>()

        @JvmStatic
        external fun nativeRegisterJvm()

        // ---------------------------------------------------------------------
        // Storage permissions & bootstrap config persistence
        // ---------------------------------------------------------------------

        @JvmStatic
        fun jniHasAllFilesAccess(): Boolean {
            val ctx = activeActivity ?: appContext ?: return false
            return hasAllFilesAccessInternal(ctx)
        }

        @JvmStatic
        fun jniRequestAllFilesAccessBlocking(): Boolean {
            val act = activeActivity ?: return jniHasAllFilesAccess()
            if (hasAllFilesAccessInternal(act)) return true

            val latch = CountDownLatch(1)
            if (!pendingPermissionLatch.compareAndSet(null, latch)) {
                return hasAllFilesAccessInternal(act)
            }
            pendingPermissionResult.set(false)

            act.runOnUiThread {
                try {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        try {
                            val intent = Intent(
                                Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                                Uri.parse("package:${act.packageName}"),
                            )
                            @Suppress("DEPRECATION")
                            act.startActivityForResult(intent, REQ_MANAGE_ALL_FILES)
                        } catch (_: Exception) {
                            val fallback = Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION)
                            @Suppress("DEPRECATION")
                            act.startActivityForResult(fallback, REQ_MANAGE_ALL_FILES)
                        }
                    } else {
                        act.requestPermissions(
                            arrayOf(
                                Manifest.permission.READ_EXTERNAL_STORAGE,
                                Manifest.permission.WRITE_EXTERNAL_STORAGE,
                            ),
                            REQ_LEGACY_STORAGE,
                        )
                    }
                } catch (e: Exception) {
                    Log.e(TAG, "Failed to request storage permission: ${e.message}", e)
                    pendingPermissionLatch.compareAndSet(latch, null)
                    latch.countDown()
                }
            }

            return try {
                latch.await(5, TimeUnit.MINUTES)
                pendingPermissionResult.get() || hasAllFilesAccessInternal(act)
            } catch (_: InterruptedException) {
                pendingPermissionLatch.compareAndSet(latch, null)
                false
            }
        }

        @JvmStatic
        fun jniPickSafTreeBlocking(): String? {
            val act = activeActivity ?: return null
            val latch = CountDownLatch(1)
            if (!pendingSafLatch.compareAndSet(null, latch)) {
                return null
            }
            pendingSafResult.set(null)

            act.runOnUiThread {
                try {
                    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
                        addFlags(
                            Intent.FLAG_GRANT_READ_URI_PERMISSION or
                                Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                                Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION or
                                Intent.FLAG_GRANT_PREFIX_URI_PERMISSION,
                        )
                    }
                    @Suppress("DEPRECATION")
                    act.startActivityForResult(intent, REQ_PICK_SAF_TREE)
                } catch (e: Exception) {
                    Log.e(TAG, "Failed to open SAF folder picker: ${e.message}", e)
                    pendingSafLatch.compareAndSet(latch, null)
                    latch.countDown()
                }
            }

            return try {
                latch.await(5, TimeUnit.MINUTES)
                pendingSafResult.get()
            } catch (_: InterruptedException) {
                pendingSafLatch.compareAndSet(latch, null)
                null
            }
        }

        @JvmStatic
        fun jniLoadSavedStorageConfig(): String? {
            val ctx = activeActivity ?: appContext ?: return null
            val prefs = ctx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            val internal = prefs.getString(PREF_INTERNAL_ROOT, null)?.trim().orEmpty()
            if (internal.isEmpty()) return null
            val external = prefs.getString(PREF_EXTERNAL_ROOT, null)?.trim().orEmpty()
            val safUri = prefs.getString(PREF_SAF_URI, null)?.trim().orEmpty()
            if (safUri.isNotEmpty() && !hasSafTreePermission(ctx, safUri)) {
                Log.w(TAG, "Persisted SAF grant missing or unmounted for $safUri; returning to setup")
                return null
            }
            return "$internal\n$external\n$safUri"
        }

        @JvmStatic
        fun jniSaveStorageConfig(internalRoot: String, externalRoot: String, safTreeUri: String) {
            val ctx = activeActivity ?: appContext ?: return
            ctx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
                .edit()
                .putString(PREF_INTERNAL_ROOT, internalRoot.trim())
                .putString(PREF_EXTERNAL_ROOT, externalRoot.trim())
                .putString(PREF_SAF_URI, safTreeUri.trim())
                .apply()
        }

        // ---------------------------------------------------------------------
        // Storage root discovery & direct-write probing
        // ---------------------------------------------------------------------

        @JvmStatic
        fun jniGetStorageRoots(): String {
            val ctx = activeActivity ?: appContext ?: return ""
            val lines = mutableListOf<String>()

            @Suppress("DEPRECATION")
            val internalStorage = Environment.getExternalStorageDirectory()
            if (internalStorage != null) {
                lines += "internal_root=${File(internalStorage, "Hydroxy Torrent").absolutePath}"
            }

            val sdRoot = findRemovableSdCardRoot(ctx)
            if (sdRoot != null) {
                val target = File(sdRoot, "Hydroxy Torrent")
                val writable = canWriteToDir(target)
                lines += "sd_card_root=${target.absolutePath}"
                lines += "sd_card_root_writable=$writable"
            }

            val sdAppDir = findRemovableSdCardAppDir(ctx)
            if (sdAppDir != null) {
                lines += "sd_card_app_root=${File(sdAppDir, "Hydroxy Torrent").absolutePath}"
            }

            return lines.joinToString("\n")
        }

        // ---------------------------------------------------------------------
        // Direct DocumentsContract SAF filesystem bridge (zero AndroidX)
        // ---------------------------------------------------------------------

        @JvmStatic
        fun jniOpenSafFile(
            treeUriStr: String,
            relativePath: String,
            write: Boolean,
            create: Boolean,
            truncate: Boolean,
        ): Int {
            val ctx = activeActivity ?: appContext ?: return -1
            return try {
                openSafFileInternal(ctx, treeUriStr, relativePath, write, create, truncate)
            } catch (e: Exception) {
                Log.e(TAG, "jniOpenSafFile($relativePath) failed: ${e.message}", e)
                -1
            }
        }

        @JvmStatic
        fun jniSafExists(treeUriStr: String, relativePath: String): Boolean {
            val ctx = activeActivity ?: appContext ?: return false
            return try {
                val parts = normalizeSafParts(relativePath)
                val normalized = parts.joinToString("/")
                val cacheKey = "$treeUriStr::$normalized"
                if (parts.isNotEmpty()) {
                    safFileUriCache[cacheKey]?.let { cached ->
                        if (documentExists(ctx, cached)) return true
                        safFileUriCache.remove(cacheKey)
                    }
                }
                resolveSafNode(ctx, treeUriStr, parts) != null
            } catch (e: Exception) {
                Log.e(TAG, "jniSafExists($relativePath) failed: ${e.message}", e)
                false
            }
        }

        @JvmStatic
        fun jniSafMkdirs(treeUriStr: String, relativePath: String): Boolean {
            val ctx = activeActivity ?: appContext ?: return false
            return try {
                val parts = normalizeSafParts(relativePath)
                synchronized(safCreateLock) {
                    val treeUri = Uri.parse(treeUriStr)
                    var currentDocId = resolveRootDocId(treeUriStr, treeUri)
                    val prefix = StringBuilder(treeUriStr)
                    for (seg in parts) {
                        prefix.append("::").append(seg)
                        val key = prefix.toString()
                        val cachedId = safDirDocIdCache[key]
                        if (cachedId != null && documentExists(
                                ctx,
                                DocumentsContract.buildDocumentUriUsingTree(treeUri, cachedId),
                            )
                        ) {
                            currentDocId = cachedId
                            continue
                        }
                        val found = findChild(ctx, treeUri, currentDocId, seg)
                        val nextId = if (found != null) {
                            found.docId
                        } else {
                            val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, currentDocId)
                            val created = DocumentsContract.createDocument(
                                ctx.contentResolver,
                                parentUri,
                                DocumentsContract.Document.MIME_TYPE_DIR,
                                seg,
                            ) ?: throw IOException("Failed to create SAF directory '$seg'")
                            DocumentsContract.getDocumentId(created)
                        }
                        safDirDocIdCache[key] = nextId
                        currentDocId = nextId
                    }
                }
                true
            } catch (e: Exception) {
                Log.e(TAG, "jniSafMkdirs($relativePath) failed: ${e.message}", e)
                false
            }
        }

        @JvmStatic
        fun jniSafListDir(treeUriStr: String, relativePath: String): String {
            val ctx = activeActivity ?: appContext ?: return ""
            return try {
                val parts = normalizeSafParts(relativePath)
                val treeUri = Uri.parse(treeUriStr)
                val node = resolveSafNode(ctx, treeUriStr, parts) ?: return ""
                if (!node.isDir) return ""
                val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, node.docId)
                val sb = StringBuilder()
                ctx.contentResolver.query(
                    childrenUri,
                    arrayOf(
                        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                        DocumentsContract.Document.COLUMN_MIME_TYPE,
                    ),
                    null,
                    null,
                    null,
                )?.use { cursor ->
                    val nameIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
                    val mimeIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE)
                    while (cursor.moveToNext()) {
                        val name = if (nameIdx >= 0) cursor.getString(nameIdx) else null
                        if (name.isNullOrEmpty()) continue
                        val mime = if (mimeIdx >= 0) cursor.getString(mimeIdx) else null
                        val kind = if (mime == DocumentsContract.Document.MIME_TYPE_DIR) 'D' else 'F'
                        sb.append(kind).append('|').append(name).append('\n')
                    }
                }
                sb.toString()
            } catch (e: Exception) {
                Log.e(TAG, "jniSafListDir($relativePath) failed: ${e.message}", e)
                ""
            }
        }

        @JvmStatic
        fun jniSafDelete(treeUriStr: String, relativePath: String): Boolean {
            val ctx = activeActivity ?: appContext ?: return false
            return try {
                val parts = normalizeSafParts(relativePath)
                if (parts.isEmpty()) return false
                synchronized(safCreateLock) {
                    val treeUri = Uri.parse(treeUriStr)
                    val node = resolveSafNode(ctx, treeUriStr, parts) ?: return@synchronized false
                    val docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, node.docId)
                    val ok = DocumentsContract.deleteDocument(ctx.contentResolver, docUri)
                    val normalized = parts.joinToString("/")
                    val filePrefix = "$treeUriStr::$normalized"
                    val fileIt = safFileUriCache.keys.iterator()
                    while (fileIt.hasNext()) {
                        val k = fileIt.next()
                        if (k == filePrefix || k.startsWith("$filePrefix/")) fileIt.remove()
                    }
                    val dirKey = "$treeUriStr::${parts.joinToString("::")}"
                    val dirIt = safDirDocIdCache.keys.iterator()
                    while (dirIt.hasNext()) {
                        val k = dirIt.next()
                        if (k == dirKey || k.startsWith("$dirKey::")) dirIt.remove()
                    }
                    ok
                }
            } catch (e: Exception) {
                Log.e(TAG, "jniSafDelete($relativePath) failed: ${e.message}", e)
                false
            }
        }

        // ---------------------------------------------------------------------
        // Internal helpers
        // ---------------------------------------------------------------------

        private data class SafNode(val docId: String, val isDir: Boolean)

        private fun hasAllFilesAccessInternal(ctx: Context): Boolean {
            return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                Environment.isExternalStorageManager()
            } else {
                ctx.checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) ==
                    PackageManager.PERMISSION_GRANTED
            }
        }

        private fun hasSafTreePermission(ctx: Context, treeUriStr: String): Boolean {
            return try {
                val uri = Uri.parse(treeUriStr)
                val persisted = ctx.contentResolver.persistedUriPermissions.any {
                    it.uri == uri && it.isReadPermission && it.isWritePermission
                }
                if (!persisted) return false
                val rootId = DocumentsContract.getTreeDocumentId(uri)
                val rootUri = DocumentsContract.buildDocumentUriUsingTree(uri, rootId)
                documentExists(ctx, rootUri)
            } catch (_: Exception) {
                false
            }
        }

        private fun formatSafDisplayName(treeUri: Uri): String {
            val rawSeg = treeUri.lastPathSegment ?: return treeUri.toString()
            val colonIdx = rawSeg.indexOf(':')
            if (colonIdx > 0) {
                val vol = rawSeg.substring(0, colonIdx)
                val rel = rawSeg.substring(colonIdx + 1)
                val base = if (vol == "primary") "/storage/emulated/0" else "/storage/$vol"
                return if (rel.isEmpty()) base else "$base/$rel"
            }
            return rawSeg
        }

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

        private fun resolveRootDocId(treeUriStr: String, treeUri: Uri): String {
            return safDirDocIdCache.getOrPut(treeUriStr) {
                DocumentsContract.getTreeDocumentId(treeUri)
            }
        }

        private fun documentExists(ctx: Context, docUri: Uri): Boolean {
            return try {
                ctx.contentResolver.query(
                    docUri,
                    arrayOf(DocumentsContract.Document.COLUMN_DOCUMENT_ID),
                    null,
                    null,
                    null,
                )?.use { it.moveToFirst() } == true
            } catch (_: Exception) {
                false
            }
        }

        private fun findChild(
            ctx: Context,
            treeUri: Uri,
            parentDocId: String,
            name: String,
        ): SafNode? {
            val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId)
            ctx.contentResolver.query(
                childrenUri,
                arrayOf(
                    DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                    DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                    DocumentsContract.Document.COLUMN_MIME_TYPE,
                ),
                null,
                null,
                null,
            )?.use { cursor ->
                val idIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
                val nameIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
                val mimeIdx = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE)
                while (cursor.moveToNext()) {
                    val childName = if (nameIdx >= 0) cursor.getString(nameIdx) else null
                    if (childName == name) {
                        val docId = if (idIdx >= 0) cursor.getString(idIdx) else return null
                        val mime = if (mimeIdx >= 0) cursor.getString(mimeIdx) else null
                        return SafNode(docId, mime == DocumentsContract.Document.MIME_TYPE_DIR)
                    }
                }
            }
            return null
        }

        private fun resolveSafNode(ctx: Context, treeUriStr: String, parts: List<String>): SafNode? {
            val treeUri = Uri.parse(treeUriStr)
            var current = SafNode(resolveRootDocId(treeUriStr, treeUri), true)
            if (parts.isEmpty()) return current

            val prefix = StringBuilder(treeUriStr)
            for (seg in parts) {
                prefix.append("::").append(seg)
                val key = prefix.toString()
                val cachedDirId = safDirDocIdCache[key]
                if (cachedDirId != null && documentExists(
                        ctx,
                        DocumentsContract.buildDocumentUriUsingTree(treeUri, cachedDirId),
                    )
                ) {
                    current = SafNode(cachedDirId, true)
                    continue
                }
                val child = findChild(ctx, treeUri, current.docId, seg) ?: return null
                if (child.isDir) {
                    safDirDocIdCache[key] = child.docId
                }
                current = child
            }
            return current
        }

        private fun openSafFileInternal(
            ctx: Context,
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

            safFileUriCache[cacheKey]?.let { cachedUri ->
                try {
                    val pfd = ctx.contentResolver.openFileDescriptor(cachedUri, mode)
                    if (pfd != null) return pfd.detachFd()
                } catch (_: Exception) {
                    safFileUriCache.remove(cacheKey)
                }
            }

            val targetUri: Uri = synchronized(safCreateLock) {
                safFileUriCache[cacheKey]?.let { return@synchronized it }

                val treeUri = Uri.parse(treeUriStr)
                var currentDocId = resolveRootDocId(treeUriStr, treeUri)
                val dirParts = parts.subList(0, parts.size - 1)
                val prefix = StringBuilder(treeUriStr)

                for (seg in dirParts) {
                    prefix.append("::").append(seg)
                    val dirKey = prefix.toString()
                    val cachedDirId = safDirDocIdCache[dirKey]
                    if (cachedDirId != null && documentExists(
                            ctx,
                            DocumentsContract.buildDocumentUriUsingTree(treeUri, cachedDirId),
                        )
                    ) {
                        currentDocId = cachedDirId
                        continue
                    }

                    val existing = findChild(ctx, treeUri, currentDocId, seg)
                    val nextId = if (existing != null) {
                        existing.docId
                    } else {
                        if (!create) {
                            throw FileNotFoundException("SAF directory not found: $seg in $normalized")
                        }
                        val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, currentDocId)
                        val created = DocumentsContract.createDocument(
                            ctx.contentResolver,
                            parentUri,
                            DocumentsContract.Document.MIME_TYPE_DIR,
                            seg,
                        ) ?: throw IOException("Failed to create SAF directory '$seg'")
                        DocumentsContract.getDocumentId(created)
                    }
                    safDirDocIdCache[dirKey] = nextId
                    currentDocId = nextId
                }

                val fileName = parts.last()
                val existingFile = findChild(ctx, treeUri, currentDocId, fileName)
                val fileUri = if (existingFile != null) {
                    DocumentsContract.buildDocumentUriUsingTree(treeUri, existingFile.docId)
                } else {
                    if (!create) {
                        throw FileNotFoundException("SAF file not found: $normalized")
                    }
                    val parentUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, currentDocId)
                    DocumentsContract.createDocument(
                        ctx.contentResolver,
                        parentUri,
                        "application/octet-stream",
                        fileName,
                    ) ?: throw IOException("Failed to create SAF file '$fileName'")
                }

                safFileUriCache[cacheKey] = fileUri
                fileUri
            }

            val pfd = ctx.contentResolver.openFileDescriptor(targetUri, mode)
                ?: throw IOException("openFileDescriptor returned null for $targetUri (mode=$mode)")
            return pfd.detachFd()
        }

        private fun canWriteToDir(dir: File): Boolean {
            return try {
                val existed = dir.exists()
                if (!existed && !dir.mkdirs()) return false
                val probe = File(dir, ".hydroxy_write_probe")
                val ok = probe.createNewFile()
                if (ok) probe.delete()
                if (!existed && dir.listFiles()?.isEmpty() == true) dir.delete()
                ok
            } catch (_: Exception) {
                false
            }
        }

        private fun findRemovableSdCardAppDir(ctx: Context): File? {
            val externalDirs = ctx.getExternalFilesDirs(null)
            for (i in 1 until externalDirs.size) {
                val dir = externalDirs[i] ?: continue
                if (dir.exists() || dir.mkdirs()) return dir
            }
            return null
        }

        private fun findRemovableSdCardRoot(ctx: Context): File? {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val sm = ctx.getSystemService(Context.STORAGE_SERVICE) as? StorageManager
                for (vol in sm?.storageVolumes.orEmpty()) {
                    if (vol.isRemovable && vol.state == Environment.MEDIA_MOUNTED) {
                        val dir = vol.directory
                        if (dir != null) return dir
                    }
                }
            }
            val externalDirs = ctx.getExternalFilesDirs(null)
            for (i in 1 until externalDirs.size) {
                val dir = externalDirs[i] ?: continue
                val path = dir.absolutePath
                val marker = "/Android/data/"
                val idx = path.indexOf(marker)
                if (idx > 0) return File(path.substring(0, idx))
            }
            return null
        }
    }
}
