package run.ntsn.wet.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import run.ntsn.wet.Formatters
import run.ntsn.wet.updates.AndroidUpdatePhase
import run.ntsn.wet.updates.AndroidUpdateState
import run.ntsn.wet.updates.UpdateManager
import kotlin.math.roundToInt

/**
 * Persistent, themed in-app update dialog modeled on tde's AndroidUpdateCoordinator:
 * shows version transition, live download progress, one-time install-permission setup
 * (with automatic resume on return from Settings), SHA-256 verification, and direct install.
 */
@Composable
fun UpdateCoordinatorDialog(state: AndroidUpdateState) {
    val release = state.release ?: return
    if (!state.modalOpen) return

    val context = LocalContext.current
    val palette = LocalWetPalette.current
    val percent = (state.progress.coerceIn(0f, 1f) * 100f).roundToInt()
    val totalBytes = if (state.totalBytes > 0L) state.totalBytes else release.sizeBytes

    val title = when (state.phase) {
        AndroidUpdatePhase.DOWNLOADING -> "downloading update"
        AndroidUpdatePhase.PERMISSION_REQUIRED -> "allow app installs"
        AndroidUpdatePhase.READY_TO_INSTALL,
        AndroidUpdatePhase.INSTALLING -> "ready to install"
        AndroidUpdatePhase.ERROR -> "update failed"
        else -> "update available"
    }

    Dialog(
        onDismissRequest = {
            if (state.phase != AndroidUpdatePhase.INSTALLING) {
                UpdateManager.dismissModal()
            }
        },
        properties = DialogProperties(
            dismissOnBackPress = state.phase != AndroidUpdatePhase.INSTALLING,
            dismissOnClickOutside = state.phase != AndroidUpdatePhase.INSTALLING,
            usePlatformDefaultWidth = false,
        ),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 24.dp)
                .widthIn(max = 420.dp)
                .clip(RoundedCornerShape(24.dp))
                .background(palette.surface)
                .border(1.dp, palette.borderStrong, RoundedCornerShape(24.dp))
                .padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // Header row with obsidian wet. squircle badge + title & version delta
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(44.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(palette.prominentBg),
                    contentAlignment = Alignment.Center,
                ) {
                    Row(verticalAlignment = Alignment.Bottom) {
                        Text(
                            text = "w",
                            fontFamily = UrwGothicFamily,
                            fontWeight = FontWeight.Bold,
                            fontSize = 18.sp,
                            color = palette.prominentInk,
                        )
                        Text(
                            text = ".",
                            fontFamily = UrwGothicFamily,
                            fontWeight = FontWeight.Bold,
                            fontSize = 20.sp,
                            color = palette.accent,
                        )
                    }
                }
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = title,
                        style = MaterialTheme.typography.titleMedium,
                        color = palette.ink,
                    )
                    val sizePart = if (totalBytes > 0L) " · ${Formatters.bytes(totalBytes)}" else ""
                    Text(
                        text = "v${state.current.version} → v${release.version}$sizePart",
                        fontFamily = WetMonoFamily,
                        fontSize = 12.sp,
                        color = palette.inkSecondary,
                    )
                }
            }

            if (!release.releaseNotes.isNullOrBlank() && state.phase != AndroidUpdatePhase.PERMISSION_REQUIRED) {
                Text(
                    text = release.releaseNotes,
                    style = MaterialTheme.typography.bodyMedium,
                    color = palette.inkSecondary,
                )
            }

            if (state.phase == AndroidUpdatePhase.DOWNLOADING) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    LinearProgressIndicator(
                        progress = { state.progress.coerceIn(0.02f, 1f) },
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(6.dp)
                            .clip(CircleShape),
                        color = palette.accent,
                        trackColor = palette.border,
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = "downloading… $percent%",
                            style = MaterialTheme.typography.bodyMedium,
                            color = palette.ink,
                        )
                        val progressBytes = if (totalBytes > 0L) {
                            "${Formatters.bytes(state.bytesWritten)} / ${Formatters.bytes(totalBytes)}"
                        } else {
                            Formatters.bytes(state.bytesWritten)
                        }
                        Text(
                            text = progressBytes,
                            fontFamily = WetMonoFamily,
                            fontSize = 11.5.sp,
                            color = palette.inkSecondary,
                        )
                    }
                }
            }

            if (state.phase == AndroidUpdatePhase.PERMISSION_REQUIRED) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(14.dp))
                        .background(palette.screen)
                        .border(1.dp, palette.border, RoundedCornerShape(14.dp))
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = "one-time setup required",
                        style = MaterialTheme.typography.titleMedium,
                        fontSize = 14.sp,
                        color = palette.ink,
                    )
                    Text(
                        text = "download finished and verified. turn on \"allow from this source\" for wet in android settings, then come back here and the installer will open automatically.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.inkSecondary,
                    )
                }
            }

            if (state.phase == AndroidUpdatePhase.READY_TO_INSTALL ||
                state.phase == AndroidUpdatePhase.INSTALLING
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(14.dp))
                        .background(palette.screen)
                        .border(1.dp, palette.border, RoundedCornerShape(14.dp))
                        .padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Text(
                        text = "download complete",
                        style = MaterialTheme.typography.titleMedium,
                        fontSize = 14.sp,
                        color = palette.ok,
                    )
                    Text(
                        text = "wet v${release.version} is verified and ready. tap install update to finish.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.inkSecondary,
                    )
                }
            }

            if (!state.error.isNullOrBlank()) {
                Text(
                    text = state.error,
                    style = MaterialTheme.typography.bodyMedium,
                    color = palette.danger,
                )
            }

            // Actions row
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(top = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.End,
            ) {
                val relUrl = release.releaseUrl ?: UpdateManager.DEFAULT_RELEASES_URL
                if (state.phase == AndroidUpdatePhase.AVAILABLE) {
                    TextButton(
                        onClick = {
                            runCatching {
                                context.startActivity(
                                    Intent(Intent.ACTION_VIEW, Uri.parse(relUrl))
                                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                                )
                            }
                        },
                        modifier = Modifier.weight(1f),
                        contentPadding = PaddingValues(horizontal = 4.dp),
                    ) {
                        Text(
                            text = "release notes",
                            color = palette.inkMuted,
                            fontSize = 12.5.sp,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }

                when (state.phase) {
                    AndroidUpdatePhase.AVAILABLE -> {
                        OutlinedButton(
                            onClick = { UpdateManager.dismissModal() },
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, palette.borderStrong),
                        ) {
                            Text("later", color = palette.ink)
                        }
                        Spacer(Modifier.width(8.dp))
                        Button(
                            onClick = { UpdateManager.startDownload(context, openModal = true) },
                            shape = RoundedCornerShape(10.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = palette.prominentBg,
                                contentColor = palette.prominentInk,
                            ),
                        ) {
                            Text("download update")
                        }
                    }

                    AndroidUpdatePhase.DOWNLOADING -> {
                        OutlinedButton(
                            onClick = { UpdateManager.cancelDownload() },
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, palette.borderStrong),
                        ) {
                            Text("cancel", color = palette.ink)
                        }
                        Spacer(Modifier.width(8.dp))
                        Button(
                            onClick = { UpdateManager.dismissModal() },
                            shape = RoundedCornerShape(10.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = palette.prominentBg,
                                contentColor = palette.prominentInk,
                            ),
                        ) {
                            Text("hide")
                        }
                    }

                    AndroidUpdatePhase.PERMISSION_REQUIRED -> {
                        OutlinedButton(
                            onClick = { UpdateManager.dismissModal() },
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, palette.borderStrong),
                        ) {
                            Text("later", color = palette.ink)
                        }
                        Spacer(Modifier.width(8.dp))
                        Button(
                            onClick = { UpdateManager.requestInstallPermission(context) },
                            shape = RoundedCornerShape(10.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = palette.prominentBg,
                                contentColor = palette.prominentInk,
                            ),
                        ) {
                            Text("allow app installs")
                        }
                    }

                    AndroidUpdatePhase.READY_TO_INSTALL,
                    AndroidUpdatePhase.INSTALLING -> {
                        OutlinedButton(
                            onClick = { UpdateManager.dismissModal() },
                            enabled = state.phase != AndroidUpdatePhase.INSTALLING,
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, palette.borderStrong),
                        ) {
                            Text("close", color = palette.ink)
                        }
                        Spacer(Modifier.width(8.dp))
                        Button(
                            onClick = { UpdateManager.installDownloadedApk(context) },
                            enabled = state.phase != AndroidUpdatePhase.INSTALLING,
                            shape = RoundedCornerShape(10.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = palette.prominentBg,
                                contentColor = palette.prominentInk,
                            ),
                        ) {
                            Text(
                                if (state.phase == AndroidUpdatePhase.INSTALLING) {
                                    "opening installer…"
                                } else {
                                    "install update"
                                }
                            )
                        }
                    }

                    AndroidUpdatePhase.ERROR -> {
                        OutlinedButton(
                            onClick = { UpdateManager.dismissModal() },
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(1.dp, palette.borderStrong),
                        ) {
                            Text("close", color = palette.ink)
                        }
                        Spacer(Modifier.width(8.dp))
                        Button(
                            onClick = { UpdateManager.startDownload(context, openModal = true) },
                            shape = RoundedCornerShape(10.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = palette.prominentBg,
                                contentColor = palette.prominentInk,
                            ),
                        ) {
                            Text("try again")
                        }
                    }

                    else -> {}
                }
            }
        }
    }
}
