package org.unisync.android.ui.state

import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefsState
import java.net.URI

internal data class RelayResult(val ok: Boolean, val message: String)

private fun relayOrigin(url: String): Triple<String, String, Int>? = runCatching {
    val uri = URI(url.trim())
    val scheme = uri.scheme.lowercase()
    val port = when {
        uri.port != -1 -> uri.port
        scheme == "https" || scheme == "wss" -> 443
        else -> 80
    }
    Triple(scheme, uri.host.lowercase(), port)
}.getOrNull()

/** Same scheme, host and port. An address that can't be read never counts as the same server. */
internal fun sameRelayServer(first: String, second: String): Boolean =
    relayOrigin(first)?.let { it == relayOrigin(second) } ?: false

private fun configured(url: String, token: String, configure: (String, String) -> JSONObject): Boolean =
    runCatching { configure(url, token).optBoolean("ok") }.getOrDefault(false)

/** A saved token belongs to the server it was entered for and is never sent to another one. Blocking. */
internal fun saveRelay(
    prefs: UniSyncPrefsState,
    url: String,
    enteredToken: String,
    configure: (String, String) -> JSONObject = UniSyncBridge::configureRelay
): RelayResult {
    val keepsToken = enteredToken.isEmpty() && sameRelayServer(prefs.relayUrl, url)
    val token = if (keepsToken) prefs.readRelayToken() else enteredToken
    if (!keepsToken && !prefs.updateRelayToken(enteredToken)) {
        return RelayResult(false, "Couldn't save relay token securely")
    }
    prefs.updateRelayUrl(url)
    val ok = configured(url, token, configure)
    prefs.updateRelayActive(ok)
    return RelayResult(ok, if (ok) "Relay saved" else "Couldn't apply relay")
}

/** Forgets the relay. When sync isn't running there is no engine left to tell. Blocking. */
internal fun clearRelay(
    prefs: UniSyncPrefsState,
    engineRunning: Boolean = UniSyncForegroundService.engineState.value == UniSyncForegroundService.EngineState.READY,
    configure: (String, String) -> JSONObject = UniSyncBridge::configureRelay
): RelayResult {
    prefs.updateRelayUrl("")
    prefs.updateRelayToken("")
    val ok = !engineRunning || configured("", "", configure)
    if (ok) prefs.updateRelayActive(false)
    return RelayResult(
        ok,
        if (ok) "Relay cleared" else "Relay removed from settings, but sync may still use it. Stop and start sync to finish."
    )
}
