package org.unisync.android.ui.screens

import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.PinDisplay
import org.unisync.android.ui.components.PinInput
import org.unisync.android.ui.components.QrCodeCard
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.copyPlainText
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncTheme

private const val DEFAULT_QR_TTL_SECS = 180

private enum class AddMode(val label: String) { QR("QR code"), PIN("6-digit PIN") }

// A PIN session disarms before another PIN session or QR request can issue an offer.
private val pairingOffers = Mutex()

private fun JSONObject.errorText(fallback: String): String =
    optString("error").takeIf { it.isNotBlank() && it != "null" } ?: fallback

private fun JSONObject.nonBlankString(key: String): String? =
    optString(key).takeIf { it.isNotBlank() && it != "null" }

private fun formatCountdown(seconds: Int): String {
    val clamped = seconds.coerceAtLeast(0)
    val mins = clamped / 60
    val secs = clamped % 60
    return "$mins:${secs.toString().padStart(2, '0')}"
}

private data class PinOffer(
    val pin: String,
    val expiresAtMs: Long,
    val listenAddress: String?,
    val deviceId: String?
)

@Composable
private fun PrimaryPillButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    busy: Boolean = false
) {
    val c = UniSyncTheme.colors
    Button(
        onClick = onClick,
        enabled = enabled && !busy,
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp),
        shape = CircleShape,
        colors = ButtonDefaults.buttonColors(
            containerColor = c.accent.solid,
            contentColor = c.accent.onSolid
        )
    ) {
        if (busy) {
            CircularProgressIndicator(
                modifier = Modifier.size(18.dp),
                strokeWidth = 2.dp,
                color = c.accent.onSolid
            )
            Spacer(Modifier.size(8.dp))
        }
        Text(text)
    }
}

