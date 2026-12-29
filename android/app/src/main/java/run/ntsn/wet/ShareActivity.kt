package run.ntsn.wet

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.PhoneAndroid
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import run.ntsn.wet.ui.LocalWetPalette
import run.ntsn.wet.ui.TrustPromptCard
import run.ntsn.wet.ui.UrwGothicFamily
import run.ntsn.wet.ui.WetMonoFamily
import run.ntsn.wet.ui.WetTheme

/**
 * Native Android Share Target (`ACTION_SEND` / `ACTION_SEND_MULTIPLE`).
 * Gallery -> Select photos -> Share -> wet -> Tap device -> Done!
 */
class ShareActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val sharedUris = extractSharedUris(intent)
        if (sharedUris.isEmpty()) {
            finish()
            return
        }

        WetController.ensureStarted(this)
        WetService.start(this)
        WetController.probeNow()

        val (summaryLabel, totalBytes) = StorageHelper.summarizeUris(this, sharedUris)

        setContent {
            val snap by WetController.snapshot.collectAsState()
            val preparing by WetController.isPreparingSend.collectAsState()

            WetTheme(themePref = snap.settings.theme) {
                ShareOverlaySheet(
                    snapshot = snap,
                    isPreparing = preparing,
                    summaryLabel = summaryLabel,
                    totalBytes = totalBytes,
                    uris = sharedUris,
                    onClose = { finish() },
                )
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun extractSharedUris(intent: Intent?): List<Uri> {
        if (intent == null) return emptyList()
        val list = mutableListOf<Uri>()
        when (intent.action) {
            Intent.ACTION_SEND -> {
                val uri = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
                if (uri != null) list.add(uri)
            }
            Intent.ACTION_SEND_MULTIPLE -> {
                val uris = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                }
                if (uris != null) list.addAll(uris)
            }
        }
        // Fallback to ClipData if EXTRA_STREAM was omitted
        if (list.isEmpty()) {
            intent.clipData?.let { clip ->
                for (i in 0 until clip.itemCount) {
                    clip.getItemAt(i).uri?.let { list.add(it) }
                }
            }
        }
        return list.distinct()
    }
}

