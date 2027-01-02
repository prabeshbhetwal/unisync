package org.unisync.android.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.ui.platform.LocalContext
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.compose.currentStateAsState
import androidx.lifecycle.viewmodel.compose.viewModel
import org.unisync.android.ui.components.findActivity
import androidx.compose.runtime.DisposableEffect
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.PeerAvatarCircle
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SwitchRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncFilterChips
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSearchField
import org.unisync.android.ui.components.peerPlatformIcon
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.absoluteTime
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.state.relativeTime
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncCode
import org.unisync.android.ui.theme.UniSyncMicro
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.Locale

// =============================================================================
// Domain Models & Wire Contract Enums (Canonical PRO-81 `dispatch.*` Schema)
// =============================================================================

internal enum class DispatchSection(val label: String) {
    COMPOSE("Dispatch"),
    RECEIPTS("Receipts"),
    HISTORY("History")
}

internal enum class DispatchMode(val label: String) {
    TEAM_SEND("Team Send"),
    SPLIT_ROUTE("Send different clips")
}

internal enum class TeamSendScope(val label: String) {
    ENTIRE_TEAM("Entire Team"),
    INDIVIDUAL("Choose Recipients")
}

internal enum class DispatchShieldPolicy(
    val wireValue: String,
    val label: String,
    val description: String
) {
    ALLOW_OVERRIDE(
        wireValue = "allow_override",
        label = "Auto-Exclude",
        description = "Blocks secrets & personal items by default; 2-step override narrows TTL to 15m."
    ),
    STRICT(
        wireValue = "strict",
        label = "Strict Block",
        description = "Blocks every shielded item; overrides are disabled."
    ),
    EXCLUDE_BLOCKED(
        wireValue = "exclude_blocked",
        label = "Drop Blocked",
        description = "Automatically drops blocked items before sending clean clips."
    );

    companion object {
        fun fromWire(raw: String?): DispatchShieldPolicy =
            entries.firstOrNull { it.wireValue == raw?.trim()?.lowercase(Locale.ROOT) } ?: ALLOW_OVERRIDE
    }
}

internal enum class DispatchTargetSpace(val wireValue: String, val label: String) {
    WORK("work", "Work Space"),
    PERSONAL("personal", "Personal Space");

    companion object {
        fun fromWire(raw: String?): DispatchTargetSpace =
            entries.firstOrNull { it.wireValue == raw?.trim()?.lowercase(Locale.ROOT) } ?: WORK
    }
}

internal enum class DispatchTtlPreset(val secs: Long, val label: String) {
    EPHEMERAL_15M(900L, "15m Ephemeral"),
    SESSION_4H(14_400L, "Session 4h"),
    TODAY(57_600L, "Today"),
    PERSISTENT(0L, "Persistent");

    companion object {
        const val OVERRIDE_MAX_TTL_SECS: Long = 900L

        fun labelFor(secs: Long): String =
            entries.firstOrNull { it.secs == secs }?.label ?: when {
                secs <= 0L -> "Persistent"
                secs < 3_600L -> "${(secs / 60L).coerceAtLeast(1L)}m"
                else -> "${secs / 3_600L}h"
            }
    }
}

internal enum class DispatchPoolFilter(val label: String) {
    UNASSIGNED("Unassigned"),
    ALL("All"),
    IMAGE("Images"),
    FILE("Files"),
    CODE("Code"),
    LINK("Links")
}

internal enum class DispatchHistoryDirection(val wireValue: String, val label: String) {
    OUTGOING("outgoing", "Outgoing"),
    INCOMING("incoming", "Incoming"),
    ALL("all", "All")
}

internal enum class DispatchWireState(val wireValue: String) {
    QUEUED_OFFLINE("QueuedOffline"),
    OFFERING("Offering"),
    AWAITING_CONSENT("AwaitingConsent"),
    STREAMING("Streaming"),
    ACCEPTED_VERIFIED("AcceptedVerified"),
    DECLINED("Declined"),
    FAILED("Failed"),
    CANCELLED("Cancelled"),
    UNKNOWN("Unknown");

    val isTerminal: Boolean
        get() = this == ACCEPTED_VERIFIED || this == DECLINED || this == FAILED || this == CANCELLED

    val isCancellable: Boolean
        get() = this == QUEUED_OFFLINE || this == OFFERING || this == AWAITING_CONSENT || this == STREAMING

    val isRetryable: Boolean
        get() = this == DECLINED || this == FAILED || this == CANCELLED

    companion object {
        fun fromWire(raw: String?): DispatchWireState {
            val clean = raw?.trim().orEmpty()
            return entries.firstOrNull { it.wireValue.equals(clean, ignoreCase = true) } ?: UNKNOWN
        }
    }
}

internal enum class ClipAvailability(val wireValue: String) {
    LOCAL_CACHED("local_cached"),
    REMOTE_ONLINE("remote_online"),
    REMOTE_OFFLINE("remote_offline");

    companion object {
        fun fromWire(raw: String?): ClipAvailability =
            entries.firstOrNull { it.wireValue == raw?.trim()?.lowercase(Locale.ROOT) } ?: REMOTE_OFFLINE
    }
}

internal enum class ClipOcrStatus(val wireValue: String) {
    NOT_APPLICABLE("not_applicable"),
    PENDING("pending"),
    COMPLETED("completed");

    companion object {
        fun fromWire(raw: String?): ClipOcrStatus =
            entries.firstOrNull { it.wireValue == raw?.trim()?.lowercase(Locale.ROOT) } ?: NOT_APPLICABLE
    }
}

internal data class TeamRosterDevice(
    val id: String,
    val name: String,
    val online: Boolean
)

internal data class TeamRosterMember(
    val id: String,
    val name: String,
    val devices: List<TeamRosterDevice>
) {
    val initials: String get() = TeamDispatchLogic.computeInitials(name)
}

internal data class TeamRoster(
    val id: String,
    val name: String,
    val members: List<TeamRosterMember>
) {
    val monogram: String get() = TeamDispatchLogic.computeInitials(name)
}

internal data class DispatchClip(
    val id: String,
    val primaryType: String,
    val previewText: String,
    val fileName: String?,
    val urlTitle: String?,
    val isCodeSnippet: Boolean,
    val codeLanguage: String?,
    val colorHex: String?,
    val isOtp: Boolean,
    val otpService: String?,
    val originDeviceId: String,
    val originDeviceName: String,
    val totalSizeBytes: Long,
    val createdMs: Long,
    val updatedMs: Long,
    val spaceId: DispatchTargetSpace,
    val blobCached: Boolean,
    val availability: ClipAvailability,
    val ocrStatus: ClipOcrStatus,
    val isPinned: Boolean,
    val sourceAppName: String?,
    val reviewVersion: String? = null,
    val copiedMs: Long = createdMs
) {
    val readyForDispatch: Boolean
        get() = blobCached && availability == ClipAvailability.LOCAL_CACHED
}

internal data class DispatchClipsResult(
    val spacesEnabled: Boolean,
    val localUserId: String,
    val localDeviceId: String,
    val missingIds: List<String>,
    val clips: List<DispatchClip>
)

internal data class ShieldFinding(
    val itemId: String,
    val ruleId: String,
    val layer: Int,
    val severity: String,
    val label: String,
    val reason: String,
    val maskedPreview: String,
    val overridable: Boolean
) {
    val isBlock: Boolean get() = severity.equals("block", ignoreCase = true)
    val isPersonalGuard: Boolean get() = ruleId == "PersonalSpaceGuard"
}

internal data class ClipShieldVerdict(
    val itemId: String,
    val excludedByDefault: Boolean,
    val pendingOcrAdvisory: Boolean,
    val recommendedTtlSecs: Long?,
    val findings: List<ShieldFinding>
) {
    val primaryFinding: ShieldFinding?
        get() = findings.firstOrNull { it.isBlock } ?: findings.firstOrNull()

    val isOverridable: Boolean
        get() {
            val blocks = findings.filter { it.isBlock }
            return if (blocks.isEmpty()) true else blocks.all { it.overridable }
        }
}

internal data class ShieldScreenResult(
    val spacesEnabled: Boolean,
    val cleanCount: Int,
    val excludedCount: Int,
    val pendingOcrCount: Int,
    val recommendedOverrideTtlSecs: Long,
    val verdicts: Map<String, ClipShieldVerdict>
)

internal data class DeviceDispatchReceipt(
    val dispatchId: String,
    val recipientUserId: String,
    val recipientUserName: String,
    val recipientInitials: String,
    val recipientDeviceId: String,
    val recipientDeviceName: String,
    val recipientPlatform: String,
    val itemCount: Int,
    val acceptedItemCount: Int,
    val totalBytes: Long,
    val transferredBytes: Long,
    val state: DispatchWireState,
    val cancellable: Boolean,
    val retryable: Boolean,
    val blake3Receipt: String?,
    val error: String?,
    val updatedAtMs: Long
) {
    val canCancel: Boolean get() = cancellable && !state.isTerminal
    val canRetry: Boolean get() = retryable && state.isRetryable
}

internal data class BatchDispatchReceipt(
    val batchId: String,
    val teamCircleId: String,
    val teamCircleName: String,
    val createdAtMs: Long,
    val ttlSecs: Long,
    val activeDevices: Int,
    val totalDevices: Int,
    val progressPercent: Int,
    val excludedItemIds: List<String>,
    val deviceReceipts: List<DeviceDispatchReceipt>
)

internal data class DispatchHistoryItem(
    val itemIndex: Int,
    val teamItemId: String,
    val sourcePasteId: String?,
    val primaryType: String,
    val titlePreview: String,
    val totalSizeBytes: Long,
    val senderOverriddenSecret: Boolean,
    val decision: String
)

internal data class DispatchHistoryEntry(
    val dispatchId: String,
    val batchId: String?,
    val teamCircleId: String,
    val teamCircleName: String,
    val direction: String,
    val senderUserId: String,
    val senderUserName: String,
    val senderDeviceId: String,
    val senderDeviceName: String,
    val recipientUserId: String,
    val recipientUserName: String,
    val recipientInitials: String,
    val recipientDeviceId: String,
    val recipientDeviceName: String,
    val state: DispatchWireState,
    val cancellable: Boolean,
    val retryable: Boolean,
    val note: String?,
    val itemCount: Int,
    val acceptedItemCount: Int,
    val totalBytes: Long,
    val transferredBytes: Long,
    val blake3Receipt: String?,
    val error: String?,
    val expiresAtMs: Long?,
    val createdAtMs: Long,
    val updatedAtMs: Long,
    val items: List<DispatchHistoryItem>
) {
    val canCancel: Boolean get() = cancellable && !state.isTerminal
    val canRetry: Boolean get() = retryable && state.isRetryable && direction == "outgoing"
}

internal data class CancelDispatchResult(
    val dispatchId: String,
    val cancelled: Boolean,
    val state: DispatchWireState,
    val error: String?,
    val updatedAtMs: Long
)

internal data class RetryDispatchResult(
    val retriedFromDispatchId: String,
    val batch: BatchDispatchReceipt
)

internal data class SplitRouteEntry(
    val recipientUserId: String,
    val recipientDeviceIds: List<String>,
    val itemIds: List<String>,
    val note: String?,
    val overriddenSecretItemIds: List<String>
)

internal data class DispatchValidationResult(
    val isValid: Boolean,
    val errorMessage: String? = null,
    val effectiveItemIds: List<String> = emptyList(),
    val effectiveOverriddenIds: List<String> = emptyList(),
    val effectiveTtlSecs: Long = DispatchTtlPreset.SESSION_4H.secs,
    val targetMemberCount: Int = 0,
    val targetDeviceCount: Int = 0,
    val routes: List<SplitRouteEntry> = emptyList(),
    val reviewVersions: Map<String, String> = emptyMap()
)

// =============================================================================
// Bridge Transport & Typed Repository (Calls UniSyncBridge.workspace on IO)
// =============================================================================

internal fun interface WorkspaceTransport {
    fun call(operation: String, args: JSONObject): JSONObject
}

private val DefaultWorkspaceTransport = WorkspaceTransport { operation, args ->
    UniSyncBridge.workspace(operation, args)
}

internal class TeamDispatchRepository(
    private val transport: WorkspaceTransport = DefaultWorkspaceTransport
) {
    private suspend fun invoke(operation: String, args: JSONObject = JSONObject()): JSONObject =
        withContext(Dispatchers.IO) {
            transport.call(operation, args)
        }

    suspend fun listTeams(): List<TeamRoster> =
        TeamDispatchWireCodec.parseTeamsList(invoke("teams.list", JSONObject()))

    suspend fun loadClips(
        ids: List<String>? = null,
        query: String? = null,
        kind: String? = null,
        limit: Int = 100
    ): DispatchClipsResult = TeamDispatchWireCodec.parseClipsResponse(
        invoke("dispatch.clips", TeamDispatchWireCodec.buildClipsRequest(ids, query, kind, limit))
    )

    suspend fun screenItems(
        itemIds: List<String>,
        targetSpace: DispatchTargetSpace = DispatchTargetSpace.WORK
    ): ShieldScreenResult = TeamDispatchWireCodec.parseScreenResponse(
        invoke("dispatch.screen", TeamDispatchWireCodec.buildScreenRequest(itemIds, targetSpace))
    )

    suspend fun send(
        teamCircleId: String,
        itemIds: List<String>,
        reviewVersions: Map<String, String>,
        recipientUserIds: List<String> = emptyList(),
        recipientDeviceIds: List<String> = emptyList(),
        onlineOnly: Boolean = false,
        ttlSecs: Long = DispatchTtlPreset.SESSION_4H.secs,
        note: String? = null,
        shieldPolicy: DispatchShieldPolicy = DispatchShieldPolicy.ALLOW_OVERRIDE,
        targetSpace: DispatchTargetSpace = DispatchTargetSpace.WORK,
        overriddenSecretItemIds: List<String> = emptyList()
    ): BatchDispatchReceipt = TeamDispatchWireCodec.parseBatchReceipt(
        invoke(
            "dispatch.send",
            TeamDispatchWireCodec.buildSendRequest(
                teamCircleId = teamCircleId,
                itemIds = itemIds,
                reviewVersions = reviewVersions,
                recipientUserIds = recipientUserIds,
                recipientDeviceIds = recipientDeviceIds,
                onlineOnly = onlineOnly,
                ttlSecs = ttlSecs,
                note = note,
                shieldPolicy = shieldPolicy,
                targetSpace = targetSpace,
                overriddenSecretItemIds = overriddenSecretItemIds
            )
        )
    )

    suspend fun splitRoute(
        teamCircleId: String,
        routes: List<SplitRouteEntry>,
        reviewVersions: Map<String, String>,
        ttlSecs: Long = DispatchTtlPreset.SESSION_4H.secs,
        shieldPolicy: DispatchShieldPolicy = DispatchShieldPolicy.ALLOW_OVERRIDE,
        targetSpace: DispatchTargetSpace = DispatchTargetSpace.WORK,
        overriddenSecretItemIds: List<String> = emptyList()
    ): BatchDispatchReceipt = TeamDispatchWireCodec.parseBatchReceipt(
        invoke(
            "dispatch.split_route",
            TeamDispatchWireCodec.buildSplitRouteRequest(
                teamCircleId = teamCircleId,
                routes = routes,
                reviewVersions = reviewVersions,
                ttlSecs = ttlSecs,
                shieldPolicy = shieldPolicy,
                targetSpace = targetSpace,
                overriddenSecretItemIds = overriddenSecretItemIds
            )
        )
    )

    suspend fun listReceipts(
        teamCircleId: String? = null,
        batchId: String? = null,
        limit: Int = 20
    ): List<BatchDispatchReceipt> = TeamDispatchWireCodec.parseReceiptsResponse(
        invoke("dispatch.receipts", TeamDispatchWireCodec.buildReceiptsRequest(teamCircleId, batchId, limit))
    )

    suspend fun listHistory(
        teamCircleId: String? = null,
        direction: DispatchHistoryDirection = DispatchHistoryDirection.OUTGOING,
        limit: Int = 50,
        includeItems: Boolean = true
    ): List<DispatchHistoryEntry> = TeamDispatchWireCodec.parseHistoryResponse(
        invoke("dispatch.history", TeamDispatchWireCodec.buildHistoryRequest(teamCircleId, direction, limit, includeItems))
    )

    suspend fun cancelDispatch(dispatchId: String): CancelDispatchResult =
        TeamDispatchWireCodec.parseCancelResponse(
            invoke("dispatch.cancel", TeamDispatchWireCodec.buildCancelRequest(dispatchId))
        )

    suspend fun retryDispatch(dispatchId: String, ttlSecs: Long? = null): RetryDispatchResult =
        TeamDispatchWireCodec.parseRetryResponse(
            invoke("dispatch.retry", TeamDispatchWireCodec.buildRetryRequest(dispatchId, ttlSecs))
        )
}

// =============================================================================
// Canonical JSON Codec (100% Aligned With PRO-81 Wire Contract)
// =============================================================================

internal object TeamDispatchWireCodec {
    private fun JSONObject.optCleanString(key: String): String? =
        if (has(key) && !isNull(key)) {
            optString(key).takeIf { it.isNotEmpty() && it != "null" }
        } else {
            null
        }

    private fun JSONObject.optNullableLong(key: String): Long? =
        if (has(key) && !isNull(key)) optLong(key) else null

