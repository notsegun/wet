package run.ntsn.wet

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

class WetApp : Application() {
    override fun onCreate() {
        super.onCreate()
        WetController.ensureNotificationChannels(this)
    }
}

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == Intent.ACTION_BOOT_COMPLETED ||
            intent.action == Intent.ACTION_MY_PACKAGE_REPLACED
        ) {
            WetService.start(context)
        }
    }
}
