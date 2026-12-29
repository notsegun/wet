package run.ntsn.wet

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import com.google.gson.Gson
import com.google.gson.reflect.TypeToken
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

object WetController {
    const val CHANNEL_SERVICE = "wet_service"
    const val CHANNEL_TRANSFERS = "wet_transfers"
    const val CHANNEL_TRUST = "wet_trust"

    private val gson = Gson()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val handle = AtomicLong(0L)
    private var eventJob: Job? = null
    private val stagingByTransfer = ConcurrentHashMap<String, File>()

    private val _snapshot = MutableStateFlow(EngineSnapshot())
    val snapshot: StateFlow<EngineSnapshot> = _snapshot.asStateFlow()

    private val _isPreparingSend = MutableStateFlow(false)
    val isPreparingSend: StateFlow<Boolean> = _isPreparingSend.asStateFlow()

    @Synchronized
    fun ensureStarted(context: Context): Boolean {
        val appCtx = context.applicationContext
        ensureNotificationChannels(appCtx)

        if (handle.get() != 0L) {
            refreshSnapshot()
            return true
        }

        val dataDir = File(appCtx.filesDir, "wet").apply { mkdirs() }
        val deviceName = Build.MODEL?.trim().takeIf { !it.isNullOrBlank() } ?: "Android"
        val destDir = StorageHelper.defaultDestinationDir(appCtx)

        val ptr = WetNative.nativeStart(
            dataDir.absolutePath,
            deviceName,
            destDir.absolutePath,
        )
        if (ptr == 0L) return false

        handle.set(ptr)
        refreshSnapshot()
        // Automatically upgrade legacy app-private staging path to public Downloads/wet
        // as soon as All Files Access is granted.
        if (StorageHelper.hasAllFilesAccess() &&
            StorageHelper.isInternalStagingPath(appCtx, _snapshot.value.destinationDir)
        ) {
            val preferred = StorageHelper.getSavedTreeUri(appCtx)
                ?.let { StorageHelper.resolveTreeUriToFilesystemPath(it) }
                ?: StorageHelper.publicWetDownloadsDir().apply { mkdirs() }.absolutePath
            updateSettings(SettingsPatch(destinationDir = preferred))
        }
        startEventLoop(appCtx, ptr)
        return true
    }

    @Synchronized
    fun stop() {
        eventJob?.cancel()
        eventJob = null
        val ptr = handle.getAndSet(0L)
        if (ptr != 0L) {
            WetNative.nativeStop(ptr)
        }
        _snapshot.value = EngineSnapshot()
    }

    fun probeNow() {
        val ptr = handle.get()
        if (ptr != 0L) {
            scope.launch { WetNative.nativeProbeNow(ptr) }
        }
    }

    fun refreshSnapshot() {
        val ptr = handle.get()
        if (ptr == 0L) return
        val raw = WetNative.nativeSnapshot(ptr)
        val type = object : TypeToken<NativeEnvelope<EngineSnapshot>>() {}.type
        val parsed = runCatching { gson.fromJson<NativeEnvelope<EngineSnapshot>>(raw, type) }.getOrNull()
        if (parsed?.ok == true && parsed.data != null) {
            _snapshot.value = parsed.data
        }
    }

    private fun startEventLoop(context: Context, ptr: Long) {
        eventJob?.cancel()
        eventJob = scope.launch {
            while (handle.get() == ptr) {
                val raw = WetNative.nativeWaitEvent(ptr, 15_000L)
                val type = object : TypeToken<NativeEnvelope<EngineEventEnvelope>>() {}.type
                val env = runCatching {
                    gson.fromJson<NativeEnvelope<EngineEventEnvelope>>(raw, type)
                }.getOrNull()

                if (env?.ok == true && env.data != null) {
                    val ev = env.data
                    when (ev.kind) {
                        "file_saved" -> {
                            ev.file?.let { f ->
                                StorageHelper.finalizeSavedFile(context, f.path, f.relPath)
                            }
                        }
                        "transfer_finished" -> {
                            ev.transfer?.let { tx ->
                                cleanupStaging(tx.id)
                                if (_snapshot.value.settings.notifyTransfers) {
                                    notifyTransferFinished(context, tx)
                                }
                            }
                        }
                        "trust_requested" -> {
                            ev.prompt?.let { p ->
                                notifyTrustRequest(context, p)
                            }
                        }
                    }
                    refreshSnapshot()
                }
            }
        }
    }

    suspend fun sendUris(context: Context, deviceId: String, uris: List<Uri>): Result<String> {
        if (uris.isEmpty()) return Result.failure(IllegalArgumentException("No files selected"))
        ensureStarted(context)
        WetService.start(context)
        _isPreparingSend.value = true
        return try {
            val batch = withContext(Dispatchers.IO) {
                StorageHelper.stageUris(context.applicationContext, uris)
            }
            if (batch.paths.isEmpty()) {
                batch.stagingDir?.deleteRecursively()
                return Result.failure(IllegalStateException("Could not read selected files"))
            }
            sendStagedBatch(deviceId, batch)
        } finally {
            _isPreparingSend.value = false
        }
    }

    suspend fun sendFolderTree(context: Context, deviceId: String, treeUri: Uri): Result<String> {
        ensureStarted(context)
        WetService.start(context)
        _isPreparingSend.value = true
        return try {
            val batch = withContext(Dispatchers.IO) {
                StorageHelper.stageFolderTree(context.applicationContext, treeUri)
            }
            if (batch.paths.isEmpty()) {
                batch.stagingDir?.deleteRecursively()
                return Result.failure(IllegalStateException("Folder is empty or unreadable"))
            }
            sendStagedBatch(deviceId, batch)
        } finally {
            _isPreparingSend.value = false
        }
    }

