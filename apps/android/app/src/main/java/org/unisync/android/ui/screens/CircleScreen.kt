package org.unisync.android.ui.screens

import android.animation.ValueAnimator
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.TransportBadge
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.copyPlainText
import org.unisync.android.ui.state.lookupLine
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.state.tier
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

/** Nearby discovery, signed Circle members and pairing tools. */
@Composable
fun CircleScreen(
    status: EngineStatus?,
    actions: ClipActions,
    active: Boolean,
    modifier: Modifier = Modifier
) {
    val scope = rememberCoroutineScope()
    var requesting by remember { mutableStateOf(false) }
    val shownNearby = remember { mutableSetOf<String>() }
    val nearby = status?.nearby.orEmpty()
    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = 32.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        item(key = "nearby-heading") {
            Text("Nearby on this network", style = MaterialTheme.typography.titleMedium)
        }
        if (nearby.isEmpty()) {
            item {
                Text(
                    "No nearby devices found yet.",
                    color = UniSyncTheme.colors.text.secondary,
                    style = MaterialTheme.typography.bodySmall
                )
            }
        }
        items(nearby, key = { "nearby-${it.deviceId}" }) { peer ->
            val arrival = remember { Animatable(1f) }
            LaunchedEffect(active) {
                if (active && shownNearby.add(peer.deviceId) && ValueAnimator.areAnimatorsEnabled()) {
                    arrival.snapTo(0.65f)
                    arrival.animateTo(1f, tween(180))
                } else {
                    arrival.snapTo(1f)
                }
            }
            Row(
                modifier = Modifier.fillMaxWidth().graphicsLayer { alpha = arrival.value },
                verticalAlignment = Alignment.CenterVertically
            ) {
                Column(Modifier.weight(1f)) {
                    Text(peer.name)
                    Text(platformLabel(peer.platform), style = MaterialTheme.typography.bodySmall)
                }
                TextButton(enabled = !requesting && status?.nearbyPairing == null, onClick = {
                    requesting = true
                    scope.launch {
                        val result = withContext(Dispatchers.IO) {
                            runCatching { UniSyncBridge.requestNearbyPairing(peer.deviceId) }.getOrNull()
                        }
                        requesting = false
                        actions.message(
                            if (result?.optBoolean("ok") == true) "Device paired"
                            else result?.optString("error") ?: "Pairing request failed"
                        )
                    }
                }) { Text("Pair") }
            }
        }
        status?.nearbyPairing?.takeUnless { it.incoming }?.let { prompt ->
            item {
                Text("Waiting for ${prompt.deviceName}. Match this code on both devices · ${prompt.code}")
            }
        }
        item { CircleHeaderCard(status, actions) }
        item { DevicesSection(status, actions) }
        item(key = "add-device") { AddDeviceCard(status, actions, active = active) }
        item { JoinCircleCard(actions) }
    }
}

@Composable
private fun CircleHeaderCard(status: EngineStatus?, actions: ClipActions) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    UniSyncCard(
        containerColor = c.accent.subtleOnCanvas,
        borderColor = c.accent.border,
        modifier = Modifier.fillMaxWidth()
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(UniSyncIcons.E2eeOnline, null, tint = c.accent.fg, modifier = Modifier.size(20.dp))
            Text(
                "Signed Device Circle",
                style = MaterialTheme.typography.titleSmall,
                color = c.text.primary,
                modifier = Modifier.weight(1f)
            )
            UniSyncPill("Epoch ${status?.circleEpoch ?: 0}", style = PillStyle.ACCENT)
        }
        Text(
            text = "Every device in your Circle holds the same end-to-end key. Nobody else can read your clips.",
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary,
            modifier = Modifier.padding(top = 8.dp)
        )
        val circleId = status?.circleId.orEmpty()
        if (circleId.isNotEmpty()) {
            Text(
                text = "Circle ${circleId.take(12)}",
                style = UniSyncCaption,
                fontFamily = FontFamily.Monospace,
                color = c.text.tertiary,
                modifier = Modifier.padding(top = 8.dp)
            )
        }
        val addr = status?.quicAddr.orEmpty()
        if (addr.isNotEmpty()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    text = "QUIC $addr",
                    style = UniSyncCaption,
                    fontFamily = FontFamily.Monospace,
                    color = c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                UniSyncIconButton(UniSyncIcons.Copy, "Copy listen address", onClick = {
                    copyPlainText(context, "UniSync address", addr)
                    actions.message("Address copied")
                })
            }
        }
    }
}

