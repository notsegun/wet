package run.ntsn.wet.ui

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings as AndroidSettings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.BatteryChargingFull
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.Notifications
import androidx.compose.material.icons.outlined.SdStorage
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import run.ntsn.wet.EngineSnapshot
import run.ntsn.wet.SettingsPatch
import run.ntsn.wet.StorageHelper
import run.ntsn.wet.WetController
import run.ntsn.wet.WetService

@Composable
fun OnboardingScreen(
    snapshot: EngineSnapshot,
    onComplete: () -> Unit,
) {
    val context = LocalContext.current
    val palette = LocalWetPalette.current
    val lifecycleOwner = LocalLifecycleOwner.current

    var hasStorage by remember { mutableStateOf(StorageHelper.hasAllFilesAccess()) }
    var hasNotif by remember { mutableStateOf(hasNotificationPermission(context)) }
    var hasBattery by remember { mutableStateOf(isBatteryUnrestricted(context)) }
    var destLabel by remember(snapshot.destinationDir) {
        mutableStateOf(StorageHelper.getDestinationLabel(context, snapshot.destinationDir))
    }

    // Re-check permissions when returning from Android system settings
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                hasStorage = StorageHelper.hasAllFilesAccess()
                hasNotif = hasNotificationPermission(context)
                hasBattery = isBatteryUnrestricted(context)
                if (hasStorage) {
                    val savedTree = StorageHelper.getSavedTreeUri(context)
                    val resolved = savedTree?.let { StorageHelper.resolveTreeUriToFilesystemPath(it) }
                        ?: StorageHelper.defaultDestinationDir(context).absolutePath
                    WetController.updateSettings(SettingsPatch(destinationDir = resolved))
                    destLabel = StorageHelper.getDestinationLabel(context, resolved)
                }
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }

    val notifLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        hasNotif = granted
    }

    val folderLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocumentTree()
    ) { uri: Uri? ->
        if (uri != null) {
            val (effectiveDir, label) = StorageHelper.saveTreeUri(context, uri)
            destLabel = label
            WetController.updateSettings(SettingsPatch(destinationDir = effectiveDir))
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(palette.screen)
            .statusBarsPadding()
            .navigationBarsPadding()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 24.dp, vertical = 28.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp),
    ) {
        Spacer(Modifier.height(12.dp))

        // Crisp wet. wordmark
        Row(verticalAlignment = Alignment.Bottom) {
            Text(
                text = "wet",
                fontFamily = UrwGothicFamily,
                fontWeight = FontWeight.Bold,
                fontSize = 36.sp,
                letterSpacing = (-1.2).sp,
                color = palette.ink,
            )
            Text(
                text = ".",
                fontFamily = UrwGothicFamily,
                fontWeight = FontWeight.Bold,
                fontSize = 38.sp,
                color = palette.accent,
            )
        }

        Text(
            text = "fast, private wireless file transfer over your local wi-fi. set up once and share directly from your gallery or any app.",
            style = MaterialTheme.typography.bodyLarge,
            color = palette.inkSecondary,
        )

        Spacer(Modifier.height(4.dp))

        // Storage permission card first so public downloads/wet writes directly at full speed
        SetupCard(
            icon = Icons.Outlined.SdStorage,
            title = "storage access",
            subtitle = if (hasStorage) {
                "granted · saves directly at full wi-fi speed"
            } else {
                "allows wet to save incoming files directly into downloads/wet without extra copies"
            },
            actionLabel = if (hasStorage) "granted" else "allow",
            completed = hasStorage,
            onAction = {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    val intent = Intent(
                        AndroidSettings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION,
                        Uri.parse("package:${context.packageName}"),
                    )
                    runCatching { context.startActivity(intent) }.onFailure {
                        context.startActivity(Intent(AndroidSettings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
                    }
                }
            },
        )

        // Destination folder card
        SetupCard(
            icon = Icons.Outlined.Folder,
            title = "incoming folder",
            subtitle = "files sent to this phone save automatically to $destLabel",
            actionLabel = "change",
            completed = true,
            onAction = { folderLauncher.launch(null) },
        )

        // Notification permission card
        SetupCard(
            icon = Icons.Outlined.Notifications,
            title = "notifications",
            subtitle = if (hasNotif) {
                "enabled · alerts when files arrive or a device connects"
            } else {
                "shows transfer completion and keeps background discovery reliable"
            },
            actionLabel = if (hasNotif) "allowed" else "allow",
            completed = hasNotif,
            onAction = {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    notifLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
            },
        )

        // Optional background reliability card
        SetupCard(
            icon = Icons.Outlined.BatteryChargingFull,
            title = "background transfers",
            subtitle = if (hasBattery) {
                "unrestricted · receives files even with the screen off"
            } else {
                "optional · prevents android from pausing large transfers"
            },
            actionLabel = if (hasBattery) "ready" else "allow",
            completed = hasBattery,
            onAction = {
                runCatching {
                    val intent = Intent(
                        AndroidSettings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                        Uri.parse("package:${context.packageName}"),
                    )
                    context.startActivity(intent)
                }
            },
        )

        Spacer(Modifier.weight(1f, fill = true))

        Button(
            onClick = {
                WetController.updateSettings(SettingsPatch(onboardingDone = true))
                WetService.start(context)
                onComplete()
            },
            modifier = Modifier
                .fillMaxWidth()
                .height(52.dp),
            shape = RoundedCornerShape(12.dp),
            colors = ButtonDefaults.buttonColors(
                containerColor = palette.prominentBg,
                contentColor = palette.prominentInk,
            ),
        ) {
            Text(
                text = "start using wet",
                style = MaterialTheme.typography.labelLarge,
            )
        }
    }
}

@Composable
private fun SetupCard(
    icon: ImageVector,
    title: String,
    subtitle: String,
    actionLabel: String,
    completed: Boolean,
    onAction: () -> Unit,
) {
    val palette = LocalWetPalette.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(palette.surface)
            .border(1.dp, palette.border, RoundedCornerShape(14.dp))
            .padding(16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        Box(
            modifier = Modifier
                .size(40.dp)
                .clip(RoundedCornerShape(10.dp))
                .background(palette.surfaceSubtle),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = if (completed) Icons.Outlined.CheckCircle else icon,
                contentDescription = null,
                tint = if (completed) palette.ok else palette.inkSecondary,
                modifier = Modifier.size(20.dp),
            )
        }
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
                color = palette.ink,
            )
            Text(
                text = subtitle,
                style = MaterialTheme.typography.bodyMedium,
                color = palette.inkSecondary,
            )
        }
        OutlinedButton(
            onClick = onAction,
            shape = RoundedCornerShape(9.dp),
            contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
            border = androidx.compose.foundation.BorderStroke(1.dp, palette.borderStrong),
        ) {
            Text(
                text = actionLabel,
                style = MaterialTheme.typography.labelLarge,
                fontSize = 12.5.sp,
                color = palette.ink,
            )
        }
    }
}

private fun hasNotificationPermission(context: android.content.Context): Boolean {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED
    } else {
        true
    }
}

private fun isBatteryUnrestricted(context: android.content.Context): Boolean {
    val pm = context.getSystemService(PowerManager::class.java) ?: return true
    return pm.isIgnoringBatteryOptimizations(context.packageName)
}
