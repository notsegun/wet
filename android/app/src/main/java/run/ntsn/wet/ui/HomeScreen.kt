package run.ntsn.wet.ui

import android.content.Intent
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.InsertDriveFile
import androidx.compose.material.icons.automirrored.outlined.OpenInNew
import androidx.compose.material.icons.outlined.*
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import run.ntsn.wet.*
import run.ntsn.wet.updates.AndroidUpdatePhase
import run.ntsn.wet.updates.AndroidUpdateState
import run.ntsn.wet.updates.UpdateManager
import kotlin.math.roundToInt

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(
    snapshot: EngineSnapshot,
    isPreparing: Boolean,
    updateState: AndroidUpdateState = AndroidUpdateState(),
) {
    val context = LocalContext.current
    val palette = LocalWetPalette.current
    val scope = rememberCoroutineScope()
    val snackbarHostState = remember { SnackbarHostState() }

    var selectedDeviceId by remember { mutableStateOf(snapshot.preferredDeviceId) }
    var showSettings by remember { mutableStateOf(false) }

    val onlineDevices = remember(snapshot.devices) { snapshot.devices.filter { it.online } }
    val activeTarget = remember(snapshot.devices, selectedDeviceId, snapshot.preferredDeviceId) {
        snapshot.devices.firstOrNull { it.id == selectedDeviceId && it.online }
            ?: snapshot.devices.firstOrNull { it.id == snapshot.preferredDeviceId && it.online }
            ?: snapshot.devices.firstOrNull { it.trusted && it.online }
            ?: snapshot.devices.firstOrNull { it.online }
    }

    // Pending pick action if user taps a specific device row directly
    var pendingTargetId by remember { mutableStateOf<String?>(null) }

    fun resolveTargetId(): String? = pendingTargetId ?: activeTarget?.id

    val photoPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.PickMultipleVisualMedia(100)
    ) { uris: List<Uri> ->
        val targetId = resolveTargetId()
        pendingTargetId = null
        if (uris.isNotEmpty() && targetId != null) {
            scope.launch {
                val res = WetController.sendUris(context, targetId, uris)
                res.onFailure { snackbarHostState.showSnackbar(it.message ?: "transfer failed") }
            }
        }
    }

    val filePicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenMultipleDocuments()
    ) { uris: List<Uri> ->
        val targetId = resolveTargetId()
        pendingTargetId = null
        if (uris.isNotEmpty() && targetId != null) {
            scope.launch {
                val res = WetController.sendUris(context, targetId, uris)
                res.onFailure { snackbarHostState.showSnackbar(it.message ?: "transfer failed") }
            }
        }
    }

    val folderPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { treeUri: Uri? ->
        val targetId = resolveTargetId()
        pendingTargetId = null
        if (treeUri != null && targetId != null) {
            scope.launch {
                val res = WetController.sendFolderTree(context, targetId, treeUri)
                res.onFailure { snackbarHostState.showSnackbar(it.message ?: "transfer failed") }
            }
        }
    }

    Scaffold(
        containerColor = palette.screen,
        snackbarHost = { SnackbarHost(snackbarHostState) },
        topBar = {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .statusBarsPadding()
                    .padding(horizontal = 20.dp, vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    verticalAlignment = Alignment.Bottom,
                    modifier = Modifier.weight(1f),
                ) {
                    Text(
                        text = "wet",
                        fontFamily = UrwGothicFamily,
                        fontWeight = FontWeight.Bold,
                        fontSize = 24.sp,
                        letterSpacing = (-0.6).sp,
                        color = palette.ink,
                    )
                    Text(
                        text = ".",
                        fontFamily = UrwGothicFamily,
                        fontWeight = FontWeight.Bold,
                        fontSize = 26.sp,
                        color = palette.accent,
                    )
                }

                // Subtle update pill when a newer release is available / downloading / ready
                if (updateState.hasActionableUpdate) {
                    val pillText = when (updateState.phase) {
                        AndroidUpdatePhase.DOWNLOADING -> "${(updateState.progress * 100f).roundToInt()}%"
                        AndroidUpdatePhase.READY_TO_INSTALL,
                        AndroidUpdatePhase.INSTALLING -> "install"
                        AndroidUpdatePhase.PERMISSION_REQUIRED -> "allow"
                        AndroidUpdatePhase.ERROR -> "retry"
                        else -> "update"
                    }
                    Row(
                        modifier = Modifier
                            .clip(CircleShape)
                            .background(palette.accentSoft)
                            .border(1.dp, palette.accent.copy(alpha = 0.5f), CircleShape)
                            .clickable { UpdateManager.openModal() }
                            .padding(horizontal = 10.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(6.dp)
                                .clip(CircleShape)
                                .background(palette.accent)
                        )
                        Text(
                            text = pillText,
                            style = MaterialTheme.typography.labelSmall,
                            color = palette.accent,
                            letterSpacing = 0.sp,
                        )
                    }
                    Spacer(Modifier.width(6.dp))
                }

                // Subtle live status pill
                Row(
                    modifier = Modifier
                        .clip(CircleShape)
                        .background(palette.surfaceSubtle)
                        .border(1.dp, palette.border, CircleShape)
                        .padding(horizontal = 10.dp, vertical = 5.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .size(6.dp)
                            .clip(CircleShape)
                            .background(if (onlineDevices.isNotEmpty()) palette.ok else palette.inkMuted)
                    )
                    Text(
                        text = if (onlineDevices.isNotEmpty()) "${onlineDevices.size} online" else "ready",
                        style = MaterialTheme.typography.labelSmall,
                        color = palette.inkSecondary,
                        letterSpacing = 0.sp,
                    )
                }

                Spacer(Modifier.width(4.dp))

                IconButton(onClick = { WetController.probeNow() }) {
                    Icon(
                        imageVector = Icons.Outlined.Refresh,
                        contentDescription = "scan wi-fi",
                        tint = palette.inkSecondary,
                    )
                }
                IconButton(onClick = { showSettings = true }) {
                    Icon(
                        imageVector = Icons.Outlined.Settings,
                        contentDescription = "settings",
                        tint = palette.inkSecondary,
                    )
                }
            }
        },
    ) { innerPadding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .padding(horizontal = 20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
            contentPadding = PaddingValues(bottom = 32.dp),
        ) {
            // 1. One-time trust prompts
            if (snapshot.trustPrompts.isNotEmpty()) {
                items(snapshot.trustPrompts, key = { it.requestId }) { prompt ->
                    TrustPromptCard(prompt)
                }
            }

            // 2. Hero Send Surface
            item {
                SendHeroCard(
                    target = activeTarget,
                    isPreparing = isPreparing,
                    onPickPhotos = {
                        if (activeTarget == null) {
                            WetController.probeNow()
                            scope.launch { snackbarHostState.showSnackbar("waiting for a device on wi-fi") }
                        } else {
                            photoPicker.launch(
                                PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)
                            )
                        }
                    },
                    onPickFiles = {
                        if (activeTarget == null) {
                            WetController.probeNow()
                            scope.launch { snackbarHostState.showSnackbar("waiting for a device on wi-fi") }
                        } else {
                            filePicker.launch(arrayOf("*/*"))
                        }
                    },
                    onPickFolder = {
                        if (activeTarget == null) {
                            WetController.probeNow()
                            scope.launch { snackbarHostState.showSnackbar("waiting for a device on wi-fi") }
                        } else {
                            folderPicker.launch(null)
                        }
                    },
                )
            }

            // 3. Devices on Wi-Fi
            item {
                Text(
                    text = "devices on wi-fi",
                    style = MaterialTheme.typography.labelSmall,
                    color = palette.inkMuted,
                    modifier = Modifier.padding(top = 4.dp),
                )
            }

            if (snapshot.devices.isEmpty()) {
                item {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(14.dp))
                            .background(palette.surface)
                            .border(1.dp, palette.border, RoundedCornerShape(14.dp))
                            .padding(18.dp),
                    ) {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = "listening on local wi-fi",
                                style = MaterialTheme.typography.titleMedium,
                                color = palette.ink,
                            )
                            Text(
                                text = "open wet on your computer to connect automatically. discoverable as ${snapshot.deviceName}.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = palette.inkSecondary,
                            )
                        }
                    }
                }
            } else {
                items(snapshot.devices, key = { it.id }) { dev ->
                    DeviceRowCard(
                        device = dev,
                        selected = activeTarget?.id == dev.id,
                        onSelect = {
                            if (dev.online) {
                                selectedDeviceId = dev.id
                            }
                        },
                        onTogglePreferred = {
                            WetController.setPreferredDevice(if (dev.preferred) null else dev.id)
                        },
                        onTrust = {
                            WetController.requestTrust(dev.id)
                        },
                    )
                }
            }

            // 4. Transfers
            if (snapshot.transfers.isNotEmpty()) {
                item {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(top = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "transfers",
                            style = MaterialTheme.typography.labelSmall,
                            color = palette.inkMuted,
                            modifier = Modifier.weight(1f),
                        )
                        if (snapshot.transfers.any { !it.isActive }) {
                            TextButton(onClick = { WetController.clearFinishedTransfers() }) {
                                Text("clear", color = palette.inkSecondary, fontSize = 12.sp)
                            }
                        }
                    }
                }
                items(snapshot.transfers.take(8), key = { it.id }) { tx ->
                    TransferCard(
                        transfer = tx,
                        onCancel = { WetController.cancelTransfer(tx.id) },
                    )
                }
            }

            // Subtle destination info footer
            item {
                val label = StorageHelper.getDestinationLabel(context, snapshot.destinationDir)
                Text(
                    text = "incoming files save automatically to $label",
                    style = MaterialTheme.typography.bodyMedium,
                    color = palette.inkMuted,
                    modifier = Modifier.padding(top = 6.dp),
                )
            }
        }
    }

    if (showSettings) {
        SettingsBottomSheet(
            snapshot = snapshot,
            updateState = updateState,
            onDismiss = { showSettings = false },
        )
    }
}

