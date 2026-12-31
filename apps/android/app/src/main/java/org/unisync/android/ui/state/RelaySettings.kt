package org.unisync.android.ui.state

import android.content.Context
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs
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

/** Held while the relay is saved or applied, so the engine never gets a token meant for another server. */
private val relayLock = Any()

/** A saved token belongs to the server it was entered for and is never sent to another one. Blocking. */
internal fun saveRelay(
    prefs: UniSyncPrefsState,
    url: String,
    enteredToken: String,
    configure: (String, String) -> JSONObject = UniSyncBridge::configureRelay
): RelayResult = synchronized(relayLock) {
    if (url.isBlank()) return RelayResult(false, "Enter a relay address or choose Clear relay")
    val saved = prefs.readRelay()
    val keepsToken = enteredToken.isEmpty() && sameRelayServer(saved.url, url)
    if (!prefs.updateRelay(url, if (keepsToken) null else enteredToken)) {
        return RelayResult(false, "Couldn't save the relay securely")
    }
    val response = runCatching { configure(url, if (keepsToken) saved.token else enteredToken) }.getOrNull()
    val ok = response?.optBoolean("ok") == true
    prefs.updateRelayActive(ok)
    // The engine's optional warning (for example about a plain http:// address) is shown, not hidden.
    val warning = response?.optJSONObject("data")?.takeUnless { it.isNull("warning") }?.optString("warning").orEmpty()
    RelayResult(ok, if (!ok) "Couldn't apply relay" else if (warning.isEmpty()) "Relay saved" else "Relay saved. $warning")
}

/** Gives the engine the saved relay when sync starts. Blocking. */
internal fun applySavedRelay(
    context: Context,
    configure: (String, String) -> JSONObject = UniSyncBridge::configureRelay
) = synchronized(relayLock) {
    val saved = UniSyncPrefs.relay(context)
    UniSyncPrefs.setRelayActive(context, saved.url.isNotBlank() && configured(saved.url, saved.token, configure))
}

/** An engine that is still starting may already have been given the relay. */
private fun engineMayRun() = UniSyncForegroundService.engineState.value.let {
    it == UniSyncForegroundService.EngineState.STARTING || it == UniSyncForegroundService.EngineState.READY
}

/** Forgets the relay. When sync isn't running there is no engine left to tell. Blocking. */
internal fun clearRelay(
    prefs: UniSyncPrefsState,
    engineRunning: Boolean? = null,
    configure: (String, String) -> JSONObject = UniSyncBridge::configureRelay
): RelayResult = synchronized(relayLock) {
    if (!prefs.updateRelay("", "")) return RelayResult(false, "Couldn’t clear the saved relay")
    // Read under the lock: a start that is applying the relay must finish before this looks.
    val ok = !(engineRunning ?: engineMayRun()) || configured("", "", configure)
    if (ok) prefs.updateRelayActive(false)
    RelayResult(
        ok,
        if (ok) "Relay cleared" else "Relay removed from settings, but sync may still use it. Stop and start sync to finish."
    )
}
