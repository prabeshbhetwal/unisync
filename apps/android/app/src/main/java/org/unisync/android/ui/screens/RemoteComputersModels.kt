package org.unisync.android.ui.screens

import org.json.JSONObject

/**
 * PRO-86 Wave 2 — opt-in paired computer remote controls (REMOTE_AND_SHARE.md `remote.*`).
 *
 * Wire contract (verbatim):
 * - `remote.listHosts` `{}` → `{hosts: Host[]}`
 * - `remote.fetchHost` `{device_id}` → `Response`
 * - `remote.requestChange` `Change` → `Response`
 * Only `confirmed` with a fresh snapshot confirms a change. Local-only fields never get a
 * setter. Offline state is last-known and strictly read-only.
 */

private fun JSONObject.optNullableString(key: String): String? =
    (opt(key) as? String)?.takeIf { it.isNotBlank() && it != "null" }

internal enum class RemotePlatform(val wire: String, val chipLabel: String, val displayName: String) {
    MACOS("macos", "On Mac", "Mac"),
    WINDOWS("windows", "On PC", "PC"),
    LINUX("linux", "On Linux", "Linux");

    companion object {
        fun fromWire(value: String?): RemotePlatform? = entries.firstOrNull { it.wire == value }
    }
}

internal enum class RemoteScope(val wire: String) {
    STARTUP("startup"),
    HOTKEYS("hotkeys"),
    WORK_SAFE("work_safe"),
    SYNC_POLICY("sync_policy"),
    DIAGNOSTICS_READ("diagnostics_read");

    companion object {
        fun fromWire(value: String?): RemoteScope? = entries.firstOrNull { it.wire == value }
    }
}

internal enum class LocalOnlyCapability(val wire: String, val label: String) {
    OS_ACCESSIBILITY("os_accessibility", "OS accessibility"),
    MCP_SERVER_AUTH("mcp_server_auth", "MCP server auth"),
    SCRIPT_PLUGIN_APPROVAL("script_plugin_approval", "Script & plugin approval"),
    QUICK_SAVE_FOLDER("quick_save_folder", "Quick Save folder"),
    BACKUP_PASSPHRASE("backup_passphrase", "Backup passphrase"),
    OS_PERMISSIONS("os_permissions", "OS permissions");

    companion object {
        fun fromWire(value: String?): LocalOnlyCapability? = entries.firstOrNull { it.wire == value }
    }
}

internal enum class IncomingMode(val wire: String, val label: String) {
    OFF("off", "Off"),
    TEXT_ONLY("text_only", "Text only"),
    SIZE_LIMIT("size_limit", "Size limit");

    companion object {
        fun fromWire(value: String?): IncomingMode? = entries.firstOrNull { it.wire == value }
    }
}

internal data class LocalOnlyStatus(
    val capability: LocalOnlyCapability,
    val enabled: Boolean?
)

internal data class RemoteSnapshot(
    val hostDeviceId: String,
    val hostName: String,
    val platform: RemotePlatform?,
    val displaySession: String?,
    val online: Boolean,
    val lastSeenMs: Long?,
    val authorized: Boolean,
    val grantedScopes: Set<RemoteScope>,
    val startupEnabled: Boolean?,
    val hotkeyPreset: String?,
    val availableHotkeyPresets: List<String>,
    val workSafe: Boolean?,
    val autoSync: Boolean?,
    val incomingMode: IncomingMode?,
    val limitBytes: Long?,
    val localOnlyStatuses: List<LocalOnlyStatus>
)

internal data class RemoteHost(
    val deviceId: String,
    val hostName: String,
    val platform: RemotePlatform?,
    val online: Boolean,
    val lastSeenMs: Long?,
    val authorized: Boolean,
    val snapshot: RemoteSnapshot?
)

internal enum class RemoteChangeStatus(val wire: String) {
    CONFIRMED("confirmed"),
    DECLINED("declined"),
    UNAUTHORIZED("unauthorized"),
    TEAM_PEER_FORBIDDEN("team_peer_forbidden"),
    LOCAL_APPROVAL_REQUIRED("local_approval_required"),
    UNSUPPORTED_ON_PLATFORM("unsupported_on_platform"),
    HOST_OFFLINE("host_offline"),
    INVALID_REQUEST("invalid_request"),
    TIMEOUT("timeout"),
    ERROR("error");

