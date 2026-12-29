package run.ntsn.wet

import com.google.gson.annotations.SerializedName

data class DeviceView(
    val id: String = "",
    val name: String = "",
    val platform: String = "",
    val version: String = "",
    val addr: String = "",
    val port: Int = 0,
    val trusted: Boolean = false,
    val preferred: Boolean = false,
    val online: Boolean = false,
    @SerializedName("last_seen_ms") val lastSeenMs: Long = 0,
    val fingerprint: String = "",
)

data class TrustPromptView(
    @SerializedName("request_id") val requestId: String = "",
    @SerializedName("device_id") val deviceId: String = "",
    val name: String = "",
    val platform: String = "",
    val code: String = "",
    val incoming: Boolean = false,
    val approved: Boolean = false,
    @SerializedName("created_ms") val createdMs: Long = 0,
)

data class TransferView(
    val id: String = "",
    val direction: String = "",
    @SerializedName("peer_id") val peerId: String = "",
    @SerializedName("peer_name") val peerName: String = "",
    val status: String = "",
    @SerializedName("bytes_done") val bytesDone: Long = 0,
    @SerializedName("total_bytes") val totalBytes: Long = 0,
    @SerializedName("files_done") val filesDone: Long = 0,
    @SerializedName("total_files") val totalFiles: Long = 0,
    @SerializedName("skipped_files") val skippedFiles: Long = 0,
    @SerializedName("current_file") val currentFile: String = "",
    @SerializedName("speed_bps") val speedBps: Long = 0,
    @SerializedName("avg_speed_bps") val avgSpeedBps: Long = 0,
    @SerializedName("max_speed_bps") val maxSpeedBps: Long = 0,
    @SerializedName("min_speed_bps") val minSpeedBps: Long = 0,
    @SerializedName("duration_ms") val durationMs: Long = 0,
    @SerializedName("eta_secs") val etaSecs: Long = 0,
    @SerializedName("destination_dir") val destinationDir: String = "",
    @SerializedName("saved_paths") val savedPaths: List<String> = emptyList(),
    val error: String = "",
    @SerializedName("started_ms") val startedMs: Long = 0,
    @SerializedName("ended_ms") val endedMs: Long = 0,
) {
    val isActive: Boolean
        get() = status in setOf("waiting_trust", "preparing", "running", "verifying")

    val progressFraction: Float
        get() = if (totalBytes > 0) (bytesDone.toFloat() / totalBytes.toFloat()).coerceIn(0f, 1f) else 0f
}

data class SavedFileEvent(
    val path: String = "",
    @SerializedName("rel_path") val relPath: String = "",
    val size: Long = 0,
    @SerializedName("peer_name") val peerName: String = "",
    @SerializedName("transfer_id") val transferId: String = "",
)

data class Settings(
    @SerializedName("destination_dir") val destinationDir: String = "",
    @SerializedName("close_to_background") val closeToBackground: Boolean = true,
    @SerializedName("launch_at_login") val launchAtLogin: Boolean = false,
    @SerializedName("notify_transfers") val notifyTransfers: Boolean = true,
    @SerializedName("auto_check_updates") val autoCheckUpdates: Boolean = true,
    @SerializedName("onboarding_done") val onboardingDone: Boolean = false,
    val theme: String = "system",
)

data class SettingsPatch(
    @SerializedName("device_name") val deviceName: String? = null,
    @SerializedName("destination_dir") val destinationDir: String? = null,
    @SerializedName("preferred_device_id") val preferredDeviceId: String? = null,
    @SerializedName("clear_preferred_device") val clearPreferredDevice: Boolean? = null,
    @SerializedName("notify_transfers") val notifyTransfers: Boolean? = null,
    @SerializedName("auto_check_updates") val autoCheckUpdates: Boolean? = null,
    @SerializedName("onboarding_done") val onboardingDone: Boolean? = null,
    val theme: String? = null,
)

data class EngineSnapshot(
    val running: Boolean = false,
    val version: String = "2.0.0",
    @SerializedName("device_id") val deviceId: String = "",
    @SerializedName("device_name") val deviceName: String = "",
    val platform: String = "android",
    val port: Int = 48300,
    val address: String = "",
    val fingerprint: String = "",
    @SerializedName("destination_dir") val destinationDir: String = "",
    @SerializedName("preferred_device_id") val preferredDeviceId: String? = null,
    val devices: List<DeviceView> = emptyList(),
    @SerializedName("trust_prompts") val trustPrompts: List<TrustPromptView> = emptyList(),
    val transfers: List<TransferView> = emptyList(),
    val settings: Settings = Settings(),
    @SerializedName("active_transfers") val activeTransfers: Int = 0,
)

data class EngineEventEnvelope(
    val kind: String = "",
    val prompt: TrustPromptView? = null,
    val file: SavedFileEvent? = null,
    val transfer: TransferView? = null,
)

data class NativeEnvelope<T>(
    val ok: Boolean = false,
    val data: T? = null,
    val error: String? = null,
)

object Formatters {
    fun bytes(b: Long): String {
        val kb = 1024.0
        val mb = kb * 1024.0
        val gb = mb * 1024.0
        val v = b.toDouble()
        return when {
            v >= gb -> "%.2f gb".format(v / gb)
            v >= mb -> "%.1f mb".format(v / mb)
            v >= kb -> "%.0f kb".format(v / kb)
            else -> "$b b"
        }
    }

    fun speed(bps: Long): String = if (bps <= 0) "" else "${bytes(bps)}/s"

    fun eta(secs: Long): String = when {
        secs <= 0 -> ""
        secs < 60 -> "${secs}s left"
        secs < 3600 -> "${secs / 60}m ${secs % 60}s left"
        else -> "${secs / 3600}h ${(secs % 3600) / 60}m left"
    }

    fun duration(ms: Long): String {
        if (ms <= 0) return ""
        return when {
            ms < 60_000 -> "%.1fs".format(ms.coerceAtLeast(100) / 1000.0)
            else -> {
                val secs = ms / 1000
                if (secs < 3600) "${secs / 60}m ${secs % 60}s"
                else "${secs / 3600}h ${(secs % 3600) / 60}m"
            }
        }
    }

    fun transferStats(tx: TransferView): String {
        val parts = mutableListOf(bytes(tx.totalBytes))
        if (tx.durationMs > 0) parts.add(duration(tx.durationMs))
        if (tx.avgSpeedBps > 0) parts.add("avg ${speed(tx.avgSpeedBps)}")
        if (tx.maxSpeedBps > 0 && tx.maxSpeedBps != tx.avgSpeedBps) {
            parts.add("max ${speed(tx.maxSpeedBps)}")
        }
        if (tx.minSpeedBps > 0 && tx.minSpeedBps != tx.maxSpeedBps) {
            parts.add("min ${speed(tx.minSpeedBps)}")
        }
        if (tx.skippedFiles > 0) parts.add("${tx.skippedFiles} skipped")
        return parts.joinToString(" · ")
    }

    fun fileCount(n: Long): String = if (n == 1L) "1 file" else "$n files"
}
