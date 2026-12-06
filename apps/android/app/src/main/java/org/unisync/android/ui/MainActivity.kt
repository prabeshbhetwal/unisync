package org.unisync.android.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.ShizukuClipboardBridge
import org.unisync.android.service.UniSyncForegroundService

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        UniSyncForegroundService.start(this)

        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
                UniSyncAndroidApp()
            }
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            // Automatic foreground clipboard capture whenever user opens UniSync
            runCatching {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                val clip = cm.primaryClip
                if (clip != null && clip.itemCount > 0) {
                    val sensitive = ShizukuClipboardBridge.isClipSensitive(clip.description)
                    val item = clip.getItemAt(0)
                    val text = item.coerceToText(this)?.toString()
                    if (!text.isNullOrBlank()) {
                        UniSyncBridge.captureText(text, item.htmlText, "UniSync Android", sensitive)
                    }
                }
            }
        }
    }
}

@Composable
fun UniSyncAndroidApp() {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val stateVersion by UniSyncBridge.stateVersion.collectAsState()

    var tab by remember { mutableStateOf(0) } // 0 = History, 1 = Circle & Pair, 2 = Capture Modes
    var query by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<EngineStatus?>(null) }
    var items by remember { mutableStateOf<List<PasteItem>>(emptyList()) }

    // Pairing fields
    var pinOffer by remember { mutableStateOf<String?>(null) }
    var qrOffer by remember { mutableStateOf<String?>(null) }
    var joinAddr by remember { mutableStateOf("") }
    var joinPin by remember { mutableStateOf("") }
    var joinQrUri by remember { mutableStateOf("") }

    LaunchedEffect(stateVersion, query) {
        status = UniSyncBridge.getStatus()
        items = UniSyncBridge.searchItems(query, false, 80)
    }

    Scaffold(
        containerColor = Color(0xFF09090B),
        bottomBar = {
            NavigationBar(containerColor = Color(0xFF121218)) {
                NavigationBarItem(
                    selected = tab == 0,
                    onClick = { tab = 0 },
                    label = { Text("Clipboard") },
                    icon = { Text("📋") }
                )
                NavigationBarItem(
                    selected = tab == 1,
                    onClick = { tab = 1 },
                    label = { Text("Circle") },
                    icon = { Text("🔐") }
                )
                NavigationBarItem(
                    selected = tab == 2,
                    onClick = { tab = 2 },
                    label = { Text("Capture") },
                    icon = { Text("⚙️") }
                )
            }
        }
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(14.dp)
        ) {
            // Top bar
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Column {
                    Text(
                        "UniSync",
                        fontSize = 20.sp,
                        fontWeight = FontWeight.Bold,
                        color = Color.White
                    )
                    Text(
                        "E2EE · Epoch #${status?.circleEpoch ?: 0} · ${status?.peers?.size ?: 1} devices",
                        fontSize = 11.sp,
                        color = Color(0xFF94A3B8)
                    )
                }
                Button(onClick = {
                    val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                    val text = cm.primaryClip?.getItemAt(0)?.coerceToText(ctx)?.toString()
                    if (!text.isNullOrBlank()) {
                        scope.launch(Dispatchers.IO) {
                            UniSyncBridge.captureText(text, null, "Android Manual", false)
                        }
                        Toast.makeText(ctx, "Synced current clipboard!", Toast.LENGTH_SHORT).show()
                    }
                }) {
                    Text("Sync Clip")
                }
            }

            Spacer(Modifier.height(12.dp))

            when (tab) {
                0 -> {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { query = it },
                        placeholder = { Text("Search encrypted clipboard (FTS5)…") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Spacer(Modifier.height(10.dp))
                    LazyColumn(
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.fillMaxSize()
                    ) {
                        items(items, key = { it.id }) { item ->
                            Card(
                                colors = CardDefaults.cardColors(containerColor = Color(0xFF18181F)),
                                shape = RoundedCornerShape(14.dp),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable {
                                        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                        UniSyncBridge.lastAppliedRemoteHash = item.previewText.hashCode()
                                        UniSyncBridge.lastAppliedRemoteAtMs = System.currentTimeMillis()
                                        cm.setPrimaryClip(ClipData.newPlainText("UniSync", item.previewText))
                                        Toast.makeText(ctx, "Copied to Android clipboard", Toast.LENGTH_SHORT).show()
                                    }
                            ) {
                                Column(Modifier.padding(12.dp)) {
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.SpaceBetween
                                    ) {
                                        Text(
                                            "${item.originDeviceName} · ${item.primaryType}",
                                            fontSize = 11.sp,
                                            color = Color(0xFF818CF8),
                                            fontWeight = FontWeight.Medium
                                        )
                                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                            Text(
                                                if (item.isPinned) "Pinned" else "Pin",
                                                fontSize = 11.sp,
                                                color = if (item.isPinned) Color(0xFFFBBF24) else Color(0xFF94A3B8),
                                                modifier = Modifier.clickable {
                                                    scope.launch(Dispatchers.IO) {
                                                        UniSyncBridge.setPinned(item.id, !item.isPinned)
                                                    }
                                                }
                                            )
                                            Text(
                                                "Delete",
                                                fontSize = 11.sp,
                                                color = Color(0xFFFB7185),
                                                modifier = Modifier.clickable {
                                                    scope.launch(Dispatchers.IO) {
                                                        UniSyncBridge.deleteItem(item.id, false)
                                                    }
                                                }
                                            )
                                        }
                                    }
                                    Spacer(Modifier.height(4.dp))
                                    Text(
                                        item.previewText.ifBlank { item.fileName ?: "(binary item)" },
                                        color = Color(0xFFF1F5F9),
                                        fontSize = 13.sp,
                                        maxLines = 3,
                                        overflow = TextOverflow.Ellipsis,
                                        fontFamily = if (item.isCodeSnippet) FontFamily.Monospace else FontFamily.Default
                                    )
                                }
                            }
                        }
                    }
                }

                1 -> {
                    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        item {
                            Text("Signed Device Circle", fontWeight = FontWeight.SemiBold, color = Color.White)
                            Spacer(Modifier.height(4.dp))
                            Text(
                                "QUIC: ${status?.quicAddr ?: "starting..."}",
                                fontSize = 11.sp,
                                fontFamily = FontFamily.Monospace,
                                color = Color(0xFF94A3B8)
                            )
                        }
                        items(status?.peers ?: emptyList()) { peer ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(Color(0xFF18181F), RoundedCornerShape(12.dp))
                                    .padding(12.dp),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Column {
                                    Text(peer.deviceName, color = Color.White, fontWeight = FontWeight.Medium)
                                    Text(
                                        "${peer.platform} · ${peer.transportTier ?: if (peer.isSelf) "This phone" else "Offline"}",
                                        fontSize = 11.sp,
                                        color = Color(0xFF34D399)
                                    )
                                }
                                if (!peer.isSelf) {
                                    TextButton(onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            UniSyncBridge.revokeDevice(peer.deviceId)
                                        }
                                    }) {
                                        Text("Revoke", color = Color(0xFFFB7185))
                                    }
                                }
                            }
                        }

                        item {
                            HorizontalDivider(color = Color(0xFF27272A))
                            Spacer(Modifier.height(6.dp))
                            Text("Join Desktop Circle (SPAKE2 PIN / QR)", fontWeight = FontWeight.SemiBold, color = Color.White)
                            Spacer(Modifier.height(6.dp))
                            OutlinedTextField(
                                value = joinAddr,
                                onValueChange = { joinAddr = it },
                                label = { Text("Desktop Host:Port (LAN or Tailscale)") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth()
                            )
                            OutlinedTextField(
                                value = joinPin,
                                onValueChange = { joinPin = it },
                                label = { Text("6-Digit SPAKE2 PIN") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth()
                            )
                            Spacer(Modifier.height(6.dp))
                            Button(
                                onClick = {
                                    scope.launch(Dispatchers.IO) {
                                        val res = UniSyncBridge.pairWithPin(joinAddr.trim(), joinPin.trim())
                                        val ok = res.optBoolean("ok", false)
                                        launch(Dispatchers.Main) {
                                            Toast.makeText(
                                                ctx,
                                                if (ok) "Paired with Signed Circle!" else res.optString("error"),
                                                Toast.LENGTH_LONG
                                            ).show()
                                        }
                                    }
                                },
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Text("Pair with 6-Digit PIN")
                            }

                            Spacer(Modifier.height(8.dp))
                            OutlinedTextField(
                                value = joinQrUri,
                                onValueChange = { joinQrUri = it },
                                label = { Text("Or paste unisync://pair/v1/... URI") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth()
                            )
                            Button(
                                onClick = {
                                    scope.launch(Dispatchers.IO) {
                                        val res = UniSyncBridge.pairWithQr(joinQrUri.trim())
                                        val ok = res.optBoolean("ok", false)
                                        launch(Dispatchers.Main) {
                                            Toast.makeText(
                                                ctx,
                                                if (ok) "Joined via QR!" else res.optString("error"),
                                                Toast.LENGTH_LONG
                                            ).show()
                                        }
                                    }
                                },
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Text("Join via QR URI")
                            }

                            Spacer(Modifier.height(10.dp))
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                OutlinedButton(onClick = {
                                    val r = UniSyncBridge.startPairing(false)
                                    pinOffer = r.optJSONObject("data")?.optString("pin6")
                                }) {
                                    Text("Show 6-Digit PIN")
                                }
                                OutlinedButton(onClick = {
                                    val r = UniSyncBridge.startPairing(true)
                                    qrOffer = r.optJSONObject("data")?.optString("qr_uri")
                                }) {
                                    Text("Generate QR URI")
                                }
                            }
                            pinOffer?.let {
                                Text(
                                    "PIN: $it",
                                    fontSize = 24.sp,
                                    fontFamily = FontFamily.Monospace,
                                    color = Color(0xFF818CF8)
                                )
                            }
                            qrOffer?.let {
                                Text(it, fontSize = 10.sp, fontFamily = FontFamily.Monospace, color = Color(0xFF94A3B8))
                            }
                        }
                    }
                }

                2 -> {
                    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        item {
                            CaptureModeCard(
                                title = "1. Automatic Incoming Sync (Active)",
                                desc = "Mac/Windows/Linux copies automatically populate your Android clipboard in the background via UniSyncForegroundService."
                            )
                        }
                        item {
                            CaptureModeCard(
                                title = "2. Share Sheet & Quick Settings Tile (Ready)",
                                desc = "Share any text, link, image, or file to UniSync, or add the 'Sync Clipboard' Quick Tile in your notification shade."
                            )
                        }
                        item {
                            CaptureModeCard(
                                title = "3. UniSync Clipboard Keyboard (IME)",
                                desc = "Enable the built-in clipboard keyboard to browse & paste cross-device history inside any app.",
                                buttonLabel = "Open Keyboard Settings",
                                onClick = { ctx.startActivity(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS)) }
                            )
                        }
                        item {
                            CaptureModeCard(
                                title = "4. AccessibilityService Automatic Capture",
                                desc = "Detects copy taps across apps (same method as CrossPaste Android) with zero PC setup.",
                                buttonLabel = "Open Accessibility Settings",
                                onClick = { ctx.startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }
                            )
                        }
                        item {
                            val shizukuReady = ShizukuClipboardBridge.hasShizukuPermission()
                            CaptureModeCard(
                                title = "5. Sideloaded Power Mode (Shizuku / One-Time ADB)",
                                desc = "100% silent background Android -> Desktop clipboard sync with zero popups.\n\nStatus: ${if (shizukuReady) "Shizuku Granted" else "Optional"}\n\nOne-time ADB commands:\n${ShizukuClipboardBridge.ADB_SETUP_COMMANDS}",
                                buttonLabel = "Request Shizuku Permission",
                                onClick = {
                                    if (ShizukuClipboardBridge.isShizukuAvailable()) {
                                        ShizukuClipboardBridge.requestShizukuPermission()
                                    } else {
                                        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                        cm.setPrimaryClip(
                                            ClipData.newPlainText("ADB Setup", ShizukuClipboardBridge.ADB_SETUP_COMMANDS)
                                        )
                                        Toast.makeText(
                                            ctx,
                                            "Shizuku not running — copied ADB commands to clipboard",
                                            Toast.LENGTH_LONG
                                        ).show()
                                    }
                                }
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun CaptureModeCard(
    title: String,
    desc: String,
    buttonLabel: String? = null,
    onClick: (() -> Unit)? = null
) {
    Card(
        colors = CardDefaults.cardColors(containerColor = Color(0xFF18181F)),
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.fillMaxWidth()
    ) {
        Column(Modifier.padding(14.dp)) {
            Text(title, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
            Spacer(Modifier.height(4.dp))
            Text(desc, color = Color(0xFF94A3B8), fontSize = 12.sp)
            if (buttonLabel != null && onClick != null) {
                Spacer(Modifier.height(8.dp))
                OutlinedButton(onClick = onClick) {
                    Text(buttonLabel)
                }
            }
        }
    }
}