@Composable
private fun ShareOverlaySheet(
    snapshot: EngineSnapshot,
    isPreparing: Boolean,
    summaryLabel: String,
    totalBytes: Long,
    uris: List<Uri>,
    onClose: () -> Unit,
) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val palette = LocalWetPalette.current
    val scope = rememberCoroutineScope()

    var activeTransferId by remember { mutableStateOf<String?>(null) }
    var errorMsg by remember { mutableStateOf<String?>(null) }

    val activeTransfer = remember(snapshot.transfers, activeTransferId) {
        activeTransferId?.let { id -> snapshot.transfers.firstOrNull { it.id == id } }
    }

    // Auto-close smoothly after showing summary stats for a moment
    LaunchedEffect(activeTransfer?.status) {
        if (activeTransfer?.status == "done") {
            delay(2600)
            onClose()
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .clickable(onClick = onClose),
        contentAlignment = Alignment.BottomCenter,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp))
                .background(palette.surface)
                .clickable(enabled = false, onClick = {})
                .navigationBarsPadding()
                .padding(horizontal = 22.dp, vertical = 18.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // Drag handle
            Box(
                modifier = Modifier
                    .align(Alignment.CenterHorizontally)
                    .width(36.dp)
                    .height(4.dp)
                    .clip(CircleShape)
                    .background(palette.borderStrong)
            )

            // Header: wet. + shared item summary
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Row(verticalAlignment = Alignment.Bottom) {
                        Text(
                            text = "wet",
                            fontFamily = UrwGothicFamily,
                            fontWeight = FontWeight.Bold,
                            fontSize = 20.sp,
                            color = palette.ink,
                        )
                        Text(
                            text = ".",
                            fontFamily = UrwGothicFamily,
                            fontWeight = FontWeight.Bold,
                            fontSize = 22.sp,
                            color = palette.accent,
                        )
                    }
                    val meta = if (totalBytes > 0) {
                        "$summaryLabel · ${Formatters.bytes(totalBytes)}"
                    } else {
                        summaryLabel
                    }
                    Text(
                        text = meta,
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.inkSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (activeTransferId == null) {
                    IconButton(onClick = { WetController.probeNow() }) {
                        Icon(Icons.Outlined.Refresh, "refresh", tint = palette.inkSecondary)
                    }
                }
            }

            // Show outgoing trust code inline if sending to a brand-new device!
            snapshot.trustPrompts.filter { !it.incoming }.forEach { prompt ->
                TrustPromptCard(prompt)
            }

            if (errorMsg != null) {
                Text(
                    text = errorMsg!!,
                    style = MaterialTheme.typography.bodyMedium,
                    color = palette.danger,
                )
            }

            if (activeTransfer != null || isPreparing) {
                // Live transfer progress right inside the Share sheet
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(14.dp))
                        .background(palette.screen)
                        .border(1.dp, palette.border, RoundedCornerShape(14.dp))
                        .padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    if (activeTransfer?.status == "done") {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(Icons.Outlined.CheckCircle, null, tint = palette.ok)
                            Text(
                                text = "sent to ${activeTransfer.peerName}",
                                style = MaterialTheme.typography.titleMedium,
                                color = palette.ink,
                            )
                        }
                        Text(
                            text = Formatters.transferStats(activeTransfer),
                            fontFamily = WetMonoFamily,
                            fontSize = 11.5.sp,
                            color = palette.inkSecondary,
                        )
                    } else {
                        Text(
                            text = when {
                                isPreparing -> "preparing files…"
                                activeTransfer?.status == "waiting_trust" ->
                                    "approve on ${activeTransfer.peerName} to begin"
                                else -> "sending to ${activeTransfer?.peerName.orEmpty()}…"
                            },
                            style = MaterialTheme.typography.titleMedium,
                            color = palette.ink,
                        )
                        LinearProgressIndicator(
                            progress = { activeTransfer?.progressFraction ?: 0f },
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(4.dp)
                                .clip(CircleShape),
                            color = palette.accent,
                            trackColor = palette.border,
                        )
                        if (activeTransfer != null) {
                            val spd = Formatters.speed(activeTransfer.speedBps)
                            val eta = Formatters.eta(activeTransfer.etaSecs)
                            Text(
                                text = listOf(spd, eta).filter { it.isNotEmpty() }.joinToString(" · ")
                                    .ifEmpty {
                                        "${Formatters.bytes(activeTransfer.bytesDone)} / ${Formatters.bytes(activeTransfer.totalBytes)}"
                                    },
                                fontFamily = WetMonoFamily,
                                fontSize = 12.sp,
                                color = palette.inkSecondary,
                            )
                        }
                    }
                }

                Button(
                    onClick = onClose,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(48.dp),
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = palette.prominentBg,
                        contentColor = palette.prominentInk,
                    ),
                ) {
                    Text(if (activeTransfer?.status == "done") "done" else "continue in background")
                }
            } else {
                // Available devices on Wi-Fi — one tap immediately begins transfer!
                val online = snapshot.devices.filter { it.online }
                if (online.isEmpty()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(14.dp))
                            .background(palette.screen)
                            .border(1.dp, palette.border, RoundedCornerShape(14.dp))
                            .padding(16.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                            color = palette.accent,
                        )
                        Column {
                            Text(
                                text = "looking for wet devices on wi-fi…",
                                style = MaterialTheme.typography.titleMedium,
                                color = palette.ink,
                            )
                            Text(
                                text = "make sure wet is running on the receiving device.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = palette.inkSecondary,
                            )
                        }
                    }
                } else {
                    LazyColumn(
                        modifier = Modifier.heightIn(max = 280.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        items(online, key = { it.id }) { dev ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(14.dp))
                                    .background(palette.screen)
                                    .border(
                                        1.dp,
                                        if (dev.preferred) palette.accent else palette.border,
                                        RoundedCornerShape(14.dp),
                                    )
                                    .clickable {
                                        errorMsg = null
                                        scope.launch {
                                            val res = WetController.sendUris(context, dev.id, uris)
                                            res.onSuccess { id -> activeTransferId = id }
                                            res.onFailure { e -> errorMsg = e.message ?: "could not start transfer" }
                                        }
                                    }
                                    .padding(horizontal = 14.dp, vertical = 13.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(38.dp)
                                        .clip(RoundedCornerShape(10.dp))
                                        .background(palette.surfaceSubtle),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Icon(
                                        imageVector = if (dev.platform == "android") {
                                            Icons.Outlined.PhoneAndroid
                                        } else {
                                            Icons.Outlined.Computer
                                        },
                                        contentDescription = null,
                                        tint = palette.ink,
                                        modifier = Modifier.size(20.dp),
                                    )
                                }
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = dev.name,
                                        style = MaterialTheme.typography.titleMedium,
                                        color = palette.ink,
                                    )
                                    Text(
                                        text = if (dev.trusted) "tap to send immediately" else "tap to connect & send",
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = palette.inkSecondary,
                                    )
                                }
                                Box(
                                    modifier = Modifier
                                        .size(8.dp)
                                        .clip(CircleShape)
                                        .background(palette.ok)
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}