    companion object {
        fun fromWire(value: String?): RemoteChangeStatus? = entries.firstOrNull { it.wire == value }
    }
}

internal data class RemoteChangeResponse(
    val requestId: String?,
    val hostDeviceId: String?,
    val snapshot: RemoteSnapshot?,
    val message: String,
    val status: RemoteChangeStatus?
)

/** Pure gating rules for the paired-computers UI, unit-tested without the engine. */
internal object RemoteComputersLogic {

    /** Editable controls exist ONLY for scopes present in `granted_scopes`. */
    fun canEdit(snapshot: RemoteSnapshot?, scope: RemoteScope): Boolean =
        snapshot != null && snapshot.online && snapshot.authorized && scope in snapshot.grantedScopes

    /** A control value is renderable when the host reported it (missing = unavailable). */
    fun <T> available(value: T?): Boolean = value != null

    /**
     * Local-only indicators are visible only with the `diagnostics_read` scope and are
     * ALWAYS read-only — never render a setter for them.
     */
    fun localOnlyVisible(snapshot: RemoteSnapshot?): Boolean =
        snapshot != null && RemoteScope.DIAGNOSTICS_READ in snapshot.grantedScopes

    /** Display session (Wayland/X11) is exposed only with `diagnostics_read`, mainly for Linux. */
    fun displaySessionVisible(snapshot: RemoteSnapshot?): Boolean = localOnlyVisible(snapshot)

    /** Only `confirmed` with a fresh snapshot confirms a change. */
    fun isConfirmed(response: RemoteChangeResponse): Boolean =
        response.status == RemoteChangeStatus.CONFIRMED &&
            response.snapshot?.let { it.authorized && it.online } == true

    fun controls(response: RemoteChangeResponse?): RemoteSnapshot? =
        response?.takeIf(::isConfirmed)?.snapshot

    fun displaySessionLabel(session: String?): String? = when (session) {
        "x11" -> "X11"
        "wayland" -> "Wayland"
        else -> null
    }

    /** Truthful banner text for a non-confirmed response. */
    fun statusMessage(response: RemoteChangeResponse): String = when (
        if (response.snapshot?.authorized == false) RemoteChangeStatus.UNAUTHORIZED else response.status
    ) {
        RemoteChangeStatus.CONFIRMED -> when {
            isConfirmed(response) -> response.message.ifBlank { "Change confirmed" }
            response.snapshot?.online == false -> "Computer is offline"
            else -> "No current settings received. Refresh before trying again."
        }
        RemoteChangeStatus.DECLINED -> response.message.ifBlank { "The computer declined the change" }
        RemoteChangeStatus.UNAUTHORIZED -> "This phone has no grant from the computer. Grant access on the computer to enable controls."
        RemoteChangeStatus.TEAM_PEER_FORBIDDEN -> "Team devices cannot control this computer"
        RemoteChangeStatus.LOCAL_APPROVAL_REQUIRED -> "Approve this change on the computer"
        RemoteChangeStatus.UNSUPPORTED_ON_PLATFORM -> "Not supported on this computer"
        RemoteChangeStatus.HOST_OFFLINE -> "Computer is offline. Reconnect and refresh to enable controls."
        RemoteChangeStatus.TIMEOUT -> "Computer did not respond. Refresh before trying again."
        RemoteChangeStatus.ERROR -> response.message.ifBlank { "Could not reach the computer" }
        RemoteChangeStatus.INVALID_REQUEST -> response.message.ifBlank { "Invalid request" }
        null -> response.message.ifBlank { "No response from computer" }
    }

    fun parseHosts(data: JSONObject): List<RemoteHost> {
        val arr = data.optJSONArray("hosts") ?: return emptyList()
        return (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            RemoteHost(
                deviceId = o.optString("device_id"),
                hostName = o.optString("host_name"),
                platform = RemotePlatform.fromWire(o.optNullableString("platform")),
                online = o.optBoolean("online", false),
                lastSeenMs = if (o.has("last_seen_ms") && !o.isNull("last_seen_ms")) o.optLong("last_seen_ms") else null,
                authorized = o.optBoolean("authorized", false),
                snapshot = o.optJSONObject("snapshot")?.let { parseSnapshot(it) }
            )
        }
    }

