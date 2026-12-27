package org.unisync.android.ui

import android.content.Context
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.InMemoryAesKeyProvider
import org.unisync.android.security.AndroidKeystoreVault
import org.unisync.android.ui.state.clearRelay
import org.unisync.android.ui.state.sameRelayServer
import org.unisync.android.ui.state.saveRelay
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RelaySettingsTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val sent = mutableListOf<Pair<String, String>>()
    private val engine = { url: String, token: String ->
        sent += url to token
        JSONObject().put("ok", true)
    }

    @Before
    fun setUp() = AndroidKeystoreVault.setKeyProviderForTesting(InMemoryAesKeyProvider())

    @After
    fun tearDown() {
        AndroidKeystoreVault.resetKeyProviderForTesting()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @Test
    fun theSavedTokenIsOnlyReusedForTheSameServer() {
        val prefs = UniSyncPrefsState(context)
        assertTrue(saveRelay(prefs, "wss://relay.example/sync", "first-token", engine).ok)
        assertTrue(saveRelay(prefs, "wss://RELAY.example:443/other", "", engine).ok)
        assertEquals("first-token", sent.last().second)

        assertTrue(saveRelay(prefs, "wss://other.example/sync", "", engine).ok)
        assertEquals("wss://other.example/sync" to "", sent.last())
        assertFalse(prefs.hasRelayToken)
    }

    @Test
    fun serversDifferByHostPortOrScheme() {
        assertTrue(sameRelayServer("https://a.example", "https://a.example:443/x"))
        assertFalse(sameRelayServer("https://a.example", "https://b.example"))
        assertFalse(sameRelayServer("https://a.example", "http://a.example"))
        assertFalse(sameRelayServer("https://a.example", "https://a.example:8443"))
        assertFalse(sameRelayServer("https://a.example", "https://a.example@b.example"))
        assertFalse(sameRelayServer("not an address", "not an address"))
    }

    @Test
    fun clearingReportsAnEngineThatKeptTheRelay() {
        val prefs = UniSyncPrefsState(context)
        val refused = clearRelay(prefs, engineRunning = true) { _, _ -> JSONObject().put("ok", false) }
        assertFalse(refused.ok)
        assertTrue(clearRelay(prefs, engineRunning = true, configure = engine).ok)
        assertTrue(clearRelay(prefs, engineRunning = false) { _, _ -> error("not running") }.ok)
    }
}