@Composable
private fun SendHeroCard(
    target: DeviceView?,
    isPreparing: Boolean,
    onPickPhotos: () -> Unit,
    onPickFiles: () -> Unit,
    onPickFolder: () -> Unit,
) {
    val palette = LocalWetPalette.current
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(18.dp))
            .background(palette.surface)
            .border(1.dp, palette.border, RoundedCornerShape(18.dp))
            .padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(44.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(palette.accentSoft),
                contentAlignment = Alignment.Center,
            ) {
                if (isPreparing) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(20.dp),
                        strokeWidth = 2.dp,
                        color = palette.accent,
                    )
                } else {
                    Icon(
                        imageVector = Icons.Outlined.FileUpload,
                        contentDescription = null,
                        tint = palette.accent,
                        modifier = Modifier.size(22.dp),
                    )
                }
            }
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = if (isPreparing) {
                        "preparing files…"
                    } else if (target != null) {
                        "send to ${target.name}"
                    } else {
                        "send over wi-fi"
                    },
                    style = MaterialTheme.typography.titleLarge,
                    color = palette.ink,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = if (target != null) {
                        "pick photos, files, or an entire folder"
                    } else {
                        "waiting for a device on your local network"
                    },
                    style = MaterialTheme.typography.bodyMedium,
                    color = palette.inkSecondary,
                )
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Button(
                onClick = onPickPhotos,
                enabled = !isPreparing,
                modifier = Modifier
                    .weight(1f)
                    .height(44.dp),
                shape = RoundedCornerShape(10.dp),
                colors = ButtonDefaults.buttonColors(
                    containerColor = palette.prominentBg,
                    contentColor = palette.prominentInk,
                ),
                contentPadding = PaddingValues(horizontal = 10.dp),
            ) {
                Icon(Icons.Outlined.PhotoLibrary, null, Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text("photos", fontSize = 13.sp, maxLines = 1)
            }

            OutlinedButton(
                onClick = onPickFiles,
                enabled = !isPreparing,
                modifier = Modifier
                    .weight(1f)
                    .height(44.dp),
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, palette.borderStrong),
                contentPadding = PaddingValues(horizontal = 10.dp),
            ) {
                Icon(Icons.AutoMirrored.Outlined.InsertDriveFile, null, Modifier.size(16.dp), tint = palette.ink)
                Spacer(Modifier.width(6.dp))
                Text("files", fontSize = 13.sp, color = palette.ink, maxLines = 1)
            }

            OutlinedButton(
                onClick = onPickFolder,
                enabled = !isPreparing,
                modifier = Modifier
                    .weight(1f)
                    .height(44.dp),
                shape = RoundedCornerShape(10.dp),
                border = BorderStroke(1.dp, palette.borderStrong),
                contentPadding = PaddingValues(horizontal = 10.dp),
            ) {
                Icon(Icons.Outlined.Folder, null, Modifier.size(16.dp), tint = palette.ink)
                Spacer(Modifier.width(6.dp))
                Text("folder", fontSize = 13.sp, color = palette.ink, maxLines = 1)
            }
        }
    }
}

