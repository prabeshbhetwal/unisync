package org.unisync.android.ui

import android.content.SharedPreferences
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import org.unisync.android.BuildConfig
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncTheme

internal data class UpgradeTip(val id: String, val changedIn: String, val title: String, val instruction: String)

// Keep one entry per Android feature, dated to its last change in behaviour.
internal val androidTips = listOf(
    UpgradeTip(
        "mobile-workspace", "0.11.0", "Teams and clipboard tools",
        "Open Teams to join a room, review offers, or send clips with Split & Route. Spaces, Quick Shelf and Copied Stack are there too. Capture methods moved to Settings."
    ),
    UpgradeTip(
        "attachment-limit", "0.9.0", "Choose an automatic download limit",
        "In Settings → Clipboard downloads, choose text and attachments. Turn on the size limit to set a maximum, or turn it off for unlimited downloads."
    )
)

private data class Release(val major: Long, val minor: Long, val patch: Long) : Comparable<Release> {
    override fun compareTo(other: Release) = compareValuesBy(this, other, Release::major, Release::minor, Release::patch)
}

private fun release(value: String): Release? {
    val parts = value.split('.')
    if (parts.size != 3) return null
    val (major, minor, patch) = parts.map { it.toLongOrNull()?.takeIf { n -> n >= 0L } ?: return null }
    return Release(major, minor, patch)
}

internal fun takeUpgradeTips(
    prefs: SharedPreferences,
    installed: String,
    tips: List<UpgradeTip> = androidTips
): List<UpgradeTip> {
    val current = release(installed) ?: return emptyList()
    // A completed profile without a record predates the guide.
    val seen = release(prefs.getString(UniSyncPrefs.KEY_GUIDE_VERSION, null) ?: "0.8.0")
    if (seen != null && current <= seen) return emptyList()
    prefs.edit().putString(UniSyncPrefs.KEY_GUIDE_VERSION, installed).apply()
    if (seen == null) return emptyList()
    return tips.filter { tip ->
        val changed = release(tip.changedIn) ?: return@filter false
        changed > seen && changed <= current
    }
}

@Composable
internal fun UpgradeGuide(blocked: Boolean, onOpenSettings: () -> Unit) {
    val context = LocalContext.current
    val colors = UniSyncTheme.colors
    // Preserve the visible sheet across rotation without replaying it on a new launch.
    var ids by rememberSaveable { mutableStateOf(emptyList<String>()) }
    // Keep the saved selection alive while pairing or another dialog takes priority.
    if (blocked) return
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        if (ids.isEmpty()) {
            ids = takeUpgradeTips(UniSyncPrefs.prefs(context), BuildConfig.VERSION_NAME).map { it.id }
        }
    }
    val tips = androidTips.filter { it.id in ids }
    if (tips.isEmpty()) return

    AlertDialog(
        onDismissRequest = { ids = emptyList() },
        containerColor = colors.surface.floating,
        titleContentColor = colors.text.primary,
        textContentColor = colors.text.secondary,
        title = { Text("What’s new in UniSync") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                tips.forEach {
                    Text(it.title, style = MaterialTheme.typography.titleSmall, color = colors.text.primary)
                    Text(it.instruction)
                }
            }
        },
        confirmButton = { TextButton(onClick = { ids = emptyList() }) { Text("Done") } },
        dismissButton = {
            if ("attachment-limit" in ids) {
                TextButton(onClick = { ids = emptyList(); onOpenSettings() }) { Text("Open Settings") }
            }
        }
    )
}
