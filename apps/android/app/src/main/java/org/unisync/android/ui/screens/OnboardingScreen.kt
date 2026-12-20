package org.unisync.android.ui.screens

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import kotlinx.coroutines.launch
import org.unisync.android.ui.components.AccentPicker
import org.unisync.android.ui.components.GlyphCircle
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncMark
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.theme.ThemeMode
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncDisplay
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

@Composable
private fun TrustRow(icon: ImageVector, title: String, body: String) {
    val c = UniSyncTheme.colors
    Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.Top) {
        GlyphCircle(icon, tint = c.accent.fg)
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleSmall, color = c.text.primary)
            Text(body, style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
        }
    }
}

/** The E2EE Circle overview diagram: this phone ⇄ one shared key ⇄ your other devices. */
@Composable
private fun CircleOverview() {
    val c = UniSyncTheme.colors
    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = c.accent.subtleOnCanvas,
        borderColor = c.accent.border
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center
        ) {
            GlyphCircle(UniSyncIcons.Phone, tint = c.text.primary, size = 48.dp)
            HorizontalDivider(modifier = Modifier.weight(1f), color = c.accent.border, thickness = 2.dp)
            Box(
                modifier = Modifier
                    .size(40.dp)
                    .clip(CircleShape)
                    .background(c.accent.subtle),
                contentAlignment = Alignment.Center
            ) {
                Icon(UniSyncIcons.LocalOnly, null, tint = c.accent.fg, modifier = Modifier.size(20.dp))
            }
            HorizontalDivider(modifier = Modifier.weight(1f), color = c.accent.border, thickness = 2.dp)
            GlyphCircle(UniSyncIcons.Computer, tint = c.text.primary, size = 48.dp)
        }
        Text(
            text = "Your Device Circle",
            style = MaterialTheme.typography.titleSmall,
            color = c.text.primary,
            modifier = Modifier.padding(top = 12.dp)
        )
        Text(
            text = "Your paired devices sync with end-to-end encryption. Removing a device immediately revokes its access.",
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary
        )
    }
}

/**
 * 3-step onboarding `HorizontalPager` (DESIGN.md $10.6):
 * 1. Welcome & Encrypted Precision trust model (+ subtle v0.2.0 migration link)
 * 2. Device name, automatic capture preference, and live theme/accent picker
 * 3. Contextual Android 13+ notification rationale & Pair / Start Local CTAs
 */
