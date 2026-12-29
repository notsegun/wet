package run.ntsn.wet

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import run.ntsn.wet.ui.HomeScreen
import run.ntsn.wet.ui.OnboardingScreen
import run.ntsn.wet.ui.UpdateCoordinatorDialog
import run.ntsn.wet.ui.WetTheme
import run.ntsn.wet.updates.UpdateManager

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()

        WetController.ensureStarted(this)
        WetController.probeNow()

        setContent {
            val snap by WetController.snapshot.collectAsState()
            val preparing by WetController.isPreparingSend.collectAsState()
            val updateState by UpdateManager.state.collectAsState()

            LaunchedEffect(snap.settings.onboardingDone, snap.settings.autoCheckUpdates) {
                if (snap.settings.onboardingDone) {
                    UpdateManager.maybeRunStartupCheck(
                        this@MainActivity,
                        snap.settings.autoCheckUpdates,
                    )
                }
            }

            WetTheme(themePref = snap.settings.theme) {
                if (!snap.settings.onboardingDone) {
                    OnboardingScreen(
                        snapshot = snap,
                        onComplete = { WetController.probeNow() },
                    )
                } else {
                    HomeScreen(
                        snapshot = snap,
                        isPreparing = preparing,
                        updateState = updateState,
                    )
                    UpdateCoordinatorDialog(state = updateState)
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        if (WetController.snapshot.value.settings.onboardingDone) {
            WetService.start(this)
        }
        WetController.probeNow()
        UpdateManager.onAppForeground(this)
    }
}
