package org.unisync.android.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

// OTP copy and reveal require the dedicated card's privacy controls.
internal fun quickShelfPreviews(pinnedItems: List<PasteItem>): List<PasteItem> =
    pinnedItems.filterNot { it.isOtp }

/**
 * PRO-86 Wave 2 — pull-up Quick Shelf, opened from the floating dock handle.
 * Pinned clips up top, then Copied Stack, Team Inbox and the Spaces switcher,
 * plus the destinations the old "Teams" junk-drawer tab used to hold.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun QuickShelfSheet(
    pinnedItems: List<PasteItem>,
    summary: WorkspaceSummary,
    actions: ClipActions,
    onOpenPage: (WorkspacePage) -> Unit,
    onOpenCircle: () -> Unit,
    onDismiss: () -> Unit
) {
    val c = UniSyncTheme.colors
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = c.surface.floating,
        contentColor = c.text.primary
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = UniSyncSpacing.screen)
                .padding(bottom = 32.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                "Quick Shelf",
                Modifier.asHeading(),
                style = MaterialTheme.typography.titleLarge,
                color = c.text.primary
            )
            val previews = quickShelfPreviews(pinnedItems)
            if (previews.isNotEmpty()) {
                LazyRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    contentPadding = PaddingValues(vertical = 2.dp)
                ) {
                    items(previews, key = { it.id }) { item ->
                        UniSyncCard(
                            modifier = Modifier.width(180.dp).heightIn(min = 72.dp),
                            contentPadding = PaddingValues(10.dp),
                            onClick = {
                                actions.copy(item)
                                onDismiss()
                            }
                        ) {
                            Icon(
                                UniSyncIcons.Pin,
                                contentDescription = null,
                                tint = c.accent.fg,
                                modifier = Modifier.size(14.dp)
                            )
                            Text(
                                item.previewText.ifBlank { item.kind().label },
                                style = MaterialTheme.typography.bodySmall,
                                color = c.text.primary,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                    }
                }
            }
            UniSyncCard(modifier = Modifier.fillMaxWidth(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp)) {
                SettingRow(
                    title = "Copied Stack",
                    subtitle = "Queue clips to paste in sequence",
                    onClick = { onOpenPage(WorkspacePage.STACK) }
                )
                SettingsDivider()
                SettingRow(
                    title = "Team Inbox",
                    subtitle = if (summary.inbox > 0) {
                        "Offers and unread deliveries · ${summary.inbox}"
                    } else {
                        "Review offers separately from your clipboard"
                    },
                    onClick = { onOpenPage(WorkspacePage.INBOX) },
                    trailing = if (summary.inbox > 0) {
                        { UniSyncPill(summary.inbox.toString(), uppercase = false) }
                    } else null
                )
                SettingsDivider()
                SettingRow(
                    title = "Spaces",
                    subtitle = summary.space ?: "Separate personal and work clips",
                    onClick = { onOpenPage(WorkspacePage.SPACES) }
                )
            }
            UniSyncCard(modifier = Modifier.fillMaxWidth(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp)) {
                SettingRow(
                    title = "Teams & members",
                    subtitle = if (summary.requests > 0) {
                        "Join requests · ${summary.requests}"
                    } else {
                        "Create or join a team and manage access"
                    },
                    onClick = { onOpenPage(WorkspacePage.MEMBERS) }
                )
                SettingsDivider()
                SettingRow(
                    title = "Send to Team",
                    subtitle = "Send together or use Split & Route",
                    onClick = { onOpenPage(WorkspacePage.DISPATCH) }
                )
                SettingsDivider()
                SettingRow(
                    title = "Devices & Circle",
                    subtitle = "Pair and manage your own devices",
                    onClick = onOpenCircle
                )
            }
        }
    }
}
