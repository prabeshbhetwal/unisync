package org.unisync.android.ui

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.screens.JoinReview
import org.unisync.android.ui.screens.circleChanged

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class JoinReviewTest {
    private fun response(name: String?, leaves: Boolean = false, others: Int = 0, expired: Boolean = false) =
        JSONObject().put("ok", true).put(
            "data",
            JSONObject()
                .put("device_name", name ?: JSONObject.NULL)
                .put("expired", expired)
                .put("leaves_circle", leaves)
                .put("other_circle_members", others)
                .put("circle", "abc")
        )

    @Test
    fun onlyAChangedCircleAsksAgain() {
        val changed = "Your Circle changed. Check it, then confirm pairing again."
        assertTrue(circleChanged(JSONObject().put("ok", false).put("error", changed)))
        assertFalse(circleChanged(JSONObject().put("ok", false).put("error", "This pairing link has expired.")))
        assertFalse(circleChanged(null))
    }

    @Test
    fun namesTheDeviceAndSaysWhatChanges() {
        val fresh = JoinReview.from(response("Desk"), null)
        assertEquals("Join “Desk”?", fresh.title)
        assertFalse(fresh.message.contains("leave"))

        val leaving = JoinReview.from(response("Desk", leaves = true, others = 2), null)
        assertTrue(leaving.message.contains("stop syncing with 2 other devices"))
        assertEquals("abc", leaving.circle)

        assertEquals("Join the device at 192.0.2.4:14129?", JoinReview.from(response(null), "192.0.2.4:14129").title)
        assertFalse(JoinReview.from(response(null), null).title.contains("null"))
    }

    @Test
    fun unusableLinksAreRefusedBeforeJoining() {
        assertThrows(IllegalArgumentException::class.java) {
            JoinReview.from(JSONObject().put("ok", false).put("error", "bad link"), null)
        }
        assertThrows(IllegalArgumentException::class.java) {
            JoinReview.from(response("Desk", expired = true), null)
        }
    }

    @Test
    fun pairingPromptKeepsItsApprovalState() {
        fun prompt(extra: String) = UniSyncBridge.parseEngineStatus(
            JSONObject(
                """{"nearby_pairing": {"request_id": "r", "device_name": "Desk", "platform": "macOS",
                    "verification_code": "", "incoming": true$extra}}"""
            )
        ).nearbyPairing!!
        assertFalse(prompt("").approved)
        assertTrue(prompt(", \"approved\": true").approved)
    }
}