@Composable
fun OnboardingScreen(
    prefs: UniSyncPrefsState,
    onStartLocal: () -> Unit,
    onPairDevice: () -> Unit,
    onTeams: () -> Unit,
    modifier: Modifier = Modifier,
    onOpenMigration: (() -> Unit)? = null
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val pagerState = rememberPagerState(pageCount = { 3 })
    var deviceNameDraft by remember { mutableStateOf(prefs.deviceName) }

    val needsNotifRuntime = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
    var notificationsGranted by remember {
        mutableStateOf(
            !needsNotifRuntime ||
                ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
        )
    }
    val permissionLauncher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        notificationsGranted = granted
    }

    BackHandler(enabled = pagerState.currentPage > 0) {
        scope.launch { pagerState.animateScrollToPage(pagerState.currentPage - 1) }
    }

    Surface(
        modifier = modifier.fillMaxSize(),
        color = c.surface.canvas,
        contentColor = c.text.primary
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .statusBarsPadding()
                .imePadding(),
            horizontalAlignment = Alignment.CenterHorizontally
        ) {
            // Endowed progress header: step 1 starts at 1/3 filled.
            Column(
                modifier = Modifier
                    .widthIn(max = 640.dp)
                    .fillMaxWidth()
                    .padding(horizontal = UniSyncSpacing.screen, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Text(
                        text = "Step ${pagerState.currentPage + 1} of 3",
                        style = UniSyncCaption,
                        color = c.text.secondary
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        repeat(3) { idx ->
                            Box(
                                modifier = Modifier
                                    .size(width = if (idx == pagerState.currentPage) 20.dp else 6.dp, height = 6.dp)
                                    .clip(CircleShape)
                                    .background(if (idx <= pagerState.currentPage) c.accent.solid else c.border.default)
                            )
                        }
                    }
                }
                LinearProgressIndicator(
                    progress = { (pagerState.currentPage + 1) / 3f },
                    color = c.accent.solid,
                    trackColor = c.surface.overlay,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(4.dp)
                        .clip(CircleShape)
                )
            }

            HorizontalPager(
                state = pagerState,
                modifier = Modifier
                    .weight(1f)
                    .widthIn(max = 640.dp)
                    .fillMaxWidth()
            ) { page ->
                when (page) {
                    0 -> WelcomeStep(onOpenMigration = onOpenMigration)
                    1 -> DeviceAndAppearanceStep(
                        deviceName = deviceNameDraft,
                        onDeviceNameChange = {
                            deviceNameDraft = it
                            if (it.isNotBlank()) prefs.updateDeviceName(it)
                        },
                        prefs = prefs
                    )
                    else -> ConnectAndNotifyStep(
                        needsNotifRuntime = needsNotifRuntime,
                        notificationsGranted = notificationsGranted,
                        onRequestNotifications = {
                            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                permissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                            }
                        }
                    )
                }
            }

            HorizontalDivider(color = c.border.subtle)
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(c.surface.base)
                    .navigationBarsPadding(),
                contentAlignment = Alignment.Center
            ) {
                Column(
                    modifier = Modifier
                        .widthIn(max = 640.dp)
                        .fillMaxWidth()
                        .padding(horizontal = UniSyncSpacing.screen, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    if (pagerState.currentPage < 2) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            if (pagerState.currentPage > 0) {
                                OutlinedButton(
                                    onClick = {
                                        scope.launch { pagerState.animateScrollToPage(pagerState.currentPage - 1) }
                                    },
                                    modifier = Modifier.heightIn(min = 48.dp),
                                    shape = CircleShape
                                ) {
                                    Text("Back", color = c.text.primary)
                                }
                            }
                            Button(
                                onClick = {
                                    if (deviceNameDraft.isNotBlank()) {
                                        prefs.updateDeviceName(deviceNameDraft)
                                    }
                                    scope.launch { pagerState.animateScrollToPage(pagerState.currentPage + 1) }
                                },
                                modifier = Modifier
                                    .weight(1f)
                                    .heightIn(min = 48.dp),
                                shape = CircleShape,
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = c.accent.solid,
                                    contentColor = c.accent.onSolid
                                )
                            ) {
                                Text(
                                    if (pagerState.currentPage == 0) "Get started" else "Continue",
                                    style = MaterialTheme.typography.labelLarge
                                )
                            }
                        }
                    } else {
                        Button(
                            onClick = {
                                if (deviceNameDraft.isNotBlank()) prefs.updateDeviceName(deviceNameDraft)
                                onPairDevice()
                            },
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp),
                            shape = CircleShape,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid
                            )
                        ) {
                            Text("Sync my own devices", style = MaterialTheme.typography.labelLarge)
                        }
                        OutlinedButton(
                            onClick = {
                                if (deviceNameDraft.isNotBlank()) prefs.updateDeviceName(deviceNameDraft)
                                onTeams()
                            },
                            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                            shape = CircleShape
                        ) {
                            Text("Join or create a team", style = MaterialTheme.typography.labelLarge)
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            OutlinedButton(
                                onClick = {
                                    scope.launch { pagerState.animateScrollToPage(1) }
                                },
                                modifier = Modifier.heightIn(min = 48.dp),
                                shape = CircleShape
                            ) {
                                Text("Back", color = c.text.primary)
                            }
                            OutlinedButton(
                                onClick = {
                                    if (deviceNameDraft.isNotBlank()) prefs.updateDeviceName(deviceNameDraft)
                                    onStartLocal()
                                },
                                modifier = Modifier
                                    .weight(1f)
                                    .heightIn(min = 48.dp),
                                shape = CircleShape
                            ) {
                                Text("Start local only", style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun WelcomeStep(onOpenMigration: (() -> Unit)?) {
    val c = UniSyncTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = UniSyncSpacing.screen, vertical = UniSyncSpacing.x4),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.x6)
    ) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
            Box(
                modifier = Modifier
                    .size(144.dp)
                    .background(
                        Brush.radialGradient(
                            listOf(c.accent.fg.copy(alpha = 0.22f), Color.Transparent)
                        ),
                        CircleShape
                    ),
                contentAlignment = Alignment.Center
            ) {
                UniSyncMark(size = 88.dp)
            }
            Spacer(Modifier.height(12.dp))
            Text(
                "Your clipboard, everywhere. Encrypted.",
                style = UniSyncDisplay,
                color = c.text.primary,
                textAlign = TextAlign.Center
            )
            Spacer(Modifier.height(8.dp))
            Text(
                "Copy on one device, paste on any other. Calm, sharp, free and open source.",
                style = MaterialTheme.typography.bodyMedium,
                color = c.text.secondary,
                textAlign = TextAlign.Center
            )
        }

        Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
            TrustRow(
                UniSyncIcons.E2eeOnline,
                "Encrypted end to end",
                "Only devices in your Circle can read your clips — never us, never a server."
            )
            TrustRow(
                UniSyncIcons.Privacy,
                "Sensitive items skipped",
                "Passwords and clips marked sensitive never leave this phone."
            )
            TrustRow(
                UniSyncIcons.LocalOnly,
                "Unpaired devices can’t connect",
                "Only devices you pair can join your Circle. Strangers get nothing."
            )
        }

        CircleOverview()

        if (onOpenMigration != null) {
            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                TextButton(
                    onClick = onOpenMigration,
                    modifier = Modifier.heightIn(min = 48.dp)
                ) {
                    Text(
                        "Restore from a backup?",
                        style = MaterialTheme.typography.labelLarge,
                        color = c.accent.fg
                    )
                }
            }
        }
    }
}

