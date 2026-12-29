package run.ntsn.wet.updates

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import run.ntsn.wet.BuildConfig
import java.io.BufferedInputStream
import java.io.File
import java.io.FileInputStream
import java.io.FileOutputStream
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean

enum class AndroidUpdatePhase {
    IDLE,
    CHECKING,
    UP_TO_DATE,
    AVAILABLE,
    DOWNLOADING,
    PERMISSION_REQUIRED,
    READY_TO_INSTALL,
    INSTALLING,
    ERROR,
}

data class AndroidUpdateState(
    val phase: AndroidUpdatePhase = AndroidUpdatePhase.IDLE,
    val current: InstalledAndroidVersion = InstalledAndroidVersion(
        version = BuildConfig.VERSION_NAME.removeSuffix("-debug"),
        versionCode = BuildConfig.VERSION_CODE,
    ),
    val release: AndroidReleaseManifest? = null,
    val modalOpen: Boolean = false,
    val bytesWritten: Long = 0L,
    val totalBytes: Long = 0L,
    val progress: Float = 0f,
    val downloadedApkPath: String? = null,
    val canInstallApps: Boolean = false,
    val error: String? = null,
) {
    val hasActionableUpdate: Boolean
        get() = phase in setOf(
            AndroidUpdatePhase.AVAILABLE,
            AndroidUpdatePhase.DOWNLOADING,
            AndroidUpdatePhase.PERMISSION_REQUIRED,
            AndroidUpdatePhase.READY_TO_INSTALL,
            AndroidUpdatePhase.INSTALLING,
        ) || (phase == AndroidUpdatePhase.ERROR && release != null)
}

object UpdateManager {
    private const val PRIMARY_MANIFEST_URL = "https://wet.ntsn.run/releases/android/latest.json"
    private const val FALLBACK_MANIFEST_URL = "https://wet.ntsn.run/api/releases/latest"
    const val DEFAULT_RELEASES_URL = "https://github.com/notsegun/wet/releases"
    private const val STARTUP_CHECK_DELAY_MS = 3_500L

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _state = MutableStateFlow(AndroidUpdateState())
    val state: StateFlow<AndroidUpdateState> = _state.asStateFlow()

    private val downloadCancelled = AtomicBoolean(false)
    private val startupCheckScheduled = AtomicBoolean(false)

    @Volatile
    private var waitingForPermissionReturn = false

    fun canRequestPackageInstalls(context: Context): Boolean {
        return Build.VERSION.SDK_INT < Build.VERSION_CODES.O ||
            context.packageManager.canRequestPackageInstalls()
    }

    fun maybeRunStartupCheck(context: Context, autoCheckEnabled: Boolean) {
        if (!autoCheckEnabled) return
        if (!startupCheckScheduled.compareAndSet(false, true)) return
        val appCtx = context.applicationContext
        scope.launch {
            delay(STARTUP_CHECK_DELAY_MS)
            checkForUpdate(appCtx, openModalOnAvailable = true, silent = true)
        }
    }

    fun openModal() {
        if (_state.value.release == null) return
        _state.update { it.copy(modalOpen = true) }
    }

    fun dismissModal() {
        if (_state.value.phase == AndroidUpdatePhase.INSTALLING) return
        _state.update { it.copy(modalOpen = false) }
    }

    fun checkForUpdateAsync(
        context: Context,
        openModalOnAvailable: Boolean = true,
        silent: Boolean = false,
    ) {
        val appCtx = context.applicationContext
        scope.launch {
            checkForUpdate(appCtx, openModalOnAvailable, silent)
        }
    }