/** Add device: generate a SPAKE2 6-digit PIN or a `unisync://pair/v1/…` QR link with live expiry countdown. */
@Composable
internal fun AddDeviceCard(status: EngineStatus?, actions: ClipActions, active: Boolean) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var mode by rememberSaveable { mutableStateOf(AddMode.QR) }
    var qrUri by remember { mutableStateOf<String?>(null) }
    var qrExpiresAtMs by remember { mutableLongStateOf(0L) }
    var qrTotalSecs by remember { mutableIntStateOf(DEFAULT_QR_TTL_SECS) }
    var qrSecondsLeft by remember { mutableIntStateOf(0) }
    var busy by remember { mutableStateOf(false) }
    var qrRequest by remember { mutableStateOf<Job?>(null) }

    LaunchedEffect(qrUri, qrExpiresAtMs) {
        if (qrUri == null || qrExpiresAtMs <= 0L) {
            qrSecondsLeft = 0
            return@LaunchedEffect
        }
        while (isActive) {
            val remaining = qrExpiresAtMs - System.currentTimeMillis()
            if (remaining <= 0L) {
                qrSecondsLeft = 0
                break
            }
            qrSecondsLeft = ((remaining + 999L) / 1_000L).toInt()
            delay(minOf(remaining, 1_000L))
        }
    }

    fun generateQr() {
        if (busy) return
        busy = true
        qrRequest = scope.launch(start = CoroutineStart.UNDISPATCHED) {
            try {
                val res = pairingOffers.withLock {
                    withContext(Dispatchers.IO) { runCatching { UniSyncBridge.startPairing(qrMode = true) }.getOrNull() }
                }
                val data = res?.optJSONObject("data")
                val uri = data?.nonBlankString("qr_uri")
                if (res?.optBoolean("ok") != true || uri == null) {
                    actions.rejectFeedback()
                    actions.message(res?.errorText("Pairing engine isn't ready yet") ?: "Pairing engine isn't ready yet")
                } else {
                    val now = System.currentTimeMillis()
                    val exp = data.optLong("expires_at_ms").takeIf { it > now }
                        ?: (now + DEFAULT_QR_TTL_SECS * 1_000L)
                    qrTotalSecs = (((exp - now) + 999L) / 1_000L).toInt().coerceAtLeast(1)
                    qrExpiresAtMs = exp
                    qrSecondsLeft = qrTotalSecs
                    qrUri = uri
                }
            } finally {
                busy = false
            }
        }
    }

    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(UniSyncIcons.Add, null, tint = c.accent.fg, modifier = Modifier.size(20.dp))
            Text("Add a device", style = MaterialTheme.typography.titleSmall, color = c.text.primary)
        }
        Text(
            "Show a QR link or a 6-digit PIN on this phone, then scan or enter it on the other device.",
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary,
            modifier = Modifier.padding(top = 4.dp, bottom = 12.dp)
        )
        SegmentedControl(
            options = AddMode.entries.toList(),
            selected = mode,
            label = { it.label },
            onSelect = {
                if (it == AddMode.PIN) {
                    qrRequest?.cancel()
                    qrUri = null
                    qrExpiresAtMs = 0L
                }
                mode = it
            },
            icon = { if (it == AddMode.QR) UniSyncIcons.Qr else UniSyncIcons.PinCode },
            modifier = Modifier.fillMaxWidth()
        )
        Spacer(Modifier.height(12.dp))

        if (mode == AddMode.PIN) {
            PinPairing(status, actions, active)
        } else {
            val uri = qrUri
            if (uri == null) {
                PrimaryPillButton("Show QR code", onClick = ::generateQr, busy = busy)
            } else {
                val expired = qrExpiresAtMs > 0L && qrSecondsLeft <= 0
                Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.fillMaxWidth()) {
                    if (!expired) {
                        QrCodeCard(content = uri)
                        Spacer(Modifier.height(12.dp))
                        LinearProgressIndicator(
                            progress = { (qrSecondsLeft.toFloat() / qrTotalSecs.toFloat()).coerceIn(0f, 1f) },
                            color = c.accent.solid,
                            trackColor = c.surface.overlay,
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(4.dp)
                                .clip(CircleShape)
                        )
                        Text(
                            text = "Expires in ${formatCountdown(qrSecondsLeft)}",
                            style = UniSyncCaption,
                            color = c.text.secondary,
                            modifier = Modifier.padding(top = 6.dp)
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 8.dp)) {
                            OutlinedButton(
                                onClick = {
                                    copyPlainText(context, "UniSync pairing link", uri)
                                    actions.confirmFeedback()
                                    actions.message("Pairing link copied")
                                },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) {
                                Icon(UniSyncIcons.Copy, null, modifier = Modifier.size(18.dp))
                                Spacer(Modifier.size(8.dp))
                                Text("Copy link")
                            }
                            TextButton(
                                onClick = ::generateQr,
                                enabled = !busy,
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) {
                                Text("New code", color = c.accent.fg)
                            }
                        }
                    } else {
                        Text(
                            "QR code expired. Generate a fresh code to pair.",
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.secondary,
                            modifier = Modifier.padding(bottom = 12.dp)
                        )
                        PrimaryPillButton("Generate new QR", onClick = ::generateQr, busy = busy)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PinPairing(status: EngineStatus?, actions: ClipActions, active: Boolean) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val window = LocalWindowInfo.current
    val lifecycleState by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val peerIds: List<String>? = status?.peers?.filterNot { it.isSelf }?.map { it.deviceId }
    // Store immutable serialized baseline peer IDs in rememberSaveable (avoids MutableCollectionMutableState).
    var initialPeersSerialized by rememberSaveable { mutableStateOf<String?>(null) }
    LaunchedEffect(peerIds) {
        if (initialPeersSerialized == null && peerIds != null) {
            initialPeersSerialized = peerIds.joinToString("\n")
        }
    }
    val initialPeerSet: Set<String>? = remember(initialPeersSerialized) {
        initialPeersSerialized?.let { raw ->
            if (raw.isEmpty()) emptySet() else raw.split('\n').toSet()
        }
    }
    val joined = initialPeerSet?.let { initial -> peerIds?.any { it !in initial } } == true
    LaunchedEffect(joined) {
        if (joined) actions.confirmFeedback()
    }

    var onScreen by remember { mutableStateOf(false) }
    var generation by remember { mutableIntStateOf(0) }
    var offer by remember { mutableStateOf<PinOffer?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var secondsLeft by remember { mutableIntStateOf(0) }
    val visible = active && onScreen && window.isWindowFocused && lifecycleState == Lifecycle.State.RESUMED
    val shouldIssue = visible && initialPeerSet != null && !joined

    LaunchedEffect(shouldIssue, generation) {
        if (!shouldIssue) return@LaunchedEffect
        error = null
        pairingOffers.withLock {
            try {
                while (isActive) {
                    val response = withContext(Dispatchers.IO) {
                        runCatching { UniSyncBridge.startPairing(qrMode = false) }.getOrNull()
                    }
                    val data = response?.optJSONObject("data")
                    val code = data?.nonBlankString("pin6")
                    val expiresAt = data?.optLong("expires_at_ms") ?: 0
                    if (response?.optBoolean("ok") != true || code == null || expiresAt <= 0) {
                        val fallback = "Couldn't start PIN pairing."
                        error = response?.errorText(fallback) ?: fallback
                        break
                    }
                    offer = PinOffer(
                        code, expiresAt, data.nonBlankString("listen_addr"), data.nonBlankString("iroh_node_id")
                    )
                    var remaining = expiresAt - System.currentTimeMillis()
                    while (remaining > 0) {
                        secondsLeft = ((remaining + 999) / 1_000).toInt()
                        delay(minOf(remaining, 1_000))
                        remaining = expiresAt - System.currentTimeMillis()
                    }
                    offer = null
                    // Let the engine's current offer expire before requesting another.
                    delay(80)
                }
            } finally {
                offer = null
                withContext(NonCancellable + Dispatchers.IO) { UniSyncBridge.cancelPinPairing() }
            }
        }
    }

    fun newPin() {
        offer = null
        error = null
        initialPeersSerialized = peerIds?.joinToString("\n")
        generation += 1
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .onGloballyPositioned {
                val bounds = it.boundsInWindow()
                onScreen = bounds.width > 0 && bounds.height > 0
            },
        verticalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        val shown = offer?.takeIf { shouldIssue }
        when {
            joined -> {
                Text("Device joined. PIN rotation has stopped.", style = UniSyncCaption, color = c.text.secondary)
                TextButton(onClick = ::newPin, modifier = Modifier.heightIn(min = 48.dp)) { Text("New PIN") }
            }
            error != null -> {
                Text(error.orEmpty(), style = UniSyncCaption, color = c.text.secondary)
                TextButton(onClick = ::newPin, modifier = Modifier.heightIn(min = 48.dp)) { Text("Try again") }
            }
            shown == null -> Text("Preparing PIN…", style = UniSyncCaption, color = c.text.secondary)
            else -> {
                PinDisplay(shown.pin)
                Text("New PIN in ${secondsLeft}s", style = UniSyncCaption, color = c.text.secondary)
                val address = shown.listenAddress ?: shown.deviceId
                val addressLabel = if (shown.listenAddress != null) "Address" else "Device ID"
                if (address != null) {
                    Text("Enter this PIN and ${addressLabel.lowercase()} on the other device.", style = UniSyncCaption)
                    Text(addressLabel, style = MaterialTheme.typography.labelLarge)
                    Text(address, style = UniSyncCaption, fontFamily = FontFamily.Monospace, color = c.text.secondary)
                } else {
                    Text("Connect to Wi-Fi or use Nearby to pair.", style = UniSyncCaption, color = c.text.secondary)
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(
                        onClick = {
                            if (offer === shown && System.currentTimeMillis() < shown.expiresAtMs) {
                                copyPlainText(context, "UniSync PIN", shown.pin)
                                actions.confirmFeedback()
                                actions.message("PIN copied")
                            }
                        },
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) { Text("Copy PIN") }
                    if (address != null) {
                        OutlinedButton(
                            onClick = {
                                copyPlainText(context, "UniSync address", address)
                                actions.confirmFeedback()
                                actions.message("$addressLabel copied")
                            },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text(if (shown.listenAddress != null) "Copy address" else "Copy device ID") }
                    }
                    TextButton(onClick = ::newPin, modifier = Modifier.heightIn(min = 48.dp)) { Text("New PIN") }
                }
            }
        }
    }
}

/** The PIN and link are secrets: held by the screen, never in saved instance state. */
internal class JoinCircleDraft {
    var pin by mutableStateOf("")
    var uri by mutableStateOf("")
}

/** Join a circle: scan QR via CameraX, enter 6-digit PIN + Host:Port / iroh NodeId, or paste link. */
@Composable
internal fun JoinCircleCard(
    actions: ClipActions,
    draft: JoinCircleDraft,
    onOpenScanner: (() -> Unit)? = null
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var pin by draft::pin
    var addr by rememberSaveable { mutableStateOf("") }
    var uri by draft::uri
    var busyPin by remember { mutableStateOf(false) }
    var busyUri by remember { mutableStateOf(false) }
    var review by remember { mutableStateOf<Pair<JoinReview, (JoinReview) -> Unit>?>(null) }

    review?.let { (details, join) ->
        JoinConfirmationDialog(
            review = details,
            onJoin = { review = null; join(details) },
            onCancel = { review = null }
        )
    }

    fun confirm(link: String? = null, address: String? = null, join: (JoinReview) -> Unit) {
        scope.launch {
            reviewJoin(link, address).fold(
                onSuccess = { review = it to join },
                onFailure = {
                    actions.rejectFeedback()
                    actions.message(it.message ?: "Couldn't read that pairing link.")
                }
            )
        }
    }

    fun joinByPin(target: String, code: String) {
        confirm(address = target) { agreed -> scope.launch {
            busyPin = true
            val res = withContext(Dispatchers.IO) {
                runCatching {
                    UniSyncBridge.joinWithPin(target, code, agreed.leavesCircle, agreed.circle)
                }.getOrNull()
            }
            busyPin = false
            if (res?.optBoolean("ok", false) == true) {
                pin = ""
                addr = ""
                actions.confirmFeedback()
                actions.message("Device paired")
            } else {
                actions.rejectFeedback()
                actions.message(res?.errorText("Pairing failed. Check the PIN and address.") ?: "Pairing failed. Check the PIN and address.")
                // The input stays the same; only the Circle it would change is different.
                if (circleChanged(res)) joinByPin(target, code)
            }
        } }
    }

    fun joinByLink(link: String) {
        confirm(link = link) { agreed -> scope.launch {
            busyUri = true
            val res = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.joinWithQr(link, agreed.leavesCircle, agreed.circle) }.getOrNull()
            }
            busyUri = false
            if (res?.optBoolean("ok", false) == true) {
                uri = ""
                actions.confirmFeedback()
                actions.message("Device paired")
            } else {
                actions.rejectFeedback()
                actions.message(res?.errorText("Couldn't join with that link.") ?: "Couldn't join with that link.")
                // The input stays the same; only the Circle it would change is different.
                if (circleChanged(res)) joinByLink(link)
            }
        } }
    }

    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(UniSyncIcons.Circle, null, tint = c.accent.fg, modifier = Modifier.size(20.dp))
            Text("Pair this phone", style = MaterialTheme.typography.titleSmall, color = c.text.primary)
        }
        Text(
            "Scan a QR code from your Mac, Windows or Linux device, or enter its 6-digit PIN and address.",
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary,
            modifier = Modifier.padding(top = 4.dp, bottom = 12.dp)
        )
        if (onOpenScanner != null) {
            Button(
                onClick = onOpenScanner,
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(
                    containerColor = c.accent.solid,
                    contentColor = c.accent.onSolid
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
            ) {
                Icon(UniSyncIcons.QrScanner, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.size(8.dp))
                Text("Scan QR code")
            }
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                HorizontalDivider(color = c.border.subtle, modifier = Modifier.weight(1f))
                Text("or enter PIN", style = UniSyncCaption, color = c.text.secondary)
                HorizontalDivider(color = c.border.subtle, modifier = Modifier.weight(1f))
            }
        }
        PinInput(value = pin, onValueChange = { pin = it })
        Spacer(Modifier.height(12.dp))
        OutlinedTextField(
            value = addr,
            onValueChange = { addr = it },
            label = { Text("Device address") },
            placeholder = { Text("192.168.1.24:14129") },
            singleLine = true,
            shape = RoundedCornerShape(8.dp),
            colors = uniSyncFieldColors(),
            modifier = Modifier.fillMaxWidth()
        )
        Spacer(Modifier.height(12.dp))
        PrimaryPillButton(
            text = "Pair with PIN",
            enabled = pin.length == 6 && addr.isNotBlank(),
            busy = busyPin,
            onClick = {
                joinByPin(addr.trim(), pin.trim())
            }
        )

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            HorizontalDivider(color = c.border.subtle, modifier = Modifier.weight(1f))
            Text("or paste link", style = UniSyncCaption, color = c.text.secondary)
            HorizontalDivider(color = c.border.subtle, modifier = Modifier.weight(1f))
        }

        OutlinedTextField(
            value = uri,
            onValueChange = { uri = it },
            label = { Text("Pairing link") },
            singleLine = true,
            shape = RoundedCornerShape(8.dp),
            colors = uniSyncFieldColors(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
            trailingIcon = {
                TextButton(
                    onClick = {
                        val pasted = runCatching {
                            val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                            val clip = cm?.primaryClip?.takeIf { it.itemCount > 0 }
                            clip?.getItemAt(0)?.coerceToText(context)?.toString()
                        }.getOrNull()
                        if (!pasted.isNullOrBlank()) uri = pasted.trim()
                    },
                    modifier = Modifier.heightIn(min = 48.dp)
                ) { Text("Paste", color = c.accent.fg) }
            },
            modifier = Modifier.fillMaxWidth()
        )
        Spacer(Modifier.height(12.dp))
        PrimaryPillButton(
            text = "Join via link",
            enabled = uri.trim().startsWith("unisync://"),
            busy = busyUri,
            onClick = {
                joinByLink(uri.trim())
            }
        )
    }
}