@Composable
fun TrustPromptCard(prompt: TrustPromptView) {
    val palette = LocalWetPalette.current
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(palette.accentSoft)
            .border(1.dp, palette.accent.copy(alpha = 0.45f), RoundedCornerShape(14.dp))
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(
            text = if (prompt.incoming) {
                "${prompt.name} wants to connect"
            } else {
                "waiting for ${prompt.name} to approve"
            },
            style = MaterialTheme.typography.titleMedium,
            color = palette.ink,
        )
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = prompt.code,
                fontFamily = WetMonoFamily,
                fontSize = 22.sp,
                letterSpacing = 2.sp,
                color = palette.ink,
                modifier = Modifier.weight(1f),
            )
            if (prompt.incoming) {
                OutlinedButton(
                    onClick = { WetController.respondTrust(prompt.requestId, false) },
                    shape = RoundedCornerShape(9.dp),
                    border = BorderStroke(1.dp, palette.borderStrong),
                ) {
                    Text("decline", color = palette.ink)
                }
                Spacer(Modifier.width(8.dp))
                Button(
                    onClick = { WetController.respondTrust(prompt.requestId, true) },
                    shape = RoundedCornerShape(9.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = palette.prominentBg,
                        contentColor = palette.prominentInk,
                    ),
                ) {
                    Text("trust")
                }
            }
        }
    }
}