@Composable
private fun DeviceAndAppearanceStep(
    deviceName: String,
    onDeviceNameChange: (String) -> Unit,
    prefs: UniSyncPrefsState
) {
    val c = UniSyncTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = UniSyncSpacing.screen, vertical = UniSyncSpacing.x4),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.x6)
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("This device", style = MaterialTheme.typography.titleLarge, color = c.text.primary)
            Text(
                "Choose how this phone appears to your other devices and pick your theme.",
                style = MaterialTheme.typography.bodyMedium,
                color = c.text.secondary
            )
        }

        UniSyncCard(modifier = Modifier.fillMaxWidth()) {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                OutlinedTextField(
                    value = deviceName,
                    onValueChange = onDeviceNameChange,
                    label = { Text("Device name") },
                    singleLine = true,
                    shape = RoundedCornerShape(8.dp),
                    colors = uniSyncFieldColors(),
                    modifier = Modifier.fillMaxWidth()
                )
                SettingRow(
                    title = "Automatic clipboard sync",
                    subtitle = "Captures copies when Android permits and prepares incoming text for Paste.",
                    trailing = {
                        UniSyncSwitch(
                            checked = prefs.automaticClipboardSync,
                            onCheckedChange = prefs::updateAutomaticClipboardSync
                        )
                    }
                )
            }
        }

        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            SectionLabel("Appearance")
            SegmentedControl(
                options = ThemeMode.entries.toList(),
                selected = prefs.themeMode,
                label = { it.label },
                onSelect = prefs::updateThemeMode,
                icon = {
                    when (it) {
                        ThemeMode.SYSTEM -> UniSyncIcons.SystemTheme
                        ThemeMode.DARK -> UniSyncIcons.Dark
                        ThemeMode.LIGHT -> UniSyncIcons.Light
                    }
                },
                modifier = Modifier.fillMaxWidth()
            )
            AccentPicker(selected = prefs.accent, onSelect = prefs::updateAccent)
        }
    }
}

@Composable
private fun ConnectAndNotifyStep(
    needsNotifRuntime: Boolean,
    notificationsGranted: Boolean,
    onRequestNotifications: () -> Unit
) {
    val c = UniSyncTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(horizontal = UniSyncSpacing.screen, vertical = UniSyncSpacing.x4),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.x6)
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text("Ready to connect", style = MaterialTheme.typography.titleLarge, color = c.text.primary)
            Text(
                "Sync clipboard history with devices you own. Choose Teams to share only selected items with other people.",
                style = MaterialTheme.typography.bodyMedium,
                color = c.text.secondary
            )
        }

        if (needsNotifRuntime) {
            UniSyncCard(
                modifier = Modifier.fillMaxWidth(),
                borderColor = if (notificationsGranted) c.border.subtle else c.accent.border
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    GlyphCircle(UniSyncIcons.Notifications, tint = c.accent.fg)
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            "Background sync notifications",
                            style = MaterialTheme.typography.titleSmall,
                            color = c.text.primary
                        )
                        Text(
                            "Android requires one quiet notification to keep encrypted sync running in the background and alert you to pairing or file requests.",
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.secondary
                        )
                    }
                }
                Spacer(Modifier.height(12.dp))
                if (notificationsGranted) {
                    UniSyncPill("Notifications allowed", style = PillStyle.SUCCESS, icon = UniSyncIcons.CheckCircle)
                } else {
                    OutlinedButton(
                        onClick = onRequestNotifications,
                        shape = CircleShape,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp)
                    ) {
                        Text("Allow notifications", color = c.accent.fg)
                    }
                }
            }
        }

        UniSyncCard(modifier = Modifier.fillMaxWidth()) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                TrustRow(
                    UniSyncIcons.QrScanner,
                    "Scan QR or enter a 6-digit PIN",
                    "End-to-end encrypted pairing — no accounts or cloud sign-in."
                )
                TrustRow(
                    UniSyncIcons.LocalOnly,
                    "Start local only anytime",
                    "The status chip reads “Local only” until you pair another device."
                )
            }
        }
    }
}
