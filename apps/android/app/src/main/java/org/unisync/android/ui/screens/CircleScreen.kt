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
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.NearbyPairingPrompt
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.LocalDockInset
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.TransportBadge
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.state.tier
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncPin
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

/** Nearby discovery, signed Circle members and pairing tools. */
@Composable
fun CircleScreen(
    status: EngineStatus?,
    actions: ClipActions,
    active: Boolean,
    modifier: Modifier = Modifier,
    listState: LazyListState = rememberLazyListState(),
    openScanner: Boolean = false,
    onScannerOpened: () -> Unit = {},
    onJoinTeam: () -> Unit = {},
    onBack: (() -> Unit)? = null
) {
    val scope = rememberCoroutineScope()
    var requesting by remember { mutableStateOf(false) }
    var pairingFromQr by remember { mutableStateOf(false) }
    val join = remember { JoinCircleDraft() }
    var showPin by rememberSaveable { mutableStateOf(false) }
    var showScanner by rememberSaveable { mutableStateOf(false) }
    // Coming back to this tab must not start the camera.
    LaunchedEffect(active) { if (!active) showScanner = false }
    LaunchedEffect(openScanner, active) {
        if (openScanner && active) {
            showScanner = true
            onScannerOpened()
        }
    }
    val shownNearby = remember { mutableSetOf<String>() }
    val nearby = status?.nearby.orEmpty()
    LaunchedEffect(pairingFromQr) {
        if (pairingFromQr) listState.scrollToItem(0)
    }
    // The link is a secret, so it stays out of saved instance state.
    var scanned by remember { mutableStateOf<Pair<String, JoinReview>?>(null) }

    fun reviewScan(uri: String) {
        scope.launch {
            reviewJoin(link = uri).fold(
                onSuccess = { scanned = uri to it },
                onFailure = {
                    actions.rejectFeedback()
                    actions.message(it.message ?: "Couldn't read that QR code.")
                }
            )
        }
    }

    scanned?.let { (uri, review) ->
        JoinConfirmationDialog(
            review = review,
            onCancel = { scanned = null },
            onJoin = {
                scanned = null
                pairingFromQr = true
                scope.launch {
                    val res = withContext(Dispatchers.IO) {
                        runCatching { UniSyncBridge.joinWithQr(uri, review.leavesCircle, review.circle) }.getOrNull()
                    }
                    pairingFromQr = false
                    if (res?.optBoolean("ok", false) == true) {
                        actions.confirmFeedback()
                        val name = res.optJSONObject("data")?.optString("peer_name").orEmpty()
                        actions.message(if (name.isBlank()) "Device paired" else "Paired with $name")
                    } else {
                        actions.rejectFeedback()
                        actions.message(
                            res?.optString("error")?.takeIf { it.isNotBlank() && it != "null" }
                                ?: "Couldn't pair with that QR code."
                        )
                        if (circleChanged(res)) reviewScan(uri)
                    }
                }
            }
        )
    }

    if (showScanner) {
        QrScannerScreen(
            onScanned = { scannedUri ->
                showScanner = false
                reviewScan(scannedUri)
            },
            onDismiss = { showScanner = false },
            modifier = modifier
        )
        return
    }

    LazyColumn(
        state = listState,
        modifier = modifier
            .fillMaxSize()
            .imePadding(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = LocalDockInset.current + 20.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        if (pairingFromQr) {
            item(key = "pairing-from-qr") {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics(mergeDescendants = true) { liveRegion = LiveRegionMode.Polite },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                    Text("Approve this phone on the other device…", style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
        if (onBack != null) item(key = "back") {
            TextButton(onClick = onBack, modifier = Modifier.heightIn(min = 48.dp)) { Text("Back") }
        }
        item(key = "nearby-heading") {
            Text("Only pair devices you own")
            TextButton(onClick = onJoinTeam, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("Join a team")
            }
            Text("Nearby on this network", Modifier.asHeading(), style = MaterialTheme.typography.titleMedium)
        }
        if (nearby.isEmpty()) {
            item(key = "nearby-empty") {
                Column {
                    Text(
                        "Open UniSync on the other device and check that both devices are on the same Wi-Fi.",
                        color = UniSyncTheme.colors.text.secondary,
                        style = MaterialTheme.typography.bodyMedium
                    )
                    TextButton(onClick = { showScanner = true }, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text("Scan QR code")
                    }
                    if (showPin) {
                        JoinCircleCard(actions = actions, draft = join, onOpenScanner = null)
                    } else {
                        TextButton(onClick = { showPin = true }, modifier = Modifier.heightIn(min = 48.dp)) {
                            Text("Enter a PIN")
                        }
                    }
                }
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
                modifier = Modifier
                    .fillMaxWidth()
                    .graphicsLayer { alpha = arrival.value },
                verticalAlignment = Alignment.CenterVertically
            ) {
                Column(Modifier.weight(1f)) {
                    Text(peer.name, style = MaterialTheme.typography.bodyLarge)
                    Text(
                        platformLabel(peer.platform),
                        style = MaterialTheme.typography.bodySmall,
                        color = UniSyncTheme.colors.text.secondary
                    )
                }
                TextButton(
                    enabled = !requesting && status?.nearbyPairing == null,
                    modifier = Modifier.heightIn(min = 48.dp),
                    onClick = {
                        requesting = true
                        scope.launch {
                            val result = withContext(Dispatchers.IO) {
                                runCatching { UniSyncBridge.requestNearbyPairing(peer.deviceId) }.getOrNull()
                            }
                            requesting = false
                            val ok = result?.optBoolean("ok") == true
                            if (ok) actions.confirmFeedback() else actions.rejectFeedback()
                            actions.message(
                                if (ok) "Device paired"
                                else result?.optString("error")?.takeIf { it.isNotBlank() && it != "null" }
                                    ?: "Pairing request failed"
                            )
                        }
                    }
                ) { Text("Pair") }
            }
        }
        status?.nearbyPairing?.takeUnless { it.incoming }?.let { prompt ->
            item(key = "outgoing-pairing-${prompt.requestId}") {
                OutgoingNearbyPairingCard(prompt = prompt, actions = actions)
            }
        }
        item(key = "circle-header") { CircleHeaderCard() }
        item(key = "devices") { DevicesSection(status, actions) }
        item(key = "add-device") { AddDeviceCard(status, actions, active = active) }
        if (nearby.isNotEmpty() || !showPin) item(key = "join-circle") {
            JoinCircleCard(actions = actions, draft = join, onOpenScanner = { showScanner = true })
        }
    }
}

@Composable
private fun OutgoingNearbyPairingCard(prompt: NearbyPairingPrompt, actions: ClipActions) {
    val c = UniSyncTheme.colors
    val scope = rememberCoroutineScope()
    var cancelling by remember(prompt.requestId) { mutableStateOf(false) }
    var approving by remember(prompt.requestId) { mutableStateOf(false) }

    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = c.accent.subtleOnCanvas,
        borderColor = c.accent.border
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            CircularProgressIndicator(
                modifier = Modifier.size(18.dp),
                strokeWidth = 2.dp,
                color = c.accent.fg
            )
            Column(Modifier.weight(1f)) {
                Text(
                    "Waiting for ${prompt.deviceName}",
                    style = MaterialTheme.typography.titleSmall,
                    color = c.text.primary
                )
                Text(
                    "${platformLabel(prompt.platform)} · " +
                        if (prompt.approved) "Now approve on the other device" else "Check that both devices show the same code",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary
                )
            }
        }
        Box(
            modifier = Modifier
                .padding(top = 12.dp)
                .fillMaxWidth()
                .clip(RoundedCornerShape(8.dp))
                .background(c.surface.sunken)
                .padding(vertical = 12.dp),
            contentAlignment = Alignment.Center
        ) {
            Text(
                text = prompt.code,
                style = UniSyncPin.copy(fontSize = 24.sp),
                color = c.text.primary
            )
        }
        Spacer(Modifier.size(8.dp))
        if (!prompt.approved) {
            Button(
                enabled = !approving && !cancelling,
                shape = CircleShape,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
                onClick = {
                    approving = true
                    scope.launch {
                        val res = withContext(Dispatchers.IO) {
                            runCatching { UniSyncBridge.respondToNearbyPairing(prompt.requestId, approve = true) }.getOrNull()
                        }
                        if (res?.optBoolean("ok") != true) {
                            approving = false
                            actions.rejectFeedback()
                            actions.message("Pairing request expired")
                        }
                    }
                }
            ) {
                Text("The codes match")
            }
            Spacer(Modifier.size(8.dp))
        }
        OutlinedButton(
            enabled = !cancelling,
            shape = CircleShape,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp),
            onClick = {
                cancelling = true
                scope.launch {
                    val result = withContext(Dispatchers.IO) {
                        runCatching { UniSyncBridge.respondToNearbyPairing(prompt.requestId, approve = false) }
                    }.getOrNull()
                    cancelling = false
                    if (result?.optBoolean("ok") == true) {
                        actions.message("Pairing request cancelled")
                    } else {
                        actions.rejectFeedback()
                        actions.message("Couldn't cancel. Decline it on ${prompt.deviceName}.")
                    }
                }
            }
        ) {
            Text(if (cancelling) "Cancelling…" else "Cancel request", color = c.text.primary)
        }
    }
}

@Composable
private fun CircleHeaderCard() {
    val c = UniSyncTheme.colors
    UniSyncCard(
        containerColor = c.accent.subtleOnCanvas,
        borderColor = c.accent.border,
        modifier = Modifier.fillMaxWidth()
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(UniSyncIcons.E2eeOnline, null, tint = c.accent.fg, modifier = Modifier.size(20.dp))
            Text(
                "Devices",
                style = MaterialTheme.typography.titleSmall,
                color = c.text.primary,
                modifier = Modifier.weight(1f)
            )
        }
        Text(
            text = "Your paired devices sync your clipboard with end-to-end encryption.",
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary,
            modifier = Modifier.padding(top = 8.dp)
        )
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
                    peer.seenOnLan -> " · nearby"
                    else -> " · offline"
                },
                style = UniSyncCaption,
                color = c.text.tertiary
            )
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
            text = { Text("$name will lose access to future clipboard sync. You can pair it again later.") },
            confirmButton = {
                Button(
                    onClick = {
                        confirmRevoke = false
                        scope.launch {
                            val ok = withContext(Dispatchers.IO) {
                                runCatching { UniSyncBridge.revokeDevice(peer.deviceId).optBoolean("ok", false) }
                                    .getOrDefault(false)
                            }
                            if (ok) actions.confirmFeedback() else actions.rejectFeedback()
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