    private fun parseStringList(arr: JSONArray?): List<String> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val value = arr.optString(i).trim()
                if (value.isNotEmpty() && value != "null") add(value)
            }
        }
    }

    fun buildClipsRequest(
        ids: List<String>? = null,
        query: String? = null,
        kind: String? = null,
        limit: Int = 100
    ): JSONObject = JSONObject().apply {
        val cleanIds = ids?.map { it.trim() }?.filter { it.isNotEmpty() }?.distinct().orEmpty()
        if (ids != null) {
            put("ids", JSONArray(cleanIds))
        }
        query?.trim()?.takeIf { it.isNotEmpty() }?.let { put("query", it) }
        kind?.trim()?.takeIf { it.isNotEmpty() }?.let { put("kind", it) }
        put("limit", limit.coerceIn(1, 200))
    }

    fun buildScreenRequest(
        itemIds: List<String>,
        targetSpace: DispatchTargetSpace = DispatchTargetSpace.WORK
    ): JSONObject = JSONObject().apply {
        put("item_ids", JSONArray(itemIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()))
        put("target_space", targetSpace.wireValue)
    }

    private fun encodeReviewVersions(itemIds: List<String>, versions: Map<String, String>) =
        JSONObject().apply {
            for (id in itemIds.distinct()) {
                val version = versions[id]
                require(!version.isNullOrBlank()) { "Refresh and review the selected clips before sending." }
                put(id, version)
            }
        }

    fun buildSendRequest(
        teamCircleId: String,
        itemIds: List<String>,
        reviewVersions: Map<String, String>,
        recipientUserIds: List<String> = emptyList(),
        recipientDeviceIds: List<String> = emptyList(),
        onlineOnly: Boolean = false,
        ttlSecs: Long = DispatchTtlPreset.SESSION_4H.secs,
        note: String? = null,
        shieldPolicy: DispatchShieldPolicy = DispatchShieldPolicy.ALLOW_OVERRIDE,
        targetSpace: DispatchTargetSpace = DispatchTargetSpace.WORK,
        overriddenSecretItemIds: List<String> = emptyList()
    ): JSONObject = JSONObject().apply {
        put("team_circle_id", teamCircleId.trim())
        put("item_ids", JSONArray(itemIds.distinct()))
        put("review_versions", encodeReviewVersions(itemIds, reviewVersions))
        require(recipientDeviceIds.isNotEmpty() && recipientDeviceIds.none { it.isBlank() }) {
            "Review the recipient devices before sending."
        }
        val cleanUsers = recipientUserIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        if (cleanUsers.isNotEmpty()) put("recipient_user_ids", JSONArray(cleanUsers))
        val cleanDevices = recipientDeviceIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        if (cleanDevices.isNotEmpty()) put("recipient_device_ids", JSONArray(cleanDevices))
        put("online_only", onlineOnly)
        put("ttl_secs", ttlSecs)
        note?.trim()?.takeIf { it.isNotEmpty() }?.let { put("note", it) }
        put("shield_policy", shieldPolicy.wireValue)
        put("target_space", targetSpace.wireValue)
        val cleanOverrides = overriddenSecretItemIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        if (cleanOverrides.isNotEmpty()) put("overridden_secret_item_ids", JSONArray(cleanOverrides))
    }

    fun buildSplitRouteRequest(
        teamCircleId: String,
        routes: List<SplitRouteEntry>,
        reviewVersions: Map<String, String>,
        ttlSecs: Long = DispatchTtlPreset.SESSION_4H.secs,
        shieldPolicy: DispatchShieldPolicy = DispatchShieldPolicy.ALLOW_OVERRIDE,
        targetSpace: DispatchTargetSpace = DispatchTargetSpace.WORK,
        overriddenSecretItemIds: List<String> = emptyList()
    ): JSONObject = JSONObject().apply {
        put("team_circle_id", teamCircleId.trim())
        put("review_versions", encodeReviewVersions(routes.flatMap { it.itemIds }, reviewVersions))
        put("ttl_secs", ttlSecs)
        put("shield_policy", shieldPolicy.wireValue)
        put("target_space", targetSpace.wireValue)
        val cleanTopOverrides = overriddenSecretItemIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        if (cleanTopOverrides.isNotEmpty()) put("overridden_secret_item_ids", JSONArray(cleanTopOverrides))
        put(
            "routes",
            JSONArray().apply {
                routes.forEach { route ->
                    put(
                        JSONObject().apply {
                            put("recipient_user_id", route.recipientUserId.trim())
                            put("recipient_device_ids", JSONArray(route.recipientDeviceIds.distinct()))
                            put("item_ids", JSONArray(route.itemIds.distinct()))
                            route.note?.trim()?.takeIf { it.isNotEmpty() }?.let { put("note", it) }
                            val routeOverrides = route.overriddenSecretItemIds.distinct()
                            if (routeOverrides.isNotEmpty()) {
                                put("overridden_secret_item_ids", JSONArray(routeOverrides))
                            }
                        }
                    )
                }
            }
        )
    }

    fun buildReceiptsRequest(
        teamCircleId: String? = null,
        batchId: String? = null,
        limit: Int = 20
    ): JSONObject = JSONObject().apply {
        teamCircleId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("team_circle_id", it) }
        batchId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("batch_id", it) }
        put("limit", limit.coerceIn(1, 100))
    }

    fun buildHistoryRequest(
        teamCircleId: String? = null,
        direction: DispatchHistoryDirection = DispatchHistoryDirection.OUTGOING,
        limit: Int = 50,
        includeItems: Boolean = true
    ): JSONObject = JSONObject().apply {
        teamCircleId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("team_circle_id", it) }
        put("direction", direction.wireValue)
        put("limit", limit.coerceIn(1, 200))
        put("include_items", includeItems)
    }

    fun buildCancelRequest(dispatchId: String): JSONObject =
        JSONObject().put("dispatch_id", dispatchId.trim())

    fun buildRetryRequest(dispatchId: String, ttlSecs: Long? = null): JSONObject =
        JSONObject().apply {
            put("dispatch_id", dispatchId.trim())
            if (ttlSecs != null) put("ttl_secs", ttlSecs)
        }

    fun parseTeamsList(json: JSONObject): List<TeamRoster> {
        val teamsArr = json.optJSONArray("teams") ?: return emptyList()
        return buildList(teamsArr.length()) {
            for (i in 0 until teamsArr.length()) {
                val t = teamsArr.optJSONObject(i) ?: continue
                val teamId = t.optCleanString("id") ?: continue
                val teamName = t.optCleanString("name") ?: "Team"
                val membersArr = t.optJSONArray("members") ?: JSONArray()
                val members = buildList(membersArr.length()) {
                    for (mIdx in 0 until membersArr.length()) {
                        val m = membersArr.optJSONObject(mIdx) ?: continue
                        val memberId = m.optCleanString("id") ?: continue
                        val memberName = m.optCleanString("name") ?: "Teammate"
                        val devArr = m.optJSONArray("devices") ?: JSONArray()
                        val devices = buildList(devArr.length()) {
                            for (dIdx in 0 until devArr.length()) {
                                val d = devArr.optJSONObject(dIdx) ?: continue
                                val devId = d.optCleanString("id") ?: continue
                                val devName = d.optCleanString("name") ?: "Device"
                                add(
                                    TeamRosterDevice(
                                        id = devId,
                                        name = devName,
                                        online = d.optBoolean("online", false)
                                    )
                                )
                            }
                        }
                        add(TeamRosterMember(id = memberId, name = memberName, devices = devices))
                    }
                }
                add(TeamRoster(id = teamId, name = teamName, members = members))
            }
        }
    }

    fun parseClipsResponse(json: JSONObject): DispatchClipsResult {
        val arr = json.optJSONArray("clips") ?: JSONArray()
        val clips = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val id = o.optCleanString("id") ?: continue
                add(
                    DispatchClip(
                        id = id,
                        primaryType = o.optCleanString("primary_type") ?: "Text",
                        previewText = o.optString("preview_text", ""),
                        fileName = o.optCleanString("file_name"),
                        urlTitle = o.optCleanString("url_title"),
                        isCodeSnippet = o.optBoolean("is_code_snippet", false),
                        codeLanguage = o.optCleanString("code_language"),
                        colorHex = o.optCleanString("color_hex"),
                        isOtp = o.optBoolean("is_otp", false),
                        otpService = o.optCleanString("otp_service"),
                        originDeviceId = o.optCleanString("origin_device_id").orEmpty(),
                        originDeviceName = o.optCleanString("origin_device_name") ?: "This Device",
                        totalSizeBytes = o.optLong("total_size_bytes", 0L),
                        createdMs = o.optLong("created_ms", 0L),
                        updatedMs = o.optLong("updated_ms", o.optLong("created_ms", 0L)),
                        copiedMs = o.optLong("copied_ms", o.optLong("created_ms", o.optLong("updated_ms"))),
                        spaceId = DispatchTargetSpace.fromWire(o.optCleanString("space_id")),
                        blobCached = o.optBoolean("blob_cached", false),
                        availability = ClipAvailability.fromWire(o.optCleanString("availability")),
                        ocrStatus = ClipOcrStatus.fromWire(o.optCleanString("ocr_status")),
                        isPinned = o.optBoolean("is_pinned", false),
                        sourceAppName = o.optCleanString("source_app_name"),
                        reviewVersion = (o.opt("review_version") as? String)?.takeIf { it.isNotBlank() }
                    )
                )
            }
        }
        return DispatchClipsResult(
            spacesEnabled = json.optBoolean("spaces_enabled", false),
            localUserId = json.optCleanString("local_user_id").orEmpty(),
            localDeviceId = json.optCleanString("local_device_id").orEmpty(),
            missingIds = parseStringList(json.optJSONArray("missing_ids")),
            clips = clips
        )
    }

    fun parseScreenResponse(json: JSONObject): ShieldScreenResult {
        val arr = json.optJSONArray("verdicts") ?: JSONArray()
        val map = LinkedHashMap<String, ClipShieldVerdict>(arr.length())
        for (i in 0 until arr.length()) {
            val v = arr.optJSONObject(i) ?: continue
            val itemId = v.optCleanString("item_id") ?: continue
            val fArr = v.optJSONArray("findings") ?: JSONArray()
            val findings = buildList(fArr.length()) {
                for (fIdx in 0 until fArr.length()) {
                    val f = fArr.optJSONObject(fIdx) ?: continue
                    add(
                        ShieldFinding(
                            itemId = f.optCleanString("item_id") ?: itemId,
                            ruleId = f.optCleanString("rule_id") ?: "SecretCredential",
                            layer = f.optInt("layer", 1),
                            severity = f.optCleanString("severity") ?: "block",
                            label = f.optCleanString("label") ?: "Shielded",
                            reason = f.optCleanString("reason").orEmpty(),
                            maskedPreview = f.optCleanString("masked_preview").orEmpty(),
                            overridable = f.optBoolean("overridable", true)
                        )
                    )
                }
            }
            map[itemId] = ClipShieldVerdict(
                itemId = itemId,
                excludedByDefault = v.optBoolean("excluded_by_default", false),
                pendingOcrAdvisory = v.optBoolean("pending_ocr_advisory", false),
                recommendedTtlSecs = v.optNullableLong("recommended_ttl_secs"),
                findings = findings
            )
        }
        return ShieldScreenResult(
            spacesEnabled = json.optBoolean("spaces_enabled", false),
            cleanCount = json.optInt("clean_count", 0),
            excludedCount = json.optInt("excluded_count", 0),
            pendingOcrCount = json.optInt("pending_ocr_count", 0),
            recommendedOverrideTtlSecs = json.optLong(
                "recommended_override_ttl_secs",
                DispatchTtlPreset.OVERRIDE_MAX_TTL_SECS
            ),
            verdicts = map
        )
    }

    fun parseDeviceReceipt(o: JSONObject): DeviceDispatchReceipt {
        val state = DispatchWireState.fromWire(o.optCleanString("state"))
        val userName = o.optCleanString("recipient_user_name") ?: "Teammate"
        return DeviceDispatchReceipt(
            dispatchId = o.optCleanString("dispatch_id").orEmpty(),
            recipientUserId = o.optCleanString("recipient_user_id").orEmpty(),
            recipientUserName = userName,
            recipientInitials = o.optCleanString("recipient_initials")
                ?: TeamDispatchLogic.computeInitials(userName),
            recipientDeviceId = o.optCleanString("recipient_device_id").orEmpty(),
            recipientDeviceName = o.optCleanString("recipient_device_name") ?: "Device",
            recipientPlatform = o.optCleanString("recipient_platform") ?: "Unknown",
            itemCount = o.optInt("item_count", 0),
            acceptedItemCount = o.optInt("accepted_item_count", 0),
            totalBytes = o.optLong("total_bytes", 0L),
            transferredBytes = o.optLong("transferred_bytes", 0L),
            state = state,
            cancellable = o.optBoolean("cancellable", state.isCancellable),
            retryable = o.optBoolean("retryable", state.isRetryable),
            blake3Receipt = o.optCleanString("blake3_receipt"),
            error = o.optCleanString("error"),
            updatedAtMs = o.optLong("updated_at_ms", 0L)
        )
    }

    fun parseBatchReceipt(o: JSONObject): BatchDispatchReceipt {
        val batchId = requireNotNull(o.optCleanString("batch_id")) {
            "Dispatch response missing batch_id"
        }
        val arr = o.optJSONArray("device_receipts") ?: JSONArray()
        val receipts = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val dv = arr.optJSONObject(i) ?: continue
                add(parseDeviceReceipt(dv))
            }
        }
        val activeCount = if (o.has("active_devices") && !o.isNull("active_devices")) {
            o.optInt("active_devices", 0)
        } else {
            receipts.count { !it.state.isTerminal }
        }
        val totalCount = if (o.has("total_devices") && !o.isNull("total_devices")) {
            o.optInt("total_devices", receipts.size)
        } else {
            receipts.size
        }
        return BatchDispatchReceipt(
            batchId = batchId,
            teamCircleId = o.optCleanString("team_circle_id").orEmpty(),
            teamCircleName = o.optCleanString("team_circle_name") ?: "Team",
            createdAtMs = o.optLong("created_at_ms", 0L),
            ttlSecs = o.optLong("ttl_secs", DispatchTtlPreset.SESSION_4H.secs),
            activeDevices = activeCount,
            totalDevices = totalCount,
            progressPercent = o.optInt("progress_percent", 0).coerceIn(0, 100),
            excludedItemIds = parseStringList(o.optJSONArray("excluded_item_ids")),
            deviceReceipts = receipts
        )
    }

    fun parseReceiptsResponse(json: JSONObject): List<BatchDispatchReceipt> {
        val arr = json.optJSONArray("batches") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val b = arr.optJSONObject(i) ?: continue
                if (b.optCleanString("batch_id") != null) {
                    add(parseBatchReceipt(b))
                }
            }
        }
    }

    fun parseHistoryResponse(json: JSONObject): List<DispatchHistoryEntry> {
        val arr = json.optJSONArray("dispatches") ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val dispatchId = o.optCleanString("dispatch_id") ?: continue
                val state = DispatchWireState.fromWire(o.optCleanString("state"))
                val recipientName = o.optCleanString("recipient_user_name") ?: "Teammate"
                val itemsArr = o.optJSONArray("items")
                val items = if (itemsArr == null) {
                    emptyList()
                } else {
                    buildList(itemsArr.length()) {
                        for (idx in 0 until itemsArr.length()) {
                            val it = itemsArr.optJSONObject(idx) ?: continue
                            add(
                                DispatchHistoryItem(
                                    itemIndex = it.optInt("item_index", idx),
                                    teamItemId = it.optCleanString("team_item_id").orEmpty(),
                                    sourcePasteId = it.optCleanString("source_paste_id"),
                                    primaryType = it.optCleanString("primary_type") ?: "Text",
                                    titlePreview = it.optCleanString("title_preview").orEmpty(),
                                    totalSizeBytes = it.optLong("total_size_bytes", 0L),
                                    senderOverriddenSecret = it.optBoolean("sender_overridden_secret", false),
                                    decision = it.optCleanString("decision") ?: "pending"
                                )
                            )
                        }
                    }
                }
                add(
                    DispatchHistoryEntry(
                        dispatchId = dispatchId,
                        batchId = o.optCleanString("batch_id"),
                        teamCircleId = o.optCleanString("team_circle_id").orEmpty(),
                        teamCircleName = o.optCleanString("team_circle_name") ?: "Team",
                        direction = o.optCleanString("direction") ?: "outgoing",
                        senderUserId = o.optCleanString("sender_user_id").orEmpty(),
                        senderUserName = o.optCleanString("sender_user_name") ?: "Sender",
                        senderDeviceId = o.optCleanString("sender_device_id").orEmpty(),
                        senderDeviceName = o.optCleanString("sender_device_name") ?: "Device",
                        recipientUserId = o.optCleanString("recipient_user_id").orEmpty(),
                        recipientUserName = recipientName,
                        recipientInitials = o.optCleanString("recipient_initials")
                            ?: TeamDispatchLogic.computeInitials(recipientName),
                        recipientDeviceId = o.optCleanString("recipient_device_id").orEmpty(),
                        recipientDeviceName = o.optCleanString("recipient_device_name") ?: "Device",
                        state = state,
                        cancellable = o.optBoolean("cancellable", state.isCancellable),
                        retryable = o.optBoolean("retryable", state.isRetryable),
                        note = o.optCleanString("note"),
                        itemCount = o.optInt("item_count", 0),
                        acceptedItemCount = o.optInt("accepted_item_count", 0),
                        totalBytes = o.optLong("total_bytes", 0L),
                        transferredBytes = o.optLong("transferred_bytes", 0L),
                        blake3Receipt = o.optCleanString("blake3_receipt"),
                        error = o.optCleanString("error"),
                        expiresAtMs = o.optNullableLong("expires_at_ms"),
                        createdAtMs = o.optLong("created_at_ms", 0L),
                        updatedAtMs = o.optLong("updated_at_ms", 0L),
                        items = items
                    )
                )
            }
        }
    }

    fun parseCancelResponse(json: JSONObject): CancelDispatchResult {
        val dispatchId = requireNotNull(json.optCleanString("dispatch_id")) {
            "Cancel response missing dispatch_id"
        }
        return CancelDispatchResult(
            dispatchId = dispatchId,
            cancelled = json.optBoolean("cancelled", false),
            state = DispatchWireState.fromWire(json.optCleanString("state")),
            error = json.optCleanString("error"),
            updatedAtMs = json.optLong("updated_at_ms", 0L)
        )
    }

    fun parseRetryResponse(json: JSONObject): RetryDispatchResult = RetryDispatchResult(
        retriedFromDispatchId = json.optCleanString("retried_from_dispatch_id").orEmpty(),
        batch = parseBatchReceipt(json)
    )
}

// =============================================================================
// Pure Business Logic, Validation, Routing & State Transitions (Unit-Tested)
// =============================================================================

internal data class MergedInitialClips(
    val clips: List<DispatchClip>,
    val preselectedIds: Set<String>,
    val missingInitialIds: List<String>
)

internal object TeamDispatchLogic {
    const val MAX_ITEMS_PER_ROUTE = 256

    fun computeInitials(name: String): String {
        val parts = name.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
        return when {
            parts.isEmpty() -> "TC"
            parts.size == 1 -> parts[0].take(2).uppercase(Locale.ROOT)
            else -> "${parts.first().first()}${parts.last().first()}".uppercase(Locale.ROOT)
        }
    }

    fun clipTitle(clip: DispatchClip, maskCodes: Boolean): String = when {
        clip.isOtp -> {
            val service = clip.otpService?.takeIf { it.isNotBlank() }
            when {
                maskCodes -> service?.let { "$it · code hidden" } ?: "Verification code hidden"
                else -> listOfNotNull(
                    service ?: "Verification code",
                    clip.previewText.trim().take(24).takeIf { it.isNotBlank() }
                ).joinToString(" · ")
            }
        }
        !clip.fileName.isNullOrBlank() -> clip.fileName
        !clip.urlTitle.isNullOrBlank() -> clip.urlTitle
        !clip.colorHex.isNullOrBlank() -> clip.colorHex.uppercase(Locale.ROOT)
        else -> clip.previewText.replace(Regex("\\s+"), " ").trim().take(80).ifEmpty { clip.primaryType }
    }

    fun matchesPoolSearch(clip: DispatchClip, query: String): Boolean {
        val q = query.trim().lowercase(Locale.ROOT)
        if (q.isEmpty()) return true
        val hay = listOfNotNull(
            clip.fileName,
            clip.urlTitle,
            clip.previewText,
            clip.originDeviceName,
            clip.codeLanguage,
            clip.otpService,
            clip.sourceAppName
        ).joinToString(" ").lowercase(Locale.ROOT)
        return hay.contains(q)
    }

    fun matchesPoolFilter(
        clip: DispatchClip,
        filter: DispatchPoolFilter,
        assignedUsers: Set<String>
    ): Boolean {
        val type = clip.primaryType.lowercase(Locale.ROOT)
        return when (filter) {
            DispatchPoolFilter.UNASSIGNED -> assignedUsers.isEmpty()
            DispatchPoolFilter.ALL -> true
            DispatchPoolFilter.IMAGE -> type.contains("image")
            DispatchPoolFilter.FILE -> type.contains("file") || type.contains("folder")
            DispatchPoolFilter.CODE -> clip.isCodeSnippet
            DispatchPoolFilter.LINK -> type.contains("url") || type.contains("link")
        }
    }

    /** Excludes `localUserId` from `teams.list` members so the local user is never treated as a remote recipient. */
    fun nonSelfMembers(team: TeamRoster?, localUserId: String?): List<TeamRosterMember> {
        if (team == null) return emptyList()
        val self = localUserId?.trim().orEmpty()
        if (self.isEmpty() || team.members.none { it.id.equals(self, ignoreCase = true) }) return emptyList()
        return team.members.filterNot { it.id.equals(self, ignoreCase = true) }
    }

    fun retainSelectedDevices(
        members: List<TeamRosterMember>,
        existing: Map<String, Set<String>>
    ): Map<String, Set<String>> = buildMap {
        members.forEach { member ->
            val retained = existing[member.id].orEmpty().intersect(member.devices.map { it.id }.toSet())
            if (retained.isNotEmpty()) put(member.id, retained)
        }
    }

    /** Merges the recent clip pool with any explicitly fetched `initialIds`, preserving order and surfacing missing IDs. */
    fun mergePoolAndInitialClips(
        pool: DispatchClipsResult,
        initialFetch: DispatchClipsResult?,
        initialIds: List<String>
    ): MergedInitialClips {
        val cleanInitial = initialIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        val byId = LinkedHashMap<String, DispatchClip>()
        initialFetch?.clips?.forEach { byId[it.id] = it }
        pool.clips.forEach { byId.putIfAbsent(it.id, it) }

        val ordered = buildList(byId.size) {
            cleanInitial.forEach { id -> byId[id]?.let { add(it) } }
            byId.values.forEach { clip -> if (clip.id !in cleanInitial) add(clip) }
        }
        val resolved = cleanInitial.filter { it in byId }.toSet()
        val missing = buildList {
            cleanInitial.forEach { id -> if (id !in byId) add(id) }
            initialFetch?.missingIds?.forEach { id -> if (id !in this && id !in byId) add(id) }
        }
        return MergedInitialClips(
            clips = ordered,
            preselectedIds = resolved,
            missingInitialIds = missing
        )
    }

    /** Enforces desktop parity: any shield-overridden item forces TTL <= 900s (never Persistent 0). */
    fun effectiveTtlSecs(
        requestedTtlSecs: Long,
        overriddenItemIds: Collection<String>,
        recommendedOverrideTtlSecs: Long = DispatchTtlPreset.OVERRIDE_MAX_TTL_SECS
    ): Long {
        if (overriddenItemIds.isEmpty()) return requestedTtlSecs.coerceAtLeast(0L)
        val cap = recommendedOverrideTtlSecs.coerceIn(60L, DispatchTtlPreset.OVERRIDE_MAX_TTL_SECS)
        return if (requestedTtlSecs <= 0L || requestedTtlSecs > cap) cap else requestedTtlSecs
    }

    fun effectiveOverriddenIds(
        candidateItemIds: Collection<String>,
        verdicts: Map<String, ClipShieldVerdict>,
        overriddenIds: Set<String>,
        policy: DispatchShieldPolicy
    ): List<String> {
        if (policy == DispatchShieldPolicy.STRICT) return emptyList()
        return candidateItemIds.distinct().filter { id ->
            id in overriddenIds && verdicts[id]?.excludedByDefault == true && verdicts[id]?.isOverridable != false
        }
    }

    fun isItemShieldBlocked(
        itemId: String,
        verdicts: Map<String, ClipShieldVerdict>,
        overriddenIds: Set<String>,
        policy: DispatchShieldPolicy
    ): Boolean {
        val verdict = verdicts[itemId] ?: return false
        if (!verdict.excludedByDefault) return false
        return when (policy) {
            DispatchShieldPolicy.STRICT -> true
            DispatchShieldPolicy.ALLOW_OVERRIDE -> !(itemId in overriddenIds && verdict.isOverridable)
            DispatchShieldPolicy.EXCLUDE_BLOCKED -> !(itemId in overriddenIds && verdict.isOverridable)
        }
    }

    // Only the versions attached to the displayed previews can authorize these IDs.
    private fun reviewedVersions(ids: Collection<String>, clips: Map<String, DispatchClip>): Map<String, String>? {
        return ids.associateWith { id -> clips[id]?.reviewVersion?.takeIf { it.isNotBlank() } ?: return null }
    }