    fun parseSnapshot(o: JSONObject): RemoteSnapshot {
        val scopes = o.optJSONArray("granted_scopes")?.let { arr ->
            (0 until arr.length()).mapNotNull { RemoteScope.fromWire(arr.optString(it)) }.toSet()
        }.orEmpty()
        val presets = o.optJSONArray("available_hotkey_presets")?.let { arr ->
            (0 until arr.length()).mapNotNull { arr.optString(it).takeIf { p -> p.isNotBlank() } }
        }.orEmpty()
        val statuses = o.optJSONArray("local_only_statuses")?.let { arr ->
            (0 until arr.length()).mapNotNull { i ->
                val s = arr.optJSONObject(i) ?: return@mapNotNull null
                val capability = LocalOnlyCapability.fromWire(s.optNullableString("capability"))
                    ?: return@mapNotNull null
                LocalOnlyStatus(
                    capability = capability,
                    enabled = if (s.has("enabled") && !s.isNull("enabled")) s.optBoolean("enabled") else null
                )
            }
        }.orEmpty()
        return RemoteSnapshot(
            hostDeviceId = o.optString("host_device_id"),
            hostName = o.optString("host_name"),
            platform = RemotePlatform.fromWire(o.optNullableString("platform")),
            displaySession = o.optNullableString("display_session"),
            online = o.optBoolean("online", false),
            lastSeenMs = if (o.has("last_seen_ms") && !o.isNull("last_seen_ms")) o.optLong("last_seen_ms") else null,
            authorized = o.optBoolean("authorized", false),
            grantedScopes = scopes,
            startupEnabled = if (o.has("startup_enabled") && !o.isNull("startup_enabled")) o.optBoolean("startup_enabled") else null,
            hotkeyPreset = o.optNullableString("hotkey_preset"),
            availableHotkeyPresets = presets,
            workSafe = if (o.has("work_safe") && !o.isNull("work_safe")) o.optBoolean("work_safe") else null,
            autoSync = if (o.has("auto_sync") && !o.isNull("auto_sync")) o.optBoolean("auto_sync") else null,
            incomingMode = IncomingMode.fromWire(o.optNullableString("incoming_mode")),
            limitBytes = if (o.has("limit_bytes") && !o.isNull("limit_bytes")) o.optLong("limit_bytes") else null,
            localOnlyStatuses = statuses
        )
    }

    fun parseResponse(data: JSONObject): RemoteChangeResponse = RemoteChangeResponse(
        requestId = data.optNullableString("request_id"),
        hostDeviceId = data.optNullableString("host_device_id"),
        snapshot = data.optJSONObject("snapshot")?.let { parseSnapshot(it) },
        message = data.optNullableString("message").orEmpty(),
        status = RemoteChangeStatus.fromWire(data.optNullableString("status"))
    )

    /** Builds a `Change` for `remote.requestChange` using exactly the listed argument keys. */
    fun buildBooleanChange(deviceId: String, action: String, value: Boolean): JSONObject =
        JSONObject().put("device_id", deviceId).put("action", action).put("value", value)

    fun buildHotkeyChange(deviceId: String, preset: String): JSONObject =
        JSONObject().put("device_id", deviceId).put("action", "set_hotkey_preset").put("value", preset)

    fun buildIncomingPolicyChange(deviceId: String, mode: IncomingMode, limitBytes: Long?): JSONObject {
        val bytes = when (mode) {
            IncomingMode.SIZE_LIMIT -> limitBytes?.takeIf { it in 1L..9_007_199_254_740_991L } ?: 104_857_600L
            IncomingMode.OFF, IncomingMode.TEXT_ONLY -> 0L
        }
        return JSONObject()
            .put("device_id", deviceId)
            .put("action", "set_incoming_policy")
            .put(
                "value",
                JSONObject().put("mode", mode.wire).put("limit_bytes", bytes)
            )
    }
}
