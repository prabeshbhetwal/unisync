package org.unisync.android.ui

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerDeliveryStatus
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.state.buildPeerDeliveryBreakdown
import org.unisync.android.ui.state.cleanTrackingUrl
import org.unisync.android.ui.state.computeDeliveryReceiptState
import org.unisync.android.ui.state.decodeJwtLocally
import org.unisync.android.ui.state.hasTrackingParams
import org.unisync.android.ui.state.nextDownloadLimitBytes
import org.unisync.android.ui.state.summarizeJsonLocally
import org.unisync.android.ui.theme.AccentName
import java.nio.charset.StandardCharsets
import java.util.Base64

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class DeliveryReceiptsAndSmartActionsTest {

    @Test
    fun bridgeParsesOptionalAckedPeerIdsSafely() {
        val withoutAcks = UniSyncBridge.parsePasteItem(
            JSONObject()
                .put("id", "item-no-acks")
                .put("origin_device_id", "self-1")
                .put("origin_device_name", "Pixel 9")
                .put("updated_ms", 1_700_000_000_000L)
                .put("primary_type", "PlainText")
                .put("preview_text", "hello")
                .put("total_size_bytes", 5L)
                .put("blob_cached", true)
        )
        assertEquals(emptyList<String>(), withoutAcks.ackedPeerIds)

        val withAcks = UniSyncBridge.parsePasteItem(
            JSONObject()
                .put("id", "item-with-acks")
                .put("origin_device_id", "self-1")
                .put("origin_device_name", "Pixel 9")
                .put("updated_ms", 1_700_000_000_000L)
                .put("primary_type", "PlainText")
                .put("preview_text", "hello")
                .put("total_size_bytes", 5L)
                .put("blob_cached", true)
                .put("gated_peer_ids", JSONArray(listOf("phone-1")))
                .put("acked_peer_ids", JSONArray(listOf("mac-1", "pc-1", "mac-1", "", "null")))
        )
        assertEquals(listOf("mac-1", "pc-1"), withAcks.ackedPeerIds)
        assertEquals(listOf("phone-1"), withAcks.gatedPeerIds)
    }

    @Test
    fun deliveryReceiptStateCoversAllFourTransitionsAndBreakdown() {
        val selfPeer = peer("self-1", "Pixel 9", "Android", isSelf = true, connected = true)
        val macPeer = peer("mac-1", "PraBookPro", "macOS", isSelf = false, connected = true)
        val pcPeer = peer("pc-1", "PrabeshPC", "Windows", isSelf = false, connected = true)
        val sleepingPeer = peer("surface-7", "Surface 7", "Windows", isSelf = false, connected = false)
        val circle = listOf(selfPeer, macPeer, pcPeer, sleepingPeer)

        // 1) Local: no remote peers paired OR no remote peer has acked yet.
        val localText = clipItem(id = "c1", originId = "self-1", acked = emptyList())
        assertEquals(
            DeliveryReceiptState.Local,
            computeDeliveryReceiptState(localText, listOf(selfPeer), thisDeviceId = "self-1")
        )
        assertEquals(
            DeliveryReceiptState.Local,
            computeDeliveryReceiptState(localText, circle, thisDeviceId = "self-1")
        )

        // 2) Online: online peers acked, sleeping peer still queued -> 3 of 4.
        val onlineText = clipItem(id = "c2", originId = "self-1", acked = listOf("mac-1", "pc-1"))
        assertEquals(
            DeliveryReceiptState.Online(acked = 3, total = 4),
            computeDeliveryReceiptState(onlineText, circle, thisDeviceId = "self-1")
        )

        // 3) AllDevices: every Circle device acked -> 4 of 4.
        val allText = clipItem(id = "c3", originId = "self-1", acked = listOf("mac-1", "pc-1", "surface-7"))
        assertEquals(
            DeliveryReceiptState.AllDevices(total = 4),
            computeDeliveryReceiptState(allText, circle, thisDeviceId = "self-1")
        )

        // A remote origin has not necessarily acknowledged a later local edit.
        val fromMacOnly = clipItem(id = "c4", originId = "mac-1", acked = emptyList())
        assertEquals(
            DeliveryReceiptState.Local,
            computeDeliveryReceiptState(fromMacOnly, listOf(selfPeer, macPeer), thisDeviceId = "self-1")
        )

        val work = onlineText.copy(gatedPeerIds = listOf("surface-7"))
        assertEquals(DeliveryReceiptState.AllDevices(total = 3), computeDeliveryReceiptState(work, circle))
        assertEquals(PeerDeliveryStatus.GATED, buildPeerDeliveryBreakdown(work, circle)
            .first { it.deviceId == "surface-7" }.status)

        // 4) SizeLimit: attachment whose blob is not cached locally takes priority.
        val overLimitFile = clipItem(
            id = "c5",
            originId = "pc-1",
            primaryType = "File",
            totalSizeBytes = 14_900_000L,
            blobCached = false,
            acked = listOf("mac-1")
        )
        assertEquals(
            DeliveryReceiptState.SizeLimit,
            computeDeliveryReceiptState(overLimitFile, circle, thisDeviceId = "self-1", blobCachedLocally = false)
        )
        // Only mac-1 has acknowledged the current revision.
        assertEquals(
            DeliveryReceiptState.Online(acked = 2, total = 4),
            computeDeliveryReceiptState(overLimitFile, circle, thisDeviceId = "self-1", blobCachedLocally = true)
        )

        // Distinguish metadata, local cache and peer presence.
        val breakdown = buildPeerDeliveryBreakdown(
            item = overLimitFile,
            peers = circle,
            thisDeviceId = "self-1",
            blobCachedLocally = false
        ).associateBy { it.deviceId }
        assertEquals(PeerDeliveryStatus.ONLINE_UNCONFIRMED, breakdown.getValue("pc-1").status)
        assertEquals(PeerDeliveryStatus.METADATA, breakdown.getValue("mac-1").status)
        assertEquals(PeerDeliveryStatus.ON_DEMAND, breakdown.getValue("self-1").status)
        assertEquals(PeerDeliveryStatus.OFFLINE_UNCONFIRMED, breakdown.getValue("surface-7").status)
    }

    @Test
    fun cleanTrackingUrlStripsUtmAndClickIdsWhilePreservingMeaningfulParams() {
        val utmOnly = "https://linear.app/changelog?utm_source=twitter&utm_medium=social&utm_campaign=v2"
        assertTrue(hasTrackingParams(utmOnly))
        assertEquals("https://linear.app/changelog", cleanTrackingUrl(utmOnly))

        val mixed = "https://example.com/watch?v=abc123&utm_source=newsletter&fbclid=IwAR99&t=42s#comments"
        assertTrue(hasTrackingParams(mixed))
        assertEquals("https://example.com/watch?v=abc123&t=42s#comments", cleanTrackingUrl(mixed))

        val clean = "https://github.com/prabeshbhetwal/unisync?tab=readme#install"
        assertFalse(hasTrackingParams(clean))
        assertEquals(clean, cleanTrackingUrl(clean))

        val noQuery = "https://unisync.org/docs#android"
        assertFalse(hasTrackingParams(noQuery))
        assertEquals(noQuery, cleanTrackingUrl(noQuery))
    }

    @Test
    fun localJwtJsonDownloadLimitAndCobaltAccentHelpersWork() {
        val enc = Base64.getUrlEncoder().withoutPadding()
        val header = enc.encodeToString("""{"alg":"EdDSA","typ":"JWT"}""".toByteArray(StandardCharsets.UTF_8))
        val payload = enc.encodeToString(
            """{"iss":"unisync.org","sub":"device-42","exp":1700000500}""".toByteArray(StandardCharsets.UTF_8)
        )
        val token = "$header.$payload.signature"

        val validJwt = decodeJwtLocally(token, nowMs = 1_700_000_000_000L)
        assertNotNull(validJwt)
        assertEquals("EdDSA", validJwt!!.alg)
        assertEquals("unisync.org", validJwt.iss)
        assertEquals("device-42", validJwt.sub)
        assertEquals(false, validJwt.isExpired)

        val expiredJwt = decodeJwtLocally(token, nowMs = 1_700_000_600_000L)
        assertEquals(true, expiredJwt?.isExpired)
        assertNull(decodeJwtLocally("not-a-jwt"))

        val jsonObj = summarizeJsonLocally("""{"name":"UniSync","version":2,"e2ee":true}""")
        assertNotNull(jsonObj)
        assertEquals("JSON Object", jsonObj!!.kind)
        assertEquals(3, jsonObj.count)
        assertTrue(jsonObj.pretty.contains("\n"))

        val jsonArr = summarizeJsonLocally("""[1, 2, 3, 4]""")
        assertNotNull(jsonArr)
        assertEquals("JSON Array", jsonArr!!.kind)
        assertEquals(4, jsonArr.count)

        assertEquals(25L * 1_048_576L, nextDownloadLimitBytes(14_900_000L))
        assertEquals(50L * 1_048_576L, nextDownloadLimitBytes(30L * 1_048_576L))

        // AccentName.INDIGO enum name stays stable while label matches v2.0 Cobalt branding.
        assertEquals(AccentName.INDIGO, AccentName.fromName("INDIGO"))
        assertEquals("Cobalt", AccentName.INDIGO.label)
    }

    private fun peer(
        id: String,
        name: String,
        platform: String,
        isSelf: Boolean,
        connected: Boolean
    ) = PeerInfo(
        deviceId = id,
        deviceName = name,
        platform = platform,
        isSelf = isSelf,
        connected = connected,
        transportTier = if (connected) "Lan" else null
    )

    private fun clipItem(
        id: String,
        originId: String,
        primaryType: String = "PlainText",
        totalSizeBytes: Long = 16L,
        blobCached: Boolean = true,
        acked: List<String> = emptyList()
    ) = PasteItem(
        id = id,
        originDeviceId = originId,
        originDeviceName = "Device",
        updatedMs = 1_700_000_000_000L,
        primaryType = primaryType,
        previewText = "sample",
        sourceAppName = "App",
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = false,
        tags = emptyList(),
        totalSizeBytes = totalSizeBytes,
        fileName = if (primaryType == "File") "release-notes-v2.4.pdf" else null,
        blobCached = blobCached,
        ackedPeerIds = acked
    )
}
