package run.ntsn.wet

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import run.ntsn.wet.ui.HomeScreen
import run.ntsn.wet.ui.OnboardingScreen
import run.ntsn.wet.ui.WetTheme

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()

        WetController.ensureStarted(this)
        WetController.probeNow()

        setContent {
            val snap by WetController.snapshot.collectAsState()
            val preparing by WetController.isPreparingSend.collectAsState()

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
                    )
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
    }
}