@Composable
fun DeviceRowCard(
    device: DeviceView,
    selected: Boolean,
    onSelect: () -> Unit,
    onTogglePreferred: () -> Unit,
    onTrust: () -> Unit,
) {
    val palette = LocalWetPalette.current
    val borderColor = if (selected) palette.accent else palette.border
    val bgColor = if (selected) palette.accentSoft else palette.surface

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(bgColor)
            .border(if (selected) 1.5.dp else 1.dp, borderColor, RoundedCornerShape(14.dp))
            .clickable(enabled = device.online, onClick = onSelect)
            .padding(horizontal = 14.dp, vertical = 12.dp),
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
                imageVector = if (device.platform == "android") Icons.Outlined.PhoneAndroid else Icons.Outlined.Computer,
                contentDescription = null,
                tint = if (device.online) palette.ink else palette.inkMuted,
                modifier = Modifier.size(20.dp),
            )
        }

        Column(modifier = Modifier.weight(1f)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(7.dp)
                        .clip(CircleShape)
                        .background(if (device.online) palette.ok else palette.inkMuted.copy(alpha = 0.4f))
                )
                Text(
                    text = device.name,
                    style = MaterialTheme.typography.titleMedium,
                    color = if (device.online) palette.ink else palette.inkSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Text(
                text = when {
                    !device.online -> "offline"
                    device.preferred -> "preferred · automatic transfers"
                    device.trusted -> "trusted · ready"
                    else -> "nearby on wi-fi"
                },
                style = MaterialTheme.typography.bodyMedium,
                color = palette.inkSecondary,
            )
        }

        if (device.trusted) {
            IconButton(onClick = onTogglePreferred) {
                Icon(
                    imageVector = if (device.preferred) Icons.Rounded.Star else Icons.Outlined.StarOutline,
                    contentDescription = "preferred device",
                    tint = if (device.preferred) palette.accent else palette.inkMuted,
                )
            }
        } else if (device.online) {
            OutlinedButton(
                onClick = onTrust,
                shape = RoundedCornerShape(9.dp),
                border = BorderStroke(1.dp, palette.borderStrong),
                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
            ) {
                Text("trust", color = palette.ink, fontSize = 13.sp)
            }
        }
    }
}

