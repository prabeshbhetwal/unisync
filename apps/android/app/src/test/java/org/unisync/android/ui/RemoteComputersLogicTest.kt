package org.unisync.android.ui

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.ui.screens.IncomingMode
import org.unisync.android.ui.screens.LocalOnlyCapability
import org.unisync.android.ui.screens.RemoteChangeStatus
import org.unisync.android.ui.screens.RemoteComputersLogic
import org.unisync.android.ui.screens.RemotePlatform
import org.unisync.android.ui.screens.RemoteScope

/**
 * PRO-86 Wave 2 — paired computers: `remote.*` decoding plus scope, local-only and
 * offline gating rules (REMOTE_AND_SHARE.md).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RemoteComputersLogicTest {

    private fun snapshotJson(
        online: Boolean = true,
        authorized: Boolean = true,
        scopes: List<String> = listOf("startup", "work_safe", "sync_policy", "diagnostics_read"),
        platform: String = "macos",
        displaySession: String = "native"
    ): JSONObject {
        val o = JSONObject()
            .put("host_device_id", "host-1")
            .put("host_name", "Studio Mac")
            .put("platform", platform)
            .put("display_session", displaySession)
            .put("online", online)
            .put("authorized", authorized)
            .put("granted_scopes", JSONArray(scopes))
            .put("startup_enabled", true)
            .put("hotkey_preset", "Default")
            .put("available_hotkey_presets", JSONArray(listOf("Default", "Gaming")))
            .put("work_safe", false)
            .put("auto_sync", true)
            .put("incoming_mode", "size_limit")
            .put("limit_bytes", 1048576L)
            .put(
                "local_only_statuses",
                JSONArray()
                    .put(JSONObject().put("capability", "os_accessibility").put("enabled", true))
                    .put(JSONObject().put("capability", "backup_passphrase").put("enabled", JSONObject.NULL))
            )
        if (!online) o.put("last_seen_ms", 1700000000000L)
        return o
    }

    // ── Decoding ─────────────────────────────────────────────────────────

    @Test
    fun `listHosts decodes hosts with and without snapshots`() {
        val data = JSONObject().put(
            "hosts",
            JSONArray()
                .put(
                    JSONObject()
                        .put("device_id", "dev-1")
                        .put("host_name", "Studio Mac")
                        .put("platform", "macos")
                        .put("online", true)
                        .put("authorized", true)
                        .put("snapshot", snapshotJson())
                        .put("last_seen_ms", JSONObject.NULL)
                )
                .put(
                    JSONObject()
                        .put("device_id", "dev-2")
                        .put("host_name", "Office PC")
                        .put("platform", "windows")
                        .put("online", false)
                        .put("authorized", false)
                        .put("last_seen_ms", 1700000000000L)
                )
        )
        val hosts = RemoteComputersLogic.parseHosts(data)
        assertEquals(2, hosts.size)
        val mac = hosts[0]
        assertEquals("dev-1", mac.deviceId)
        assertEquals(RemotePlatform.MACOS, mac.platform)
        assertTrue(mac.online)
        assertEquals("On Mac", mac.platform?.chipLabel)
        assertNull(mac.lastSeenMs)
        val snapshot = mac.snapshot!!
        assertEquals(
            setOf(RemoteScope.STARTUP, RemoteScope.WORK_SAFE, RemoteScope.SYNC_POLICY, RemoteScope.DIAGNOSTICS_READ),
            snapshot.grantedScopes
        )
        assertEquals(true, snapshot.startupEnabled)
        assertEquals("Default", snapshot.hotkeyPreset)
        assertEquals(listOf("Default", "Gaming"), snapshot.availableHotkeyPresets)
        assertEquals(IncomingMode.SIZE_LIMIT, snapshot.incomingMode)
        assertEquals(1048576L, snapshot.limitBytes)
        assertEquals(2, snapshot.localOnlyStatuses.size)
        assertEquals(LocalOnlyCapability.OS_ACCESSIBILITY, snapshot.localOnlyStatuses[0].capability)
        assertEquals(true, snapshot.localOnlyStatuses[0].enabled)
        assertNull(snapshot.localOnlyStatuses[1].enabled) // explicit null → unavailable

        val pc = hosts[1]
        assertEquals(RemotePlatform.WINDOWS, pc.platform)
        assertEquals("On PC", pc.platform?.chipLabel)
        assertFalse(pc.online)
        assertNull(pc.snapshot)
        assertEquals(1700000000000L, pc.lastSeenMs)
    }

    @Test
    fun `missing snapshot values decode as unavailable`() {
        val snapshot = RemoteComputersLogic.parseSnapshot(
            JSONObject()
                .put("host_device_id", "h")
                .put("host_name", "n")
                .put("platform", "linux")
                .put("display_session", "wayland")
                .put("online", true)
                .put("authorized", true)
                .put("granted_scopes", JSONArray())
        )
        assertNull(snapshot.startupEnabled)
        assertNull(snapshot.hotkeyPreset)
        assertNull(snapshot.workSafe)
        assertNull(snapshot.autoSync)
        assertNull(snapshot.incomingMode)
        assertNull(snapshot.limitBytes)
        assertTrue(snapshot.availableHotkeyPresets.isEmpty())
        assertTrue(snapshot.localOnlyStatuses.isEmpty())
        assertEquals("wayland", snapshot.displaySession)
        assertEquals("On Linux", snapshot.platform?.chipLabel)
    }

    @Test
    fun `response decoding covers every status`() {
        val statuses = listOf(
            "confirmed" to RemoteChangeStatus.CONFIRMED,
            "declined" to RemoteChangeStatus.DECLINED,
            "unauthorized" to RemoteChangeStatus.UNAUTHORIZED,
            "team_peer_forbidden" to RemoteChangeStatus.TEAM_PEER_FORBIDDEN,
            "local_approval_required" to RemoteChangeStatus.LOCAL_APPROVAL_REQUIRED,
            "unsupported_on_platform" to RemoteChangeStatus.UNSUPPORTED_ON_PLATFORM,
            "host_offline" to RemoteChangeStatus.HOST_OFFLINE,
            "invalid_request" to RemoteChangeStatus.INVALID_REQUEST
        )
        for ((wire, expected) in statuses) {
            val response = RemoteComputersLogic.parseResponse(
                JSONObject().put("status", wire).put("message", "m")
            )
            assertEquals(wire, expected, response.status)
        }
    }

    // ── Gating rules ─────────────────────────────────────────────────────

    @Test
    fun `controls are editable only for granted scopes on an online authorized host`() {
        val snapshot = RemoteComputersLogic.parseSnapshot(snapshotJson(scopes = listOf("startup")))
        assertTrue(RemoteComputersLogic.canEdit(snapshot, RemoteScope.STARTUP))
        assertFalse(RemoteComputersLogic.canEdit(snapshot, RemoteScope.WORK_SAFE))
        assertFalse(RemoteComputersLogic.canEdit(snapshot, RemoteScope.HOTKEYS))
        assertFalse(RemoteComputersLogic.canEdit(snapshot, RemoteScope.SYNC_POLICY))
    }

    @Test
    fun `offline and unauthorized snapshots are read-only`() {
        val offline = RemoteComputersLogic.parseSnapshot(snapshotJson(online = false))
        assertFalse(RemoteComputersLogic.canEdit(offline, RemoteScope.STARTUP))
        val unauthorized = RemoteComputersLogic.parseSnapshot(snapshotJson(authorized = false))
        assertFalse(RemoteComputersLogic.canEdit(unauthorized, RemoteScope.STARTUP))
        assertFalse(RemoteComputersLogic.canEdit(null, RemoteScope.STARTUP))
    }

    @Test
    fun `local-only indicators and display session require diagnostics_read`() {
        val withDiag = RemoteComputersLogic.parseSnapshot(snapshotJson(scopes = listOf("diagnostics_read")))
        assertTrue(RemoteComputersLogic.localOnlyVisible(withDiag))
        assertTrue(RemoteComputersLogic.displaySessionVisible(withDiag))
        val withoutDiag = RemoteComputersLogic.parseSnapshot(snapshotJson(scopes = listOf("startup")))
        assertFalse(RemoteComputersLogic.localOnlyVisible(withoutDiag))
        assertFalse(RemoteComputersLogic.displaySessionVisible(withoutDiag))
    }

    @Test
    fun `only confirmed with a fresh snapshot confirms a change`() {
        val confirmed = RemoteComputersLogic.parseResponse(
            JSONObject().put("status", "confirmed").put("message", "ok").put("snapshot", snapshotJson())
        )
        assertTrue(RemoteComputersLogic.isConfirmed(confirmed))
        val confirmedNoSnapshot = RemoteComputersLogic.parseResponse(
            JSONObject().put("status", "confirmed").put("message", "ok")
        )
        assertFalse(RemoteComputersLogic.isConfirmed(confirmedNoSnapshot))
        val declined = RemoteComputersLogic.parseResponse(
            JSONObject().put("status", "declined").put("message", "no").put("snapshot", snapshotJson())
        )
        assertFalse(RemoteComputersLogic.isConfirmed(declined))
    }

    @Test
    fun `status messages stay truthful for offline and approval states`() {
        val offline = RemoteComputersLogic.parseResponse(JSONObject().put("status", "host_offline").put("message", ""))
        assertEquals("Computer is offline. Reconnect and refresh to enable controls.", RemoteComputersLogic.statusMessage(offline))
        val approval = RemoteComputersLogic.parseResponse(JSONObject().put("status", "local_approval_required").put("message", ""))
        assertEquals("Approve this change on the computer", RemoteComputersLogic.statusMessage(approval))
        val teamForbidden = RemoteComputersLogic.parseResponse(JSONObject().put("status", "team_peer_forbidden").put("message", ""))
        assertEquals("Team devices cannot control this computer", RemoteComputersLogic.statusMessage(teamForbidden))
    }

    // ── Change builders use exactly the listed argument keys ─────────────

    @Test
    fun `boolean change wire shape`() {
        val change = RemoteComputersLogic.buildBooleanChange("dev-1", "set_work_safe", true)
        assertEquals("dev-1", change.getString("device_id"))
        assertEquals("set_work_safe", change.getString("action"))
        assertTrue(change.getBoolean("value"))
        assertEquals(3, change.length())
    }

    @Test
    fun `hotkey change wire shape`() {
        val change = RemoteComputersLogic.buildHotkeyChange("dev-1", "Gaming")
        assertEquals("set_hotkey_preset", change.getString("action"))
        assertEquals("Gaming", change.getString("value"))
    }

    @Test
    fun `incoming policy change wire shape`() {
        val change = RemoteComputersLogic.buildIncomingPolicyChange("dev-1", IncomingMode.SIZE_LIMIT, 2048L)
        assertEquals("set_incoming_policy", change.getString("action"))
        val value = change.getJSONObject("value")
        assertEquals("size_limit", value.getString("mode"))
        assertEquals(2048L, value.getLong("limit_bytes"))
        val off = RemoteComputersLogic.buildIncomingPolicyChange("dev-1", IncomingMode.OFF, 0L)
        assertEquals(0L, off.getJSONObject("value").getLong("limit_bytes"))
    }

    @Test
    fun `optional strings reject absent, JSON null, blank and literal null fields`() {
        val snap = RemoteComputersLogic.parseSnapshot(snapshotJson()
            .put("platform", JSONObject.NULL).put("display_session", "null")
            .put("hotkey_preset", "  ").put("incoming_mode", JSONObject.NULL))
        assertNull(snap.platform)
        assertNull(snap.displaySession)
        assertNull(snap.hotkeyPreset)
        assertNull(snap.incomingMode)
        assertNull(RemoteComputersLogic.parseResponse(JSONObject()).status)
        assertNull(RemoteComputersLogic.displaySessionLabel("mir"))
        assertEquals("X11", RemoteComputersLogic.displaySessionLabel("x11"))
    }

    @Test
    fun `switching from off to size limit never reuses zero`() {
        fun limit(mode: IncomingMode, bytes: Long?) =
            RemoteComputersLogic.buildIncomingPolicyChange("dev", mode, bytes)
                .getJSONObject("value").getLong("limit_bytes")
        assertEquals(104_857_600L, limit(IncomingMode.SIZE_LIMIT, 0L))
        assertEquals(104_857_600L, limit(IncomingMode.SIZE_LIMIT, null))
        assertEquals(0L, limit(IncomingMode.TEXT_ONLY, 2048L))
    }

    @Test
    fun `a new response replaces authority including revocation with no snapshot`() {
        val data = JSONObject().put("snapshot", snapshotJson())
        fun controls(status: String) =
            RemoteComputersLogic.controls(RemoteComputersLogic.parseResponse(data.put("status", status)))
        assertTrue(RemoteComputersLogic.canEdit(controls("confirmed"), RemoteScope.STARTUP))
        for (status in listOf("host_offline", "declined", "timeout", "error", "unknown")) {
            assertNull(controls(status))
        }
        data.put("snapshot", JSONObject.NULL)
        assertNull(controls("unauthorized"))
        val revoked = RemoteComputersLogic.parseResponse(data)
        assertTrue(RemoteComputersLogic.statusMessage(revoked).contains("no grant"))
        assertNull(controls("confirmed"))
        data.put("snapshot", snapshotJson(authorized = false))
        assertNull(controls("confirmed"))
    }
}