    fun validateTeamSend(
        team: TeamRoster?,
        localUserId: String?,
        selectedClipIds: Set<String>,
        clipsById: Map<String, DispatchClip>,
        verdicts: Map<String, ClipShieldVerdict>,
        overriddenIds: Set<String>,
        shieldPolicy: DispatchShieldPolicy,
        scope: TeamSendScope,
        selectedMemberIds: Set<String>,
        selectedDevicesByMember: Map<String, Set<String>>,
        onlineOnly: Boolean,
        requestedTtlSecs: Long,
        recommendedOverrideTtlSecs: Long = DispatchTtlPreset.OVERRIDE_MAX_TTL_SECS
    ): DispatchValidationResult {
        if (team == null) {
            return DispatchValidationResult(false, "Select a team before sending.")
        }
        val members = nonSelfMembers(team, localUserId)
        if (members.isEmpty()) {
            return DispatchValidationResult(false, "No other teammates are in this team yet.")
        }
        val selectedClips = selectedClipIds.mapNotNull { clipsById[it] }
        if (selectedClips.size != selectedClipIds.size) {
            return DispatchValidationResult(false, "A selected clip is unavailable. Refresh and review your selection.")
        }
        if (selectedClips.isEmpty()) {
            return DispatchValidationResult(false, "Select at least one clip to send.")
        }
        if (selectedClips.any { !it.readyForDispatch }) {
            return DispatchValidationResult(false, "Download attachments in Clipboard, then refresh Dispatch.")
        }
        if (selectedClips.any { it.id !in verdicts }) {
            return DispatchValidationResult(false, "Wait for the safety check to finish, or refresh.")
        }
        if (selectedClips.size > MAX_ITEMS_PER_ROUTE) {
            return DispatchValidationResult(false, "Select at most $MAX_ITEMS_PER_ROUTE clips per dispatch.")
        }

        val blocked = selectedClips.filter { clip ->
            isItemShieldBlocked(clip.id, verdicts, overriddenIds, shieldPolicy)
        }
        val effectiveItems = when (shieldPolicy) {
            DispatchShieldPolicy.STRICT -> {
                if (blocked.isNotEmpty()) {
                    return DispatchValidationResult(
                        false,
                        "${blocked.size} clip(s) look private and are blocked. Deselect them or change the safety check."
                    )
                }
                selectedClips.map { it.id }
            }
            DispatchShieldPolicy.ALLOW_OVERRIDE -> {
                if (blocked.isNotEmpty()) {
                    return DispatchValidationResult(
                        false,
                        "${blocked.size} selected clip(s) are blocked: looks private. Deselect them or include them anyway."
                    )
                }
                selectedClips.map { it.id }
            }
            DispatchShieldPolicy.EXCLUDE_BLOCKED -> {
                val clean = selectedClips.filterNot { it in blocked }.map { it.id }
                if (clean.isEmpty()) {
                    return DispatchValidationResult(
                        false,
                        "All selected clips are blocked because they look private."
                    )
                }
                clean
            }
        }

        var targetMembers = 0
        var targetDevices = 0
        when (scope) {
            TeamSendScope.ENTIRE_TEAM -> {
                members.forEach { member ->
                    val eligible = member.devices.filter { !onlineOnly || it.online }
                    if (eligible.isNotEmpty()) {
                        targetMembers += 1
                        targetDevices += eligible.size
                    }
                }
                if (targetDevices == 0) {
                    return DispatchValidationResult(
                        false,
                        if (onlineOnly) "No online teammate devices are currently available." else "No teammate devices are registered in this team."
                    )
                }
            }
            TeamSendScope.INDIVIDUAL -> {
                val recipientIds = members.map { it.id }.toSet()
                if (selectedMemberIds.any { it !in recipientIds || selectedDevicesByMember[it].isNullOrEmpty() } ||
                    selectedDevicesByMember.any { (id, devices) -> devices.isNotEmpty() && id !in recipientIds }
                ) {
                    return DispatchValidationResult(false, "Recipients changed. Review the selected devices.")
                }
                members.forEach { member ->
                    val chosenDevs = selectedDevicesByMember[member.id].orEmpty()
                    if (chosenDevs.any { id -> member.devices.none { it.id == id } }) {
                        return DispatchValidationResult(false, "A selected device is no longer available.")
                    }
                    val eligible = member.devices.filter { dev ->
                        dev.id in chosenDevs && (!onlineOnly || dev.online)
                    }
                    if (eligible.isNotEmpty()) {
                        targetMembers += 1
                        targetDevices += eligible.size
                    }
                }
                if (targetDevices == 0) {
                    return DispatchValidationResult(
                        false,
                        if (onlineOnly) "Select at least one online recipient device." else "Select at least one recipient member or device."
                    )
                }
            }
        }

        val effOverrides = effectiveOverriddenIds(effectiveItems, verdicts, overriddenIds, shieldPolicy)
        val effTtl = effectiveTtlSecs(requestedTtlSecs, effOverrides, recommendedOverrideTtlSecs)
        return DispatchValidationResult(
            isValid = true,
            effectiveItemIds = effectiveItems,
            reviewVersions = reviewedVersions(effectiveItems, clipsById)
                ?: return DispatchValidationResult(false, "Refresh and review the selected clips before sending."),
            effectiveOverriddenIds = effOverrides,
            effectiveTtlSecs = effTtl,
            targetMemberCount = targetMembers,
            targetDeviceCount = targetDevices
        )
    }

    /**
     * Builds canonical `dispatch.split_route` entries (partitioning single-device pinned clips vs
     * member's checked device set, matching desktop `TeamDispatchStudio.tsx` exact route partitioning).
     */
    fun validateSplitRoute(
        team: TeamRoster?,
        localUserId: String?,
        clips: List<DispatchClip>,
        routesByClip: Map<String, Set<String>>,
        deviceOnlyRoutes: Map<String, Map<String, String>>,
        selectedDevicesByMember: Map<String, Set<String>>,
        notesByMember: Map<String, String>,
        verdicts: Map<String, ClipShieldVerdict>,
        overriddenIds: Set<String>,
        shieldPolicy: DispatchShieldPolicy,
        requestedTtlSecs: Long,
        recommendedOverrideTtlSecs: Long = DispatchTtlPreset.OVERRIDE_MAX_TTL_SECS
    ): DispatchValidationResult {
        if (team == null) {
            return DispatchValidationResult(false, "Select a team before sending.")
        }
        val members = nonSelfMembers(team, localUserId)
        if (members.isEmpty()) {
            return DispatchValidationResult(false, "No other teammates are in this team yet.")
        }

        val lookup = clips.associateBy { it.id }
        val memberIds = members.map { it.id }.toSet()
        for ((id, assigned) in routesByClip) {
            if (assigned.isEmpty()) continue
            if (lookup[id]?.readyForDispatch != true) {
                return DispatchValidationResult(false, "A routed clip is unavailable. Download it in Clipboard or clear the route.")
            }
            if (id !in verdicts) {
                return DispatchValidationResult(false, "Wait for the safety check to finish, or refresh.")
            }
            if (!memberIds.containsAll(assigned)) {
                return DispatchValidationResult(false, "A teammate left. Clear the routes and review recipients.")
            }
        }
        val builtRoutes = mutableListOf<SplitRouteEntry>()
        val activeMembers = LinkedHashSet<String>()
        val allTargetDevices = LinkedHashSet<String>()
        val allRoutedItems = LinkedHashSet<String>()

        for (member in members) {
            val validDeviceIds = member.devices.map { it.id }.toSet()
            val assigned = clips.filter { member.id in routesByClip[it.id].orEmpty() }
            if (assigned.isEmpty()) continue

            val blockedForMember = assigned.filter { clip ->
                isItemShieldBlocked(clip.id, verdicts, overriddenIds, shieldPolicy)
            }
            val deliverable = when (shieldPolicy) {
                DispatchShieldPolicy.STRICT -> {
                    if (blockedForMember.isNotEmpty()) {
                        return DispatchValidationResult(
                            false,
                            "${blockedForMember.size} clip(s) for ${member.name} look private and are blocked."
                        )
                    }
                    assigned
                }
                DispatchShieldPolicy.ALLOW_OVERRIDE -> {
                    if (blockedForMember.isNotEmpty()) {
                        return DispatchValidationResult(
                            false,
                            "${blockedForMember.size} routed clip(s) for ${member.name} are blocked: looks private. Remove them or confirm override."
                        )
                    }
                    assigned
                }
                DispatchShieldPolicy.EXCLUDE_BLOCKED -> assigned.filterNot { it in blockedForMember }
            }
            if (deliverable.isEmpty()) continue

            val memberDevices = selectedDevicesByMember[member.id].orEmpty().toList()
            val byDeviceSet = LinkedHashMap<String, Pair<List<String>, MutableList<String>>>()

            for (clip in deliverable) {
                val pinned = deviceOnlyRoutes[clip.id]?.get(member.id)
                val targets = if (pinned != null) listOf(pinned) else memberDevices
                if (targets.isEmpty() || !validDeviceIds.containsAll(targets)) {
                    return DispatchValidationResult(false, "Review the target devices for ${member.name}. Every clip needs a valid destination.")
                }
                val key = targets.sorted().joinToString("|")
                val bucket = byDeviceSet.getOrPut(key) { targets to mutableListOf() }
                bucket.second.add(clip.id)
            }

            for ((deviceIds, itemIds) in byDeviceSet.values) {
                if (itemIds.size > MAX_ITEMS_PER_ROUTE) {
                    return DispatchValidationResult(
                        false,
                        "${member.name}'s route exceeds $MAX_ITEMS_PER_ROUTE items."
                    )
                }
                val routeOverrides = effectiveOverriddenIds(itemIds, verdicts, overriddenIds, shieldPolicy)
                builtRoutes.add(
                    SplitRouteEntry(
                        recipientUserId = member.id,
                        recipientDeviceIds = deviceIds,
                        itemIds = itemIds.toList(),
                        note = notesByMember[member.id]?.trim()?.takeIf { it.isNotEmpty() },
                        overriddenSecretItemIds = routeOverrides
                    )
                )
                activeMembers.add(member.id)
                allTargetDevices.addAll(deviceIds)
                allRoutedItems.addAll(itemIds)
            }
        }

        if (builtRoutes.isEmpty()) {
            return DispatchValidationResult(
                false,
                if (shieldPolicy == DispatchShieldPolicy.EXCLUDE_BLOCKED && routesByClip.values.any { it.isNotEmpty() }) {
                    "All assigned clips are blocked because they look private."
                } else {
                    "Assign at least one clip to a teammate and select a target device."
                }
            )
        }

        val allOverrides = effectiveOverriddenIds(allRoutedItems, verdicts, overriddenIds, shieldPolicy)
        val effTtl = effectiveTtlSecs(requestedTtlSecs, allOverrides, recommendedOverrideTtlSecs)
        return DispatchValidationResult(
            isValid = true,
            effectiveItemIds = allRoutedItems.toList(),
            reviewVersions = reviewedVersions(allRoutedItems, lookup)
                ?: return DispatchValidationResult(false, "Refresh and review the routed clips before sending."),
            effectiveOverriddenIds = allOverrides,
            effectiveTtlSecs = effTtl,
            targetMemberCount = activeMembers.size,
            targetDeviceCount = allTargetDevices.size,
            routes = builtRoutes
        )
    }

    /**
     * Applies a REAL `dispatch.cancel` response from the Rust engine (never optimistic!).
     */
    fun applyCancelResultToBatches(
        batches: List<BatchDispatchReceipt>,
        result: CancelDispatchResult
    ): List<BatchDispatchReceipt> = batches.map { batch ->
        if (batch.deviceReceipts.none { it.dispatchId == result.dispatchId }) return@map batch
        val updatedRows = batch.deviceReceipts.map { row ->
            if (row.dispatchId != result.dispatchId) {
                row
            } else {
                row.copy(
                    state = result.state,
                    cancellable = result.state.isCancellable,
                    retryable = result.state.isRetryable,
                    error = result.error ?: row.error,
                    updatedAtMs = if (result.updatedAtMs > 0L) result.updatedAtMs else row.updatedAtMs
                )
            }
        }
        val active = updatedRows.count { !it.state.isTerminal }
        val pct = computeBatchProgressPercent(updatedRows)
        batch.copy(
            deviceReceipts = updatedRows,
            activeDevices = active,
            progressPercent = pct
        )
    }

    fun applyCancelResultToHistory(
        history: List<DispatchHistoryEntry>,
        result: CancelDispatchResult
    ): List<DispatchHistoryEntry> = history.map { entry ->
        if (entry.dispatchId != result.dispatchId) {
            entry
        } else {
            entry.copy(
                state = result.state,
                cancellable = result.state.isCancellable,
                retryable = result.state.isRetryable,
                error = result.error ?: entry.error,
                updatedAtMs = if (result.updatedAtMs > 0L) result.updatedAtMs else entry.updatedAtMs
            )
        }
    }

    fun computeBatchProgressPercent(rows: List<DeviceDispatchReceipt>): Int {
        if (rows.isEmpty()) return 100
        var totalBytes = 0L
        var doneBytes = 0L
        var stateSum = 0
        for (r in rows) {
            val safeTotal = r.totalBytes.coerceAtLeast(1L)
            totalBytes += safeTotal
            when (r.state) {
                DispatchWireState.ACCEPTED_VERIFIED -> {
                    doneBytes += safeTotal
                    stateSum += 100
                }
                DispatchWireState.STREAMING -> {
                    doneBytes += r.transferredBytes.coerceIn(0L, r.totalBytes)
                    stateSum += if (r.totalBytes > 0L) {
                        ((r.transferredBytes * 100L) / r.totalBytes).toInt().coerceIn(0, 100)
                    } else {
                        50
                    }
                }
                DispatchWireState.AWAITING_CONSENT, DispatchWireState.OFFERING -> stateSum += 20
                DispatchWireState.DECLINED, DispatchWireState.FAILED, DispatchWireState.CANCELLED -> stateSum += 100
                DispatchWireState.QUEUED_OFFLINE, DispatchWireState.UNKNOWN -> stateSum += 0
            }
        }
        val bytePct = if (totalBytes > 0L) ((doneBytes * 100L) / totalBytes).toInt() else 0
        val avgPct = stateSum / rows.size
        return maxOf(bytePct, avgPct).coerceIn(0, 100)
    }

    fun parseHexColorOrNull(raw: String?): Color? {
        val hex = raw?.trim()?.removePrefix("#").orEmpty()
        return when (hex.length) {
            6 -> hex.toLongOrNull(16)?.let { Color((0xFF000000L or it).toInt()) }
            8 -> hex.toLongOrNull(16)?.let {
                val r = ((it shr 24) and 0xFF).toInt()
                val g = ((it shr 16) and 0xFF).toInt()
                val b = ((it shr 8) and 0xFF).toInt()
                val a = (it and 0xFF).toInt()
                Color(r, g, b, a)
            }
            else -> null
        }
    }
}

// =============================================================================
// Screen State Container (Testable End-to-End Without UI Harness)
// =============================================================================

internal data class TeamDispatchUiState(
    val loading: Boolean = true,
    val loadError: String? = null,
    val section: DispatchSection = DispatchSection.COMPOSE,
    val mode: DispatchMode = DispatchMode.TEAM_SEND,
    val teams: List<TeamRoster> = emptyList(),
    val selectedTeamId: String? = null,
    val circleSwitchNotice: String? = null,
    val localUserId: String = "",
    val localDeviceId: String = "",
    val spacesEnabled: Boolean = false,
    val clips: List<DispatchClip> = emptyList(),
    val missingInitialIds: List<String> = emptyList(),
    val poolFilter: DispatchPoolFilter = DispatchPoolFilter.ALL,
    val poolSearch: String = "",
    // Team Send state
    val selectedSendClipIds: Set<String> = emptySet(),
    val sendScope: TeamSendScope = TeamSendScope.INDIVIDUAL,
    val sendSelectedMemberIds: Set<String> = emptySet(),
    val sendOnlineOnly: Boolean = false,
    val sendNote: String = "",
    // Split & Route state
    val splitCheckedClipIds: Set<String> = emptySet(),
    val splitRoutesByClip: Map<String, Set<String>> = emptyMap(),
    val splitDeviceOnlyRoutes: Map<String, Map<String, String>> = emptyMap(),
    val splitNotesByMember: Map<String, String> = emptyMap(),
    val peekMemberId: String? = null,
    val openOverlapClipId: String? = null,
    // Shared member device selection
    val selectedDevicesByMember: Map<String, Set<String>> = emptyMap(),
    // 6-Layer Shield + TTL controls
    val shieldPolicy: DispatchShieldPolicy = DispatchShieldPolicy.ALLOW_OVERRIDE,
    val targetSpace: DispatchTargetSpace = DispatchTargetSpace.WORK,
    val ttlSecs: Long = DispatchTtlPreset.SESSION_4H.secs,
    val screening: Boolean = false,
    val screenError: String? = null,
    val screenResult: ShieldScreenResult? = null,
    val shieldDrawerExpanded: Boolean = false,
    val offlineDrawerExpanded: Boolean = true,
    val confirmOverrideClipId: String? = null,
    val overriddenClipIds: Set<String> = emptySet(),
    // Dispatch execution, receipts & history
    val dispatching: Boolean = false,
    val dispatchError: String? = null,
    val receiptsLoading: Boolean = false,
    val receiptsError: String? = null,
    val batches: List<BatchDispatchReceipt> = emptyList(),
    val focusedBatchId: String? = null,
    val historyDirection: DispatchHistoryDirection = DispatchHistoryDirection.OUTGOING,
    val historyAllTeams: Boolean = false,
    val historyLoading: Boolean = false,
    val historyError: String? = null,
    val history: List<DispatchHistoryEntry> = emptyList(),
    val expandedHistoryIds: Set<String> = emptySet(),
    val cancellingDispatchIds: Set<String> = emptySet(),
    val retryingDispatchIds: Set<String> = emptySet()
) {
    val activeTeam: TeamRoster?
        get() = teams.firstOrNull { it.id == selectedTeamId }

    val recipients: List<TeamRosterMember>
        get() = TeamDispatchLogic.nonSelfMembers(activeTeam, localUserId)

    val clipsById: Map<String, DispatchClip>
        get() = clips.associateBy { it.id }

    val verdicts: Map<String, ClipShieldVerdict>
        get() = screenResult?.verdicts.orEmpty()

    val recommendedOverrideTtlSecs: Long
        get() = screenResult?.recommendedOverrideTtlSecs ?: DispatchTtlPreset.OVERRIDE_MAX_TTL_SECS

    val activeBatch: BatchDispatchReceipt?
        get() = batches.firstOrNull { it.batchId == focusedBatchId } ?: batches.firstOrNull()

    val activeDispatchCount: Int
        get() = batches.sumOf { it.activeDevices }

    fun validateTeamSend() = TeamDispatchLogic.validateTeamSend(
        team = activeTeam,
        localUserId = localUserId,
        selectedClipIds = selectedSendClipIds,
        clipsById = clipsById,
        verdicts = verdicts,
        overriddenIds = overriddenClipIds,
        shieldPolicy = shieldPolicy,
        scope = sendScope,
        selectedMemberIds = sendSelectedMemberIds,
        selectedDevicesByMember = selectedDevicesByMember,
        onlineOnly = sendOnlineOnly,
        requestedTtlSecs = ttlSecs,
        recommendedOverrideTtlSecs = recommendedOverrideTtlSecs
    )

    fun validateSplitRoute() = TeamDispatchLogic.validateSplitRoute(
        team = activeTeam,
        localUserId = localUserId,
        clips = clips,
        routesByClip = splitRoutesByClip,
        deviceOnlyRoutes = splitDeviceOnlyRoutes,
        selectedDevicesByMember = selectedDevicesByMember,
        notesByMember = splitNotesByMember,
        verdicts = verdicts,
        overriddenIds = overriddenClipIds,
        shieldPolicy = shieldPolicy,
        requestedTtlSecs = ttlSecs,
        recommendedOverrideTtlSecs = recommendedOverrideTtlSecs
    )
}

internal fun initialDispatchTeamId(teamIds: List<String>, preferredId: String?): String? =
    preferredId?.takeIf { it in teamIds } ?: teamIds.singleOrNull()