@Composable
fun TransferCard(
    transfer: TransferView,
    onCancel: () -> Unit,
) {
    val palette = LocalWetPalette.current
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(palette.surface)
            .border(1.dp, palette.border, RoundedCornerShape(14.dp))
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = if (transfer.direction == "send") Icons.Outlined.ArrowUpward else Icons.Outlined.ArrowDownward,
                contentDescription = null,
                tint = palette.inkSecondary,
                modifier = Modifier.size(16.dp),
            )
            val title = when (transfer.status) {
                "done" -> {
                    val verb = if (transfer.direction == "send") "sent" else "received"
                    val prep = if (transfer.direction == "send") "to" else "from"
                    "$verb ${Formatters.fileCount(transfer.totalFiles.coerceAtLeast(transfer.filesDone))} $prep ${transfer.peerName}"
                }
                "waiting_trust" -> "waiting for ${transfer.peerName} to trust…"
                "cancelled" -> "cancelled · ${transfer.peerName}"
                "error" -> "failed · ${transfer.peerName}"
                else -> {
                    val verb = if (transfer.direction == "send") "sending to" else "receiving from"
                    "$verb ${transfer.peerName}"
                }
            }
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
                fontSize = 14.5.sp,
                color = palette.ink,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (transfer.isActive) {
                IconButton(onClick = onCancel, modifier = Modifier.size(28.dp)) {
                    Icon(
                        imageVector = Icons.Outlined.Close,
                        contentDescription = "Cancel",
                        tint = palette.inkSecondary,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
        }

        if (transfer.isActive) {
            LinearProgressIndicator(
                progress = { transfer.progressFraction },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(4.dp)
                    .clip(CircleShape),
                color = palette.accent,
                trackColor = palette.border,
            )
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = transfer.currentFile.ifBlank { transfer.status },
                    style = MaterialTheme.typography.bodyMedium,
                    color = palette.inkSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(8.dp))
                val spd = Formatters.speed(transfer.speedBps)
                val eta = Formatters.eta(transfer.etaSecs)
                val stats = when {
                    spd.isNotEmpty() && eta.isNotEmpty() -> "$spd · $eta"
                    spd.isNotEmpty() -> spd
                    else -> "${Formatters.bytes(transfer.bytesDone)} / ${Formatters.bytes(transfer.totalBytes)}"
                }
                Text(
                    text = stats,
                    fontFamily = WetMonoFamily,
                    fontSize = 11.5.sp,
                    color = palette.inkSecondary,
                )
            }
        } else {
            val detail = when (transfer.status) {
                "done" -> Formatters.transferStats(transfer)
                "error" -> transfer.error
                else -> "cancelled"
            }
            Text(
                text = detail,
                fontFamily = if (transfer.status == "done") WetMonoFamily else UrwGothicFamily,
                fontSize = if (transfer.status == "done") 11.5.sp else 13.5.sp,
                lineHeight = 17.sp,
                color = when (transfer.status) {
                    "done" -> palette.ok
                    "error" -> palette.danger
                    else -> palette.inkMuted
                },
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SettingsBottomSheet(
    snapshot: EngineSnapshot,
    updateState: AndroidUpdateState,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val palette = LocalWetPalette.current
    var nameInput by remember(snapshot.deviceName) { mutableStateOf(snapshot.deviceName) }
    var destLabel by remember(snapshot.destinationDir) {
        mutableStateOf(StorageHelper.getDestinationLabel(context, snapshot.destinationDir))
    }

    val folderPicker = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { uri: Uri? ->
        if (uri != null) {
            val (effectiveDir, label) = StorageHelper.saveTreeUri(context, uri)
            destLabel = label
            WetController.updateSettings(SettingsPatch(destinationDir = effectiveDir))
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = palette.surface,
        contentColor = palette.ink,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(horizontal = 20.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(
                text = "settings",
                style = MaterialTheme.typography.titleLarge,
                color = palette.ink,
            )

            // Device name
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                OutlinedTextField(
                    value = nameInput,
                    onValueChange = { nameInput = it },
                    label = { Text("device name") },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                    shape = RoundedCornerShape(10.dp),
                )
                Button(
                    onClick = {
                        WetController.updateSettings(SettingsPatch(deviceName = nameInput))
                    },
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = palette.prominentBg,
                        contentColor = palette.prominentInk,
                    ),
                ) {
                    Text("save")
                }
            }

            // Incoming folder
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text("incoming folder", style = MaterialTheme.typography.titleMedium, color = palette.ink)
                    Text(destLabel, style = MaterialTheme.typography.bodyMedium, color = palette.inkSecondary)
                }
                OutlinedButton(
                    onClick = { folderPicker.launch(null) },
                    shape = RoundedCornerShape(9.dp),
                    border = BorderStroke(1.dp, palette.borderStrong),
                ) {
                    Text("change", color = palette.ink)
                }
            }

            // Appearance selector
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("appearance", style = MaterialTheme.typography.titleMedium, color = palette.ink)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf("system" to "system", "light" to "light", "dark" to "dark").forEach { (id, label) ->
                        val active = snapshot.settings.theme == id
                        FilterChip(
                            selected = active,
                            onClick = { WetController.updateSettings(SettingsPatch(theme = id)) },
                            label = { Text(label) },
                        )
                    }
                }
            }

            // Notifications toggle
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text("transfer notifications", style = MaterialTheme.typography.titleMedium, color = palette.ink)
                    Text("notify when files finish arriving", style = MaterialTheme.typography.bodyMedium, color = palette.inkSecondary)
                }
                Switch(
                    checked = snapshot.settings.notifyTransfers,
                    onCheckedChange = {
                        WetController.updateSettings(SettingsPatch(notifyTransfers = it))
                    },
                )
            }

            // Updates section
            HorizontalDivider(color = palette.border)
            Text("updates", style = MaterialTheme.typography.labelSmall, color = palette.inkMuted)

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "wet v${updateState.current.version}",
                        style = MaterialTheme.typography.titleMedium,
                        color = palette.ink,
                    )
                    val statusSubtitle = when (updateState.phase) {
                        AndroidUpdatePhase.CHECKING -> "checking for updates…"
                        AndroidUpdatePhase.UP_TO_DATE -> "up to date"
                        AndroidUpdatePhase.AVAILABLE -> {
                            val v = updateState.release?.version.orEmpty()
                            "v$v available"
                        }
                        AndroidUpdatePhase.DOWNLOADING ->
                            "downloading… ${(updateState.progress * 100f).roundToInt()}%"
                        AndroidUpdatePhase.PERMISSION_REQUIRED -> "allow app installs to finish"
                        AndroidUpdatePhase.READY_TO_INSTALL -> {
                            val v = updateState.release?.version.orEmpty()
                            "v$v ready to install"
                        }
                        AndroidUpdatePhase.INSTALLING -> "opening installer…"
                        AndroidUpdatePhase.ERROR -> updateState.error ?: "could not check for updates"
                        AndroidUpdatePhase.IDLE -> "check wet.ntsn.run for new releases"
                    }
                    Text(
                        text = statusSubtitle,
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (updateState.phase == AndroidUpdatePhase.ERROR) {
                            palette.danger
                        } else if (updateState.phase == AndroidUpdatePhase.READY_TO_INSTALL) {
                            palette.ok
                        } else {
                            palette.inkSecondary
                        },
                    )
                }

                val buttonLabel = when (updateState.phase) {
                    AndroidUpdatePhase.CHECKING -> "checking…"
                    AndroidUpdatePhase.AVAILABLE -> "update"
                    AndroidUpdatePhase.DOWNLOADING -> "progress"
                    AndroidUpdatePhase.PERMISSION_REQUIRED -> "allow"
                    AndroidUpdatePhase.READY_TO_INSTALL -> "install"
                    AndroidUpdatePhase.INSTALLING -> "opening…"
                    AndroidUpdatePhase.ERROR -> "retry"
                    else -> "check now"
                }
                val isPrimary = updateState.hasActionableUpdate
                if (isPrimary) {
                    Button(
                        onClick = {
                            onDismiss()
                            when (updateState.phase) {
                                AndroidUpdatePhase.AVAILABLE -> UpdateManager.openModal()
                                AndroidUpdatePhase.DOWNLOADING -> UpdateManager.openModal()
                                AndroidUpdatePhase.PERMISSION_REQUIRED -> UpdateManager.openModal()
                                AndroidUpdatePhase.READY_TO_INSTALL -> UpdateManager.installDownloadedApk(context)
                                else -> UpdateManager.openModal()
                            }
                        },
                        enabled = updateState.phase != AndroidUpdatePhase.INSTALLING,
                        shape = RoundedCornerShape(9.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = palette.prominentBg,
                            contentColor = palette.prominentInk,
                        ),
                    ) {
                        Text(buttonLabel)
                    }
                } else {
                    OutlinedButton(
                        onClick = {
                            UpdateManager.checkForUpdateAsync(
                                context,
                                openModalOnAvailable = true,
                                silent = false,
                            )
                        },
                        enabled = updateState.phase != AndroidUpdatePhase.CHECKING,
                        shape = RoundedCornerShape(9.dp),
                        border = BorderStroke(1.dp, palette.borderStrong),
                    ) {
                        Text(buttonLabel, color = palette.ink)
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        "check for updates automatically",
                        style = MaterialTheme.typography.titleMedium,
                        color = palette.ink,
                    )
                    Text(
                        "quietly check on startup",
                        style = MaterialTheme.typography.bodyMedium,
                        color = palette.inkSecondary,
                    )
                }
                Switch(
                    checked = snapshot.settings.autoCheckUpdates,
                    onCheckedChange = {
                        WetController.updateSettings(SettingsPatch(autoCheckUpdates = it))
                    },
                )
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(10.dp))
                    .clickable {
                        val url = updateState.release?.releaseUrl ?: UpdateManager.DEFAULT_RELEASES_URL
                        runCatching {
                            context.startActivity(
                                Intent(Intent.ACTION_VIEW, Uri.parse(url))
                                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                            )
                        }
                    }
                    .padding(vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = "release notes",
                    style = MaterialTheme.typography.bodyMedium,
                    color = palette.inkSecondary,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = Icons.AutoMirrored.Outlined.OpenInNew,
                    contentDescription = "open release notes",
                    tint = palette.inkMuted,
                    modifier = Modifier.size(16.dp),
                )
            }

            // Trusted devices
            val trusted = snapshot.devices.filter { it.trusted }
            if (trusted.isNotEmpty()) {
                HorizontalDivider(color = palette.border)
                Text("trusted devices", style = MaterialTheme.typography.labelSmall, color = palette.inkMuted)
                trusted.forEach { dev ->
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = dev.name,
                            style = MaterialTheme.typography.bodyLarge,
                            color = palette.ink,
                            modifier = Modifier.weight(1f),
                        )
                        TextButton(onClick = { WetController.forgetDevice(dev.id) }) {
                            Text("forget", color = palette.danger)
                        }
                    }
                }
            }

            Spacer(Modifier.height(12.dp))
        }
    }
}
