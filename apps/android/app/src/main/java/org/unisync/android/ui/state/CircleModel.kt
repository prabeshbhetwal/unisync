package org.unisync.android.ui.state

import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.PeerInfo
import java.util.Locale

/** `TransportTier` badges — DESIGN.md §3.5. */
enum class TransportTier(val label: String, val statusLabel: String) {
    LAN("LAN", "Online"),
    MESH("Tailscale", "Online"),
    P2P("P2P", "Online"),
    RELAY("Relay", "Online"),
    SEEN_LAN("Seen on LAN", "Nearby"),
    OFFLINE("Offline", "Offline");

    companion object {
        /** Maps the engine's wire value (`Lan`, `MeshVpn`, `P2pIroh`, `OfflineRelay`, null). */
        fun fromWire(raw: String?): TransportTier {
            val v = raw?.lowercase(Locale.ROOT) ?: return OFFLINE
            return when {
                v.isEmpty() || v == "null" || v == "none" -> OFFLINE
                v.contains("relay") -> RELAY
                v.contains("p2p") || v.contains("iroh") -> P2P
                v.contains("mesh") || v.contains("vpn") || v.contains("tailscale") ||
                    v.contains("wireguard") || v.contains("zerotier") -> MESH
                v.contains("lan") -> LAN
                else -> OFFLINE
            }
        }
    }
}

fun PeerInfo.tier(): TransportTier = when {
    isSelf || connected -> TransportTier.fromWire(transportTier)
    seenOnLan -> TransportTier.SEEN_LAN
    else -> TransportTier.OFFLINE
}

fun PeerInfo.lookupLine(): String {
    if (isSelf) return ""
    val direct = "Direct " + (if (directLookupReady) "ready" else "not ready") +
        (directCloseReason?.let { " · $it" } ?: "")
    val iroh = "iroh " + (if (irohLookupReady) "ready" else "not ready") +
        (irohCloseReason?.let { " · $it" } ?: "")
    return "$direct · $iroh"
}

enum class E2eeState { LOCAL_ONLY, ONLINE, SYNCING, IDLE, VIA_RELAY }

/** What the always-visible E2EE status chip shows (DESIGN.md §3.5 exact copy). */
data class E2eeChipModel(
    val state: E2eeState,
    val label: String,
    val description: String
)

fun buildE2eeChip(
    status: EngineStatus?,
    syncing: Boolean,
    relayConfigured: Boolean
): E2eeChipModel {
    val others = status?.peers?.filter { !it.isSelf }.orEmpty()
    if (others.isEmpty()) {
        return E2eeChipModel(
            E2eeState.LOCAL_ONLY,
            "Local only",
            "Local only. No devices are paired yet; clips stay on this phone."
        )
    }
    val online = others.filter { it.connected }
    val seen = others.count { it.seenOnLan && !it.connected }
    val detail = online.joinToString(", ") { it.deviceName }
    val summary = "End-to-end encrypted. ${online.size} of ${others.size} devices online" +
        (if (seen > 0) " · $seen nearby" else "") +
        if (detail.isEmpty()) "." else ": $detail."
    return when {
        syncing -> E2eeChipModel(E2eeState.SYNCING, "Encrypted · syncing", summary)
        online.isNotEmpty() -> E2eeChipModel(E2eeState.ONLINE, "Encrypted · ${online.size} online", summary)
        relayConfigured -> E2eeChipModel(E2eeState.VIA_RELAY, "Encrypted · via relay", summary)
        else -> E2eeChipModel(E2eeState.IDLE, "Encrypted · 0 online", summary)
    }
}

/** Short lowercase platform label for device rows. */
fun platformLabel(platform: String): String {
    val p = platform.lowercase(Locale.ROOT)
    return when {
        p.contains("mac") || p.contains("darwin") -> "macOS"
        p.contains("win") -> "Windows"
        p.contains("linux") -> "Linux"
        p.contains("android") -> "Android"
        p.contains("ios") || p.contains("iphone") || p.contains("ipad") -> "iOS"
        p.isBlank() -> "Device"
        else -> platform.replaceFirstChar { it.uppercase() }
    }
}