internal class TeamDispatchController(
    private val repository: TeamDispatchRepository = TeamDispatchRepository()
) {
    var state by mutableStateOf(TeamDispatchUiState())
        private set

    /** The last dispatch sent from here. Its draft is offered again on its receipt only. */
    var lastSent by mutableStateOf<SentDraft?>(null)
        private set

    /** Set while it isn't known whether a send went out. Nothing else is sent before that is settled. */
    private var unconfirmed: DispatchAttempt? = null
    private var hasLoaded = false
    private var initialClipIds = emptyList<String>()
    private var loadedVersions = emptyMap<String, String?>()
    private var refreshPending = false
    private var loadRevision = 0L
    private var screenRevision = 0L
    private var receiptsRevision = 0L
    private var historyRevision = 0L

    private fun TeamRoster?.deviceRoster() =
        this?.members?.associate { member -> member.id to member.devices.map { it.id }.toSet() }

    private fun invalidateRequests() {
        ++screenRevision
        ++receiptsRevision
        ++historyRevision
    }

    fun updateState(transform: (TeamDispatchUiState) -> TeamDispatchUiState) {
        state = transform(state)
    }

    private fun mutationInFlight() = state.dispatching ||
        state.retryingDispatchIds.isNotEmpty() || state.cancellingDispatchIds.isNotEmpty()

    suspend fun loadInitial(initialIds: List<String>, preferredTeamId: String? = null) {
        initialClipIds = initialIds.toList()
        val revision = ++loadRevision
        invalidateRequests()
        // Invalidate approvals immediately; nothing can be sent while loading. Coalesce changes
        // while the engine is mutating dispatches, then read the latest workspace when the last
        // one finishes. Otherwise the clips on screen stay until the new ones arrive.
        refreshPending = mutationInFlight()
        state = state.copy(
            loading = true, loadError = null, clips = if (refreshPending) emptyList() else state.clips,
            screening = false, screenResult = null, screenError = null,
            confirmOverrideClipId = null, overriddenClipIds = emptySet()
        )
        if (refreshPending) return
        try {
            val teams = repository.listTeams()
            if (revision != loadRevision) return
            val pool = repository.loadClips(limit = 100)
            if (revision != loadRevision) return
            val cleanInitial = initialIds.map { it.trim().lowercase(Locale.ROOT) }.filter { it.isNotEmpty() }.distinct()
            val poolIds = pool.clips.map { it.id }.toSet()
            val previous = state.selectedSendClipIds + state.splitRoutesByClip.keys + state.splitCheckedClipIds
            val missingFromPool = (cleanInitial + previous).distinct().filter { it !in poolIds }
            val initialFetch = if (missingFromPool.isNotEmpty()) {
                repository.loadClips(ids = missingFromPool, limit = missingFromPool.size.coerceAtLeast(1))
            } else {
                null
            }
            if (revision != loadRevision) return
            check(pool.localUserId.isNotBlank() && pool.localDeviceId.isNotBlank() &&
                (initialFetch == null || (initialFetch.localUserId == pool.localUserId &&
                    initialFetch.localDeviceId == pool.localDeviceId))) {
                "Workspace identity changed. Refresh to try again."
            }
            val merged = TeamDispatchLogic.mergePoolAndInitialClips(pool, initialFetch, cleanInitial)
            val isFirstLoad = !hasLoaded
            hasLoaded = true
            val selectedTeam = when {
                isFirstLoad -> initialDispatchTeamId(teams.map { it.id }, preferredTeamId)
                state.selectedTeamId != null -> state.selectedTeamId?.takeIf { id -> teams.any { it.id == id } }
                state.teams.isEmpty() -> teams.singleOrNull()?.id
                else -> null
            }
            val activeTeam = teams.firstOrNull { it.id == selectedTeam }
            val recipients = TeamDispatchLogic.nonSelfMembers(activeTeam, pool.localUserId)
            val ready = merged.clips.filter { it.readyForDispatch }.map { it.id }.toSet()
            val versions = merged.clips.associate { it.id to it.reviewVersion }
            val edited = previous.any { versions[it] != loadedVersions[it] }
            loadedVersions = versions
            val lostTeam = state.selectedTeamId != null && selectedTeam == null
            val changedRoster = !isFirstLoad && (
                state.localUserId != pool.localUserId || state.localDeviceId != pool.localDeviceId ||
                    (state.selectedTeamId != null && state.activeTeam.deviceRoster() != activeTeam.deviceRoster())
                )
            if (lostTeam || changedRoster || !ready.containsAll(previous)) {
                val notice = when {
                    lostTeam -> "This team is no longer available. Draft cleared. Choose a team to continue."
                    changedRoster -> "Team devices changed. Draft cleared. Review the recipients before sending."
                    else -> "A clip is no longer available. Draft cleared. Review your selection."
                }
                state = TeamDispatchUiState(circleSwitchNotice = notice, mode = state.mode)
            } else if (edited) {
                // An ID may now refer to different contents, even in the same Space. Never
                // silently keep an assignment (including one hidden by a pool filter).
                state = state.copy(
                    selectedSendClipIds = emptySet(), splitCheckedClipIds = emptySet(),
                    splitRoutesByClip = emptyMap(), splitDeviceOnlyRoutes = emptyMap(),
                    peekMemberId = null, openOverlapClipId = null,
                    circleSwitchNotice = "A clip changed. Review and select your clips again."
                )
            }
            val devicesByMember = TeamDispatchLogic.retainSelectedDevices(recipients, state.selectedDevicesByMember)
            val initialPreselect = if (isFirstLoad) {
                merged.preselectedIds.intersect(ready)
            } else state.selectedSendClipIds
            val initialMode = if (isFirstLoad && merged.preselectedIds.size > 1) {
                DispatchMode.SPLIT_ROUTE
            } else {
                state.mode
            }
            val initialPoolFilter = if (isFirstLoad && initialMode == DispatchMode.SPLIT_ROUTE) {
                DispatchPoolFilter.UNASSIGNED
            } else {
                state.poolFilter
            }

            state = state.copy(
                loading = false,
                loadError = null,
                teams = teams,
                selectedTeamId = selectedTeam,
                localUserId = pool.localUserId,
                localDeviceId = pool.localDeviceId,
                spacesEnabled = pool.spacesEnabled,
                clips = merged.clips,
                missingInitialIds = merged.missingInitialIds,
                selectedSendClipIds = initialPreselect,
                splitCheckedClipIds = if (isFirstLoad) initialPreselect else state.splitCheckedClipIds,
                selectedDevicesByMember = devicesByMember,
                sendSelectedMemberIds = state.sendSelectedMemberIds.intersect(devicesByMember.keys),
                mode = initialMode,
                poolFilter = initialPoolFilter
            )

            // Screen available clips & load real receipts/history right away.
            val screenIds = merged.clips
                .filter { it.readyForDispatch }
                .map { it.id }
            if (screenIds.isNotEmpty()) {
                runScreen(screenIds)
            } else {
                state = state.copy(screenResult = null, screenError = null)
            }
            if (revision == loadRevision) refreshReceipts()
            if (revision == loadRevision) refreshHistory()
        } catch (e: CancellationException) {
            if (revision == loadRevision) state = state.copy(loading = false)
            throw e
        } catch (e: Exception) {
            if (revision != loadRevision) return
            invalidateRequests()
            // Keep the draft for a retry. Clips are hidden until they have been read again.
            state = state.copy(
                loading = false,
                clips = emptyList(),
                loadError = e.message?.takeIf { it.isNotBlank() } ?: "Couldn't load your teams and clips."
            )
        }
    }

    suspend fun runScreen(itemIds: List<String> = defaultScreenTargetIds()) {
        val revision = ++screenRevision
        state = state.copy(confirmOverrideClipId = null, overriddenClipIds = emptySet())
        val uniqueIds = itemIds.distinct()
        if (uniqueIds.isEmpty()) {
            state = state.copy(screening = false, screenError = null, screenResult = null)
            return
        }
        state = state.copy(screening = true, screenError = null, screenResult = null)
        try {
            val result = repository.screenItems(uniqueIds, state.targetSpace)
            if (revision != screenRevision) return
            state = state.copy(
                screening = false,
                screenError = null,
                spacesEnabled = result.spacesEnabled || state.spacesEnabled,
                screenResult = result
            )
        } catch (e: CancellationException) {
            if (revision == screenRevision) state = state.copy(screening = false)
            throw e
        } catch (e: Exception) {
            if (revision != screenRevision) return
            state = state.copy(
                screening = false,
                screenError = e.message?.takeIf { it.isNotBlank() } ?: "The safety check failed."
            )
        }
    }

    private fun defaultScreenTargetIds(): List<String> =
        state.clips.filter { it.readyForDispatch }.map { it.id }

    fun switchTeam(teamId: String) {
        if (teamId == state.activeTeam?.id || state.loading || mutationInFlight()) return
        val nextTeam = state.teams.firstOrNull { it.id == teamId } ?: return
        val nextRecipients = TeamDispatchLogic.nonSelfMembers(nextTeam, state.localUserId)
        val choosingFirstTeam = state.selectedTeamId == null
        val devicesByMember = if (choosingFirstTeam) {
            TeamDispatchLogic.retainSelectedDevices(nextRecipients, state.selectedDevicesByMember)
        } else {
            emptyMap()
        }
        ++receiptsRevision
        ++historyRevision
        state = TeamDispatchUiState(
            loading = false,
            teams = state.teams,
            mode = state.mode,
            section = state.section,
            selectedTeamId = teamId,
            localUserId = state.localUserId,
            localDeviceId = state.localDeviceId,
            spacesEnabled = state.spacesEnabled,
            clips = state.clips,
            screenResult = state.screenResult,
            screening = state.screening,
            screenError = state.screenError,
            shieldPolicy = state.shieldPolicy,
            targetSpace = state.targetSpace,
            ttlSecs = state.ttlSecs,
            missingInitialIds = if (choosingFirstTeam) state.missingInitialIds else emptyList(),
            selectedSendClipIds = if (choosingFirstTeam) state.selectedSendClipIds else emptySet(),
            sendScope = if (choosingFirstTeam) state.sendScope else TeamSendScope.INDIVIDUAL,
            sendNote = if (choosingFirstTeam) state.sendNote else "",
            sendOnlineOnly = choosingFirstTeam && state.sendOnlineOnly,
            sendSelectedMemberIds = if (choosingFirstTeam) state.sendSelectedMemberIds.intersect(devicesByMember.keys) else emptySet(),
            splitCheckedClipIds = if (choosingFirstTeam) state.splitCheckedClipIds else emptySet(),
            circleSwitchNotice = if (choosingFirstTeam) null else "Team changed. Previous selections, notes and overrides were cleared.",
            selectedDevicesByMember = devicesByMember
        )
    }

    fun switchMode(nextMode: DispatchMode) {
        val nextFilter = if (nextMode == DispatchMode.SPLIT_ROUTE && state.poolFilter == DispatchPoolFilter.ALL) {
            DispatchPoolFilter.UNASSIGNED
        } else if (nextMode == DispatchMode.TEAM_SEND && state.poolFilter == DispatchPoolFilter.UNASSIGNED) {
            DispatchPoolFilter.ALL
        } else {
            state.poolFilter
        }
        state = state.copy(
            mode = nextMode,
            poolFilter = nextFilter,
            peekMemberId = null,
            openOverlapClipId = null,
            dispatchError = null
        )
    }

    fun setShieldPolicy(policy: DispatchShieldPolicy) {
        val nextOverrides = if (policy == DispatchShieldPolicy.STRICT) emptySet() else state.overriddenClipIds
        state = state.copy(
            shieldPolicy = policy,
            overriddenClipIds = nextOverrides,
            confirmOverrideClipId = null,
            dispatchError = null
        )
    }

    suspend fun setTargetSpace(space: DispatchTargetSpace) {
        if (space == state.targetSpace) return
        state = state.copy(
            targetSpace = space,
            overriddenClipIds = emptySet(),
            confirmOverrideClipId = null,
            dispatchError = null
        )
        runScreen()
    }

    /** Desktop 2-step override: first tap arms confirmation, second tap overrides & caps TTL to 15m. */
    fun tapShieldOverride(clipId: String): Boolean {
        if (state.shieldPolicy == DispatchShieldPolicy.STRICT) return false
        val verdict = state.verdicts[clipId] ?: return false
        if (!verdict.isOverridable) return false

        if (state.confirmOverrideClipId != clipId) {
            state = state.copy(confirmOverrideClipId = clipId)
            return false
        }
        // The shorter limit applies while an override is active (effectiveTtlSecs). The user's own
        // choice stays, so removing the override brings it back.
        state = state.copy(
            confirmOverrideClipId = null,
            overriddenClipIds = state.overriddenClipIds + clipId,
            dispatchError = null
        )
        return true
    }

    fun revokeShieldOverride(clipId: String) {
        state = state.copy(
            overriddenClipIds = state.overriddenClipIds - clipId,
            confirmOverrideClipId = if (state.confirmOverrideClipId == clipId) null else state.confirmOverrideClipId
        )
    }

    fun toggleSendClip(clipId: String) {
        val next = if (clipId in state.selectedSendClipIds) {
            state.selectedSendClipIds - clipId
        } else {
            state.selectedSendClipIds + clipId
        }
        state = state.copy(selectedSendClipIds = next, dispatchError = null)
    }

    fun toggleSplitCheckClip(clipId: String) {
        val next = if (clipId in state.splitCheckedClipIds) {
            state.splitCheckedClipIds - clipId
        } else {
            state.splitCheckedClipIds + clipId
        }
        state = state.copy(splitCheckedClipIds = next, dispatchError = null)
    }

    fun assignCheckedToMember(memberId: String, pinDeviceId: String? = null): Int {
        val ids = state.splitCheckedClipIds
        if (ids.isEmpty()) return 0
        val nextRoutes = state.splitRoutesByClip.toMutableMap()
        val nextPins = state.splitDeviceOnlyRoutes.toMutableMap()
        ids.forEach { clipId ->
            nextRoutes[clipId] = nextRoutes[clipId].orEmpty() + memberId
            if (pinDeviceId != null) {
                val perClip = nextPins[clipId].orEmpty().toMutableMap()
                perClip[memberId] = pinDeviceId
                nextPins[clipId] = perClip
            }
        }
        state = state.copy(
            splitRoutesByClip = nextRoutes,
            splitDeviceOnlyRoutes = nextPins,
            splitCheckedClipIds = emptySet(),
            dispatchError = null
        )
        return ids.size
    }

    fun assignUnassignedToMember(memberId: String, unassignedClipIds: List<String>): Int {
        if (state.splitCheckedClipIds.isNotEmpty() || unassignedClipIds.isEmpty()) return 0
        val nextRoutes = state.splitRoutesByClip.toMutableMap()
        unassignedClipIds.forEach { clipId ->
            nextRoutes[clipId] = setOf(memberId)
        }
        state = state.copy(splitRoutesByClip = nextRoutes, dispatchError = null)
        return unassignedClipIds.size
    }

    fun toggleRouteClipForMember(clipId: String, memberId: String) {
        val current = state.splitRoutesByClip[clipId].orEmpty()
        val nextMembers = if (memberId in current) current - memberId else current + memberId
        val nextRoutes = state.splitRoutesByClip.toMutableMap()
        if (nextMembers.isEmpty()) nextRoutes.remove(clipId) else nextRoutes[clipId] = nextMembers

        val nextPins = state.splitDeviceOnlyRoutes.toMutableMap()
        nextPins[clipId]?.let { perClip ->
            if (memberId in perClip) {
                val updated = perClip - memberId
                if (updated.isEmpty()) nextPins.remove(clipId) else nextPins[clipId] = updated
            }
        }
        state = state.copy(
            splitRoutesByClip = nextRoutes,
            splitDeviceOnlyRoutes = nextPins,
            dispatchError = null
        )
    }

    fun toggleMemberDevice(memberId: String, deviceId: String) {
        val current = state.selectedDevicesByMember[memberId].orEmpty()
        val next = if (deviceId in current) current - deviceId else current + deviceId
        val nextMap = state.selectedDevicesByMember.toMutableMap().apply { put(memberId, next) }
        val nextSelectedMembers = if (next.isNotEmpty()) {
            state.sendSelectedMemberIds + memberId
        } else {
            state.sendSelectedMemberIds - memberId
        }
        state = state.copy(
            selectedDevicesByMember = nextMap,
            sendSelectedMemberIds = nextSelectedMembers,
            dispatchError = null
        )
    }

    fun toggleMemberAllDevices(member: TeamRosterMember) {
        val allIds = member.devices.map { it.id }.toSet()
        val current = state.selectedDevicesByMember[member.id].orEmpty()
        val selectAll = current.size < allIds.size
        val nextDevs = if (selectAll) allIds else emptySet()
        val nextMap = state.selectedDevicesByMember.toMutableMap().apply { put(member.id, nextDevs) }
        val nextMembers = if (selectAll) state.sendSelectedMemberIds + member.id else state.sendSelectedMemberIds - member.id
        state = state.copy(
            selectedDevicesByMember = nextMap,
            sendSelectedMemberIds = nextMembers,
            dispatchError = null
        )
    }

    fun clearRoutes() {
        state = state.copy(
            splitRoutesByClip = emptyMap(),
            splitDeviceOnlyRoutes = emptyMap(),
            splitCheckedClipIds = emptySet(),
            peekMemberId = null,
            openOverlapClipId = null,
            dispatchError = null
        )
    }

    suspend fun submitTeamSend(
        visibleVersions: Map<String, String> = state.validateTeamSend().reviewVersions
    ): Result<BatchDispatchReceipt> {
        if (state.loading || state.screening || state.dispatching) {
            return Result.failure(IllegalStateException("Wait for Dispatch to finish."))
        }
        val validation = state.validateTeamSend()
        if (!validation.isValid) {
            val msg = validation.errorMessage ?: "Dispatch configuration is incomplete."
            state = state.copy(dispatchError = msg)
            return Result.failure(IllegalArgumentException(msg))
        }
        val team = requireNotNull(state.activeTeam)
        // Freeze exactly the devices the user reviewed, even for a whole-team send.
        val recipientDeviceIds = state.recipients.flatMap { member ->
            val chosen = state.selectedDevicesByMember[member.id].orEmpty()
            member.devices.filter { dev ->
                (state.sendScope == TeamSendScope.ENTIRE_TEAM || dev.id in chosen) &&
                    (!state.sendOnlineOnly || dev.online)
            }.map { it.id }
        }.distinct()
        if (recipientDeviceIds.isEmpty()) return Result.failure(IllegalArgumentException("Select recipient devices."))

        return dispatch(team.id, "Team dispatch failed.", visibleVersions, validation.reviewVersions) {
            repository.send(
                teamCircleId = team.id,
                itemIds = validation.effectiveItemIds,
                reviewVersions = validation.reviewVersions,
                recipientUserIds = emptyList(),
                recipientDeviceIds = recipientDeviceIds,
                onlineOnly = state.sendOnlineOnly,
                ttlSecs = validation.effectiveTtlSecs,
                note = state.sendNote.trim().takeIf { it.isNotEmpty() },
                shieldPolicy = state.shieldPolicy,
                targetSpace = state.targetSpace,
                overriddenSecretItemIds = validation.effectiveOverriddenIds
            )
        }
    }

    suspend fun submitSplitRoute(
        visibleVersions: Map<String, String> = state.validateSplitRoute().reviewVersions
    ): Result<BatchDispatchReceipt> {
        if (state.loading || state.screening || state.dispatching) {
            return Result.failure(IllegalStateException("Wait for Dispatch to finish."))
        }
        val validation = state.validateSplitRoute()
        if (!validation.isValid) {
            val msg = validation.errorMessage ?: "Choose clips for each recipient."
            state = state.copy(dispatchError = msg)
            return Result.failure(IllegalArgumentException(msg))
        }
        val team = requireNotNull(state.activeTeam)
        return dispatch(team.id, "Couldn’t send the selected clips.", visibleVersions, validation.reviewVersions) {
            repository.splitRoute(
                teamCircleId = team.id,
                routes = validation.routes,
                reviewVersions = validation.reviewVersions,
                ttlSecs = validation.effectiveTtlSecs,
                shieldPolicy = state.shieldPolicy,
                targetSpace = state.targetSpace,
                overriddenSecretItemIds = validation.effectiveOverriddenIds
            )
        }
    }

    private suspend fun dispatch(
        teamId: String,
        failureMessage: String,
        visibleVersions: Map<String, String>,
        currentVersions: Map<String, String>,
        submit: suspend () -> BatchDispatchReceipt
    ): Result<BatchDispatchReceipt> {
        // A tap can be queued just before a refresh or selection change. The exact set
        // of reviewed IDs and their versions must still match the rendered action.
        if (visibleVersions != currentVersions) {
            return Result.failure(IllegalStateException("Clips changed. Review the selection before sending."))
        }
        state = state.copy(dispatching = true, dispatchError = null)
        return try {
            settleEarlierSend()
            val batch = confirmed(teamId) { submit() }
            lastSent = state.sentDraft(batch.batchId)
            state = state.withoutDraft().copy(dispatching = false, dispatchError = null)
            showReceipt(batch)
            refreshAfterMutation(includeReceipts = false)
            Result.success(batch)
        } catch (e: CancellationException) {
            state = state.copy(dispatching = false)
            throw e
        } catch (e: Exception) {
            val msg = e.message?.takeIf { it.isNotBlank() } ?: failureMessage
            state = state.copy(dispatching = false, dispatchError = msg)
            // The engine can reject a stale version before the change event reaches us.
            loadInitial(initialClipIds)
            Result.failure(e)
        }
    }

    /**
     * Runs [submit] and returns its receipt. A failure can hide a send that did go out, so the
     * receipts are checked before the error is reported. A receipt found that way is shown, but the
     * draft stays and the send is never reported as confirmed.
     */
    private suspend fun confirmed(teamId: String?, submit: suspend () -> BatchDispatchReceipt): BatchDispatchReceipt {
        val attempt = DispatchAttempt(teamId, System.currentTimeMillis(), state.batches.map { it.batchId }.toSet())
        unconfirmed = attempt
        val batch = try {
            submit()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            val sent = try {
                repository.receiptOf(attempt)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                throw IllegalStateException(SEND_UNCONFIRMED, e)
            }
            if (sent == null) throw e
            // No request id ties a receipt to this send, so it is never reported as this send's result.
            unconfirmed = null
            showReceipt(sent)
            throw IllegalStateException(SEND_POSSIBLY_FOUND, e)
        }
        unconfirmed = null
        return batch
    }

    /** Throws when an earlier send went out after all, or when that still can't be checked. */
    private suspend fun settleEarlierSend() {
        val sent = try {
            repository.receiptOf(unconfirmed ?: return)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            throw IllegalStateException(EARLIER_SEND_UNKNOWN, e)
        }
        unconfirmed = null
        if (sent != null) {
            showReceipt(sent)
            error(SEND_POSSIBLY_FOUND)
        }
    }

    private fun showReceipt(batch: BatchDispatchReceipt) {
        ++receiptsRevision
        state = state.copy(
            receiptsLoading = false,
            batches = listOf(batch) + state.batches.filterNot { it.batchId == batch.batchId },
            focusedBatchId = batch.batchId,
            section = DispatchSection.RECEIPTS
        )
    }

    /** Brings the last sent draft back for review. */
    fun composeAgain() {
        val draft = lastSent ?: return
        if (state.loading || mutationInFlight() || draft.teamId != state.selectedTeamId) return
        state = state.restore(draft)
    }

    private suspend fun refreshAfterMutation(includeReceipts: Boolean) {
        if (refreshPending) {
            if (!mutationInFlight()) loadInitial(initialClipIds)
            return
        }
        if (includeReceipts) refreshReceipts()
        refreshHistory()
    }

    suspend fun refreshReceipts() {
        val revision = ++receiptsRevision
        val teamId = state.activeTeam?.id ?: run {
            state = state.copy(receiptsLoading = false, batches = emptyList(), focusedBatchId = null)
            return
        }
        state = state.copy(receiptsLoading = true, receiptsError = null)
        try {
            val list = repository.listReceipts(teamCircleId = teamId, limit = 20)
            if (revision != receiptsRevision) return
            val focused = state.focusedBatchId
                ?.takeIf { id -> list.any { it.batchId == id } }
                ?: list.firstOrNull()?.batchId
            state = state.copy(
                receiptsLoading = false,
                receiptsError = null,
                batches = list,
                focusedBatchId = focused
            )
        } catch (e: CancellationException) {
            if (revision == receiptsRevision) state = state.copy(receiptsLoading = false)
            throw e
        } catch (e: Exception) {
            if (revision != receiptsRevision) return
            // The last known receipts stay, so the screen keeps checking deliveries under way.
            state = state.copy(
                receiptsLoading = false,
                receiptsError = e.message?.takeIf { it.isNotBlank() } ?: "Couldn't load dispatch receipts."
            )
        }
    }

    suspend fun refreshHistory() {
        val revision = ++historyRevision
        if (state.activeTeam == null && !state.historyAllTeams) {
            state = state.copy(historyLoading = false, history = emptyList())
            return
        }
        state = state.copy(historyLoading = true, historyError = null)
        try {
            val list = repository.listHistory(
                teamCircleId = if (state.historyAllTeams) null else state.activeTeam?.id,
                direction = state.historyDirection,
                limit = 50,
                includeItems = true
            )
            if (revision != historyRevision) return
            state = state.copy(
                historyLoading = false,
                historyError = null,
                history = list
            )
        } catch (e: CancellationException) {
            if (revision == historyRevision) state = state.copy(historyLoading = false)
            throw e
        } catch (e: Exception) {
            if (revision != historyRevision) return
            state = state.copy(
                history = emptyList(),
                historyLoading = false,
                historyError = e.message?.takeIf { it.isNotBlank() } ?: "Couldn't load dispatch history."
            )
        }
    }

    /**
     * Cancels a dispatch via real `dispatch.cancel` — NEVER optimistically mutates status before
     * the Rust engine confirms and returns the refreshed row state.
     */
    suspend fun cancelDispatch(dispatchId: String): Result<CancelDispatchResult> {
        if (dispatchId in state.cancellingDispatchIds) {
            return Result.failure(IllegalStateException("Cancel already in progress."))
        }
        state = state.copy(cancellingDispatchIds = state.cancellingDispatchIds + dispatchId)
        return try {
            val result = repository.cancelDispatch(dispatchId)
            state = state.copy(
                cancellingDispatchIds = state.cancellingDispatchIds - dispatchId,
                batches = TeamDispatchLogic.applyCancelResultToBatches(state.batches, result),
                history = TeamDispatchLogic.applyCancelResultToHistory(state.history, result)
            )
            // Re-sync live receipts and SQLCipher history so displayed state stays strictly authoritative.
            refreshAfterMutation(includeReceipts = true)
            Result.success(result)
        } catch (e: Exception) {
            state = state.copy(cancellingDispatchIds = state.cancellingDispatchIds - dispatchId)
            if (e is CancellationException) throw e
            if (refreshPending && !mutationInFlight()) loadInitial(initialClipIds)
            Result.failure(e)
        }
    }

    suspend fun retryDispatch(dispatchId: String, ttlSecs: Long? = null): Result<RetryDispatchResult> {
        if (state.loading || state.dispatching || dispatchId in state.retryingDispatchIds) {
            return Result.failure(IllegalStateException("Retry already in progress."))
        }
        state = state.copy(retryingDispatchIds = state.retryingDispatchIds + dispatchId)
        return try {
            settleEarlierSend()
            val teamId = state.batches.firstOrNull { batch -> batch.deviceReceipts.any { it.dispatchId == dispatchId } }
                ?.teamCircleId
            var answer: RetryDispatchResult? = null
            val batch = confirmed(teamId) { repository.retryDispatch(dispatchId, ttlSecs).also { answer = it }.batch }
            state = state.copy(retryingDispatchIds = state.retryingDispatchIds - dispatchId)
            showReceipt(batch)
            refreshAfterMutation(includeReceipts = true)
            Result.success(answer ?: RetryDispatchResult(dispatchId, batch))
        } catch (e: Exception) {
            state = state.copy(retryingDispatchIds = state.retryingDispatchIds - dispatchId)
            if (e is CancellationException) throw e
            if (refreshPending && !mutationInFlight()) loadInitial(initialClipIds)
            Result.failure(e)
        }
    }
}