    suspend fun checkForUpdate(
        context: Context,
        openModalOnAvailable: Boolean = true,
        silent: Boolean = false,
    ) {
        val cur = _state.value
        if (cur.phase == AndroidUpdatePhase.CHECKING || cur.phase == AndroidUpdatePhase.DOWNLOADING) {
            return
        }
        val canInstall = canRequestPackageInstalls(context)
        if (!silent) {
            _state.update {
                it.copy(
                    phase = AndroidUpdatePhase.CHECKING,
                    error = null,
                    canInstallApps = canInstall,
                )
            }
        }
        try {
            val manifest = fetchManifest()
            val installed = InstalledAndroidVersion(
                version = BuildConfig.VERSION_NAME.removeSuffix("-debug"),
                versionCode = BuildConfig.VERSION_CODE,
            )
            if (VersionCheck.isNewerAndroidRelease(installed, manifest)) {
                val cachedApk = findVerifiedCachedApk(context, manifest)
                val nextPhase = when {
                    cachedApk != null && canInstall -> AndroidUpdatePhase.READY_TO_INSTALL
                    cachedApk != null -> AndroidUpdatePhase.PERMISSION_REQUIRED
                    else -> AndroidUpdatePhase.AVAILABLE
                }
                _state.update { prev ->
                    prev.copy(
                        phase = nextPhase,
                        current = installed,
                        release = manifest,
                        canInstallApps = canInstall,
                        error = null,
                        downloadedApkPath = cachedApk?.absolutePath,
                        bytesWritten = cachedApk?.length() ?: 0L,
                        totalBytes = if (manifest.sizeBytes > 0L) manifest.sizeBytes else (cachedApk?.length() ?: 0L),
                        progress = if (cachedApk != null) 1f else 0f,
                        modalOpen = if (openModalOnAvailable) true else prev.modalOpen,
                    )
                }
            } else {
                _state.update { prev ->
                    prev.copy(
                        phase = AndroidUpdatePhase.UP_TO_DATE,
                        current = installed,
                        release = null,
                        downloadedApkPath = null,
                        canInstallApps = canInstall,
                        error = null,
                        bytesWritten = 0L,
                        totalBytes = 0L,
                        progress = 0f,
                        modalOpen = false,
                    )
                }
            }
        } catch (err: Exception) {
            if (silent) return
            _state.update { prev ->
                prev.copy(
                    phase = AndroidUpdatePhase.ERROR,
                    canInstallApps = canInstall,
                    error = (err.message ?: "could not check for updates").lowercase(),
                )
            }
        }
    }

    fun startDownload(context: Context, openModal: Boolean = true) {
        val release = _state.value.release ?: return
        if (_state.value.phase == AndroidUpdatePhase.DOWNLOADING) return
        val appCtx = context.applicationContext

        downloadCancelled.set(false)
        _state.update {
            it.copy(
                phase = AndroidUpdatePhase.DOWNLOADING,
                bytesWritten = 0L,
                totalBytes = release.sizeBytes,
                progress = 0f,
                error = null,
                modalOpen = openModal,
            )
        }

        scope.launch {
            try {
                val apkFile = downloadAndVerifyApk(appCtx, release)
                val canInstall = canRequestPackageInstalls(appCtx)
                val finalSize = apkFile.length().coerceAtLeast(release.sizeBytes)

                if (!canInstall) {
                    _state.update {
                        it.copy(
                            phase = AndroidUpdatePhase.PERMISSION_REQUIRED,
                            downloadedApkPath = apkFile.absolutePath,
                            bytesWritten = finalSize,
                            totalBytes = finalSize,
                            progress = 1f,
                            canInstallApps = false,
                            error = null,
                            modalOpen = true,
                        )
                    }
                    return@launch
                }

                _state.update {
                    it.copy(
                        phase = AndroidUpdatePhase.READY_TO_INSTALL,
                        downloadedApkPath = apkFile.absolutePath,
                        bytesWritten = finalSize,
                        totalBytes = finalSize,
                        progress = 1f,
                        canInstallApps = true,
                        error = null,
                        modalOpen = true,
                    )
                }

                // Launch Android's native system "update wet?" dialog immediately after verification.
                withContext(Dispatchers.Main) {
                    installDownloadedApk(appCtx)
                }
            } catch (err: Exception) {
                val msg = (err.message ?: "could not download the update").lowercase()
                val cancelled = msg.contains("cancel")
                _state.update {
                    it.copy(
                        phase = if (cancelled) AndroidUpdatePhase.AVAILABLE else AndroidUpdatePhase.ERROR,
                        bytesWritten = 0L,
                        progress = 0f,
                        error = if (cancelled) null else msg,
                    )
                }
            }
        }
    }

    fun cancelDownload() {
        if (_state.value.phase != AndroidUpdatePhase.DOWNLOADING) return
        downloadCancelled.set(true)
        _state.update {
            it.copy(
                phase = if (it.release != null) AndroidUpdatePhase.AVAILABLE else AndroidUpdatePhase.IDLE,
                bytesWritten = 0L,
                progress = 0f,
                error = null,
            )
        }
    }