@Composable
private fun DevicesSection(status: EngineStatus?, actions: ClipActions) {
    val c = UniSyncTheme.colors
    val peers = status?.peers.orEmpty()
    // Self first, then online (by tier), then offline.
    val ordered = peers.sortedWith(
        compareByDescending<PeerInfo> { it.isSelf }
            .thenByDescending { it.connected }
            .thenBy { it.tier().ordinal }
    )
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Your devices", style = MaterialTheme.typography.titleMedium, color = c.text.primary)
        if (ordered.isEmpty()) {
            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                Text(
                    "Only this phone for now. Add a device below to start syncing — the chip stays “Local only” until then.",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary
                )
            }
        } else {
            UniSyncCard(modifier = Modifier.fillMaxWidth(), contentPadding = PaddingValues(vertical = 4.dp)) {
                ordered.forEachIndexed { index, peer ->
                    if (index > 0) HorizontalDivider(color = c.border.subtle, modifier = Modifier.padding(horizontal = 12.dp))
                    DeviceRow(peer, actions)
                }
            }
        }
    }
}

@Composable
private fun DeviceRow(peer: PeerInfo, actions: ClipActions) {
    val c = UniSyncTheme.colors
    val scope = rememberCoroutineScope()
    var menuOpen by remember { mutableStateOf(false) }
    var confirmRevoke by remember { mutableStateOf(false) }
    val name = peer.deviceName.ifBlank { "Unnamed device" }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(start = 12.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Box(
            modifier = Modifier
                .size(32.dp)
                .clip(RoundedCornerShape(8.dp))
                .background(c.surface.overlay),
            contentAlignment = Alignment.Center
        ) {
            val p = platformLabel(peer.platform)
            Icon(
                if (p == "Android" || p == "iOS") UniSyncIcons.Phone else UniSyncIcons.Computer,
                contentDescription = p,
                tint = c.text.secondary,
                modifier = Modifier.size(18.dp)
            )
        }
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(
                    name,
                    style = MaterialTheme.typography.labelLarge,
                    color = c.text.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f, fill = false)
                )
                if (peer.isSelf) UniSyncPill("This device", style = PillStyle.ACCENT)
            }
            Text(
                text = platformLabel(peer.platform) + when {
                    peer.isSelf -> " · this phone"
                    peer.connected -> " · connected"
                    peer.seenOnLan -> " · seen on LAN"
                    else -> " · not connected"
                },
                style = UniSyncCaption,
                color = c.text.tertiary
            )
            if (!peer.isSelf) {
                Text(
                    text = peer.lookupLine(),
                    style = UniSyncCaption,
                    color = c.text.tertiary,
                    maxLines = 3
                )
            }
        }
        if (!peer.isSelf) {
            TransportBadge(peer.tier())
            Box {
                UniSyncIconButton(UniSyncIcons.More, "More actions for $name", onClick = { menuOpen = true })
                DropdownMenu(
                    expanded = menuOpen,
                    onDismissRequest = { menuOpen = false },
                    modifier = Modifier.background(c.surface.floating)
                ) {
                    DropdownMenuItem(
                        text = { Text("Revoke…", color = c.status.danger.fg) },
                        onClick = {
                            menuOpen = false
                            confirmRevoke = true
                        }
                    )
                }
            }
        }
    }

    if (confirmRevoke) {
        AlertDialog(
            onDismissRequest = { confirmRevoke = false },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            shape = RoundedCornerShape(16.dp),
            title = { Text("Revoke $name?") },
            text = { Text("$name will be removed and the circle key rotated. It can no longer read new items.") },
            confirmButton = {
                Button(
                    onClick = {
                        confirmRevoke = false
                        scope.launch(Dispatchers.IO) {
                            val ok = runCatching { UniSyncBridge.revokeDevice(peer.deviceId).optBoolean("ok", true) }
                                .getOrDefault(false)
                            actions.message(if (ok) "$name revoked" else "Couldn't revoke $name")
                        }
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = c.status.danger.solid,
                        contentColor = c.status.danger.onSolid
                    )
                ) { Text("Revoke device") }
            },
            dismissButton = { TextButton(onClick = { confirmRevoke = false }) { Text("Cancel") } }
        )
    }
}
