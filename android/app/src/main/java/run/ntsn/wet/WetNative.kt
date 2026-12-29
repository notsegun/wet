package run.ntsn.wet

object WetNative {
    init {
        System.loadLibrary("wet_core")
    }

    external fun nativeStart(
        dataDir: String,
        deviceName: String,
        destinationDir: String,
    ): Long

    external fun nativeStop(handle: Long)
    external fun nativeSnapshot(handle: Long): String
    external fun nativeProbeNow(handle: Long)
    external fun nativeWaitEvent(handle: Long, timeoutMs: Long): String
    external fun nativeSendPaths(handle: Long, deviceId: String, pathsJson: String): String
    external fun nativeRequestTrust(handle: Long, deviceId: String): String
    external fun nativeRespondTrust(handle: Long, requestId: String, approve: Boolean): String
    external fun nativeForgetDevice(handle: Long, deviceId: String): String
    external fun nativeUpdateSettings(handle: Long, patchJson: String): String
    external fun nativeCancelTransfer(handle: Long, transferId: String)
    external fun nativeClearFinished(handle: Long)
}
