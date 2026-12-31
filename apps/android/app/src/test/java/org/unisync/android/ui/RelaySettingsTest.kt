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
import org.unisync.android.security.VaultKeyProvider
import org.unisync.android.ui.state.applySavedRelay
import org.unisync.android.ui.state.clearRelay
import org.unisync.android.ui.state.sameRelayServer
import org.unisync.android.ui.state.saveRelay
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import javax.crypto.SecretKey
import kotlin.concurrent.thread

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
        assertFalse(saveRelay(prefs, " ", "", engine).ok)
        assertTrue(prefs.hasRelayToken)
        assertEquals("wss://relay.example/sync", prefs.relayUrl)
        assertEquals(1, sent.size)
        assertTrue(saveRelay(prefs, "wss://RELAY.example:443/other", "", engine).ok)
        assertEquals("first-token", sent.last().second)

        assertTrue(saveRelay(prefs, "wss://other.example/sync", "", engine).ok)
        assertEquals("wss://other.example/sync" to "", sent.last())
        assertFalse(prefs.hasRelayToken)
    }

    @Test
    fun startingSyncDuringASaveNeverMixesTwoServers() {
        val prefs = UniSyncPrefsState(context)
        assertTrue(saveRelay(prefs, "wss://old.example", "old-token", engine).ok)
        val saving = CountDownLatch(1)
        val starting = CountDownLatch(1)
        val save = thread {
            saveRelay(prefs, "wss://new.example", "new-token") { url, token ->
                saving.countDown()
                starting.await(5, TimeUnit.SECONDS)
                Thread.sleep(100)
                engine(url, token)
            }
        }
        assertTrue(saving.await(5, TimeUnit.SECONDS))
        val start = thread {
            starting.countDown()
            applySavedRelay(context, engine)
        }
        save.join(10_000)
        start.join(10_000)
        assertEquals(
            listOf("wss://old.example" to "old-token", "wss://new.example" to "new-token", "wss://new.example" to "new-token"),
            sent.toList()
        )
    }

    @Test
    fun aTokenThatCannotBeEncryptedChangesNothing() {
        val prefs = UniSyncPrefsState(context)
        assertTrue(saveRelay(prefs, "wss://old.example", "old-token", engine).ok)
        AndroidKeystoreVault.setKeyProviderForTesting(object : VaultKeyProvider {
            override fun getOrCreateKey(alias: String): SecretKey = error("keystore unavailable")
            override fun hasKey(alias: String) = false
            override fun deleteKey(alias: String) = Unit
        })
        assertFalse(saveRelay(prefs, "wss://new.example", "new-token", engine).ok)
        assertEquals("wss://old.example", prefs.relayUrl)
        assertEquals(1, sent.size)
    }

    @Test
    fun anEngineWarningIsShownWithTheSavedMessage() {
        val prefs = UniSyncPrefsState(context)
        val warned = saveRelay(prefs, "http://relay.example/sync", "t") { _, _ ->
            JSONObject().put("ok", true).put("data", JSONObject().put("warning", "This address isn't encrypted."))
        }
        assertEquals("Relay saved. This address isn't encrypted.", warned.message)
        val quiet = saveRelay(prefs, "wss://relay.example/sync", "t") { _, _ ->
            JSONObject().put("ok", true).put("data", JSONObject().put("warning", JSONObject.NULL))
        }
        assertEquals("Relay saved", quiet.message)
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