    private suspend fun sendStagedBatch(deviceId: String, batch: StagedBatch): Result<String> =
        withContext(Dispatchers.IO) {
            val ptr = handle.get()
            if (ptr == 0L) {
                batch.stagingDir?.deleteRecursively()
                return@withContext Result.failure(IllegalStateException("Engine not running"))
            }
            val raw = WetNative.nativeSendPaths(ptr, deviceId, gson.toJson(batch.paths))
            val type = object : TypeToken<NativeEnvelope<String>>() {}.type
            val env = gson.fromJson<NativeEnvelope<String>>(raw, type)
            if (env?.ok == true && !env.data.isNullOrBlank()) {
                batch.stagingDir?.let { stagingByTransfer[env.data] = it }
                refreshSnapshot()
                Result.success(env.data)
            } else {
                batch.stagingDir?.deleteRecursively()
                Result.failure(IllegalStateException(env?.error ?: "Could not start transfer"))
            }
        }

    fun requestTrust(deviceId: String) {
        val ptr = handle.get()
        if (ptr == 0L) return
        scope.launch {
            WetNative.nativeRequestTrust(ptr, deviceId)
            refreshSnapshot()
        }
    }

    fun respondTrust(requestId: String, approve: Boolean) {
        val ptr = handle.get()
        if (ptr == 0L) return
        scope.launch {
            WetNative.nativeRespondTrust(ptr, requestId, approve)
            refreshSnapshot()
        }
    }

    fun forgetDevice(deviceId: String) {
        val ptr = handle.get()
        if (ptr == 0L) return
        scope.launch {
            WetNative.nativeForgetDevice(ptr, deviceId)
            refreshSnapshot()
        }
    }

    fun updateSettings(patch: SettingsPatch) {
        val ptr = handle.get()
        if (ptr == 0L) return
        scope.launch {
            WetNative.nativeUpdateSettings(ptr, gson.toJson(patch))
            refreshSnapshot()
        }
    }

    fun setPreferredDevice(deviceId: String?) {
        updateSettings(
            if (deviceId == null) SettingsPatch(clearPreferredDevice = true)
            else SettingsPatch(preferredDeviceId = deviceId)
        )
    }

    fun cancelTransfer(transferId: String) {
        val ptr = handle.get()
        if (ptr == 0L) return
        scope.launch {
            WetNative.nativeCancelTransfer(ptr, transferId)
            cleanupStaging(transferId)
            refreshSnapshot()
        }
    }

    fun clearFinishedTransfers() {
        val ptr = handle.get()
        if (ptr == 0L) return
        scope.launch {
            WetNative.nativeClearFinished(ptr)
            refreshSnapshot()
        }
    }

    private fun cleanupStaging(transferId: String) {
        stagingByTransfer.remove(transferId)?.let { dir ->
            runCatching { dir.deleteRecursively() }
        }
    }

    fun ensureNotificationChannels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_SERVICE, "Background discovery", NotificationManager.IMPORTANCE_MIN)
                .apply {
                    description = "Keeps wet discoverable on Wi-Fi"
                    setShowBadge(false)
                }
        )
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_TRANSFERS, "Transfers", NotificationManager.IMPORTANCE_DEFAULT)
                .apply { description = "Completed file transfers" }
        )
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_TRUST, "Connection requests", NotificationManager.IMPORTANCE_HIGH)
                .apply { description = "One-time device trust prompts" }
        )
    }

    private fun canNotify(context: Context): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED
            ) return false
        }
        return true
    }

    private fun notifyTransferFinished(context: Context, tx: TransferView) {
        if (!canNotify(context)) return
        if (tx.status != "done" && tx.status != "error") return

        val title = when {
            tx.status == "error" -> "Transfer failed"
            tx.direction == "receive" -> "Received ${Formatters.fileCount(tx.filesDone.coerceAtLeast(1))} from ${tx.peerName}"
            else -> "Sent ${Formatters.fileCount(tx.filesDone.coerceAtLeast(1))} to ${tx.peerName}"
        }
        val body = if (tx.status == "error") {
            tx.error
        } else {
            Formatters.bytes(tx.totalBytes)
        }

        val pi = PendingIntent.getActivity(
            context,
            tx.id.hashCode(),
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val notif = NotificationCompat.Builder(context, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_wet)
            .setContentTitle(title)
            .setContentText(body)
            .setAutoCancel(true)
            .setContentIntent(pi)
            .build()

        runCatching {
            NotificationManagerCompat.from(context).notify(tx.id.hashCode(), notif)
        }
    }

    private fun notifyTrustRequest(context: Context, prompt: TrustPromptView) {
        if (!canNotify(context)) return
        val pi = PendingIntent.getActivity(
            context,
            prompt.requestId.hashCode(),
            Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notif = NotificationCompat.Builder(context, CHANNEL_TRUST)
            .setSmallIcon(R.drawable.ic_stat_wet)
            .setContentTitle("${prompt.name} wants to connect")
            .setContentText("Code ${prompt.code} · Tap to trust")
            .setAutoCancel(true)
            .setContentIntent(pi)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .build()

        runCatching {
            NotificationManagerCompat.from(context).notify(prompt.requestId.hashCode(), notif)
        }
    }
}
