package org.unisync.android.ui.screens

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.theme.LocalUniSyncColors

/** One person, device or "everyone" choice. The whole row toggles and is read out with its state. */
@Composable
internal fun ShareCheckRow(
    label: String,
    checked: Boolean,
    enabled: Boolean,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
    detail: String? = null,
    detailColor: Color = LocalUniSyncColors.current.text.secondary,
    emphasised: Boolean = false
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier
            .fillMaxWidth()
            .toggleable(value = checked, enabled = enabled, role = Role.Checkbox, onValueChange = { onToggle() })
            .heightIn(min = 48.dp)
            .padding(vertical = 4.dp)
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(
                label,
                style = if (emphasised) MaterialTheme.typography.titleSmall else MaterialTheme.typography.bodyLarge,
                fontWeight = if (emphasised) FontWeight.SemiBold else null
            )
            if (detail != null) {
                Text(detail, style = MaterialTheme.typography.bodySmall, color = detailColor)
            }
        }
        Checkbox(checked = checked, onCheckedChange = null, enabled = enabled, colors = CheckboxDefaults.colors(uncheckedColor = LocalUniSyncColors.current.border.control))
    }
}

/** One team with its member list directly beneath, headed by a "Whole team" choice. */
@Composable
internal fun TeamShareRow(
    roster: TeamRoster,
    selfUserId: String?,
    selection: TeamShareSelection,
    expanded: Boolean,
    enabled: Boolean,
    onToggleExpanded: () -> Unit,
    onToggleWholeTeam: () -> Unit,
    onToggleMember: (String) -> Unit
) {
    val colors = LocalUniSyncColors.current
    val members = TeamDispatchLogic.nonSelfMembers(roster, selfUserId)
    val receiverIds = ShareSheetLogic.receivers(roster, selfUserId).map { it.id }
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = enabled, role = Role.Button, onClick = onToggleExpanded)
                .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" }
                .heightIn(min = 48.dp)
                .padding(vertical = 6.dp)
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(roster.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                Text(
                    when {
                        members.isNotEmpty() && receiverIds.isEmpty() -> "Nobody in this team can receive yet"
                        selection.allMembers -> "Whole team"
                        selection.userIds.isNotEmpty() -> "${selection.userIds.size} selected"
                        else -> "${members.size} members"
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = if (selection.isEmpty) colors.text.secondary else colors.accent.fg
                )
            }
            Icon(
                imageVector = UniSyncIcons.Expand,
                contentDescription = null,
                tint = colors.text.secondary,
                modifier = Modifier.rotate(if (expanded) 180f else 0f)
            )
        }
        if (expanded) {
            val indent = Modifier.padding(start = 12.dp)
            ShareCheckRow("Whole team", selection.allMembers, enabled, onToggleWholeTeam, indent, emphasised = true)
            members.forEach { member ->
                ShareCheckRow(
                    label = member.name,
                    checked = member.id in receiverIds && (selection.allMembers || member.id in selection.userIds),
                    enabled = enabled && member.id in receiverIds,
                    onToggle = { onToggleMember(member.id) },
                    modifier = indent,
                    detail = if (member.devices.isEmpty()) "No devices, so can't receive" else "${member.devices.count { it.online }} of ${member.devices.size} devices online"
                )
            }
        }
    }
}
