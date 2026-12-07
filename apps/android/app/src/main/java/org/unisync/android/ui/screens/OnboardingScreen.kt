package org.unisync.android.ui.screens

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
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
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import org.unisync.android.ui.components.AccentPicker
import org.unisync.android.ui.components.GlyphCircle
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncMark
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
            text = "Your Signed Device Circle",
            style = MaterialTheme.typography.titleSmall,
            color = c.text.primary,
            modifier = Modifier.padding(top = 12.dp)
        )
        Text(
            text = "This phone and your Mac, Windows or Linux devices share one end-to-end key. " +
                "Revoke a device and the key rotates.",
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary
        )
    }
}

/**
 * First-run onboarding: Linked Clipboards hero, "Encrypted Precision" value prop,
 * Circle overview, live appearance picker and the Start Local / Pair Device CTAs.
 */
@Composable
fun OnboardingScreen(
    prefs: UniSyncPrefsState,
    onStartLocal: () -> Unit,
    onPairDevice: () -> Unit,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    var pending by remember { mutableStateOf<(() -> Unit)?>(null) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        pending?.invoke()
        pending = null
    }

    fun proceed(action: () -> Unit) {
        val needsPermission = Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        if (needsPermission) {
            pending = action
            permission.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            action()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(c.surface.canvas)
            .statusBarsPadding()
    ) {
        Column(
            modifier = Modifier
                .weight(1f)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = UniSyncSpacing.screen, vertical = UniSyncSpacing.x6),
            verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.x6)
        ) {
            // Hero — the only place besides the mark where the brand gradient appears.
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                Box(
                    modifier = Modifier
                        .size(160.dp)
                        .background(
                            Brush.radialGradient(
                                listOf(c.brand.via.copy(alpha = 0.30f), Color.Transparent)
                            ),
                            CircleShape
                        ),
                    contentAlignment = Alignment.Center
                ) {
                    UniSyncMark(size = 96.dp)
                }
                Spacer(Modifier.height(16.dp))
                Text(
                    "Your clipboard, everywhere. Encrypted.",
                    style = UniSyncDisplay,
                    color = c.text.primary,
                    textAlign = TextAlign.Center
                )
                Spacer(Modifier.height(8.dp))
                Text(
                    "Encrypted Precision: calm, sharp and unmistakably private. " +
                        "Copy on one device, paste on any other — free and open source.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = c.text.secondary,
                    textAlign = TextAlign.Center
                )
            }

            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                TrustRow(UniSyncIcons.E2eeOnline, "Encrypted end to end", "Only devices in your Circle can read your clips — not us, not a server.")
                TrustRow(UniSyncIcons.Privacy, "Sensitive items skipped", "Passwords and items marked sensitive never leave this phone.")
                TrustRow(UniSyncIcons.LocalOnly, "Unpaired devices can’t connect", "Every device is signed into your Circle. Strangers get nothing.")
            }

            CircleOverview()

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

        HorizontalDivider(color = c.border.subtle)
        Column(
            modifier = Modifier
                .background(c.surface.base)
                .navigationBarsPadding()
                .padding(horizontal = UniSyncSpacing.screen, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Button(
                onClick = { proceed(onPairDevice) },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(48.dp),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(containerColor = c.accent.solid, contentColor = c.accent.onSolid)
            ) { Text("Pair a device", style = MaterialTheme.typography.labelLarge) }
            OutlinedButton(
                onClick = { proceed(onStartLocal) },
                modifier = Modifier
                    .fillMaxWidth()
                    .height(48.dp),
                shape = CircleShape
            ) { Text("Start local only", style = MaterialTheme.typography.labelLarge, color = c.text.primary) }
            Text(
                "UniSync shows one quiet notification to keep sync alive. You can pair a device any time from the Circle tab.",
                style = UniSyncCaption,
                color = c.text.tertiary,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth()
            )
        }
    }
}