// =============================================================================
// Public Screen Entry Point (Required PRO-81 Signature — No Duplicate TopAppBar)
// =============================================================================

@Composable
fun TeamDispatchScreen(
    actions: ClipActions,
    modifier: Modifier = Modifier,
    initialIds: List<String> = emptyList(),
) {
    val holder = viewModel<TeamDispatchHolder>()
    val controller = holder.controllerFor(initialIds)
    val activity = LocalContext.current.findActivity()
    DisposableEffect(holder, activity) {
        onDispose { if (activity?.isChangingConfigurations != true) holder.screenLeft() }
    }
    val state = controller.state
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    val c = UniSyncTheme.colors

    val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val owner = LocalLifecycleOwner.current
    val context = LocalContext.current
    var showTeamSetup by rememberSaveable { mutableStateOf(false) }
    var teamSetupRefresh by rememberSaveable { mutableIntStateOf(0) }
    if (showTeamSetup) TeamSetupDialog {
        showTeamSetup = false
        teamSetupRefresh++
    }
    val preferences = remember(context) { context.getSharedPreferences("team_sharing", android.content.Context.MODE_PRIVATE) }
    val choices = listOf(5, 10, 15)
    var undoSeconds by remember { mutableStateOf(preferences.getInt("undo_seconds", 10).takeIf { it in choices } ?: 10) }
    var pending by remember(controller) { mutableStateOf<(suspend () -> Unit)?>(null) }
    var remaining by remember(controller) { mutableStateOf(0) }
    var confirming by remember(controller) { mutableStateOf(false) }
    var reviewTitle by remember(controller) { mutableStateOf("") }
    var reviewText by remember(controller) { mutableStateOf("") }
    var leftBeforeSending by remember(controller) { mutableStateOf(false) }

    fun cancelPending() {
        pending = null
        remaining = 0
        confirming = false
    }
    fun reviewSend(retry: Boolean = false, action: suspend () -> Unit) {
        val reviewed = controller.state
        if (pending != null || holder.sending || reviewed.loading || reviewed.dispatching ||
            owner.lifecycle.currentState != Lifecycle.State.RESUMED) return
        // Mobile previews can be truncated. Confirm every send, including unclassified codes.
        val name = reviewed.activeTeam?.name ?: "this team"
        reviewTitle = when {
            retry -> "Retry for the original recipient?"
            reviewed.mode == DispatchMode.TEAM_SEND && reviewed.sendScope == TeamSendScope.ENTIRE_TEAM ->
                if (reviewed.sendOnlineOnly) "Send to everyone online in $name?" else "Send to everyone in $name?"
            else -> "Send to the selected recipients in $name?"
        }
        reviewText = if (retry) "The same clips are offered again." else reviewed.reviewSummary()
        confirming = true
        remaining = 0
        pending = {
            val live = controller.state
            if (live.loading || live.dispatching || live.mode != reviewed.mode ||
                (!retry && (live.screening || live.screenResult != reviewed.screenResult ||
                    live.clips != reviewed.clips)) ||
                live.activeTeam != reviewed.activeTeam || live.localUserId != reviewed.localUserId ||
                live.localDeviceId != reviewed.localDeviceId || live.selectedSendClipIds != reviewed.selectedSendClipIds ||
                live.sendScope != reviewed.sendScope || live.sendOnlineOnly != reviewed.sendOnlineOnly ||
                live.selectedDevicesByMember != reviewed.selectedDevicesByMember ||
                live.sendSelectedMemberIds != reviewed.sendSelectedMemberIds ||
                live.splitRoutesByClip != reviewed.splitRoutesByClip ||
                live.splitDeviceOnlyRoutes != reviewed.splitDeviceOnlyRoutes ||
                live.splitNotesByMember != reviewed.splitNotesByMember || live.sendNote != reviewed.sendNote ||
                live.overriddenClipIds != reviewed.overriddenClipIds || live.targetSpace != reviewed.targetSpace ||
                live.shieldPolicy != reviewed.shieldPolicy || live.ttlSecs != reviewed.ttlSecs) {
                actions.message("Selection changed. Review your items and recipients again.")
            } else action()
        }
    }
    LaunchedEffect(lifecycle, pending, confirming) {
        if (lifecycle != Lifecycle.State.RESUMED) {
            if (pending != null) leftBeforeSending = true
            cancelPending()
            return@LaunchedEffect
        }
        if (leftBeforeSending) {
            leftBeforeSending = false
            actions.message("Not sent: you left UniSync")
        }
        val action = pending ?: return@LaunchedEffect
        if (confirming) return@LaunchedEffect
        while (remaining > 0) {
            delay(1_000L)
            remaining--
        }
        if (pending !== action) return@LaunchedEffect
        cancelPending()
        if (owner.lifecycle.currentState == Lifecycle.State.RESUMED) holder.send(action)
    }
    if (pending != null) {
        AlertDialog(
            onDismissRequest = { cancelPending() },
            title = { Text(if (confirming) reviewTitle else "Sending in $remaining seconds") },
            text = {
                Text(
                    if (confirming) reviewText else "Nothing has been sent yet.",
                    modifier = Modifier.verticalScroll(rememberScrollState())
                )
            },
            dismissButton = { TextButton(onClick = { cancelPending() }) { Text(if (confirming) "Cancel" else "Undo") } },
            confirmButton = {
                if (confirming) TextButton(onClick = { remaining = undoSeconds; confirming = false }) { Text("Confirm send") }
            }
        )
    }

    val stateVersion by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    // A review must neither cancel an in-flight read nor launch one on Undo.
    // Only actual workspace changes and resumes request a refresh.
    LaunchedEffect(controller, lifecycle, stateVersion, teamSetupRefresh) {
        if (lifecycle != Lifecycle.State.RESUMED) return@LaunchedEffect
        snapshotFlow { pending == null && !holder.sending }.first { it }
        controller.loadInitial(initialIds, currentTeamId(context))
    }

    // Poll receipts while the screen is visible and a dispatch in the active team is not finished.
    val polling = lifecycle.isAtLeast(Lifecycle.State.STARTED) &&
        state.section == DispatchSection.RECEIPTS && state.activeDispatchCount > 0
    LaunchedEffect(controller, polling, state.activeTeam?.id) {
        var wait = RECEIPT_POLL_MS
        while (polling) {
            delay(wait)
            controller.refreshReceipts()
            wait = if (controller.state.receiptsError == null) RECEIPT_POLL_MS else minOf(wait * 2, RECEIPT_POLL_MAX_MS)
        }
    }

    val routableClips = remember(state.clips) {
        state.clips.filter { it.readyForDispatch }
    }
    val offlineClips = remember(state.clips) {
        state.clips.filterNot { it.readyForDispatch }
    }
    val shieldQuarantinedClips = remember(routableClips, state.verdicts, state.overriddenClipIds, state.shieldPolicy) {
        routableClips.filter { clip ->
            TeamDispatchLogic.isItemShieldBlocked(
                itemId = clip.id,
                verdicts = state.verdicts,
                overriddenIds = state.overriddenClipIds,
                policy = state.shieldPolicy
            )
        }
    }
    val pendingOcrClips = remember(routableClips, state.verdicts) {
        routableClips.filter { clip ->
            clip.ocrStatus == ClipOcrStatus.PENDING || state.verdicts[clip.id]?.pendingOcrAdvisory == true
        }
    }
    val unassignedSplitClips = remember(routableClips, state.splitRoutesByClip) {
        routableClips.filter { state.splitRoutesByClip[it.id].orEmpty().isEmpty() }
    }
    val visibleClips = remember(routableClips, state.poolFilter, state.poolSearch, state.splitRoutesByClip, state.mode) {
        routableClips.filter { clip ->
            val filter = if (state.mode == DispatchMode.TEAM_SEND && state.poolFilter == DispatchPoolFilter.UNASSIGNED) {
                DispatchPoolFilter.ALL
            } else {
                state.poolFilter
            }
            TeamDispatchLogic.matchesPoolFilter(clip, filter, state.splitRoutesByClip[clip.id].orEmpty()) &&
                TeamDispatchLogic.matchesPoolSearch(clip, state.poolSearch)
        }
    }

    // An action on the filtered pool must not include hidden search results or,
    // when opened from another screen, expand a staged selection to all history.
    val restCandidates = remember(visibleClips, initialIds, state.splitRoutesByClip) {
        val staged = initialIds.map { it.trim().lowercase(Locale.ROOT) }.toSet()
        visibleClips.filter { (staged.isEmpty() || it.id in staged) && state.splitRoutesByClip[it.id].isNullOrEmpty() }
    }
    val sendValidation = remember(
        state.activeTeam,
        state.localUserId,
        state.selectedSendClipIds,
        state.clips,
        state.verdicts,
        state.overriddenClipIds,
        state.shieldPolicy,
        state.sendScope,
        state.sendSelectedMemberIds,
        state.selectedDevicesByMember,
        state.sendOnlineOnly,
        state.ttlSecs,
        state.recommendedOverrideTtlSecs
    ) {
        state.validateTeamSend()
    }

    val splitValidation = remember(
        state.activeTeam,
        state.localUserId,
        state.clips,
        state.splitRoutesByClip,
        state.splitDeviceOnlyRoutes,
        state.selectedDevicesByMember,
        state.splitNotesByMember,
        state.verdicts,
        state.overriddenClipIds,
        state.shieldPolicy,
        state.ttlSecs,
        state.recommendedOverrideTtlSecs
    ) {
        state.validateSplitRoute()
    }

    LazyColumn(
        state = listState,
        modifier = modifier
            .fillMaxSize()
            .imePadding(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = 36.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.cardGap)
    ) {
        item(key = "send-delay") {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Undo send", modifier = Modifier.weight(1f))
                choices.forEach { seconds ->
                    TextButton(onClick = {
                        undoSeconds = seconds
                        preferences.edit().putInt("undo_seconds", seconds).apply()
                    }) { Text(if (undoSeconds == seconds) "✓ ${seconds}s" else "${seconds}s") }
                }
            }
        }
        // 1. Team selector header card (Single-Circle Lock)
        item(key = "team-header") {
            TeamCircleSelectorCard(
                teams = state.teams,
                activeTeam = state.activeTeam,
                recipientsCount = state.recipients.size,
                onlineDeviceCount = state.recipients.sumOf { m -> m.devices.count { it.online } },
                loading = state.loading,
                loadError = state.loadError,
                circleSwitchNotice = state.circleSwitchNotice,
                onSelectTeam = { teamId ->
                    controller.switchTeam(teamId)
                    scope.launch {
                        controller.refreshReceipts()
                        controller.refreshHistory()
                    }
                },
                onDismissSwitchNotice = {
                    controller.updateState { it.copy(circleSwitchNotice = null) }
                },
                onRefresh = {
                    scope.launch { controller.loadInitial(initialIds, currentTeamId(context)) }
                },
                onSetUpTeam = { showTeamSetup = true }
            )
        }

        // 2. Top-Level Section Switcher: Dispatch | Receipts | History
        item(key = "section-switcher") {
            SegmentedControl(
                options = DispatchSection.entries.toList(),
                selected = state.section,
                label = { section ->
                    if (section == DispatchSection.RECEIPTS && state.activeDispatchCount > 0) {
                        "${section.label} (${state.activeDispatchCount})"
                    } else {
                        section.label
                    }
                },
                onSelect = { next ->
                    controller.updateState { it.copy(section = next) }
                    when (next) {
                        DispatchSection.RECEIPTS -> scope.launch { controller.refreshReceipts() }
                        DispatchSection.HISTORY -> scope.launch { controller.refreshHistory() }
                        DispatchSection.COMPOSE -> Unit
                    }
                },
                modifier = Modifier.fillMaxWidth()
            )
        }

        if (state.loading && state.teams.isEmpty() && state.clips.isEmpty()) {
            item(key = "initial-loading") {
                UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(20.dp),
                            strokeWidth = 2.dp,
                            color = c.accent.solid
                        )
                        Text(
                            "Loading teams and clips…",
                            style = MaterialTheme.typography.bodyMedium,
                            color = c.text.secondary
                        )
                    }
                }
            }
        } else {
            when (state.section) {
                DispatchSection.COMPOSE -> {
                    // Mode Switcher: Team Send vs Split & Route
                    item(key = "mode-switcher") {
                        SegmentedControl(
                            options = DispatchMode.entries.toList(),
                            selected = state.mode,
                            label = { it.label },
                            onSelect = { controller.switchMode(it) },
                            modifier = Modifier.fillMaxWidth()
                        )
                    }

                    // Missing initialIds banner (if any pre-selected IDs were deleted/unavailable)
                    if (state.missingInitialIds.isNotEmpty()) {
                        item(key = "missing-initial-ids") {
                            InlineBannerCard(
                                tone = PillStyle.WARNING,
                                icon = UniSyncIcons.Warning,
                                text = "${state.missingInitialIds.size} pre-selected clip(s) are no longer available and were omitted."
                            )
                        }
                    }

                    // 6-Layer Shield Policy, Target Space, TTL & Quarantine Drawer
                    item(key = "shield-policy-card") {
                        ShieldPolicyAndTtlCard(
                            state = state,
                            routableCount = routableClips.size,
                            quarantinedClips = shieldQuarantinedClips,
                            pendingOcrCount = pendingOcrClips.size,
                            onSelectPolicy = { controller.setShieldPolicy(it) },
                            onSelectSpace = { space ->
                                scope.launch { controller.setTargetSpace(space) }
                            },
                            onSelectTtl = { ttl ->
                                controller.updateState { it.copy(ttlSecs = ttl) }
                            },
                            onToggleDrawer = {
                                controller.updateState {
                                    it.copy(
                                        shieldDrawerExpanded = !it.shieldDrawerExpanded,
                                        confirmOverrideClipId = null
                                    )
                                }
                            },
                            onOverrideClick = { clipId ->
                                val confirmed = controller.tapShieldOverride(clipId)
                                if (confirmed) {
                                    actions.confirmFeedback()
                                    actions.message("Included. It is marked private and expires in 15 minutes.")
                                }
                            },
                            onRevokeOverride = { clipId ->
                                controller.revokeShieldOverride(clipId)
                                actions.message("Clip blocked again")
                            },
                            onRescreen = {
                                scope.launch { controller.runScreen() }
                            }
                        )
                    }

                    // Clip Selection / Staging Pool Header & Controls
                    item(key = "clip-pool-controls") {
                        ClipPoolControlsCard(
                            mode = state.mode,
                            poolFilter = state.poolFilter,
                            poolSearch = state.poolSearch,
                            routableCount = routableClips.size,
                            unassignedCount = unassignedSplitClips.size,
                            visibleCount = visibleClips.size,
                            selectedIds = if (state.mode == DispatchMode.TEAM_SEND) {
                                state.selectedSendClipIds
                            } else {
                                state.splitCheckedClipIds
                            },
                            visibleIds = visibleClips.map { it.id },
                            peekMember = state.recipients.firstOrNull { it.id == state.peekMemberId },
                            peekAssignedCount = state.peekMemberId?.let { pid ->
                                routableClips.count { pid in state.splitRoutesByClip[it.id].orEmpty() }
                            } ?: 0,
                            onSearchChange = { q -> controller.updateState { it.copy(poolSearch = q) } },
                            onFilterChange = { f -> controller.updateState { it.copy(poolFilter = f) } },
                            onToggleSelectAll = {
                                val visIds = visibleClips.map { it.id }.toSet()
                                controller.updateState { cur ->
                                    if (cur.mode == DispatchMode.TEAM_SEND) {
                                        val allChecked = visIds.isNotEmpty() && visIds.all { it in cur.selectedSendClipIds }
                                        cur.copy(
                                            selectedSendClipIds = if (allChecked) cur.selectedSendClipIds - visIds else cur.selectedSendClipIds + visIds
                                        )
                                    } else {
                                        val allChecked = visIds.isNotEmpty() && visIds.all { it in cur.splitCheckedClipIds }
                                        cur.copy(
                                            splitCheckedClipIds = if (allChecked) cur.splitCheckedClipIds - visIds else cur.splitCheckedClipIds + visIds
                                        )
                                    }
                                }
                            },
                            onClearPeek = { controller.updateState { it.copy(peekMemberId = null) } }
                        )
                    }

                    // Clip Pool Items
                    if (visibleClips.isEmpty()) {
                        item(key = "empty-clip-pool") {
                            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                                val message = when {
                                    state.loadError != null -> "Your draft is kept. Tap Retry above to load your clips."
                                    state.loading -> "Loading clips…"
                                    state.clips.isEmpty() -> "No clips available to send yet. Copy something first."
                                    state.mode == DispatchMode.SPLIT_ROUTE &&
                                        state.poolFilter == DispatchPoolFilter.UNASSIGNED &&
                                        unassignedSplitClips.isEmpty() &&
                                        routableClips.isNotEmpty() ->
                                        "All ${routableClips.size} clip(s) are assigned. Switch to All to review or tap Send all."
                                    else -> "No clips match the current filter."
                                }
                                Text(
                                    text = message,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = c.text.secondary,
                                    modifier = Modifier.padding(vertical = 8.dp)
                                )
                            }
                        }
                    } else {
                        items(visibleClips, key = { "clip-${it.id}" }) { clip ->
                            val isChecked = if (state.mode == DispatchMode.TEAM_SEND) {
                                clip.id in state.selectedSendClipIds
                            } else {
                                clip.id in state.splitCheckedClipIds
                            }
                            val assignedUsers = state.splitRoutesByClip[clip.id].orEmpty()
                            val verdict = state.verdicts[clip.id]
                            val isOverridden = clip.id in state.overriddenClipIds && verdict?.excludedByDefault == true
                            val isBlocked = TeamDispatchLogic.isItemShieldBlocked(
                                clip.id,
                                state.verdicts,
                                state.overriddenClipIds,
                                state.shieldPolicy
                            )
                            val isPeeked = state.mode == DispatchMode.SPLIT_ROUTE &&
                                state.peekMemberId != null &&
                                state.peekMemberId in assignedUsers
                            val isDimmed = state.mode == DispatchMode.SPLIT_ROUTE &&
                                state.peekMemberId != null &&
                                !isPeeked

                            DispatchClipRowCard(
                                clip = clip,
                                mode = state.mode,
                                checked = isChecked,
                                spacesEnabled = state.spacesEnabled,
                                isBlocked = isBlocked,
                                isOverridden = isOverridden,
                                isPeeked = isPeeked,
                                isDimmed = isDimmed,
                                assignedMemberIds = assignedUsers,
                                pinnedDevicesByMember = state.splitDeviceOnlyRoutes[clip.id].orEmpty(),
                                recipients = state.recipients,
                                overlapOpen = state.openOverlapClipId == clip.id,
                                onToggleChecked = {
                                    if (state.mode == DispatchMode.TEAM_SEND) {
                                        controller.toggleSendClip(clip.id)
                                    } else {
                                        controller.toggleSplitCheckClip(clip.id)
                                    }
                                },
                                onToggleOverlap = {
                                    controller.updateState { cur ->
                                        cur.copy(openOverlapClipId = if (cur.openOverlapClipId == clip.id) null else clip.id)
                                    }
                                },
                                onToggleMemberRoute = { memberId ->
                                    controller.toggleRouteClipForMember(clip.id, memberId)
                                }
                            )
                        }
                    }

                    // Offline-Origin Quarantined Clips Drawer (Desktop CD-15 Parity)
                    if (offlineClips.isNotEmpty()) {
                        item(key = "offline-quarantine") {
                            OfflineClipsDrawerCard(
                                offlineClips = offlineClips,
                                expanded = state.offlineDrawerExpanded,
                                onToggleExpand = {
                                    controller.updateState { it.copy(offlineDrawerExpanded = !it.offlineDrawerExpanded) }
                                }
                            )
                        }
                    }

                    // Mode-Specific Routing & Action Panel
                    if (state.mode == DispatchMode.TEAM_SEND) {
                        item(key = "team-send-panel") {
                            TeamSendTargetsCard(
                                state = state,
                                validation = sendValidation,
                                onScopeChange = { nextScope ->
                                    controller.updateState { it.copy(sendScope = nextScope, dispatchError = null) }
                                },
                                onOnlineOnlyChange = { enabled ->
                                    controller.updateState { it.copy(sendOnlineOnly = enabled, dispatchError = null) }
                                },
                                onToggleMemberAll = { member -> controller.toggleMemberAllDevices(member) },
                                onToggleDevice = { memberId, devId -> controller.toggleMemberDevice(memberId, devId) },
                                onSelectAllRecipients = {
                                    controller.updateState { cur ->
                                        val allMap = cur.recipients.associate { m ->
                                            m.id to m.devices.map { it.id }.toSet()
                                        }
                                        cur.copy(
                                            selectedDevicesByMember = allMap,
                                            sendSelectedMemberIds = cur.recipients.map { it.id }.toSet(),
                                            dispatchError = null
                                        )
                                    }
                                },
                                onSelectOnlineRecipients = {
                                    controller.updateState { cur ->
                                        val onlineMap = cur.recipients.associate { m ->
                                            m.id to m.devices.filter { it.online }.map { it.id }.toSet()
                                        }
                                        cur.copy(
                                            selectedDevicesByMember = onlineMap,
                                            sendSelectedMemberIds = onlineMap.filterValues { it.isNotEmpty() }.keys,
                                            dispatchError = null
                                        )
                                    }
                                },
                                onClearRecipients = {
                                    controller.updateState { cur ->
                                        cur.copy(
                                            selectedDevicesByMember = cur.recipients.associate { it.id to emptySet() },
                                            sendSelectedMemberIds = emptySet(),
                                            dispatchError = null
                                        )
                                    }
                                },
                                onNoteChange = { note -> controller.updateState { it.copy(sendNote = note) } },
                                onSend = {
                                    reviewSend {
                                        val result = controller.submitTeamSend(sendValidation.reviewVersions)
                                        if (result.isSuccess) {
                                            actions.confirmFeedback()
                                            val batch = result.getOrThrow()
                                            actions.message("Dispatched to ${batch.totalDevices} device(s)")
                                        } else {
                                            actions.rejectFeedback()
                                            actions.message(result.exceptionOrNull()?.message ?: "Dispatch failed")
                                        }
                                    }
                                }
                            )
                        }
                    } else {
                        item(key = "split-route-header") {
                            val routedCount = routableClips.size - unassignedSplitClips.size
                            val overlapCount = routableClips.count { state.splitRoutesByClip[it.id].orEmpty().size > 1 }
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 4.dp),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                SectionLabel("Teammate Routes (${state.recipients.size})")
                                Text(
                                    text = "$routedCount/${routableClips.size} routed" +
                                        if (overlapCount > 0) " · $overlapCount shared" else "",
                                    style = UniSyncCaption,
                                    color = c.text.secondary
                                )
                            }
                        }

                        if (state.recipients.isEmpty()) {
                            item(key = "split-no-recipients") {
                                UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                                    Text(
                                        "No other teammates in this team yet. Join or invite teammates first.",
                                        style = MaterialTheme.typography.bodyMedium,
                                        color = c.text.secondary
                                    )
                                }
                            }
                        } else {
                            items(state.recipients, key = { "member-${it.id}" }) { member ->
                                val assigned = routableClips.filter { member.id in state.splitRoutesByClip[it.id].orEmpty() }
                                SplitRouteMemberCard(
                                    member = member,
                                    assignedClips = assigned,
                                    checkedClipCount = state.splitCheckedClipIds.size,
                                    unassignedCount = restCandidates.size,
                                    selectedDeviceIds = state.selectedDevicesByMember[member.id].orEmpty(),
                                    pinnedDevicesByClip = state.splitDeviceOnlyRoutes,
                                    note = state.splitNotesByMember[member.id].orEmpty(),
                                    isPeeking = state.peekMemberId == member.id,
                                    onTogglePeek = {
                                        controller.updateState { cur ->
                                            cur.copy(peekMemberId = if (cur.peekMemberId == member.id) null else member.id)
                                        }
                                    },
                                    onAssignChecked = {
                                        val count = controller.assignCheckedToMember(member.id)
                                        if (count > 0) {
                                            actions.confirmFeedback()
                                            actions.message("Assigned $count clip(s) → ${member.name}")
                                        }
                                    },
                                    onAssignRest = {
                                        val count = controller.assignUnassignedToMember(
                                            member.id,
                                            restCandidates.map { it.id }
                                        )
                                        if (count > 0) {
                                            actions.confirmFeedback()
                                            actions.message("Assigned remaining $count clip(s) → ${member.name}")
                                        }
                                    },
                                    onPinCheckedToDevice = { dev ->
                                        val count = controller.assignCheckedToMember(member.id, pinDeviceId = dev.id)
                                        if (count > 0) {
                                            actions.confirmFeedback()
                                            actions.message("Pinned $count clip(s) → ${member.name} (${dev.name})")
                                        }
                                    },
                                    onToggleDevice = { devId ->
                                        controller.toggleMemberDevice(member.id, devId)
                                    },
                                    onUnrouteClip = { clipId ->
                                        controller.toggleRouteClipForMember(clipId, member.id)
                                    },
                                    onNoteChange = { text ->
                                        controller.updateState { cur ->
                                            cur.copy(splitNotesByMember = cur.splitNotesByMember + (member.id to text))
                                        }
                                    }
                                )
                            }
                        }

                        item(key = "split-route-footer") {
                            SplitRouteActionCard(
                                state = state,
                                validation = splitValidation,
                                routedCount = routableClips.size - unassignedSplitClips.size,
                                routableCount = routableClips.size,
                                onClearRoutes = { controller.clearRoutes() },
                                onBeamAll = {
                                    reviewSend {
                                        val result = controller.submitSplitRoute(splitValidation.reviewVersions)
                                        if (result.isSuccess) {
                                            actions.confirmFeedback()
                                            val batch = result.getOrThrow()
                                            actions.message("Sent to ${batch.totalDevices} device(s)")
                                        } else {
                                            actions.rejectFeedback()
                                            actions.message(result.exceptionOrNull()?.message ?: "Couldn’t send the selected clips")
                                        }
                                    }
                                }
                            )
                        }
                    }
                }

                DispatchSection.RECEIPTS -> {
                    item(key = "receipts-header") {
                        ReceiptsOverviewCard(
                            batches = state.batches,
                            activeBatch = state.activeBatch,
                            loading = state.receiptsLoading,
                            error = state.receiptsError,
                            onSelectBatch = { batchId ->
                                controller.updateState { it.copy(focusedBatchId = batchId) }
                            },
                            onRefresh = {
                                scope.launch { controller.refreshReceipts() }
                            },
                            onSendAgain = if (!state.loading && controller.lastSent?.batchId == state.activeBatch?.batchId &&
                                controller.lastSent?.teamId == state.selectedTeamId && controller.lastSent != null
                            ) {
                                { controller.composeAgain() }
                            } else {
                                null
                            }
                        )
                    }

                    val activeBatch = state.activeBatch
                    if (activeBatch != null) {
                        val grouped = activeBatch.deviceReceipts.groupBy { it.recipientUserId }.entries.toList()
                        items(grouped, key = { "receipt-user-${activeBatch.batchId}-${it.key}" }) { (_, rows) ->
                            RecipientReceiptGroupCard(
                                rows = rows,
                                cancellingIds = state.cancellingDispatchIds,
                                retryingIds = state.retryingDispatchIds,
                                onCancel = { dv ->
                                    scope.launch {
                                        actions.reportCancel(controller.cancelDispatch(dv.dispatchId), dv.recipientDeviceName)
                                    }
                                },
                                onRetry = { dv ->
                                    reviewSend(retry = true) {
                                        val result = controller.retryDispatch(dv.dispatchId, activeBatch.ttlSecs)
                                        if (result.isSuccess) {
                                            actions.confirmFeedback()
                                            actions.message("Retried delivery → ${dv.recipientDeviceName}")
                                        } else {
                                            actions.rejectFeedback()
                                            actions.message(result.exceptionOrNull()?.message ?: "Retry failed")
                                        }
                                    }
                                }
                            )
                        }
                    } else if (!state.receiptsLoading && state.receiptsError == null) {
                        item(key = "receipts-empty") {
                            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                                Text(
                                    "Send clips to see who received them.",
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = c.text.secondary,
                                    modifier = Modifier.padding(vertical = 8.dp)
                                )
                            }
                        }
                    }
                }

                DispatchSection.HISTORY -> {
                    item(key = "history-controls") {
                        HistoryControlsCard(
                            direction = state.historyDirection,
                            allTeams = state.historyAllTeams,
                            loading = state.historyLoading,
                            error = state.historyError,
                            count = state.history.size,
                            onSelectDirection = { dir ->
                                controller.updateState { it.copy(historyDirection = dir, history = emptyList()) }
                                scope.launch { controller.refreshHistory() }
                            },
                            onToggleAllTeams = { all ->
                                controller.updateState { it.copy(historyAllTeams = all, history = emptyList()) }
                                scope.launch { controller.refreshHistory() }
                            },
                            onRefresh = {
                                scope.launch { controller.refreshHistory() }
                            }
                        )
                    }

                    if (state.history.isEmpty() && !state.historyLoading && state.historyError == null) {
                        item(key = "history-empty") {
                            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                                Text(
                                    "No dispatches recorded for this filter.",
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = c.text.secondary,
                                    modifier = Modifier.padding(vertical = 8.dp)
                                )
                            }
                        }
                    } else {
                        items(state.history, key = { "hist-${it.dispatchId}" }) { entry ->
                            HistoryEntryCard(
                                entry = entry,
                                expanded = entry.dispatchId in state.expandedHistoryIds,
                                cancelling = entry.dispatchId in state.cancellingDispatchIds,
                                retrying = entry.dispatchId in state.retryingDispatchIds,
                                onToggleExpand = {
                                    controller.updateState { cur ->
                                        val next = if (entry.dispatchId in cur.expandedHistoryIds) {
                                            cur.expandedHistoryIds - entry.dispatchId
                                        } else {
                                            cur.expandedHistoryIds + entry.dispatchId
                                        }
                                        cur.copy(expandedHistoryIds = next)
                                    }
                                },
                                onCancel = {
                                    scope.launch {
                                        actions.reportCancel(
                                            controller.cancelDispatch(entry.dispatchId),
                                            entry.recipientDeviceName
                                        )
                                    }
                                },
                                onRetry = {
                                    reviewSend(retry = true) {
                                        val result = controller.retryDispatch(entry.dispatchId)
                                        if (result.isSuccess) {
                                            actions.confirmFeedback()
                                            actions.message("Retried dispatch → ${entry.recipientDeviceName}")
                                        } else {
                                            actions.rejectFeedback()
                                            actions.message(result.exceptionOrNull()?.message ?: "Retry failed")
                                        }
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

private const val RECEIPT_POLL_MS = 2_500L
private const val RECEIPT_POLL_MAX_MS = 40_000L

private fun ClipActions.reportCancel(result: Result<CancelDispatchResult>, deviceName: String) {
    val (stopped, text) = result.map { cancelMessage(it, deviceName) }
        .getOrElse { false to (it.message ?: "Cancel failed") }
    if (stopped) confirmFeedback() else rejectFeedback()
    message(text)
}

// =============================================================================
// Modular Compose UI Components (Matching UniSync Material 3 Design System)
// =============================================================================

@Composable
private fun TeamCircleSelectorCard(
    teams: List<TeamRoster>,
    activeTeam: TeamRoster?,
    recipientsCount: Int,
    onlineDeviceCount: Int,
    loading: Boolean,
    loadError: String?,
    circleSwitchNotice: String?,
    onSelectTeam: (String) -> Unit,
    onDismissSwitchNotice: () -> Unit,
    onRefresh: () -> Unit,
    onSetUpTeam: () -> Unit
) {
    val c = UniSyncTheme.colors
    var menuOpen by remember { mutableStateOf(false) }

    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Box(
                modifier = Modifier
                    .size(40.dp)
                    .clip(CircleShape)
                    .background(c.accent.subtle)
                    .border(1.dp, c.accent.border, CircleShape),
                contentAlignment = Alignment.Center
            ) {
                Text(
                    text = activeTeam?.monogram ?: "TC",
                    style = MaterialTheme.typography.titleSmall,
                    color = c.accent.fg,
                    fontWeight = FontWeight.SemiBold
                )
            }

            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = activeTeam?.name ?: "No active team",
                    style = MaterialTheme.typography.titleMedium,
                    color = c.text.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                Text(
                    text = if (activeTeam != null) {
                        "$recipientsCount teammate(s) · $onlineDeviceCount online device(s)"
                    } else {
                        if (teams.isEmpty()) "Create or join a team to share clips" else "Choose a team to send these clips"
                    },
                    style = UniSyncCaption,
                    color = c.text.secondary
                )
            }

            if (teams.size > 1 || (teams.isNotEmpty() && activeTeam == null)) {
                Box {
                    OutlinedButton(
                        onClick = { menuOpen = true },
                        border = BorderStroke(1.dp, c.accent.border),
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) {
                        Text(if (activeTeam == null) "Choose team" else "Switch", style = MaterialTheme.typography.labelMedium, color = c.accent.fg)
                        Spacer(Modifier.width(2.dp))
                        Icon(UniSyncIcons.Expand, contentDescription = "Switch team", tint = c.accent.fg, modifier = Modifier.size(16.dp))
                    }
                    DropdownMenu(
                        expanded = menuOpen,
                        onDismissRequest = { menuOpen = false }
                    ) {
                        teams.forEach { team ->
                            val isSelected = team.id == activeTeam?.id
                            DropdownMenuItem(
                                text = {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                                    ) {
                                        Text(team.monogram, style = UniSyncCode, color = c.accent.fg)
                                        Text(
                                            team.name,
                                            style = MaterialTheme.typography.bodyMedium,
                                            fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Normal
                                        )
                                    }
                                },
                                trailingIcon = if (isSelected) {
                                    { Icon(UniSyncIcons.Check, contentDescription = null, tint = c.accent.fg, modifier = Modifier.size(16.dp)) }
                                } else {
                                    null
                                },
                                onClick = {
                                    menuOpen = false
                                    onSelectTeam(team.id)
                                }
                            )
                        }
                    }
                }
            }

            UniSyncIconButton(
                icon = UniSyncIcons.Syncing,
                contentDescription = "Refresh Team Dispatch",
                onClick = onRefresh,
                tint = if (loading) c.accent.fg else c.text.secondary
            )
        }

        if (!loading && loadError == null && teams.isEmpty()) {
            TextButton(onClick = onSetUpTeam) { Text("Create or join a team") }
        }

        if (!loadError.isNullOrBlank()) {
            Spacer(Modifier.height(8.dp))
            InlineBannerCard(
                tone = PillStyle.DANGER,
                icon = UniSyncIcons.Warning,
                text = loadError
            )
            TextButton(onClick = onRefresh, modifier = Modifier.heightIn(min = 48.dp)) { Text("Retry") }
        }

        if (!circleSwitchNotice.isNullOrBlank()) {
            Spacer(Modifier.height(8.dp))
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(8.dp))
                    .background(c.accent.subtle)
                    .border(1.dp, c.accent.border, RoundedCornerShape(8.dp))
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Text(
                    text = circleSwitchNotice,
                    style = UniSyncCaption,
                    color = c.accent.fg,
                    modifier = Modifier.weight(1f)
                )
                UniSyncIconButton(
                    icon = UniSyncIcons.Close,
                    contentDescription = "Dismiss team switch notice",
                    onClick = onDismissSwitchNotice,
                    tint = c.accent.fg,
                    iconSize = 16.dp
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ShieldPolicyAndTtlCard(
    state: TeamDispatchUiState,
    routableCount: Int,
    quarantinedClips: List<DispatchClip>,
    pendingOcrCount: Int,
    onSelectPolicy: (DispatchShieldPolicy) -> Unit,
    onSelectSpace: (DispatchTargetSpace) -> Unit,
    onSelectTtl: (Long) -> Unit,
    onToggleDrawer: () -> Unit,
    onOverrideClick: (String) -> Unit,
    onRevokeOverride: (String) -> Unit,
    onRescreen: () -> Unit
) {
    val c = UniSyncTheme.colors
    val hasOverrides = state.overriddenClipIds.isNotEmpty() && state.shieldPolicy != DispatchShieldPolicy.STRICT
    val effectiveTtl = TeamDispatchLogic.effectiveTtlSecs(
        requestedTtlSecs = state.ttlSecs,
        overriddenItemIds = if (hasOverrides) state.overriddenClipIds else emptySet(),
        recommendedOverrideTtlSecs = state.recommendedOverrideTtlSecs
    )

    SettingsGroup("Safety check", UniSyncIcons.E2eeOnline) {
        Column(
            modifier = Modifier.padding(vertical = 6.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            // Screening status row
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                when {
                    state.screening -> {
                        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = c.accent.solid)
                        Text(
                            "Checking clips for private details…",
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.secondary,
                            modifier = Modifier.weight(1f)
                        )
                    }
                    state.loading || state.screenResult == null && state.screenError == null -> Text(
                        if (state.loading) "Checking…" else "Nothing to check yet",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary,
                        modifier = Modifier.weight(1f)
                    )
                    state.screenError != null -> {
                        UniSyncPill("Check failed", style = PillStyle.DANGER, icon = UniSyncIcons.Warning, uppercase = false)
                        Text(
                            state.screenError,
                            style = UniSyncCaption,
                            color = c.status.danger.fg,
                            modifier = Modifier.weight(1f),
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis
                        )
                        TextButton(onClick = onRescreen) { Text("Retry") }
                    }
                    quarantinedClips.isNotEmpty() -> {
                        UniSyncPill(
                            text = "${quarantinedClips.size} of $routableCount blocked: looks private",
                            style = PillStyle.WARNING,
                            icon = UniSyncIcons.Warning,
                            uppercase = false
                        )
                        Spacer(Modifier.weight(1f))
                        TextButton(onClick = onToggleDrawer) {
                            Text(if (state.shieldDrawerExpanded) "Hide" else "Review (${quarantinedClips.size})")
                        }
                    }
                    else -> {
                        UniSyncPill(
                            text = "No private details found",
                            style = PillStyle.SUCCESS,
                            icon = UniSyncIcons.E2eeOnline,
                            uppercase = false
                        )
                        Spacer(Modifier.weight(1f))
                        if (hasOverrides) {
                            UniSyncPill(
                                text = "${state.overriddenClipIds.size} Override(s)",
                                style = PillStyle.WARNING,
                                uppercase = false
                            )
                        }
                    }
                }
            }

            if (pendingOcrCount > 0) {
                InlineBannerCard(
                    tone = PillStyle.WARNING,
                    icon = UniSyncIcons.Ocr,
                    text = "OCR still scanning $pendingOcrCount image(s) — verify image content before sending."
                )
            }

            // Shield Policy Chips
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text("Private clips", style = UniSyncCaption, color = c.text.tertiary)
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    DispatchShieldPolicy.entries.forEach { policy ->
                        val selected = state.shieldPolicy == policy
                        FilterChip(
                            modifier = Modifier.heightIn(min = 48.dp),
                            selected = selected,
                            onClick = { onSelectPolicy(policy) },
                            label = { Text(policy.label, style = MaterialTheme.typography.labelMedium) },
                            leadingIcon = if (selected) {
                                { Icon(UniSyncIcons.Check, contentDescription = null, modifier = Modifier.size(14.dp)) }
                            } else {
                                null
                            },
                            shape = RoundedCornerShape(8.dp),
                            colors = FilterChipDefaults.filterChipColors(
                                containerColor = c.surface.overlay,
                                labelColor = c.text.secondary,
                                selectedContainerColor = c.accent.subtle,
                                selectedLabelColor = c.accent.fg,
                                selectedLeadingIconColor = c.accent.fg
                            ),
                            border = FilterChipDefaults.filterChipBorder(
                                enabled = true,
                                selected = selected,
                                borderColor = c.border.default,
                                selectedBorderColor = c.accent.border
                            )
                        )
                    }
                }
                Text(state.shieldPolicy.description, style = UniSyncCaption, color = c.text.secondary)
            }

            // Target Space Selector (Layer 6 PersonalSpaceGuard)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    if (state.spacesEnabled) "Target space (personal clips are checked)" else "Target space",
                    style = UniSyncCaption,
                    color = c.text.tertiary
                )
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    DispatchTargetSpace.entries.forEach { space ->
                        val selected = state.targetSpace == space
                        FilterChip(
                            modifier = Modifier.heightIn(min = 48.dp),
                            selected = selected,
                            onClick = { onSelectSpace(space) },
                            label = { Text(space.label, style = MaterialTheme.typography.labelMedium) },
                            leadingIcon = if (selected) {
                                { Icon(UniSyncIcons.Check, contentDescription = null, modifier = Modifier.size(14.dp)) }
                            } else {
                                null
                            },
                            shape = RoundedCornerShape(8.dp),
                            colors = FilterChipDefaults.filterChipColors(
                                containerColor = c.surface.overlay,
                                labelColor = c.text.secondary,
                                selectedContainerColor = c.accent.subtle,
                                selectedLabelColor = c.accent.fg,
                                selectedLeadingIconColor = c.accent.fg
                            ),
                            border = FilterChipDefaults.filterChipBorder(
                                enabled = true,
                                selected = selected,
                                borderColor = c.border.default,
                                selectedBorderColor = c.accent.border
                            )
                        )
                    }
                }
            }

            // Keep items for Presets (Forced to 15m Ephemeral when any override is active!)
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text("Keep items for", style = UniSyncCaption, color = c.text.tertiary)
                    if (hasOverrides) {
                        UniSyncPill("Private items expire in 15 minutes", style = PillStyle.WARNING, uppercase = false)
                    }
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    DispatchTtlPreset.entries.forEach { preset ->
                        val selected = effectiveTtl == preset.secs
                        val enabled = !hasOverrides || preset.secs == DispatchTtlPreset.EPHEMERAL_15M.secs
                        FilterChip(
                            modifier = Modifier.heightIn(min = 48.dp),
                            selected = selected,
                            enabled = enabled,
                            onClick = { onSelectTtl(preset.secs) },
                            label = { Text(preset.label, style = MaterialTheme.typography.labelMedium) },
                            shape = RoundedCornerShape(8.dp),
                            colors = FilterChipDefaults.filterChipColors(
                                containerColor = c.surface.overlay,
                                labelColor = c.text.secondary,
                                selectedContainerColor = if (hasOverrides) c.e2ee.attention.bg else c.accent.subtle,
                                selectedLabelColor = if (hasOverrides) c.e2ee.attention.fg else c.accent.fg
                            ),
                            border = FilterChipDefaults.filterChipBorder(
                                enabled = enabled,
                                selected = selected,
                                borderColor = c.border.default,
                                selectedBorderColor = if (hasOverrides) c.e2ee.attention.border else c.accent.border
                            )
                        )
                    }
                }
            }

            // Expandable 6-Layer Shield Quarantine & Overridden Items Drawer
            val allShielded = remember(state.clips, state.verdicts) {
                state.clips.filter { state.verdicts[it.id]?.excludedByDefault == true }
            }
            if ((state.shieldDrawerExpanded || hasOverrides) && allShielded.isNotEmpty()) {
                SettingsDivider()
                Text(
                    "Blocked: looks private (${allShielded.size})",
                    style = MaterialTheme.typography.labelLarge,
                    color = c.e2ee.attention.fg
                )
                allShielded.forEach { clip ->
                    val verdict = state.verdicts[clip.id] ?: return@forEach
                    val primary = verdict.primaryFinding
                    val isPersonal = primary?.isPersonalGuard == true
                    val isOverridden = clip.id in state.overriddenClipIds && state.shieldPolicy != DispatchShieldPolicy.STRICT
                    val confirming = state.confirmOverrideClipId == clip.id

                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .background(c.surface.sunken)
                            .border(1.dp, c.e2ee.attention.border, RoundedCornerShape(10.dp))
                            .padding(10.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Icon(
                                imageVector = if (isPersonal) UniSyncIcons.LocalOnly else UniSyncIcons.Warning,
                                contentDescription = null,
                                tint = c.e2ee.attention.fg,
                                modifier = Modifier.size(16.dp)
                            )
                            Text(
                                text = primary?.maskedPreview?.takeIf { it.isNotBlank() }
                                    ?: dispatchClipTitle(clip),
                                style = UniSyncCode,
                                color = c.text.primary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f)
                            )
                            UniSyncPill(
                                text = "Looks like: ${primary?.label ?: "private details"}",
                                style = PillStyle.WARNING,
                                uppercase = false
                            )
                        }
                        val reasonText = primary?.reason?.takeIf { it.isNotBlank() }
                        if (reasonText != null) {
                            Text(
                                text = reasonText,
                                style = UniSyncCaption,
                                color = c.text.secondary
                            )
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Text(
                                text = "from ${clip.originDeviceName}",
                                style = UniSyncCaption,
                                color = c.text.tertiary
                            )
                            when {
                                state.shieldPolicy == DispatchShieldPolicy.STRICT -> {
                                    UniSyncPill("Blocked (Strict)", style = PillStyle.DANGER, uppercase = false)
                                }
                                isOverridden -> {
                                    TextButton(onClick = { onRevokeOverride(clip.id) }) {
                                        Text("Re-Exclude", color = c.status.danger.fg)
                                    }
                                }
                                !verdict.isOverridable -> {
                                    UniSyncPill("Non-overridable", style = PillStyle.DANGER, uppercase = false)
                                }
                                else -> {
                                    OutlinedButton(
                                        onClick = { onOverrideClick(clip.id) },
                                        border = BorderStroke(
                                            1.dp,
                                            if (confirming) c.status.danger.fg else c.e2ee.attention.border
                                        ),
                                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                                        modifier = Modifier.heightIn(min = 48.dp)
                                    ) {
                                        Text(
                                            text = when {
                                                confirming && isPersonal -> "Confirm: Share Personal?"
                                                confirming -> "Confirm: Send Secret?"
                                                else -> "Include Anyway"
                                            },
                                            style = MaterialTheme.typography.labelMedium,
                                            color = if (confirming) c.status.danger.fg else c.e2ee.attention.fg
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ClipPoolControlsCard(
    mode: DispatchMode,
    poolFilter: DispatchPoolFilter,
    poolSearch: String,
    routableCount: Int,
    unassignedCount: Int,
    visibleCount: Int,
    selectedIds: Set<String>,
    visibleIds: List<String>,
    peekMember: TeamRosterMember?,
    peekAssignedCount: Int,
    onSearchChange: (String) -> Unit,
    onFilterChange: (DispatchPoolFilter) -> Unit,
    onToggleSelectAll: () -> Unit,
    onClearPeek: () -> Unit
) {
    val c = UniSyncTheme.colors
    val filterOptions = remember(mode) {
        if (mode == DispatchMode.SPLIT_ROUTE) {
            DispatchPoolFilter.entries.toList()
        } else {
            DispatchPoolFilter.entries.filterNot { it == DispatchPoolFilter.UNASSIGNED }
        }
    }
    val effectiveFilter = if (mode == DispatchMode.TEAM_SEND && poolFilter == DispatchPoolFilter.UNASSIGNED) {
        DispatchPoolFilter.ALL
    } else {
        poolFilter
    }
    val allVisibleSelected = visibleIds.isNotEmpty() && visibleIds.all { it in selectedIds }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            SectionLabel(
                if (mode == DispatchMode.TEAM_SEND) {
                    "Clips to Send (${selectedIds.size} selected)"
                } else {
                    "Clips (${selectedIds.size} checked)"
                }
            )
            if (visibleCount > 0) {
                TextButton(onClick = onToggleSelectAll) {
                    Text(if (allVisibleSelected) "Clear ($visibleCount)" else "Select All ($visibleCount)")
                }
            }
        }

        UniSyncSearchField(
            value = poolSearch,
            onValueChange = onSearchChange,
            placeholder = "Filter clips by text, file, device…"
        )

        UniSyncFilterChips(
            options = filterOptions,
            selected = effectiveFilter,
            label = { tab ->
                when (tab) {
                    DispatchPoolFilter.UNASSIGNED -> "${tab.label} ($unassignedCount)"
                    DispatchPoolFilter.ALL -> "${tab.label} ($routableCount)"
                    else -> tab.label
                }
            },
            onSelect = onFilterChange
        )

        if (peekMember != null) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(10.dp))
                    .background(c.accent.subtle)
                    .border(1.dp, c.accent.border, RoundedCornerShape(10.dp))
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Text(
                    text = "Peeking ${peekMember.name}: $peekAssignedCount assigned clip(s) (checkboxes unchanged)",
                    style = UniSyncCaption,
                    color = c.accent.fg,
                    modifier = Modifier.weight(1f)
                )
                TextButton(onClick = onClearPeek) {
                    Text("Show All", color = c.accent.fg)
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DispatchClipRowCard(
    clip: DispatchClip,
    mode: DispatchMode,
    checked: Boolean,
    spacesEnabled: Boolean,
    isBlocked: Boolean,
    isOverridden: Boolean,
    isPeeked: Boolean,
    isDimmed: Boolean,
    assignedMemberIds: Set<String>,
    pinnedDevicesByMember: Map<String, String>,
    recipients: List<TeamRosterMember>,
    overlapOpen: Boolean,
    onToggleChecked: () -> Unit,
    onToggleOverlap: () -> Unit,
    onToggleMemberRoute: (String) -> Unit
) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(12.dp)
    val bg = when {
        isPeeked -> c.accent.subtle
        checked -> c.surface.recess
        else -> c.surface.raised
    }
    val border = when {
        isOverridden -> c.e2ee.attention.border
        isPeeked || checked -> c.accent.border
        else -> c.border.subtle
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .alpha(if (isDimmed) 0.45f else 1f)
            .clip(shape)
            .background(bg)
            .border(1.dp, border, shape)
            .toggleable(value = checked, role = Role.Checkbox, onValueChange = { onToggleChecked() })
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Checkbox(checked = checked, onCheckedChange = null, colors = CheckboxDefaults.colors(uncheckedColor = UniSyncTheme.colors.border.control))
            ClipTypeGlyph(clip)
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = dispatchClipTitle(clip),
                    style = MaterialTheme.typography.titleSmall,
                    color = c.text.primary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis
                )
                val sizeLabel = if (clip.totalSizeBytes > 0L) formatBytes(clip.totalSizeBytes) else clip.primaryType
                val timePart = if (clip.copiedMs > 0L) " · ${relativeTime(clip.copiedMs)}" else ""
                Text(
                    text = "$sizeLabel · ${clip.originDeviceName}$timePart",
                    style = UniSyncCaption,
                    color = c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            if (mode == DispatchMode.SPLIT_ROUTE && recipients.isNotEmpty()) {
                UniSyncIconButton(
                    icon = if (overlapOpen) UniSyncIcons.Close else UniSyncIcons.Add,
                    contentDescription = "Assign recipients for clip",
                    onClick = onToggleOverlap,
                    tint = if (overlapOpen) c.accent.fg else c.text.secondary,
                    iconSize = 18.dp
                )
            }
        }

        // Metadata / Shield / Availability Pills
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            if (isOverridden) {
                UniSyncPill("SECRET · 15m", style = PillStyle.WARNING)
            } else if (isBlocked) {
                UniSyncPill("Looks private", style = PillStyle.WARNING, icon = UniSyncIcons.Warning, uppercase = false)
            }
            if (spacesEnabled && clip.spaceId == DispatchTargetSpace.PERSONAL) {
                UniSyncPill("Personal", style = PillStyle.INFO, uppercase = false)
            }
            if (clip.ocrStatus == ClipOcrStatus.PENDING) {
                UniSyncPill("OCR pending", style = PillStyle.WARNING, uppercase = false)
            }
            if (mode == DispatchMode.SPLIT_ROUTE) {
                assignedMemberIds.forEach { uid ->
                    val member = recipients.firstOrNull { it.id == uid } ?: return@forEach
                    val pinnedDevId = pinnedDevicesByMember[uid]
                    val pinnedName = pinnedDevId?.let { id -> member.devices.firstOrNull { it.id == id }?.name }
                    val label = if (pinnedName != null) {
                        "${member.initials} · ${pinnedName.substringBefore(' ')} ×"
                    } else {
                        "${member.initials} ×"
                    }
                    Row(
                        modifier = Modifier
                            .heightIn(min = 48.dp)
                            .clip(CircleShape)
                            .background(c.accent.subtle)
                            .border(1.dp, c.accent.border, CircleShape)
                            .clickable(
                                onClickLabel = "Remove ${member.name} from this clip",
                                role = Role.Button
                            ) { onToggleMemberRoute(uid) }
                            .padding(horizontal = 12.dp, vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(label, style = UniSyncMicro, color = c.accent.fg)
                    }
                }
            }
        }

        // Inline Overlap Toggle Strip (Desktop CD-11 parity)
        if (mode == DispatchMode.SPLIT_ROUTE && overlapOpen && recipients.isNotEmpty()) {
            HorizontalDivider(color = c.border.subtle)
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                recipients.forEach { member ->
                    val active = member.id in assignedMemberIds
                    FilterChip(
                        modifier = Modifier.heightIn(min = 48.dp),
                        selected = active,
                        onClick = { onToggleMemberRoute(member.id) },
                        label = { Text(member.name, style = UniSyncCaption) },
                        leadingIcon = if (active) {
                            { Icon(UniSyncIcons.Check, null, modifier = Modifier.size(14.dp)) }
                        } else null,
                        shape = RoundedCornerShape(8.dp),
                        colors = FilterChipDefaults.filterChipColors(
                            containerColor = c.surface.overlay,
                            labelColor = c.text.secondary,
                            selectedContainerColor = c.accent.subtle,
                            selectedLabelColor = c.accent.fg
                        ),
                        border = FilterChipDefaults.filterChipBorder(
                            enabled = true,
                            selected = active,
                            borderColor = c.border.default,
                            selectedBorderColor = c.accent.border
                        )
                    )
                }
            }
        }
    }
}

@Composable
private fun ClipTypeGlyph(clip: DispatchClip) {
    val c = UniSyncTheme.colors
    val parsedColor = remember(clip.colorHex) { TeamDispatchLogic.parseHexColorOrNull(clip.colorHex) }
    if (parsedColor != null) {
        Box(
            modifier = Modifier
                .size(32.dp)
                .clip(RoundedCornerShape(8.dp))
                .background(parsedColor)
                .border(1.dp, c.border.strong, RoundedCornerShape(8.dp))
        )
        return
    }
    val type = clip.primaryType.lowercase(Locale.ROOT)
    val (icon, tint) = when {
        clip.isOtp -> UniSyncIcons.OtpKey to c.e2ee.attention.fg
        type.contains("image") -> UniSyncIcons.TypeImage to c.contentType.image
        type.contains("file") || type.contains("folder") -> UniSyncIcons.TypeFile to c.contentType.file
        clip.isCodeSnippet -> UniSyncIcons.TypeCode to c.contentType.code
        type.contains("url") || type.contains("link") -> UniSyncIcons.TypeUrl to c.contentType.url
        type.contains("html") || type.contains("rtf") -> UniSyncIcons.TypeRich to c.contentType.html
        else -> UniSyncIcons.TypeText to c.contentType.text
    }
    Box(
        modifier = Modifier
            .size(32.dp)
            .clip(RoundedCornerShape(8.dp))
            .background(c.surface.overlay)
            .border(1.dp, c.border.subtle, RoundedCornerShape(8.dp)),
        contentAlignment = Alignment.Center
    ) {
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
    }
}

@Composable
private fun OfflineClipsDrawerCard(
    offlineClips: List<DispatchClip>,
    expanded: Boolean,
    onToggleExpand: () -> Unit
) {
    val c = UniSyncTheme.colors
    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = c.surface.sunken,
        borderColor = c.e2ee.attention.border
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button, onClick = onToggleExpand),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Text(
                text = "${offlineClips.size} clip(s) need a local download",
                style = MaterialTheme.typography.labelLarge,
                color = c.e2ee.attention.fg,
                modifier = Modifier.weight(1f)
            )
            Icon(UniSyncIcons.Expand, contentDescription = "Toggle unavailable clips", tint = c.e2ee.attention.fg, modifier = Modifier.size(18.dp))
        }
        if (expanded) {
            Spacer(Modifier.height(6.dp))
            Text("Download in Clipboard, then refresh Dispatch.", style = UniSyncCaption, color = c.text.secondary)
            offlineClips.forEach { clip ->
                Text(
                    text = "• ${dispatchClipTitle(clip)} (${clip.originDeviceName} · ${formatBytes(clip.totalSizeBytes)})",
                    style = UniSyncCaption,
                    color = c.text.secondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(vertical = 2.dp)
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TeamSendTargetsCard(
    state: TeamDispatchUiState,
    validation: DispatchValidationResult,
    onScopeChange: (TeamSendScope) -> Unit,
    onOnlineOnlyChange: (Boolean) -> Unit,
    onToggleMemberAll: (TeamRosterMember) -> Unit,
    onToggleDevice: (String, String) -> Unit,
    onSelectAllRecipients: () -> Unit,
    onSelectOnlineRecipients: () -> Unit,
    onClearRecipients: () -> Unit,
    onNoteChange: (String) -> Unit,
    onSend: () -> Unit
) {
    val c = UniSyncTheme.colors
    SettingsGroup("Recipients & Send", UniSyncIcons.Transfers) {
        Column(
            modifier = Modifier.padding(vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            SegmentedControl(
                options = TeamSendScope.entries.toList(),
                selected = state.sendScope,
                label = { it.label },
                onSelect = onScopeChange,
                modifier = Modifier.fillMaxWidth()
            )

            SwitchRow(
                title = "Online devices only",
                subtitle = "Skip offline teammate devices instead of queueing offers until they come online.",
                checked = state.sendOnlineOnly,
                onCheckedChange = onOnlineOnlyChange
            )

            if (state.recipients.isEmpty()) {
                Text(
                    "No other teammates in this team yet.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = c.text.tertiary
                )
            } else if (state.sendScope == TeamSendScope.INDIVIDUAL) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(4.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        "Teammates & devices",
                        style = MaterialTheme.typography.labelLarge,
                        color = c.text.primary,
                        modifier = Modifier.weight(1f)
                    )
                    TextButton(onClick = onSelectAllRecipients) { Text("All") }
                    TextButton(onClick = onSelectOnlineRecipients) { Text("Online") }
                    TextButton(onClick = onClearRecipients) { Text("Clear") }
                }

                state.recipients.forEach { member ->
                    val chosen = state.selectedDevicesByMember[member.id].orEmpty()
                    val allSelected = member.devices.isNotEmpty() && chosen.size == member.devices.size
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(10.dp))
                            .background(c.surface.sunken)
                            .border(
                                1.dp,
                                if (chosen.isNotEmpty()) c.accent.border else c.border.subtle,
                                RoundedCornerShape(10.dp)
                            )
                            .padding(10.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            MemberInitialsBadge(member.initials, highlighted = chosen.isNotEmpty())
                            Column(Modifier.weight(1f)) {
                                Text(member.name, style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                                Text(
                                    "${chosen.size}/${member.devices.size} device(s) selected",
                                    style = UniSyncCaption,
                                    color = c.text.tertiary
                                )
                            }
                            TextButton(onClick = { onToggleMemberAll(member) }) {
                                Text(if (allSelected) "None" else "All")
                            }
                        }
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            member.devices.forEach { dev ->
                                val selected = dev.id in chosen
                                DeviceTargetChip(
                                    device = dev,
                                    selected = selected,
                                    enabled = !state.sendOnlineOnly || dev.online,
                                    onClick = { onToggleDevice(member.id, dev.id) }
                                )
                            }
                        }
                    }
                }
            } else {
                val eligibleDevices = state.recipients.sumOf { m ->
                    m.devices.count { !state.sendOnlineOnly || it.online }
                }
                Text(
                    text = "Targeting all ${state.recipients.size} teammate(s) ($eligibleDevices device(s)).",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary
                )
            }

            OutlinedTextField(
                value = state.sendNote,
                onValueChange = onNoteChange,
                enabled = !state.dispatching,
                label = { Text("Optional dispatch note") },
                singleLine = true,
                shape = RoundedCornerShape(8.dp),
                colors = uniSyncFieldColors(),
                modifier = Modifier.fillMaxWidth()
            )

            val errorText = state.dispatchError ?: if (!validation.isValid) validation.errorMessage else null
            if (!errorText.isNullOrBlank()) {
                InlineBannerCard(
                    tone = if (state.dispatchError != null) PillStyle.DANGER else PillStyle.WARNING,
                    icon = UniSyncIcons.Warning,
                    text = errorText
                )
            }

            Button(
                onClick = onSend,
                enabled = validation.isValid && !state.loading && !state.dispatching && !state.screening,
                colors = ButtonDefaults.buttonColors(
                    containerColor = c.accent.solid,
                    contentColor = c.accent.onSolid
                ),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
            ) {
                if (state.dispatching) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = c.accent.onSolid)
                    Spacer(Modifier.width(8.dp))
                    Text("Sending…")
                } else {
                    Text(
                        if (validation.isValid) {
                            "Send ${validation.effectiveItemIds.size} Clip(s) → ${validation.targetDeviceCount} Device(s)"
                        } else {
                            "Select Clips & Recipients"
                        }
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun SplitRouteMemberCard(
    member: TeamRosterMember,
    assignedClips: List<DispatchClip>,
    checkedClipCount: Int,
    unassignedCount: Int,
    selectedDeviceIds: Set<String>,
    pinnedDevicesByClip: Map<String, Map<String, String>>,
    note: String,
    isPeeking: Boolean,
    onTogglePeek: () -> Unit,
    onAssignChecked: () -> Unit,
    onAssignRest: () -> Unit,
    onPinCheckedToDevice: (TeamRosterDevice) -> Unit,
    onToggleDevice: (String) -> Unit,
    onUnrouteClip: (String) -> Unit,
    onNoteChange: (String) -> Unit
) {
    val c = UniSyncTheme.colors
    val totalBytes = remember(assignedClips) { assignedClips.sumOf { it.totalSizeBytes } }

    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        borderColor = if (isPeeking) c.accent.solid else if (assignedClips.isNotEmpty()) c.accent.border else c.border.subtle
    ) {
        // Header: tap = Read-only Peek (CD-11 Zero-Mode-Confusion!)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(role = Role.Button, onClick = onTogglePeek)
                .padding(bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            MemberInitialsBadge(member.initials, highlighted = assignedClips.isNotEmpty() || isPeeking)
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = member.name,
                    style = MaterialTheme.typography.titleSmall,
                    color = c.text.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                Text(
                    text = "${assignedClips.size} clip(s)" +
                        (if (totalBytes > 0L) " · ${formatBytes(totalBytes)}" else "") +
                        if (isPeeking) " · Peeking" else " · Tap to peek",
                    style = UniSyncCaption,
                    color = if (isPeeking) c.accent.fg else c.text.tertiary
                )
            }
            when {
                checkedClipCount > 0 -> {
                    Button(
                        onClick = onAssignChecked,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = c.accent.solid,
                            contentColor = c.accent.onSolid
                        ),
                        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) {
                        Text("+ Add $checkedClipCount")
                    }
                }
                unassignedCount > 0 -> {
                    OutlinedButton(
                        onClick = onAssignRest,
                        border = BorderStroke(1.dp, c.border.default),
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) {
                        Text("+ Rest ($unassignedCount)", color = c.text.primary)
                    }
                }
                else -> {
                    UniSyncPill("Ready ✓", style = PillStyle.SUCCESS, uppercase = false)
                }
            }
        }

        // Per-device selection chips (plus one-tap single-device pin when clips are checked)
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            member.devices.forEach { dev ->
                val selected = dev.id in selectedDeviceIds
                DeviceTargetChip(
                    device = dev,
                    selected = selected,
                    enabled = true,
                    onClick = { onToggleDevice(dev.id) }
                )
                if (checkedClipCount > 0) {
                    OutlinedButton(
                        onClick = { onPinCheckedToDevice(dev) },
                        border = BorderStroke(1.dp, c.accent.border),
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) {
                        Text(
                            "Pin $checkedClipCount → ${dev.name.substringBefore(' ')}",
                            style = UniSyncMicro,
                            color = c.accent.fg
                        )
                    }
                }
            }
        }

        if (assignedClips.isNotEmpty()) {
            Spacer(Modifier.height(8.dp))
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                assignedClips.forEach { clip ->
                    val pinnedDevId = pinnedDevicesByClip[clip.id]?.get(member.id)
                    val pinnedName = pinnedDevId?.let { id -> member.devices.firstOrNull { it.id == id }?.name }
                    val chipText = buildString {
                        append(dispatchClipTitle(clip).take(22))
                        if (pinnedName != null) append(" (${pinnedName.substringBefore(' ')})")
                        append(" ×")
                    }
                    Row(
                        modifier = Modifier
                            .clip(RoundedCornerShape(8.dp))
                            .background(c.surface.overlay)
                            .border(1.dp, c.border.subtle, RoundedCornerShape(8.dp))
                            .clickable(role = Role.Button) { onUnrouteClip(clip.id) }
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(chipText, style = UniSyncCaption, color = c.text.secondary, maxLines = 1)
                    }
                }
            }
        }

        Spacer(Modifier.height(8.dp))
        OutlinedTextField(
            value = note,
            onValueChange = onNoteChange,
            placeholder = { Text("Private note for ${member.name.substringBefore(' ')}…") },
            singleLine = true,
            shape = RoundedCornerShape(8.dp),
            colors = uniSyncFieldColors(),
            modifier = Modifier.fillMaxWidth()
        )
    }
}

@Composable
private fun SplitRouteActionCard(
    state: TeamDispatchUiState,
    validation: DispatchValidationResult,
    routedCount: Int,
    routableCount: Int,
    onClearRoutes: () -> Unit,
    onBeamAll: () -> Unit
) {
    val c = UniSyncTheme.colors
    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = "$routedCount/$routableCount routed · ${validation.targetMemberCount} teammate(s) · ${validation.targetDeviceCount} device(s)",
                    style = UniSyncCaption,
                    color = c.text.secondary
                )
                UniSyncPill(
                    text = DispatchTtlPreset.labelFor(validation.effectiveTtlSecs),
                    style = if (validation.effectiveOverriddenIds.isNotEmpty()) PillStyle.WARNING else PillStyle.NEUTRAL,
                    uppercase = false
                )
            }

            val errorText = state.dispatchError ?: if (!validation.isValid) validation.errorMessage else null
            if (!errorText.isNullOrBlank()) {
                InlineBannerCard(
                    tone = if (state.dispatchError != null) PillStyle.DANGER else PillStyle.WARNING,
                    icon = UniSyncIcons.Warning,
                    text = errorText
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                OutlinedButton(
                    onClick = onClearRoutes,
                    enabled = routedCount > 0 && !state.dispatching,
                    modifier = Modifier.heightIn(min = 48.dp)
                ) {
                    Text("Clear Routes")
                }
                Button(
                    onClick = onBeamAll,
                    enabled = validation.isValid && !state.loading && !state.dispatching && !state.screening,
                    colors = ButtonDefaults.buttonColors(
                        containerColor = c.accent.solid,
                        contentColor = c.accent.onSolid
                    ),
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 48.dp)
                ) {
                    if (state.dispatching) {
                        CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp, color = c.accent.onSolid)
                        Spacer(Modifier.width(8.dp))
                        Text("Sending…")
                    } else {
                        Text("Send all (${validation.targetDeviceCount} Device${if (validation.targetDeviceCount == 1) "" else "s"})")
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ReceiptsOverviewCard(
    batches: List<BatchDispatchReceipt>,
    activeBatch: BatchDispatchReceipt?,
    loading: Boolean,
    error: String?,
    onSelectBatch: (String) -> Unit,
    onRefresh: () -> Unit,
    onSendAgain: (() -> Unit)? = null
) {
    val c = UniSyncTheme.colors
    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Column(Modifier.weight(1f)) {
                    Text(
                        "Delivery status",
                        style = MaterialTheme.typography.titleMedium,
                        color = c.text.primary
                    )
                    Text(
                        "Track delivery to each device",
                        style = UniSyncCaption,
                        color = c.text.tertiary
                    )
                }
                UniSyncIconButton(
                    icon = UniSyncIcons.Syncing,
                    contentDescription = "Refresh receipts",
                    onClick = onRefresh,
                    tint = if (loading) c.accent.fg else c.text.secondary
                )
            }

            if (!error.isNullOrBlank()) {
                InlineBannerCard(tone = PillStyle.DANGER, icon = UniSyncIcons.Warning, text = error)
            }

            if (batches.size > 1) {
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    batches.take(8).forEach { batch ->
                        val selected = batch.batchId == activeBatch?.batchId
                        FilterChip(
                            modifier = Modifier.heightIn(min = 48.dp),
                            selected = selected,
                            onClick = { onSelectBatch(batch.batchId) },
                            label = {
                                val timeSuffix = if (batch.createdAtMs > 0L) " · ${relativeTime(batch.createdAtMs)}" else ""
                                Text(
                                    "${batch.batchId.take(8)}$timeSuffix",
                                    style = UniSyncCaption
                                )
                            },
                            shape = RoundedCornerShape(8.dp),
                            colors = FilterChipDefaults.filterChipColors(
                                containerColor = c.surface.overlay,
                                labelColor = c.text.secondary,
                                selectedContainerColor = c.accent.subtle,
                                selectedLabelColor = c.accent.fg
                            ),
                            border = FilterChipDefaults.filterChipBorder(
                                enabled = true,
                                selected = selected,
                                borderColor = c.border.default,
                                selectedBorderColor = c.accent.border
                            )
                        )
                    }
                }
            }

            if (activeBatch != null) {
                LinearProgressIndicator(
                    progress = { (activeBatch.progressPercent / 100f).coerceIn(0f, 1f) },
                    color = c.accent.solid,
                    trackColor = c.surface.overlay,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(6.dp)
                        .clip(CircleShape)
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    UniSyncPill("Batch ${activeBatch.batchId.take(8)}", style = PillStyle.NEUTRAL, uppercase = false)
                    UniSyncPill(
                        "${activeBatch.progressPercent}% · ${activeBatch.totalDevices - activeBatch.activeDevices}/${activeBatch.totalDevices} settled",
                        style = if (activeBatch.activeDevices == 0) PillStyle.SUCCESS else PillStyle.INFO,
                        uppercase = false
                    )
                    UniSyncPill(DispatchTtlPreset.labelFor(activeBatch.ttlSecs), style = PillStyle.NEUTRAL, uppercase = false)
                    if (activeBatch.excludedItemIds.isNotEmpty()) {
                        UniSyncPill(
                            "${activeBatch.excludedItemIds.size} not sent: looked private",
                            style = PillStyle.WARNING,
                            uppercase = false
                        )
                    }
                }
                val createdLabel = if (activeBatch.createdAtMs > 0L) {
                    "Created ${absoluteTime(activeBatch.createdAtMs)} · ${activeBatch.teamCircleName}"
                } else {
                    activeBatch.teamCircleName
                }
                Text(
                    text = createdLabel,
                    style = UniSyncCaption,
                    color = c.text.tertiary
                )
                if (onSendAgain != null) {
                    TextButton(onClick = onSendAgain, modifier = Modifier.heightIn(min = 48.dp)) { Text("Send again") }
                }
            }
        }
    }
}