    fun requestInstallPermission(context: Context) {
        if (canRequestPackageInstalls(context)) {
            _state.update { it.copy(canInstallApps = true) }
            if (_state.value.downloadedApkPath != null) {
                _state.update { it.copy(phase = AndroidUpdatePhase.READY_TO_INSTALL) }
                installDownloadedApk(context)
            }
            return
        }
        waitingForPermissionReturn = true
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                val intent = Intent(
                    Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:${context.packageName}"),
                ).apply {
                    addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                }
                context.startActivity(intent)
            }
        } catch (err: Exception) {
            waitingForPermissionReturn = false
            _state.update {
                it.copy(
                    phase = AndroidUpdatePhase.ERROR,
                    error = (err.message ?: "could not open android install settings").lowercase(),
                )
            }
        }
    }

    fun installDownloadedApk(context: Context) {
        val path = _state.value.downloadedApkPath
        if (path == null) {
            if (_state.value.release != null) {
                startDownload(context, openModal = true)
            }
            return
        }

        if (!canRequestPackageInstalls(context)) {
            _state.update {
                it.copy(
                    phase = AndroidUpdatePhase.PERMISSION_REQUIRED,
                    canInstallApps = false,
                    modalOpen = true,
                )
            }
            return
        }

        val apkFile = File(path)
        if (!apkFile.isFile || apkFile.length() <= 0L) {
            _state.update {
                it.copy(
                    phase = AndroidUpdatePhase.AVAILABLE,
                    downloadedApkPath = null,
                    error = "downloaded update file is missing. tap download to retry.",
                )
            }
            return
        }

        _state.update {
            it.copy(
                phase = AndroidUpdatePhase.INSTALLING,
                canInstallApps = true,
                error = null,
            )
        }

        try {
            val contentUri = FileProvider.getUriForFile(
                context,
                "${context.packageName}.files",
                apkFile,
            )
            val intent = Intent(Intent.ACTION_VIEW).apply {
                setDataAndType(contentUri, "application/vnd.android.package-archive")
                addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            }
            context.startActivity(intent)
            // Keep READY_TO_INSTALL so if the user cancels the system sheet,
            // tapping install update reopens it immediately without re-downloading.
            _state.update {
                it.copy(
                    phase = AndroidUpdatePhase.READY_TO_INSTALL,
                    canInstallApps = true,
                    error = null,
                )
            }
        } catch (err: Exception) {
            _state.update {
                it.copy(
                    phase = AndroidUpdatePhase.ERROR,
                    error = (err.message ?: "could not open android installer").lowercase(),
                )
            }
        }
    }

    /**
     * Called from MainActivity.onResume(). Detects when the user just enabled
     * "Allow from this source" in Android Settings and automatically launches
     * the system update installer for the already-verified APK.
     */
    fun onAppForeground(context: Context) {
        val allowed = canRequestPackageInstalls(context)
        val cur = _state.value
        if (allowed != cur.canInstallApps) {
            _state.update { it.copy(canInstallApps = allowed) }
        }
        if (allowed &&
            cur.downloadedApkPath != null &&
            (cur.phase == AndroidUpdatePhase.PERMISSION_REQUIRED || waitingForPermissionReturn)
        ) {
            waitingForPermissionReturn = false
            _state.update {
                it.copy(
                    phase = AndroidUpdatePhase.READY_TO_INSTALL,
                    canInstallApps = true,
                    modalOpen = true,
                    error = null,
                )
            }
            installDownloadedApk(context)
            return
        }
        if (!allowed) {
            waitingForPermissionReturn = false
        }
    }

    private fun updatesDir(context: Context): File =
        File(context.cacheDir, "updates").apply { mkdirs() }

    private fun safeVersionName(version: String): String =
        version.replace(Regex("[^a-zA-Z0-9._-]"), "_")

    private fun findVerifiedCachedApk(context: Context, release: AndroidReleaseManifest): File? {
        val dest = File(updatesDir(context), "wet-update-${safeVersionName(release.version)}.apk")
        if (!dest.isFile || dest.length() <= 0L) return null
        val expected = release.sha256?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }
        if (expected != null && sha256OfFile(dest) != expected) {
            dest.delete()
            return null
        }
        return dest
    }

    private fun fetchManifest(): AndroidReleaseManifest {
        return try {
            fetchManifestFrom(PRIMARY_MANIFEST_URL)
        } catch (primaryErr: Exception) {
            try {
                fetchManifestFrom(FALLBACK_MANIFEST_URL)
            } catch (_: Exception) {
                throw primaryErr
            }
        }
    }

    private fun fetchManifestFrom(url: String): AndroidReleaseManifest {
        val conn = openFollowingRedirects(url, "application/json")
        try {
            val code = conn.responseCode
            if (code !in 200..299) {
                error("could not check for updates (http $code)")
            }
            val raw = conn.inputStream.bufferedReader().use { it.readText() }
            return VersionCheck.parseManifestJson(raw)
        } finally {
            conn.disconnect()
        }
    }

    private fun downloadAndVerifyApk(context: Context, release: AndroidReleaseManifest): File {
        val dir = updatesDir(context)
        val safeVer = safeVersionName(release.version)
        val destFile = File(dir, "wet-update-$safeVer.apk")
        val partFile = File(dir, "wet-update-$safeVer.apk.part")
        val expectedSha = release.sha256?.trim()?.lowercase()?.takeIf { it.isNotEmpty() }

        // Reuse an already-downloaded verified APK so permission-return or retry is instant.
        if (destFile.isFile && destFile.length() > 0L) {
            if (expectedSha == null || sha256OfFile(destFile) == expectedSha) {
                val sz = destFile.length()
                _state.update {
                    it.copy(bytesWritten = sz, totalBytes = sz, progress = 1f)
                }
                return destFile
            }
            destFile.delete()
        }

        // Remove older cached APKs to avoid wasting storage.
        dir.listFiles()?.forEach { f ->
            if (f.name.startsWith("wet-update-") && f.name != destFile.name) {
                f.delete()
            }
        }
        if (partFile.exists()) partFile.delete()

        val conn = openFollowingRedirects(
            release.apkUrl,
            "application/vnd.android.package-archive, */*",
        )
        try {
            val code = conn.responseCode
            if (code !in 200..299) {
                error("could not download update (http $code)")
            }
            val totalBytes = conn.contentLengthLong.coerceAtLeast(0L).let {
                if (it > 0L) it else release.sizeBytes
            }
            val digest = MessageDigest.getInstance("SHA-256")
            var written = 0L
            var lastEmit = 0L

            _state.update {
                it.copy(bytesWritten = 0L, totalBytes = totalBytes, progress = 0f)
            }

            BufferedInputStream(conn.inputStream, 64 * 1024).use { input ->
                FileOutputStream(partFile).use { output ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        if (downloadCancelled.get()) {
                            error("download cancelled")
                        }
                        val n = input.read(buffer)
                        if (n == -1) break
                        output.write(buffer, 0, n)
                        digest.update(buffer, 0, n)
                        written += n

                        val now = System.currentTimeMillis()
                        if (now - lastEmit >= 100L) {
                            lastEmit = now
                            val frac = if (totalBytes > 0L) {
                                (written.toFloat() / totalBytes.toFloat()).coerceIn(0f, 0.995f)
                            } else {
                                0f
                            }
                            _state.update {
                                it.copy(
                                    bytesWritten = written,
                                    totalBytes = totalBytes,
                                    progress = frac,
                                )
                            }
                        }
                    }
                    output.flush()
                }
            }

            if (written <= 0L) {
                error("downloaded update file was empty")
            }

            val actualSha = digest.digest().joinToString("") { "%02x".format(it) }
            if (expectedSha != null && actualSha != expectedSha) {
                partFile.delete()
                error("update verification failed (checksum mismatch)")
            }

            if (destFile.exists()) destFile.delete()
            if (!partFile.renameTo(destFile)) {
                partFile.copyTo(destFile, overwrite = true)
                partFile.delete()
            }

            val finalTotal = if (totalBytes > 0L) totalBytes else written
            _state.update {
                it.copy(
                    bytesWritten = written,
                    totalBytes = finalTotal,
                    progress = 1f,
                )
            }
            return destFile
        } catch (err: Exception) {
            partFile.delete()
            throw err
        } finally {
            conn.disconnect()
        }
    }

    private fun openFollowingRedirects(initialUrl: String, accept: String): HttpURLConnection {
        var currentUrl = initialUrl
        repeat(5) {
            val conn = (URL(currentUrl).openConnection() as HttpURLConnection).apply {
                instanceFollowRedirects = false
                connectTimeout = 15_000
                readTimeout = 60_000
                requestMethod = "GET"
                setRequestProperty("Accept", accept)
                setRequestProperty("Cache-Control", "no-cache")
                setRequestProperty("User-Agent", "wet-android/${BuildConfig.VERSION_NAME}")
            }
            val code = conn.responseCode
            if (code in listOf(301, 302, 303, 307, 308)) {
                val loc = conn.getHeaderField("Location")
                conn.disconnect()
                if (loc.isNullOrBlank()) {
                    error("update redirect was missing a destination")
                }
                currentUrl = URL(URL(currentUrl), loc).toString()
            } else {
                return conn
            }
        }
        error("too many redirects while downloading update")
    }

    private fun sha256OfFile(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        FileInputStream(file).use { input ->
            val buf = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n == -1) break
                digest.update(buf, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }
}