@Composable
private fun RecipientReceiptGroupCard(
    rows: List<DeviceDispatchReceipt>,
    cancellingIds: Set<String>,
    retryingIds: Set<String>,
    onCancel: (DeviceDispatchReceipt) -> Unit,
    onRetry: (DeviceDispatchReceipt) -> Unit
) {
    val c = UniSyncTheme.colors
    val first = rows.firstOrNull() ?: return

    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                MemberInitialsBadge(first.recipientInitials, highlighted = true)
                Column(Modifier.weight(1f)) {
                    Text(first.recipientUserName, style = MaterialTheme.typography.titleSmall, color = c.text.primary)
                    Text(
                        "${rows.size} target device(s)",
                        style = UniSyncCaption,
                        color = c.text.tertiary
                    )
                }
            }

            rows.forEachIndexed { idx, dv ->
                if (idx > 0) HorizontalDivider(color = c.border.subtle)
                val cancelling = dv.dispatchId in cancellingIds
                val retrying = dv.dispatchId in retryingIds
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        PeerAvatarCircle(
                            icon = if (dv.recipientPlatform == "Unknown") UniSyncIcons.Circle else peerPlatformIcon(dv.recipientPlatform),
                            selected = dv.state == DispatchWireState.ACCEPTED_VERIFIED,
                            online = dv.state != DispatchWireState.QUEUED_OFFLINE && dv.state != DispatchWireState.FAILED,
                            showDot = true,
                            avatarSize = 32.dp,
                            dotSize = 6.dp,
                            cutoutColor = c.surface.raised
                        )
                        Column(Modifier.weight(1f)) {
                            Text(
                                text = dv.recipientDeviceName,
                                style = MaterialTheme.typography.labelLarge,
                                color = c.text.primary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                            val timeSuffix = if (dv.updatedAtMs > 0L) " · ${relativeTime(dv.updatedAtMs)}" else ""
                            Text(
                                text = "${platformLabel(dv.recipientPlatform)} · ${dv.itemCount} item(s)$timeSuffix",
                                style = UniSyncCaption,
                                color = c.text.tertiary
                            )
                        }
                        DispatchStatePill(dv.state)
                    }

                    // Detailed transfer / verification / error info
                    when (dv.state) {
                        DispatchWireState.STREAMING -> {
                            val frac = if (dv.totalBytes > 0L) {
                                (dv.transferredBytes.toFloat() / dv.totalBytes.toFloat()).coerceIn(0f, 1f)
                            } else {
                                0f
                            }
                            LinearProgressIndicator(
                                progress = { frac },
                                color = c.accent.solid,
                                trackColor = c.surface.overlay,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(5.dp)
                                    .clip(CircleShape)
                            )
                            Text(
                                text = "${formatBytes(dv.transferredBytes)} / ${formatBytes(dv.totalBytes)}",
                                style = UniSyncCaption,
                                color = c.accent.fg
                            )
                        }
                        DispatchWireState.ACCEPTED_VERIFIED -> {
                            Text(
                                text = buildString {
                                    append("Accepted ${dv.acceptedItemCount}/${dv.itemCount}")
                                    if (!dv.blake3Receipt.isNullOrBlank()) {
                                        append(" · Verified")
                                    }
                                },
                                style = UniSyncCode,
                                color = c.status.success.fg
                            )
                        }
                        DispatchWireState.QUEUED_OFFLINE -> {
                            Text(
                                text = "Queued offline — auto-offers when the device comes online.",
                                style = UniSyncCaption,
                                color = c.e2ee.attention.fg
                            )
                        }
                        else -> Unit
                    }

                    if (!dv.error.isNullOrBlank()) {
                        Text(
                            text = dv.error,
                            style = UniSyncCaption,
                            color = c.status.danger.fg
                        )
                    }

                    if (dv.canCancel || dv.canRetry) {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (dv.canCancel) {
                                OutlinedButton(
                                    onClick = { onCancel(dv) },
                                    enabled = !cancelling,
                                    border = BorderStroke(1.dp, c.status.danger.fg.copy(alpha = 0.5f)),
                                    modifier = Modifier.heightIn(min = 48.dp)
                                ) {
                                    if (cancelling) {
                                        CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = c.status.danger.fg)
                                        Spacer(Modifier.width(6.dp))
                                        Text("Cancelling…", color = c.status.danger.fg)
                                    } else {
                                        Text("Cancel", color = c.status.danger.fg)
                                    }
                                }
                            }
                            if (dv.canRetry) {
                                OutlinedButton(
                                    onClick = { onRetry(dv) },
                                    enabled = !retrying,
                                    border = BorderStroke(1.dp, c.accent.border),
                                    modifier = Modifier.heightIn(min = 48.dp)
                                ) {
                                    if (retrying) {
                                        CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = c.accent.fg)
                                        Spacer(Modifier.width(6.dp))
                                        Text("Retrying…", color = c.accent.fg)
                                    } else {
                                        Text("Retry", color = c.accent.fg)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun HistoryControlsCard(
    direction: DispatchHistoryDirection,
    allTeams: Boolean,
    loading: Boolean,
    error: String?,
    count: Int,
    onSelectDirection: (DispatchHistoryDirection) -> Unit,
    onToggleAllTeams: (Boolean) -> Unit,
    onRefresh: () -> Unit
) {
    val c = UniSyncTheme.colors
    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Column(Modifier.weight(1f)) {
                    Text("Sent and received ($count)", style = MaterialTheme.typography.titleMedium, color = c.text.primary)
                    Text("History on this phone", style = UniSyncCaption, color = c.text.tertiary)
                }
                UniSyncIconButton(
                    icon = UniSyncIcons.Syncing,
                    contentDescription = "Refresh history",
                    onClick = onRefresh,
                    tint = if (loading) c.accent.fg else c.text.secondary
                )
            }

            SegmentedControl(
                options = DispatchHistoryDirection.entries.toList(),
                selected = direction,
                label = { it.label },
                onSelect = onSelectDirection,
                modifier = Modifier.fillMaxWidth()
            )

            SwitchRow(
                title = "All teams",
                subtitle = "Include history across every team instead of only the active one.",
                checked = allTeams,
                onCheckedChange = onToggleAllTeams
            )

            if (!error.isNullOrBlank()) {
                InlineBannerCard(tone = PillStyle.DANGER, icon = UniSyncIcons.Warning, text = error)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun HistoryEntryCard(
    entry: DispatchHistoryEntry,
    expanded: Boolean,
    cancelling: Boolean,
    retrying: Boolean,
    onToggleExpand: () -> Unit,
    onCancel: () -> Unit,
    onRetry: () -> Unit
) {
    val c = UniSyncTheme.colors
    val isOutgoing = entry.direction == "outgoing"
    val counterparty = if (isOutgoing) {
        "To ${entry.recipientUserName} · ${entry.recipientDeviceName}"
    } else {
        "From ${entry.senderUserName} · ${entry.senderDeviceName}"
    }

    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        onClick = if (entry.items.isNotEmpty()) onToggleExpand else null
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                UniSyncPill(
                    text = if (isOutgoing) "Outgoing" else "Incoming",
                    style = if (isOutgoing) PillStyle.ACCENT else PillStyle.INFO,
                    uppercase = false
                )
                Text(
                    text = counterparty,
                    style = MaterialTheme.typography.titleSmall,
                    color = c.text.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                DispatchStatePill(entry.state)
            }

            val timeSuffix = if (entry.createdAtMs > 0L) " · ${absoluteTime(entry.createdAtMs)}" else ""
            Text(
                text = "${entry.teamCircleName} · ${entry.acceptedItemCount}/${entry.itemCount} item(s) · ${formatBytes(entry.totalBytes)}$timeSuffix",
                style = UniSyncCaption,
                color = c.text.secondary
            )

            if (!entry.note.isNullOrBlank()) {
                Text(
                    text = "Note: \"${entry.note}\"",
                    style = UniSyncCaption,
                    color = c.text.tertiary
                )
            }

            if (!entry.blake3Receipt.isNullOrBlank()) {
                Text(
                    text = "Delivery verified",
                    style = UniSyncCaption,
                    color = c.status.success.fg
                )
            }

            if (!entry.error.isNullOrBlank()) {
                Text(
                    text = entry.error,
                    style = UniSyncCaption,
                    color = c.status.danger.fg
                )
            }

            if (expanded && entry.items.isNotEmpty()) {
                HorizontalDivider(color = c.border.subtle)
                entry.items.forEach { item ->
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text(
                            text = if (item.senderOverriddenSecret) "Sensitive item" else item.titlePreview.ifBlank { item.primaryType },
                            style = UniSyncCaption,
                            color = c.text.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f)
                        )
                        if (item.senderOverriddenSecret) {
                            UniSyncPill("SECRET", style = PillStyle.WARNING)
                        }
                        UniSyncPill(item.decision, style = PillStyle.NEUTRAL, uppercase = false)
                    }
                }
            } else if (entry.items.isNotEmpty()) {
                Text(
                    text = "Tap to inspect ${entry.items.size} item(s)",
                    style = UniSyncCaption,
                    color = c.accent.fg
                )
            }

            if (entry.canCancel || entry.canRetry) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (entry.canCancel) {
                        OutlinedButton(
                            onClick = onCancel,
                            enabled = !cancelling,
                            border = BorderStroke(1.dp, c.status.danger.fg.copy(alpha = 0.5f)),
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) {
                            Text(if (cancelling) "Cancelling…" else "Cancel", color = c.status.danger.fg)
                        }
                    }
                    if (entry.canRetry) {
                        OutlinedButton(
                            onClick = onRetry,
                            enabled = !retrying,
                            border = BorderStroke(1.dp, c.accent.border),
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) {
                            Text(if (retrying) "Retrying…" else "Retry", color = c.accent.fg)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun MemberInitialsBadge(initials: String, highlighted: Boolean) {
    val c = UniSyncTheme.colors
    Box(
        modifier = Modifier
            .size(34.dp)
            .clip(CircleShape)
            .background(if (highlighted) c.accent.subtle else c.surface.overlay)
            .border(1.dp, if (highlighted) c.accent.border else c.border.subtle, CircleShape),
        contentAlignment = Alignment.Center
    ) {
        Text(
            text = initials,
            style = MaterialTheme.typography.labelMedium,
            color = if (highlighted) c.accent.fg else c.text.secondary,
            fontWeight = FontWeight.SemiBold
        )
    }
}

/** A clip's name in every list on this screen, with its code hidden when codes are masked. */
@Composable
private fun dispatchClipTitle(clip: DispatchClip): String =
    TeamDispatchLogic.clipTitle(clip, UniSyncPrefs.otpMaskByDefault(LocalContext.current))

@Composable
private fun DeviceTargetChip(
    device: TeamRosterDevice,
    selected: Boolean,
    enabled: Boolean,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    val statusWord = if (device.online) "Online" else "Offline"
    FilterChip(
        modifier = Modifier.heightIn(min = 48.dp),
        selected = selected,
        enabled = enabled,
        onClick = onClick,
        label = {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp)
            ) {
                Box(
                    modifier = Modifier
                        .size(6.dp)
                        .clip(CircleShape)
                        .background(if (device.online) c.status.success.fg else c.transport.offline)
                )
                Text(
                    text = "${device.name} · $statusWord",
                    style = UniSyncCaption,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
        },
        leadingIcon = if (selected) {
            { Icon(UniSyncIcons.Check, contentDescription = null, modifier = Modifier.size(14.dp)) }
        } else {
            null
        },
        shape = RoundedCornerShape(8.dp),
        colors = FilterChipDefaults.filterChipColors(
            containerColor = c.surface.overlay,
            labelColor = c.text.secondary,
            selectedContainerColor = c.accent.subtle,
            selectedLabelColor = c.accent.fg,
            selectedLeadingIconColor = c.accent.fg
        ),
        border = FilterChipDefaults.filterChipBorder(
            enabled = enabled,
            selected = selected,
            borderColor = c.border.default,
            selectedBorderColor = c.accent.border
        )
    )
}

@Composable
private fun DispatchStatePill(state: DispatchWireState) {
    val (label, style) = when (state) {
        DispatchWireState.QUEUED_OFFLINE -> "Queued · Offline" to PillStyle.WARNING
        DispatchWireState.OFFERING -> "Offering" to PillStyle.INFO
        DispatchWireState.AWAITING_CONSENT -> "Awaiting Consent" to PillStyle.WARNING
        DispatchWireState.STREAMING -> "Streaming" to PillStyle.INFO
        DispatchWireState.ACCEPTED_VERIFIED -> "Verified" to PillStyle.SUCCESS
        DispatchWireState.DECLINED -> "Declined" to PillStyle.NEUTRAL
        DispatchWireState.FAILED -> "Failed" to PillStyle.DANGER
        DispatchWireState.CANCELLED -> "Cancelled" to PillStyle.NEUTRAL
        DispatchWireState.UNKNOWN -> "Unknown" to PillStyle.NEUTRAL
    }
    UniSyncPill(text = label, style = style, uppercase = false)
}

@Composable
private fun InlineBannerCard(
    tone: PillStyle,
    icon: ImageVector,
    text: String
) {
    val c = UniSyncTheme.colors
    val (fg, bg, border) = when (tone) {
        PillStyle.DANGER -> Triple(c.status.danger.fg, c.surface.overlay, c.status.danger.fg.copy(alpha = 0.45f))
        PillStyle.WARNING -> Triple(c.e2ee.attention.fg, c.e2ee.attention.bg, c.e2ee.attention.border)
        PillStyle.SUCCESS -> Triple(c.e2ee.online.fg, c.e2ee.online.bg, c.e2ee.online.border)
        else -> Triple(c.accent.fg, c.accent.subtle, c.accent.border)
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(bg)
            .border(1.dp, border, RoundedCornerShape(10.dp))
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Icon(icon, contentDescription = null, tint = fg, modifier = Modifier.size(16.dp))
        Text(text = text, style = UniSyncCaption, color = fg, modifier = Modifier.weight(1f))
    }
}
