package org.unisync.android.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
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
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Send
import androidx.compose.material.icons.rounded.Archive
import androidx.compose.material.icons.rounded.CheckBox
import androidx.compose.material.icons.rounded.CheckBoxOutlineBlank
import androidx.compose.material.icons.rounded.Groups
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.LockOpen
import androidx.compose.material.icons.rounded.Person
import androidx.compose.material.icons.rounded.RestartAlt
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material.icons.rounded.StarOutline
import androidx.compose.material.icons.rounded.Work
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.ClipboardDownloadPolicy
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.SmartLens
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.nativebridge.parseDetectedEntities
import org.unisync.android.nativebridge.parseOtpInfo
import org.unisync.android.nativebridge.parseStringArray
import org.unisync.android.ui.components.ClipCard
import org.unisync.android.ui.components.ClipDetailSheet
import org.unisync.android.ui.components.DeliveryReceiptSheet
import org.unisync.android.ui.components.OtpClipCard
import org.unisync.android.ui.components.PeerAvatarCircle
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSearchField
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.components.peerPlatformIcon
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.AttachmentRequest
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.ClipKind
import org.unisync.android.ui.state.buildPeerDeliveryBreakdown
import org.unisync.android.ui.state.computeDeliveryReceiptState
import org.unisync.android.ui.state.displayText
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.hasTrackingParams
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.state.relativeTime
import org.unisync.android.ui.state.rememberThumbnailBitmap
import org.unisync.android.ui.state.summarizeJsonLocally
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncCode
import org.unisync.android.ui.theme.UniSyncMicro
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong

// =============================================================================
// 1. Hardware Tint Palette & Quick Shelf Domain Models (Desktop Parity · PRO-81)
// =============================================================================

internal data class ShelfDeviceTintSpec(
    val slot: Int,
    val name: String,
    val dark: Color,
    val light: Color
)

/** Deterministic 8-slot hardware tint palette matching desktop `DEVICE_TINTS` (`CD-13`). */
internal val SHELF_DEVICE_TINTS: List<ShelfDeviceTintSpec> = listOf(
    ShelfDeviceTintSpec(0, "Periwinkle", Color(0xFF8EA0FF), Color(0xFF3F4CD3)),
    ShelfDeviceTintSpec(1, "Coral Copper", Color(0xFFFB9A65), Color(0xFFB84B14)),
    ShelfDeviceTintSpec(2, "Orchid Violet", Color(0xFFC49BFF), Color(0xFF6D3CC9)),
    ShelfDeviceTintSpec(3, "Sage Mint", Color(0xFF7CE8B4), Color(0xFF1F7A52)),
    ShelfDeviceTintSpec(4, "Warm Gold", Color(0xFFE8C66A), Color(0xFF8F6A08)),
    ShelfDeviceTintSpec(5, "Blush Pink", Color(0xFFF59CC0), Color(0xFFB0356B)),
    ShelfDeviceTintSpec(6, "Sky Glacier", Color(0xFF8AC4FF), Color(0xFF2563EB)),
    ShelfDeviceTintSpec(7, "Titanium Slate", Color(0xFFA6B3C7), Color(0xFF475569))
)

internal fun resolveShelfDeviceTint(slot: Int, isDark: Boolean): Color {
    val count = SHELF_DEVICE_TINTS.size
    val normalized = ((slot % count) + count) % count
    val spec = SHELF_DEVICE_TINTS[normalized]
    return if (isDark) spec.dark else spec.light
}

/** FNV-1a 32-bit hash matching desktop `getDeviceTintSlot` for deterministic slot assignment. */
internal fun defaultShelfColorSlot(deviceId: String, overrideSlot: Int? = null): Int {
    if (overrideSlot != null && overrideSlot in SHELF_DEVICE_TINTS.indices) return overrideSlot
    var hash = 2166136261L
    for (ch in deviceId) {
        hash = hash xor (ch.code.toLong() and 0xFFL)
        hash = (hash * 16777619L) and 0xFFFFFFFFL
    }
    return ((hash and 0xFFL).toInt()) % SHELF_DEVICE_TINTS.size
}

internal fun shelfComputeMonogram(name: String): String {
    val parts = name.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }
    if (parts.isEmpty()) return "TM"
    if (parts.size == 1) return parts[0].take(2).uppercase(Locale.ROOT)
    return "${parts.first().first()}${parts.last().first()}".uppercase(Locale.ROOT)
}

internal fun shelfNormalizeHexId(raw: String): String = raw.trim().lowercase(Locale.ROOT)

internal enum class ShelfSpaceId(val wireValue: String, val label: String) {
    PERSONAL("personal", "Personal"),
    WORK("work", "Work");

    companion object {
        fun fromWire(raw: String?): ShelfSpaceId = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "work" -> WORK
            else -> PERSONAL
        }
    }
}

internal enum class ShelfSpaceScope(val wireValue: String, val label: String) {
    PERSONAL("personal", "Personal"),
    WORK("work", "Work"),
    BOTH("both", "Both");

    companion object {
        fun fromWire(raw: String?): ShelfSpaceScope = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "personal" -> PERSONAL
            "work" -> WORK
            "both" -> BOTH
            else -> BOTH
        }
    }
}

internal enum class ShelfDeviceSpaceRole(val wireValue: String, val label: String) {
    PERSONAL("personal", "Personal"),
    WORK("work", "Work"),
    DUAL("dual", "Dual");

    companion object {
        fun fromWire(raw: String?): ShelfDeviceSpaceRole = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "personal", "personal_only" -> PERSONAL
            "work", "work_only" -> WORK
            else -> DUAL
        }
    }
}

internal enum class ShelfTabKind(val wireValue: String) {
    PERSONAL("personal"),
    TEAM("team");

    companion object {
        fun fromWire(raw: String?): ShelfTabKind =
            if (raw?.trim()?.equals("team", ignoreCase = true) == true) TEAM else PERSONAL
    }
}

internal enum class ShelfQueryTabKind(val wireValue: String) {
    ALL("all"),
    PINNED("pinned"),
    TEAM("team"),
    PERSONAL_DEVICE("personal_device"),
    TEAM_DEVICE("team_device");

    companion object {
        fun fromWire(raw: String?): ShelfQueryTabKind =
            entries.firstOrNull { it.wireValue.equals(raw?.trim(), ignoreCase = true) } ?: ALL
    }
}

internal enum class ShelfTypeFilter(val wireValue: String, val label: String) {
    ALL("all", "All"),
    OTP("otp", "2FA Codes"),
    IMAGE("image", "Images"),
    LINK("link", "Links"),
    CODE("code", "Code"),
    FILE("file", "Files"),
    COLOR("color", "Colors"),
    TEXT("text", "Text");

    companion object {
        fun fromWire(raw: String?): ShelfTypeFilter =
            entries.firstOrNull { it.wireValue.equals(raw?.trim(), ignoreCase = true) } ?: ALL
    }
}

internal enum class ShelfCopyMode(val wireValue: String, val label: String) {
    DEFAULT("default", "Copy"),
    PLAIN("plain", "Copy plain text"),
    CLEAN_URL("clean_url", "Copy clean URL"),
    MARKDOWN_LINK("markdown_link", "Copy Markdown link"),
    CODE_FENCE("code_fence", "Copy Markdown fence"),
    JSON_PRETTY("json_pretty", "Copy pretty JSON"),
    JSON_MINIFY("json_minify", "Copy minified JSON"),
    OCR("ocr", "Copy OCR text"),
    COLOR_HEX("color_hex", "Copy HEX"),
    COLOR_RGB("color_rgb", "Copy RGB"),
    COLOR_OKLCH("color_oklch", "Copy OKLCH"),
    COLOR_CSS("color_css", "Copy CSS variable");

    companion object {
        fun fromWire(raw: String?): ShelfCopyMode =
            entries.firstOrNull { it.wireValue.equals(raw?.trim(), ignoreCase = true) } ?: DEFAULT
    }
}

internal data class ShelfColorInfo(
    val r: Int,
    val g: Int,
    val b: Int,
    val a: Int,
    val hex: String
)

internal data class ShelfFileEntry(
    val relativePath: String,
    val sizeBytes: Long,
    val isDir: Boolean
)

internal data class ShelfClip(
    val pasteItem: PasteItem,
    val spaceId: ShelfSpaceId = ShelfSpaceId.PERSONAL,
    val isBridged: Boolean = false,
    val bridgedExpiresAtMs: Long? = null,
    val colorInfo: ShelfColorInfo? = null,
    val fileEntries: List<ShelfFileEntry> = emptyList(),
    val imageWidth: Int? = null,
    val imageHeight: Int? = null,
    val sourceAppId: String? = null
) {
    val id: String get() = pasteItem.id
    val isPinned: Boolean get() = pasteItem.isPinned
    val isOtp: Boolean get() = pasteItem.isOtp

    fun isActivelyBridged(nowMs: Long = System.currentTimeMillis()): Boolean =
        isBridged && (bridgedExpiresAtMs == null || bridgedExpiresAtMs > nowMs)

    /**
     * Work Safe strictly permits only native Work-space clips; Personal clips and
     * Personal→Work bridges (even unexpired) are excluded.
     */
    fun isVisibleInWorkSafe(): Boolean = spaceId == ShelfSpaceId.WORK

    fun isVisibleInSpaces(spaces: ShelfSpacesInfo, nowMs: Long = System.currentTimeMillis()): Boolean {
        if (!spaces.enabled) return true
        if (spaces.workSafe) return isVisibleInWorkSafe()
        return when (spaces.effectiveScope) {
            ShelfSpaceScope.BOTH -> true
            ShelfSpaceScope.WORK -> spaceId == ShelfSpaceId.WORK || isActivelyBridged(nowMs)
            ShelfSpaceScope.PERSONAL -> spaceId == ShelfSpaceId.PERSONAL || isActivelyBridged(nowMs)
        }
    }
}

internal data class ShelfTeamInboxItem(
    val teamItemId: String,
    val dispatchId: String,
    val teamCircleId: String,
    val teamCircleName: String,
    val teamCircleMonogram: String,
    val senderUserId: String,
    val senderDisplayName: String,
    val senderInitials: String,
    val senderDeviceId: String?,
    val senderDeviceName: String,
    val receivedAtMs: Long,
    val expiresAtMs: Long?,
    val primaryType: String,
    val previewText: String,
    val isCodeSnippet: Boolean,
    val codeLanguage: String?,
    val colorInfo: ShelfColorInfo?,
    val fileName: String?,
    val thumbnailB64: String?,
    val mimeType: String?,
    val totalSizeBytes: Long,
    val ocrText: String?,
    val markedSensitive: Boolean,
    val blake3Receipt: String?,
    val promotedPasteId: String?,
    val isDismissed: Boolean,
    val isRead: Boolean,
    val note: String?
)

internal data class ShelfDeviceTab(
    val deviceId: String,
    val displayName: String,
    val rawDeviceName: String,
    val localAlias: String? = null,
    val platform: String = "Device",
    val isSelf: Boolean = false,
    val online: Boolean = false,
    val isRevoked: Boolean = false,
    val isPinnedTab: Boolean = false,
    val pinOrder: Int? = null,
    val isHidden: Boolean = false,
    val orderIndex: Int? = null,
    val colorSlot: Int = 0,
    val spaceRole: ShelfDeviceSpaceRole = ShelfDeviceSpaceRole.DUAL,
    val totalClips: Int = 0,
    val clips24h: Int = 0,
    val hasActiveOtp: Boolean = false,
    val lastClipMs: Long? = null,
    val lastSeenMs: Long? = null,
    val latencyMs: Double? = null,
    val score: Double = 0.0,
    val tabKind: ShelfTabKind = ShelfTabKind.PERSONAL,
    val teamId: String? = null,
    val teamName: String? = null,
    val teamMonogram: String? = null,
    val memberId: String? = null,
    val memberName: String? = null,
    val inboxItemCount: Int = 0
) {
    val effectiveLabel: String
        get() = when {
            !localAlias.isNullOrBlank() -> localAlias
            isSelf && displayName.isBlank() -> "This device"
            displayName.isNotBlank() -> displayName
            rawDeviceName.isNotBlank() -> rawDeviceName
            else -> "Device"
        }
}

internal data class ShelfDeviceHitCount(
    val deviceId: String,
    val deviceName: String,
    val hitCount: Int
)

internal data class ShelfDeviceTabPrefItem(
    val deviceId: String,
    val localAlias: String? = null,
    val colorSlot: Int? = null,
    val isPinnedTab: Boolean = false,
    val pinOrder: Int? = null,
    val isHidden: Boolean = false,
    val orderIndex: Int? = null,
    val updatedAtMs: Long = 0L
)

internal data class ShelfPrefs(
    val defaultTab: String = TAB_ALL,
    val tabOrder: List<String> = emptyList(),
    val hiddenDeviceIds: List<String> = emptyList(),
    val devicePrefs: List<ShelfDeviceTabPrefItem> = emptyList()
)

internal data class ShelfSpaceRoutingRule(
    val ruleId: String,
    val matchKind: String,
    val pattern: String,
    val targetSpace: ShelfSpaceId,
    val priority: Int,
    val enabled: Boolean
)

internal data class ShelfSpacesInfo(
    val enabled: Boolean = false,
    val activeScope: ShelfSpaceScope = ShelfSpaceScope.BOTH,
    val effectiveScope: ShelfSpaceScope = ShelfSpaceScope.BOTH,
    val workSafe: Boolean = false,
    val personalLocked: Boolean = false,
    val autoDetectAppSpace: Boolean = false,
    val requireBiometricPersonalUnlock: Boolean = false,
    val deviceRoles: Map<String, ShelfDeviceSpaceRole> = emptyMap(),
    val routingRules: List<ShelfSpaceRoutingRule> = emptyList()
)

internal data class ShelfTeamMemberDevice(
    val id: String,
    val name: String,
    val online: Boolean
)

internal data class ShelfTeamMember(
    val id: String,
    val name: String,
    val devices: List<ShelfTeamMemberDevice>
)

internal data class ShelfTeamCircle(
    val id: String,
    val name: String,
    val members: List<ShelfTeamMember>
)

internal data class ShelfStateResponse(
    val localDeviceId: String,
    val devices: List<ShelfDeviceTab>,
    val zeroClipDevices: List<ShelfDeviceTab>,
    val archivedDevices: List<ShelfDeviceTab>,
    val teamDevices: List<ShelfDeviceTab>,
    val activeTeamCirclesCount: Int,
    val unreadTeamInboxCount: Int,
    val pinnedCount: Int,
    val totalPersonalClips: Int,
    val spaces: ShelfSpacesInfo,
    val prefs: ShelfPrefs
)

internal data class ShelfQueryResponse(
    val tab: String,
    val tabKind: ShelfQueryTabKind,
    val query: String,
    val typeFilter: ShelfTypeFilter,
    val effectiveSpace: ShelfSpaceScope,
    val spacesEnabled: Boolean,
    val workSafe: Boolean,
    val items: List<ShelfClip>,
    val activeOtps: List<ShelfClip>,
    val teamItems: List<ShelfTeamInboxItem>,
    val nextCursor: String?,
    val hasMore: Boolean,
    val totalHits: Int,
    val tabHits: Int,
    val pinnedHits: Int,
    val teamHits: Int,
    val deviceHits: List<ShelfDeviceHitCount>,
    val remoteHits: List<ShelfDeviceHitCount>,
    val remoteHitTotal: Int
)

internal data class ShelfHitsResponse(
    val query: String,
    val effectiveSpace: ShelfSpaceScope,
    val totalHits: Int,
    val pinnedHits: Int,
    val teamHits: Int,
    val hits: List<ShelfDeviceHitCount>
)

internal data class ShelfPinResponse(
    val pinned: Boolean,
    val changedCount: Int,
    val updatedIds: List<String>,
    val pinnedCount: Int
)

internal data class ShelfCopyResponse(
    val copied: Boolean,
    val itemId: String,
    val mode: ShelfCopyMode,
    val text: String,
    val html: String?,
    val sensitive: Boolean,
    val promoted: Boolean,
    val burned: Boolean,
    val primaryType: String,
    val item: ShelfClip?
)

internal data class ShelfActionResponse(
    val ok: Boolean,
    val action: String,
    val affectedCount: Int,
    val itemIds: List<String>,
    val promotedPasteId: String?,
    val expiresAtMs: Long?,
    val confirmedCount: Int?,
    val item: ShelfClip?
)

/** Tri-state field so `shelf.prefs.set_device` distinguishes omitted vs explicit `null` vs value. */
internal sealed class ShelfPatchField<out T> {
    data object Unchanged : ShelfPatchField<Nothing>()
    data class Value<out T>(val value: T) : ShelfPatchField<T>()
}

internal data class ShelfDevicePrefPatch(
    val deviceId: String,
    val localAlias: ShelfPatchField<String?> = ShelfPatchField.Unchanged,
    val colorSlot: ShelfPatchField<Int?> = ShelfPatchField.Unchanged,
    val isPinnedTab: ShelfPatchField<Boolean> = ShelfPatchField.Unchanged,
    val pinOrder: ShelfPatchField<Int?> = ShelfPatchField.Unchanged,
    val isHidden: ShelfPatchField<Boolean> = ShelfPatchField.Unchanged,
    val orderIndex: ShelfPatchField<Int?> = ShelfPatchField.Unchanged,
    val renameSelf: Boolean = false
)

internal data class ShelfResolvedTabs(
    val visibleTabs: List<ShelfDeviceTab> = emptyList(),
    val hiddenTabs: List<ShelfDeviceTab> = emptyList(),
    val zeroClipTabs: List<ShelfDeviceTab> = emptyList(),
    val archivedTabs: List<ShelfDeviceTab> = emptyList(),
    val allConfigurableTabs: List<ShelfDeviceTab> = emptyList(),
    val byId: Map<String, ShelfDeviceTab> = emptyMap(),
    val showTeamInboxTab: Boolean = false
)

internal const val TAB_ALL = "all"
internal const val TAB_PINNED = "pinned"
internal const val TAB_TEAM = "team"

// =============================================================================
// 2. Wire Transport & JSON Codecs + `teams.list` Merger
// =============================================================================

internal fun interface ShelfWorkspaceTransport {
    suspend fun request(operation: String, args: JSONObject): JSONObject
}

internal object BridgeShelfWorkspaceTransport : ShelfWorkspaceTransport {
    override suspend fun request(operation: String, args: JSONObject): JSONObject =
        withContext(Dispatchers.IO) {
            UniSyncBridge.workspace(operation, args)
        }
}

private inline fun <T> runSuspendCatching(block: () -> T): Result<T> = try {
    Result.success(block())
} catch (c: CancellationException) {
    throw c
} catch (t: Throwable) {
    Result.failure(t)
}

internal object QuickShelfCodec {

    private fun JSONObject.optCleanString(key: String): String? =
        if (has(key) && !isNull(key)) {
            optString(key).takeIf { it.isNotEmpty() && it != "null" }
        } else {
            null
        }

    private fun JSONObject.optNullableLong(key: String): Long? =
        if (has(key) && !isNull(key)) optLong(key) else null

    private fun JSONObject.optNullableInt(key: String): Int? =
        if (has(key) && !isNull(key)) optInt(key) else null

    private fun JSONObject.optNullableDouble(key: String): Double? =
        if (has(key) && !isNull(key)) {
            optDouble(key).takeIf { !it.isNaN() && !it.isInfinite() }
        } else {
            null
        }

    private fun stripDataUrlPrefix(raw: String?): String? {
        val clean = raw?.trim()?.takeIf { it.isNotEmpty() && it != "null" } ?: return null
        val marker = "base64,"
        val idx = clean.indexOf(marker, ignoreCase = true)
        return if (clean.startsWith("data:", ignoreCase = true) && idx >= 0) {
            clean.substring(idx + marker.length).takeIf { it.isNotEmpty() }
        } else {
            clean
        }
    }

    // ---- Encoders ----

    fun encodeStateArgs(spaceScope: ShelfSpaceScope? = null): JSONObject = JSONObject().apply {
        if (spaceScope != null) put("space_scope", spaceScope.wireValue)
    }

    fun encodeQueryArgs(
        tab: String = TAB_ALL,
        query: String = "",
        typeFilter: ShelfTypeFilter = ShelfTypeFilter.ALL,
        smartLens: SmartLens? = null,
        tag: String? = null,
        pinnedOnly: Boolean = false,
        spaceScope: ShelfSpaceScope? = null,
        sortOrder: String = "chronological",
        limit: Int = 80,
        cursor: String? = null,
        includeHits: Boolean = true,
        includeTeamInbox: Boolean = false
    ): JSONObject = JSONObject().apply {
        put("tab", tab)
        if (query.isNotEmpty()) put("query", query)
        put("type_filter", typeFilter.wireValue)
        if (smartLens != null) put("smart_lens", smartLens.wireValue)
        if (!tag.isNullOrBlank()) put("tag", tag.trim())
        put("pinned_only", pinnedOnly)
        if (spaceScope != null) put("space_scope", spaceScope.wireValue)
        put("sort_order", sortOrder)
        put("limit", limit.coerceIn(1, 500))
        if (!cursor.isNullOrBlank()) put("cursor", cursor)
        put("include_hits", includeHits)
        put("include_team_inbox", includeTeamInbox)
    }

    fun encodeHitsArgs(
        query: String = "",
        spaceScope: ShelfSpaceScope? = null,
        typeFilter: ShelfTypeFilter = ShelfTypeFilter.ALL,
        excludeDeviceId: String? = null
    ): JSONObject = JSONObject().apply {
        put("query", query)
        if (spaceScope != null) put("space_scope", spaceScope.wireValue)
        put("type_filter", typeFilter.wireValue)
        if (!excludeDeviceId.isNullOrBlank()) put("exclude_device_id", shelfNormalizeHexId(excludeDeviceId))
    }

    fun encodeSetDevicePrefArgs(patch: ShelfDevicePrefPatch): JSONObject = JSONObject().apply {
        put("device_id", shelfNormalizeHexId(patch.deviceId))
        if (patch.localAlias is ShelfPatchField.Value) {
            put("local_alias", patch.localAlias.value ?: JSONObject.NULL)
        }
        if (patch.colorSlot is ShelfPatchField.Value) {
            put("color_slot", patch.colorSlot.value ?: JSONObject.NULL)
        }
        if (patch.isPinnedTab is ShelfPatchField.Value) {
            put("is_pinned_tab", patch.isPinnedTab.value)
        }
        if (patch.pinOrder is ShelfPatchField.Value) {
            put("pin_order", patch.pinOrder.value ?: JSONObject.NULL)
        }
        if (patch.isHidden is ShelfPatchField.Value) {
            put("is_hidden", patch.isHidden.value)
        }
        if (patch.orderIndex is ShelfPatchField.Value) {
            put("order_index", patch.orderIndex.value ?: JSONObject.NULL)
        }
        if (patch.renameSelf) {
            put("rename_self", true)
        }
    }

    fun encodeSavePrefsArgs(
        defaultTab: String? = null,
        tabOrder: List<String>? = null,
        hiddenDeviceIds: List<String>? = null,
        devicePrefs: List<ShelfDeviceTabPrefItem>? = null
    ): JSONObject = JSONObject().apply {
        if (defaultTab != null) put("default_tab", defaultTab)
        if (tabOrder != null) put("tab_order", JSONArray(tabOrder.map(::shelfNormalizeHexId)))
        if (hiddenDeviceIds != null) {
            put("hidden_device_ids", JSONArray(hiddenDeviceIds.map(::shelfNormalizeHexId).distinct()))
        }
        if (devicePrefs != null) {
            put(
                "device_prefs",
                JSONArray().apply {
                    devicePrefs.forEach { item ->
                        put(
                            JSONObject().apply {
                                put("device_id", shelfNormalizeHexId(item.deviceId))
                                put("local_alias", item.localAlias ?: JSONObject.NULL)
                                put("color_slot", item.colorSlot ?: JSONObject.NULL)
                                put("is_pinned_tab", item.isPinnedTab)
                                put("pin_order", item.pinOrder ?: JSONObject.NULL)
                                put("is_hidden", item.isHidden)
                            }
                        )
                    }
                }
            )
        }
    }

    fun encodeResetPrefsArgs(deviceId: String? = null): JSONObject = JSONObject().apply {
        if (!deviceId.isNullOrBlank()) put("device_id", shelfNormalizeHexId(deviceId))
    }

    fun encodePinArgs(
        itemId: String? = null,
        itemIds: List<String>? = null,
        pinned: Boolean? = null
    ): JSONObject = JSONObject().apply {
        if (!itemId.isNullOrBlank()) put("item_id", itemId)
        if (!itemIds.isNullOrEmpty()) put("item_ids", JSONArray(itemIds))
        if (pinned != null) put("pinned", pinned)
    }

    fun encodeCopyArgs(
        itemId: String? = null,
        teamItemId: String? = null,
        mode: ShelfCopyMode = ShelfCopyMode.DEFAULT,
        promote: Boolean = true,
        burnOtp: Boolean = false
    ): JSONObject = JSONObject().apply {
        if (!itemId.isNullOrBlank()) put("item_id", itemId)
        if (!teamItemId.isNullOrBlank()) put("team_item_id", teamItemId)
        put("mode", mode.wireValue)
        put("promote", promote)
        put("burn_otp", burnOtp)
    }

    fun encodeActionArgs(
        action: String,
        itemId: String? = null,
        itemIds: List<String>? = null,
        teamItemId: String? = null,
        localOnly: Boolean? = null,
        peerDeviceId: String? = null,
        suppressSender: Boolean? = null,
        spaceId: ShelfSpaceId? = null,
        ttlSecs: Long? = null,
        tags: List<String>? = null,
        text: String? = null,
        html: String? = null
    ): JSONObject = JSONObject().apply {
        put("action", action)
        if (!itemId.isNullOrBlank()) put("item_id", itemId)
        if (!itemIds.isNullOrEmpty()) put("item_ids", JSONArray(itemIds))
        if (!teamItemId.isNullOrBlank()) put("team_item_id", teamItemId)
        if (localOnly != null) put("local_only", localOnly)
        if (!peerDeviceId.isNullOrBlank()) put("peer_device_id", shelfNormalizeHexId(peerDeviceId))
        if (suppressSender != null) put("suppress_sender", suppressSender)
        if (spaceId != null) put("space_id", spaceId.wireValue)
        if (ttlSecs != null) put("ttl_secs", ttlSecs)
        if (tags != null) put("tags", JSONArray(tags))
        if (text != null) put("text", text)
        if (html != null) put("html", html)
    }

    fun encodeSpacesSetArgs(
        enabled: Boolean? = null,
        workSafe: Boolean? = null,
        activeScope: ShelfSpaceScope? = null,
        autoDetectAppSpace: Boolean? = null,
        requireBiometricPersonalUnlock: Boolean? = null,
        deviceId: String? = null,
        deviceRole: ShelfDeviceSpaceRole? = null
    ): JSONObject = JSONObject().apply {
        if (enabled != null) put("enabled", enabled)
        if (workSafe != null) put("work_safe", workSafe)
        if (activeScope != null) put("active_scope", activeScope.wireValue)
        if (autoDetectAppSpace != null) put("auto_detect_app_space", autoDetectAppSpace)
        if (requireBiometricPersonalUnlock != null) {
            put("require_biometric_personal_unlock", requireBiometricPersonalUnlock)
        }
        if (!deviceId.isNullOrBlank() && deviceRole != null) {
            put("device_id", shelfNormalizeHexId(deviceId))
            put("device_role", deviceRole.wireValue)
        }
    }

    // ---- Decoders ----

    fun parseColorInfo(obj: JSONObject?): ShelfColorInfo? {
        if (obj == null) return null
        val hex = obj.optCleanString("hex") ?: return null
        return ShelfColorInfo(
            r = obj.optInt("r", 0).coerceIn(0, 255),
            g = obj.optInt("g", 0).coerceIn(0, 255),
            b = obj.optInt("b", 0).coerceIn(0, 255),
            a = obj.optInt("a", 255).coerceIn(0, 255),
            hex = hex
        )
    }

    fun parseFileEntries(arr: JSONArray?): List<ShelfFileEntry> {
        if (arr == null) return emptyList()
        return (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            val path = o.optCleanString("relative_path") ?: return@mapNotNull null
            ShelfFileEntry(
                relativePath = path,
                sizeBytes = o.optLong("size_bytes", 0L),
                isDir = o.optBoolean("is_dir", false)
            )
        }
    }

    fun parseShelfClip(o: JSONObject): ShelfClip {
        val blobCached = when {
            o.has("blob_cached") && !o.isNull("blob_cached") -> o.optBoolean("blob_cached", true)
            o.has("blob_cached_locally") && !o.isNull("blob_cached_locally") ->
                o.optBoolean("blob_cached_locally", true)
            else -> true
        }
        val html = o.optCleanString("clipboard_html") ?: o.optCleanString("html_content")
        val thumb = stripDataUrlPrefix(o.optCleanString("thumbnail_b64") ?: o.optCleanString("thumbnail_data_url"))
        val updatedMs = o.optLong("updated_ms", 0L)
        val pasteItem = PasteItem(
            id = o.optString("id"),
            originDeviceId = shelfNormalizeHexId(o.optString("origin_device_id")),
            originDeviceName = o.optString("origin_device_name"),
            updatedMs = updatedMs,
            primaryType = o.optString("primary_type", "Text"),
            previewText = o.optString("preview_text"),
            sourceAppName = o.optCleanString("source_app_name"),
            isCodeSnippet = o.optBoolean("is_code_snippet", false),
            codeLanguage = o.optCleanString("code_language"),
            isPinned = o.optBoolean("is_pinned", false),
            tags = parseStringArray(o.optJSONArray("tags")),
            totalSizeBytes = o.optLong("total_size_bytes", 0L),
            fileName = o.optCleanString("file_name"),
            blobCached = blobCached,
            mimeType = o.optCleanString("mime_type"),
            clipboardHtml = html,
            createdMs = o.optLong("created_ms", updatedMs),
            keptOffline = o.optBoolean("kept_offline", false),
            thumbnailB64 = thumb,
            ocrText = o.optCleanString("ocr_text"),
            urlTitle = o.optCleanString("url_title"),
            updatedDeviceId = o.optCleanString("updated_device_id")?.let(::shelfNormalizeHexId),
            expiresAtMs = o.optNullableLong("expires_at_ms"),
            otpInfo = parseOtpInfo(o.optJSONObject("otp_info")),
            smartLens = SmartLens.fromWire(o.optCleanString("smart_lens")),
            detectedEntities = parseDetectedEntities(o.optJSONArray("detected_entities")),
            ackedPeerIds = parseStringArray(o.optJSONArray("acked_peer_ids")).map(::shelfNormalizeHexId).distinct(),
            gatedPeerIds = parseStringArray(o.optJSONArray("gated_peer_ids")).map(::shelfNormalizeHexId).distinct()
        )
        return ShelfClip(
            pasteItem = pasteItem,
            spaceId = ShelfSpaceId.fromWire(o.optCleanString("space_id")),
            isBridged = o.optBoolean("is_bridged", false),
            bridgedExpiresAtMs = o.optNullableLong("bridged_expires_at_ms"),
            colorInfo = parseColorInfo(o.optJSONObject("color_info")),
            fileEntries = parseFileEntries(o.optJSONArray("file_entries")),
            imageWidth = o.optNullableInt("image_width"),
            imageHeight = o.optNullableInt("image_height"),
            sourceAppId = o.optCleanString("source_app_id")
        )
    }

    fun parseTeamInboxItem(o: JSONObject): ShelfTeamInboxItem {
        val circleName = o.optString("team_circle_name", "Team")
        val senderName = o.optString("sender_display_name", "Teammate")
        return ShelfTeamInboxItem(
            teamItemId = o.optString("team_item_id"),
            dispatchId = o.optString("dispatch_id"),
            teamCircleId = shelfNormalizeHexId(o.optString("team_circle_id")),
            teamCircleName = circleName,
            teamCircleMonogram = o.optCleanString("team_circle_monogram") ?: shelfComputeMonogram(circleName),
            senderUserId = shelfNormalizeHexId(o.optString("sender_user_id")),
            senderDisplayName = senderName,
            senderInitials = o.optCleanString("sender_initials") ?: shelfComputeMonogram(senderName),
            senderDeviceId = o.optCleanString("sender_device_id")?.let(::shelfNormalizeHexId),
            senderDeviceName = o.optString("sender_device_name", "Device"),
            receivedAtMs = o.optLong("received_at_ms", 0L),
            expiresAtMs = o.optNullableLong("expires_at_ms"),
            primaryType = o.optString("primary_type", "Text"),
            previewText = o.optString("preview_text"),
            isCodeSnippet = o.optBoolean("is_code_snippet", false),
            codeLanguage = o.optCleanString("code_language"),
            colorInfo = parseColorInfo(o.optJSONObject("color_info")),
            fileName = o.optCleanString("file_name"),
            thumbnailB64 = stripDataUrlPrefix(
                o.optCleanString("thumbnail_b64") ?: o.optCleanString("thumbnail_data_url")
            ),
            mimeType = o.optCleanString("mime_type"),
            totalSizeBytes = o.optLong("total_size_bytes", 0L),
            ocrText = o.optCleanString("ocr_text"),
            markedSensitive = o.optBoolean("marked_sensitive", false),
            blake3Receipt = o.optCleanString("blake3_receipt"),
            promotedPasteId = o.optCleanString("promoted_paste_id"),
            isDismissed = o.optBoolean("is_dismissed", false),
            isRead = o.optBoolean("is_read", false),
            note = o.optCleanString("note")
        )
    }

    fun parseDeviceTab(o: JSONObject, defaultKind: ShelfTabKind = ShelfTabKind.PERSONAL): ShelfDeviceTab {
        val deviceId = shelfNormalizeHexId(o.optString("device_id"))
        val tabKind = if (o.has("tab_kind") && !o.isNull("tab_kind")) {
            ShelfTabKind.fromWire(o.optCleanString("tab_kind"))
        } else {
            defaultKind
        }
        val rawName = o.optString("raw_device_name", o.optString("display_name", "Device"))
        val displayName = o.optString("display_name", rawName)
        return ShelfDeviceTab(
            deviceId = deviceId,
            displayName = displayName,
            rawDeviceName = rawName,
            localAlias = o.optCleanString("local_alias"),
            platform = o.optCleanString("platform") ?: "Device",
            isSelf = o.optBoolean("is_self", false),
            online = o.optBoolean("online", false),
            isRevoked = o.optBoolean("is_revoked", false),
            isPinnedTab = o.optBoolean("is_pinned_tab", false),
            pinOrder = o.optNullableInt("pin_order"),
            isHidden = o.optBoolean("is_hidden", false),
            orderIndex = o.optNullableInt("order_index"),
            colorSlot = o.optNullableInt("color_slot") ?: defaultShelfColorSlot(deviceId),
            spaceRole = ShelfDeviceSpaceRole.fromWire(
                o.optCleanString("space_role") ?: if (tabKind == ShelfTabKind.TEAM) "work" else "dual"
            ),
            totalClips = o.optInt("total_clips", 0),
            clips24h = o.optInt("clips_24h", 0),
            hasActiveOtp = o.optBoolean("has_active_otp", false),
            lastClipMs = o.optNullableLong("last_clip_ms"),
            lastSeenMs = o.optNullableLong("last_seen_ms"),
            latencyMs = o.optNullableDouble("latency_ms"),
            score = o.optNullableDouble("score") ?: 0.0,
            tabKind = tabKind,
            teamId = o.optCleanString("team_id")?.let(::shelfNormalizeHexId),
            teamName = o.optCleanString("team_name"),
            teamMonogram = o.optCleanString("team_monogram"),
            memberId = o.optCleanString("member_id")?.let(::shelfNormalizeHexId),
            memberName = o.optCleanString("member_name"),
            inboxItemCount = o.optInt("inbox_item_count", 0)
        )
    }

    fun parseDeviceHitCounts(arr: JSONArray?): List<ShelfDeviceHitCount> {
        if (arr == null) return emptyList()
        return (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            val id = shelfNormalizeHexId(o.optString("device_id"))
            if (id.isEmpty()) return@mapNotNull null
            ShelfDeviceHitCount(
                deviceId = id,
                deviceName = o.optString("device_name", "Device"),
                hitCount = o.optInt("hit_count", 0)
            )
        }
    }

    fun parseDeviceTabPrefItem(o: JSONObject): ShelfDeviceTabPrefItem = ShelfDeviceTabPrefItem(
        deviceId = shelfNormalizeHexId(o.optString("device_id")),
        localAlias = o.optCleanString("local_alias"),
        colorSlot = o.optNullableInt("color_slot"),
        isPinnedTab = o.optBoolean("is_pinned_tab", false),
        pinOrder = o.optNullableInt("pin_order"),
        isHidden = o.optBoolean("is_hidden", false),
        orderIndex = o.optNullableInt("order_index"),
        updatedAtMs = o.optLong("updated_at_ms", 0L)
    )

    fun parseShelfPrefs(o: JSONObject?): ShelfPrefs {
        if (o == null) return ShelfPrefs()
        val rawDefault = o.optCleanString("default_tab") ?: TAB_ALL
        val normalizedDefault = when (rawDefault.lowercase(Locale.ROOT)) {
            TAB_ALL -> TAB_ALL
            TAB_PINNED -> TAB_PINNED
            TAB_TEAM -> TAB_TEAM
            else -> shelfNormalizeHexId(rawDefault)
        }
        val prefsArr = o.optJSONArray("device_prefs")
        val devicePrefs = if (prefsArr != null) {
            (0 until prefsArr.length()).mapNotNull { i ->
                prefsArr.optJSONObject(i)?.let(::parseDeviceTabPrefItem)?.takeIf { it.deviceId.isNotEmpty() }
            }
        } else {
            emptyList()
        }
        return ShelfPrefs(
            defaultTab = normalizedDefault,
            tabOrder = parseStringArray(o.optJSONArray("tab_order")).map(::shelfNormalizeHexId).distinct(),
            hiddenDeviceIds = parseStringArray(o.optJSONArray("hidden_device_ids")).map(::shelfNormalizeHexId).distinct(),
            devicePrefs = devicePrefs
        )
    }

    fun parseSpacesInfo(o: JSONObject?): ShelfSpacesInfo {
        if (o == null) return ShelfSpacesInfo()
        val enabled = o.optBoolean("enabled", false)
        val workSafe = o.optBoolean("work_safe", false)
        val activeScope = ShelfSpaceScope.fromWire(o.optCleanString("active_scope"))
        val effectiveRaw = o.optCleanString("effective_scope") ?: o.optCleanString("effective_space")
        val parsedEffective = if (effectiveRaw != null) ShelfSpaceScope.fromWire(effectiveRaw) else activeScope
        val effectiveScope = when {
            !enabled -> ShelfSpaceScope.BOTH
            workSafe -> ShelfSpaceScope.WORK
            activeScope != ShelfSpaceScope.BOTH -> activeScope
            else -> parsedEffective
        }
        val rolesMap = mutableMapOf<String, ShelfDeviceSpaceRole>()
        o.optJSONObject("device_roles")?.let { rolesObj ->
            val keys = rolesObj.keys()
            while (keys.hasNext()) {
                val key = keys.next()
                rolesMap[shelfNormalizeHexId(key)] = ShelfDeviceSpaceRole.fromWire(rolesObj.optCleanString(key))
            }
        }
        val rulesArr = o.optJSONArray("routing_rules")
        val rules = if (rulesArr != null) {
            (0 until rulesArr.length()).mapNotNull { i ->
                val r = rulesArr.optJSONObject(i) ?: return@mapNotNull null
                val ruleId = r.optCleanString("rule_id") ?: return@mapNotNull null
                ShelfSpaceRoutingRule(
                    ruleId = ruleId,
                    matchKind = r.optString("match_kind"),
                    pattern = r.optString("pattern"),
                    targetSpace = ShelfSpaceId.fromWire(r.optCleanString("target_space")),
                    priority = r.optInt("priority", 0),
                    enabled = r.optBoolean("enabled", true)
                )
            }
        } else {
            emptyList()
        }
        return ShelfSpacesInfo(
            enabled = enabled,
            activeScope = activeScope,
            effectiveScope = effectiveScope,
            workSafe = workSafe,
            personalLocked = o.optBoolean("personal_locked", enabled && workSafe),
            autoDetectAppSpace = o.optBoolean("auto_detect_app_space", false),
            requireBiometricPersonalUnlock = o.optBoolean("require_biometric_personal_unlock", false),
            deviceRoles = rolesMap,
            routingRules = rules
        )
    }

    /** Parses shared `teams.list` `{teams:[{id,name,members:[{id,name,devices:[{id,name,online}]}]}]}` with real hex IDs. */
    fun parseTeamsList(o: JSONObject?): List<ShelfTeamCircle> {
        val teamsArr = o?.optJSONArray("teams") ?: return emptyList()
        return (0 until teamsArr.length()).mapNotNull { tIdx ->
            val t = teamsArr.optJSONObject(tIdx) ?: return@mapNotNull null
            val teamId = shelfNormalizeHexId(t.optString("id"))
            if (teamId.isEmpty()) return@mapNotNull null
            val teamName = t.optCleanString("name") ?: "Team"
            val membersArr = t.optJSONArray("members") ?: JSONArray()
            val members = (0 until membersArr.length()).mapNotNull { mIdx ->
                val m = membersArr.optJSONObject(mIdx) ?: return@mapNotNull null
                val memberId = shelfNormalizeHexId(m.optString("id"))
                if (memberId.isEmpty()) return@mapNotNull null
                val memberName = m.optCleanString("name") ?: "Member"
                val devsArr = m.optJSONArray("devices") ?: JSONArray()
                val devices = (0 until devsArr.length()).mapNotNull { dIdx ->
                    val d = devsArr.optJSONObject(dIdx) ?: return@mapNotNull null
                    val devId = shelfNormalizeHexId(d.optString("id"))
                    if (devId.isEmpty()) return@mapNotNull null
                    ShelfTeamMemberDevice(
                        id = devId,
                        name = d.optCleanString("name") ?: "Device",
                        online = d.optBoolean("online", false)
                    )
                }
                ShelfTeamMember(id = memberId, name = memberName, devices = devices)
            }
            ShelfTeamCircle(id = teamId, name = teamName, members = members)
        }
    }

    fun parseStateResponse(o: JSONObject): ShelfStateResponse {
        fun parseTabArray(key: String, kind: ShelfTabKind): List<ShelfDeviceTab> {
            val arr = o.optJSONArray(key) ?: return emptyList()
            return (0 until arr.length()).mapNotNull { i ->
                arr.optJSONObject(i)?.let { parseDeviceTab(it, kind) }?.takeIf { it.deviceId.isNotEmpty() }
            }
        }
        val spacesObj = o.optJSONObject("spaces")
        val spaces = if (spacesObj != null) {
            parseSpacesInfo(spacesObj)
        } else {
            val enabled = o.optBoolean("spaces_enabled", false)
            val workSafe = o.optBoolean("work_safe", false)
            val active = ShelfSpaceScope.fromWire(o.optCleanString("active_space"))
            val parsedEffective = ShelfSpaceScope.fromWire(
                o.optCleanString("effective_space") ?: o.optCleanString("active_space")
            )
            val effective = when {
                !enabled -> ShelfSpaceScope.BOTH
                workSafe -> ShelfSpaceScope.WORK
                active != ShelfSpaceScope.BOTH -> active
                else -> parsedEffective
            }
            ShelfSpacesInfo(
                enabled = enabled,
                activeScope = active,
                effectiveScope = effective,
                workSafe = workSafe,
                personalLocked = enabled && workSafe
            )
        }
        return ShelfStateResponse(
            localDeviceId = shelfNormalizeHexId(o.optString("local_device_id")),
            devices = parseTabArray("devices", ShelfTabKind.PERSONAL),
            zeroClipDevices = parseTabArray("zero_clip_devices", ShelfTabKind.PERSONAL),
            archivedDevices = parseTabArray("archived_devices", ShelfTabKind.PERSONAL),
            teamDevices = parseTabArray("team_devices", ShelfTabKind.TEAM),
            activeTeamCirclesCount = o.optInt("active_team_circles_count", 0),
            unreadTeamInboxCount = o.optInt("unread_team_inbox_count", 0),
            pinnedCount = o.optInt("pinned_count", 0),
            totalPersonalClips = o.optInt("total_personal_clips", 0),
            spaces = spaces,
            prefs = parseShelfPrefs(o.optJSONObject("prefs"))
        )
    }

    fun parseQueryResponse(o: JSONObject): ShelfQueryResponse {
        fun parseClipArray(key: String): List<ShelfClip> {
            val arr = o.optJSONArray(key) ?: return emptyList()
            return (0 until arr.length()).mapNotNull { i ->
                arr.optJSONObject(i)?.let(::parseShelfClip)?.takeIf { it.id.isNotEmpty() }
            }
        }
        val teamArr = o.optJSONArray("team_items")
        val teamItems = if (teamArr != null) {
            (0 until teamArr.length()).mapNotNull { i ->
                teamArr.optJSONObject(i)?.let(::parseTeamInboxItem)?.takeIf { it.teamItemId.isNotEmpty() }
            }
        } else {
            emptyList()
        }
        val rawTab = o.optCleanString("tab") ?: TAB_ALL
        val normalizedTab = when (rawTab.lowercase(Locale.ROOT)) {
            TAB_ALL -> TAB_ALL
            TAB_PINNED -> TAB_PINNED
            TAB_TEAM -> TAB_TEAM
            else -> shelfNormalizeHexId(rawTab)
        }
        val spacesEnabled = o.optBoolean("spaces_enabled", false)
        val workSafe = o.optBoolean("work_safe", false)
        val rawEffectiveSpace = ShelfSpaceScope.fromWire(o.optCleanString("effective_space"))
        val effectiveSpace = if (spacesEnabled && workSafe) ShelfSpaceScope.WORK else rawEffectiveSpace
        return ShelfQueryResponse(
            tab = normalizedTab,
            tabKind = ShelfQueryTabKind.fromWire(o.optCleanString("tab_kind")),
            query = o.optString("query"),
            typeFilter = ShelfTypeFilter.fromWire(o.optCleanString("type_filter")),
            effectiveSpace = effectiveSpace,
            spacesEnabled = spacesEnabled,
            workSafe = workSafe,
            items = parseClipArray("items"),
            activeOtps = parseClipArray("active_otps"),
            teamItems = teamItems,
            nextCursor = o.optCleanString("next_cursor"),
            hasMore = o.optBoolean("has_more", false),
            totalHits = o.optInt("total_hits", 0),
            tabHits = o.optInt("tab_hits", 0),
            pinnedHits = o.optInt("pinned_hits", 0),
            teamHits = o.optInt("team_hits", 0),
            deviceHits = parseDeviceHitCounts(o.optJSONArray("device_hits")),
            remoteHits = parseDeviceHitCounts(o.optJSONArray("remote_hits")),
            remoteHitTotal = o.optInt("remote_hit_total", 0)
        )
    }

    fun parseHitsResponse(o: JSONObject): ShelfHitsResponse = ShelfHitsResponse(
        query = o.optString("query"),
        effectiveSpace = ShelfSpaceScope.fromWire(o.optCleanString("effective_space")),
        totalHits = o.optInt("total_hits", 0),
        pinnedHits = o.optInt("pinned_hits", 0),
        teamHits = o.optInt("team_hits", 0),
        hits = parseDeviceHitCounts(o.optJSONArray("hits"))
    )

    fun parsePinResponse(o: JSONObject): ShelfPinResponse = ShelfPinResponse(
        pinned = o.optBoolean("pinned", false),
        changedCount = o.optInt("changed_count", 0),
        updatedIds = parseStringArray(o.optJSONArray("updated_ids")),
        pinnedCount = o.optInt("pinned_count", 0)
    )

    fun parseCopyResponse(o: JSONObject): ShelfCopyResponse = ShelfCopyResponse(
        copied = o.optBoolean("copied", false),
        itemId = o.optString("item_id"),
        mode = ShelfCopyMode.fromWire(o.optCleanString("mode")),
        text = o.optString("text"),
        html = o.optCleanString("html"),
        sensitive = o.optBoolean("sensitive", false),
        promoted = o.optBoolean("promoted", false),
        burned = o.optBoolean("burned", false),
        primaryType = o.optString("primary_type", "Text"),
        item = o.optJSONObject("item")?.let(::parseShelfClip)
    )

    fun parseActionResponse(o: JSONObject): ShelfActionResponse = ShelfActionResponse(
        ok = o.optBoolean("ok", false),
        action = o.optString("action"),
        affectedCount = o.optInt("affected_count", 0),
        itemIds = parseStringArray(o.optJSONArray("item_ids")),
        promotedPasteId = o.optCleanString("promoted_paste_id"),
        expiresAtMs = o.optNullableLong("expires_at_ms"),
        confirmedCount = o.optNullableInt("confirmed_count"),
        item = o.optJSONObject("item")?.let(::parseShelfClip)
    )

    // ---- Spaces Visibility & `teams.list` Device Tab Merging ----

    private fun deviceAllowedInSpace(role: ShelfDeviceSpaceRole, spaces: ShelfSpacesInfo): Boolean {
        if (!spaces.enabled) return true
        return when (spaces.effectiveScope) {
            ShelfSpaceScope.BOTH -> true
            ShelfSpaceScope.WORK -> role == ShelfDeviceSpaceRole.WORK || role == ShelfDeviceSpaceRole.DUAL
            ShelfSpaceScope.PERSONAL -> role == ShelfDeviceSpaceRole.PERSONAL || role == ShelfDeviceSpaceRole.DUAL
        }
    }

    /**
     * Merges real hex-ID devices from `teams.list` into `shelf.state.team_devices` while:
     * 1. Respecting Spaces visibility (team device tabs are work-scoped and excluded in `personal`-only space).
     * 2. Never duplicating devices already in the personal circle or local self device.
     * 3. Applying saved `ShelfPrefs` (alias, color tint, pinned state, hidden flag, explicit tab order).
     */
    fun mergeTeamDevices(
        state: ShelfStateResponse,
        teams: List<ShelfTeamCircle>
    ): List<ShelfDeviceTab> {
        if (state.spaces.enabled && state.spaces.effectiveScope == ShelfSpaceScope.PERSONAL) {
            return emptyList()
        }
        val personalIds = buildSet {
            if (state.localDeviceId.isNotEmpty()) add(state.localDeviceId)
            state.devices.forEach { add(it.deviceId) }
            state.zeroClipDevices.forEach { add(it.deviceId) }
            state.archivedDevices.forEach { add(it.deviceId) }
        }
        val prefsByDevice = state.prefs.devicePrefs.associateBy { it.deviceId }
        val hiddenSet = state.prefs.hiddenDeviceIds.toSet()
        val orderByDevice = state.prefs.tabOrder.withIndex().associate { (idx, id) -> id to idx }

        val merged = LinkedHashMap<String, ShelfDeviceTab>()
        for (existing in state.teamDevices) {
            if (existing.deviceId.isEmpty() || existing.deviceId in personalIds) continue
            merged[existing.deviceId] = applyPrefsToDevice(existing, prefsByDevice[existing.deviceId], hiddenSet, orderByDevice)
        }

        for (team in teams) {
            val monogram = shelfComputeMonogram(team.name)
            for (member in team.members) {
                for (dev in member.devices) {
                    val devId = shelfNormalizeHexId(dev.id)
                    if (devId.isEmpty() || devId in personalIds) continue
                    val prev = merged[devId]
                    val pref = prefsByDevice[devId]
                    if (prev != null) {
                        val updated = prev.copy(
                            online = prev.online || dev.online,
                            rawDeviceName = prev.rawDeviceName.ifBlank { dev.name },
                            displayName = pref?.localAlias?.takeIf { it.isNotBlank() }
                                ?: prev.localAlias?.takeIf { it.isNotBlank() }
                                ?: prev.displayName.ifBlank { dev.name },
                            teamId = prev.teamId ?: team.id,
                            teamName = prev.teamName ?: team.name,
                            teamMonogram = prev.teamMonogram ?: monogram,
                            memberId = prev.memberId ?: member.id,
                            memberName = prev.memberName ?: member.name
                        )
                        merged[devId] = applyPrefsToDevice(updated, pref, hiddenSet, orderByDevice)
                    } else {
                        val alias = pref?.localAlias?.takeIf { it.isNotBlank() }
                        val synthesized = ShelfDeviceTab(
                            deviceId = devId,
                            displayName = alias ?: dev.name,
                            rawDeviceName = dev.name,
                            localAlias = alias,
                            platform = "Device",
                            isSelf = false,
                            online = dev.online,
                            isRevoked = false,
                            isPinnedTab = pref?.isPinnedTab ?: false,
                            pinOrder = pref?.pinOrder,
                            isHidden = (pref?.isHidden == true) || (devId in hiddenSet),
                            orderIndex = orderByDevice[devId] ?: pref?.orderIndex,
                            colorSlot = defaultShelfColorSlot(devId, pref?.colorSlot),
                            spaceRole = ShelfDeviceSpaceRole.WORK,
                            tabKind = ShelfTabKind.TEAM,
                            teamId = team.id,
                            teamName = team.name,
                            teamMonogram = monogram,
                            memberId = member.id,
                            memberName = member.name,
                            inboxItemCount = 0
                        )
                        merged[devId] = synthesized
                    }
                }
            }
        }
        return merged.values.toList()
    }

    private fun applyPrefsToDevice(
        tab: ShelfDeviceTab,
        pref: ShelfDeviceTabPrefItem?,
        hiddenSet: Set<String>,
        orderByDevice: Map<String, Int>
    ): ShelfDeviceTab {
        val alias = pref?.localAlias?.takeIf { it.isNotBlank() } ?: tab.localAlias
        val resolvedName = alias ?: tab.rawDeviceName.ifBlank { tab.displayName }
        return tab.copy(
            displayName = resolvedName,
            localAlias = alias,
            colorSlot = pref?.colorSlot ?: tab.colorSlot,
            isPinnedTab = pref?.isPinnedTab ?: tab.isPinnedTab,
            pinOrder = pref?.pinOrder ?: tab.pinOrder,
            isHidden = tab.isHidden || (pref?.isHidden == true) || (tab.deviceId in hiddenSet),
            orderIndex = orderByDevice[tab.deviceId] ?: pref?.orderIndex ?: tab.orderIndex
        )
    }

    private fun canonicalTabComparator(tabOrderIndex: Map<String, Int>): Comparator<ShelfDeviceTab> =
        Comparator { a, b ->
            // 1. Pinned tabs first, sorted by pinOrder ASC
            if (a.isPinnedTab != b.isPinnedTab) return@Comparator if (a.isPinnedTab) -1 else 1
            if (a.isPinnedTab && b.isPinnedTab) {
                val pinCmp = (a.pinOrder ?: Int.MAX_VALUE).compareTo(b.pinOrder ?: Int.MAX_VALUE)
                if (pinCmp != 0) return@Comparator pinCmp
            }
            // 2. Explicit tab_order / orderIndex ASC
            val ordA = tabOrderIndex[a.deviceId] ?: a.orderIndex ?: Int.MAX_VALUE
            val ordB = tabOrderIndex[b.deviceId] ?: b.orderIndex ?: Int.MAX_VALUE
            if (ordA != ordB) return@Comparator ordA.compareTo(ordB)
            // 3. Local device (isSelf) first
            if (a.isSelf != b.isSelf) return@Comparator if (a.isSelf) -1 else 1
            // 4. Personal devices before synthesized zero-score team devices unless scored higher
            val scoreCmp = b.score.compareTo(a.score)
            if (scoreCmp != 0) return@Comparator scoreCmp
            // 5. Most recent clip timestamp DESC
            val clipCmp = (b.lastClipMs ?: 0L).compareTo(a.lastClipMs ?: 0L)
            if (clipCmp != 0) return@Comparator clipCmp
            // 6. Online devices before offline
            if (a.online != b.online) return@Comparator if (a.online) -1 else 1
            // 7. Deterministic alphabetical tie-break
            a.effectiveLabel.lowercase(Locale.ROOT).compareTo(b.effectiveLabel.lowercase(Locale.ROOT))
        }

    /** Builds the canonical visible, hidden, zero-clip, and archived device tab lists respecting Spaces & prefs. */
    fun buildOrderedDeviceTabs(
        state: ShelfStateResponse,
        teams: List<ShelfTeamCircle>
    ): ShelfResolvedTabs {
        val prefsByDevice = state.prefs.devicePrefs.associateBy { it.deviceId }
        val hiddenSet = state.prefs.hiddenDeviceIds.toSet()
        val orderMap = state.prefs.tabOrder.withIndex().associate { (idx, id) -> id to idx }
        val comparator = canonicalTabComparator(orderMap)

        val scopedPersonal = state.devices
            .map { dev ->
                val resolvedRole = state.spaces.deviceRoles[dev.deviceId] ?: dev.spaceRole
                applyPrefsToDevice(dev.copy(spaceRole = resolvedRole), prefsByDevice[dev.deviceId], hiddenSet, orderMap)
            }
            .filter { deviceAllowedInSpace(it.spaceRole, state.spaces) }
        val scopedZeroClip = state.zeroClipDevices
            .map { dev ->
                val resolvedRole = state.spaces.deviceRoles[dev.deviceId] ?: dev.spaceRole
                applyPrefsToDevice(dev.copy(spaceRole = resolvedRole), prefsByDevice[dev.deviceId], hiddenSet, orderMap)
            }
            .filter { deviceAllowedInSpace(it.spaceRole, state.spaces) }
            .sortedWith(comparator)
        val scopedArchived = state.archivedDevices
            .map { dev ->
                val resolvedRole = state.spaces.deviceRoles[dev.deviceId] ?: dev.spaceRole
                applyPrefsToDevice(dev.copy(spaceRole = resolvedRole), prefsByDevice[dev.deviceId], hiddenSet, orderMap)
            }
            .filter { deviceAllowedInSpace(it.spaceRole, state.spaces) }
        val mergedTeam = mergeTeamDevices(state, teams)

        val activePool = (scopedPersonal + mergedTeam).sortedWith(comparator)
        val visible = activePool.filter { !it.isHidden }
        val hidden = activePool.filter { it.isHidden }

        val configurable = buildList {
            val seen = mutableSetOf<String>()
            for (tab in activePool) {
                if (seen.add(tab.deviceId)) add(tab)
            }
            for (tab in scopedZeroClip) {
                if (seen.add(tab.deviceId)) add(tab)
            }
        }
        val byId = LinkedHashMap<String, ShelfDeviceTab>()
        for (tab in activePool) byId[tab.deviceId] = tab
        for (tab in scopedZeroClip) byId.putIfAbsent(tab.deviceId, tab)
        for (tab in scopedArchived) byId.putIfAbsent(tab.deviceId, tab)

        // Per contract addendum #10: quarantined Team Inbox remains accessible & isolated in Personal space too.
        val showTeamInbox = state.activeTeamCirclesCount > 0 ||
            state.unreadTeamInboxCount > 0 ||
            teams.isNotEmpty() ||
            state.teamDevices.isNotEmpty()

        return ShelfResolvedTabs(
            visibleTabs = visible,
            hiddenTabs = hidden,
            zeroClipTabs = scopedZeroClip,
            archivedTabs = scopedArchived,
            allConfigurableTabs = configurable,
            byId = byId,
            showTeamInboxTab = showTeamInbox
        )
    }

    /**
     * Resolves the space scope sent to `shelf.query` / `shelf.hits` from authoritative backend
     * Spaces state:
     * - Returns `null` when Spaces is disabled.
     * - Clamps strictly to [ShelfSpaceScope.WORK] when Work Safe is active.
     * - Never requests a broader scope than [spaces.activeScope] when Spaces is enabled.
     */
    fun resolveEffectiveSpaceScope(
        spaces: ShelfSpacesInfo,
        requested: ShelfSpaceScope? = null
    ): ShelfSpaceScope? {
        if (!spaces.enabled) return null
        if (spaces.workSafe) return ShelfSpaceScope.WORK
        return when (spaces.activeScope) {
            ShelfSpaceScope.WORK -> ShelfSpaceScope.WORK
            ShelfSpaceScope.PERSONAL -> ShelfSpaceScope.PERSONAL
            ShelfSpaceScope.BOTH -> requested ?: spaces.effectiveScope
        }
    }

    /** Client-side Spaces visibility defense-in-depth matching desktop & Rust guards. */
    fun enforceSpacesVisibility(
        clips: List<ShelfClip>,
        spaces: ShelfSpacesInfo,
        nowMs: Long = System.currentTimeMillis()
    ): List<ShelfClip> {
        if (!spaces.enabled) return clips
        return clips.filter { it.isVisibleInSpaces(spaces, nowMs) }
    }
}

// =============================================================================
// 3. Pure Testable Controller & Immutable UI State
// =============================================================================

internal data class QuickShelfUiState(
    val isInitialLoading: Boolean = true,
    val isRefreshing: Boolean = false,
    val errorMessage: String? = null,
    val state: ShelfStateResponse? = null,
    val teams: List<ShelfTeamCircle> = emptyList(),
    val resolvedTabs: ShelfResolvedTabs = ShelfResolvedTabs(),
    val activeTab: String = TAB_ALL,
    val ephemeralTabId: String? = null,
    val query: String = "",
    val typeFilter: ShelfTypeFilter = ShelfTypeFilter.ALL,
    val pinnedOnly: Boolean = false,
    val sortOrder: String = "chronological",
    val spaceScopeOverride: ShelfSpaceScope? = null,
    val queryResult: ShelfQueryResponse? = null,
    val hitCountsByDevice: Map<String, Int> = emptyMap(),
    val remoteHits: List<ShelfDeviceHitCount> = emptyList(),
    val remoteHitTotal: Int = 0,
    val selectedClipIds: List<String> = emptyList(),
    val revealedTeamItemIds: Set<String> = emptySet(),
    val lastDeletedClipIds: List<String> = emptyList(),
    val busyClipIds: Set<String> = emptySet()
) {
    val spaces: ShelfSpacesInfo get() = state?.spaces ?: ShelfSpacesInfo()
    val prefs: ShelfPrefs get() = state?.prefs ?: ShelfPrefs()
    val activeDeviceTab: ShelfDeviceTab?
        get() = if (activeTab != TAB_ALL && activeTab != TAB_PINNED && activeTab != TAB_TEAM) {
            resolvedTabs.byId[activeTab]
        } else {
            null
        }
    val isTeamView: Boolean
        get() = activeTab == TAB_TEAM || activeDeviceTab?.tabKind == ShelfTabKind.TEAM
    val isPersonalDeviceTab: Boolean
        get() = activeDeviceTab?.tabKind == ShelfTabKind.PERSONAL
    fun visibleClipsAt(nowMs: Long): List<ShelfClip> =
        QuickShelfCodec.enforceSpacesVisibility(queryResult?.items.orEmpty(), spaces, nowMs)

    val visibleClips: List<ShelfClip>
        get() = visibleClipsAt(System.currentTimeMillis())

    val visibleTeamItems: List<ShelfTeamInboxItem>
        get() = queryResult?.teamItems.orEmpty().filter { !it.isDismissed }

    val effectiveSpaceScope: ShelfSpaceScope?
        get() = QuickShelfCodec.resolveEffectiveSpaceScope(spaces, spaceScopeOverride)
}

internal class QuickShelfController(
    private val transport: ShelfWorkspaceTransport = BridgeShelfWorkspaceTransport,
    private val clipboardWriter: (text: String, html: String?, sensitive: Boolean) -> Unit = { _, _, _ -> },
    private val onFeedback: (message: String, isError: Boolean) -> Unit = { _, _ -> },
    private val nowMsProvider: () -> Long = System::currentTimeMillis
) {
    private val _uiState = MutableStateFlow(QuickShelfUiState())
    val uiState: StateFlow<QuickShelfUiState> = _uiState.asStateFlow()

    private var appliedInitialDefaultTab = false
    private val externalRefreshMutex = Mutex()
    private val stateVersionLock = Any()
    private var hasObservedStateVersionBaseline = false
    private var lastObservedStateVersion: Long = 0L
    private var inFlightStateVersion: Long = Long.MIN_VALUE
    private var pendingStateVersion: Long? = null
    private val stateSeq = AtomicLong(0L)
    private val querySeq = AtomicLong(0L)

    suspend fun loadInitial(
        applyDefaultTab: Boolean = true,
        initialStateVersion: Long? = null
    ) {
        if (initialStateVersion != null) {
            synchronized(stateVersionLock) {
                if (!hasObservedStateVersionBaseline || initialStateVersion > lastObservedStateVersion) {
                    lastObservedStateVersion = initialStateVersion
                }
                hasObservedStateVersionBaseline = true
            }
        }
        val myStateSeq = stateSeq.incrementAndGet()
        _uiState.update { it.copy(isInitialLoading = it.state == null, isRefreshing = true, errorMessage = null) }
        val stateResult = fetchStateAndTeams()
        if (myStateSeq != stateSeq.get()) return
        if (stateResult.isFailure) {
            val msg = stateResult.exceptionOrNull()?.message?.takeIf { it.isNotBlank() }
                ?: "Couldn't load Quick Shelf"
            _uiState.update { it.copy(isInitialLoading = false, isRefreshing = false, errorMessage = msg) }
            return
        }
        val (loadedState, loadedTeams) = stateResult.getOrThrow()
        val resolved = QuickShelfCodec.buildOrderedDeviceTabs(loadedState, loadedTeams)
        val initialTab = resolveActiveTabAfterState(
            currentTab = _uiState.value.activeTab,
            ephemeralTabId = _uiState.value.ephemeralTabId,
            prefs = loadedState.prefs,
            resolved = resolved,
            applyDefault = applyDefaultTab && !appliedInitialDefaultTab
        )
        appliedInitialDefaultTab = true
        _uiState.update {
            it.copy(
                state = loadedState,
                teams = loadedTeams,
                resolvedTabs = resolved,
                activeTab = initialTab,
                ephemeralTabId = it.ephemeralTabId?.takeIf { id -> id == initialTab },
                spaceScopeOverride = null,
                errorMessage = null
            )
        }
        runQueryInternal(resetList = true)
    }

    suspend fun refresh(includeState: Boolean = true) {
        _uiState.update { it.copy(isRefreshing = true, errorMessage = null) }
        if (includeState) {
            val myStateSeq = stateSeq.incrementAndGet()
            val stateResult = fetchStateAndTeams()
            if (myStateSeq != stateSeq.get()) return
            if (stateResult.isFailure) {
                val msg = stateResult.exceptionOrNull()?.message?.takeIf { it.isNotBlank() }
                    ?: "Couldn't refresh Quick Shelf"
                _uiState.update { it.copy(isInitialLoading = false, isRefreshing = false, errorMessage = msg) }
                return
            }
            val (loadedState, loadedTeams) = stateResult.getOrThrow()
            val resolved = QuickShelfCodec.buildOrderedDeviceTabs(loadedState, loadedTeams)
            val nextTab = resolveActiveTabAfterState(
                currentTab = _uiState.value.activeTab,
                ephemeralTabId = _uiState.value.ephemeralTabId,
                prefs = loadedState.prefs,
                resolved = resolved,
                applyDefault = false
            )
            _uiState.update { current ->
                val spaceChanged = current.state?.spaces?.enabled != loadedState.spaces.enabled ||
                    current.state?.spaces?.effectiveScope != loadedState.spaces.effectiveScope ||
                    current.state?.spaces?.workSafe != loadedState.spaces.workSafe
                val tabChanged = current.activeTab != nextTab
                current.copy(
                    state = loadedState,
                    teams = loadedTeams,
                    resolvedTabs = resolved,
                    activeTab = nextTab,
                    ephemeralTabId = current.ephemeralTabId?.takeIf { id -> id == nextTab },
                    spaceScopeOverride = null,
                    selectedClipIds = if (tabChanged || spaceChanged || loadedState.spaces.workSafe) {
                        emptyList()
                    } else {
                        current.selectedClipIds
                    }
                )
            }
        }
        runQueryInternal(resetList = true)
    }

    /**
     * Observes external `UniSyncBridge.stateVersion` bumps (Spaces changes, `backup.restore`,
     * inbox mutations). The first collected emission seeds the baseline without duplicating
     * initial load, while bumps arriving after (or during) initial load trigger a coalesced
     * refresh of `shelf.state`, `teams.list`, and the current tab query.
     */
    suspend fun observeStateVersion(stateVersionFlow: StateFlow<Long>) {
        stateVersionFlow.collect { version ->
            val shouldSkipInitial = synchronized(stateVersionLock) {
                if (!hasObservedStateVersionBaseline) {
                    hasObservedStateVersionBaseline = true
                    lastObservedStateVersion = version
                    true
                } else {
                    false
                }
            }
            if (!shouldSkipInitial) {
                onExternalStateVersionChanged(version)
            }
        }
    }

    /**
     * Handles an external `stateVersion` bump by refreshing `shelf.state`, `teams.list`, and the
     * active tab query (falling back cleanly to [TAB_ALL] if the active tab is no longer visible).
     * Duplicate or stale versions are ignored, and rapid consecutive bumps coalesce cleanly onto
     * the latest state without looping.
     *
     * @return `true` if a refresh was executed, `false` if ignored or coalesced.
     */
    suspend fun onExternalStateVersionChanged(version: Long): Boolean {
        synchronized(stateVersionLock) {
            val floor = maxOf(
                lastObservedStateVersion,
                inFlightStateVersion,
                pendingStateVersion ?: Long.MIN_VALUE
            )
            if (version <= floor) {
                return false
            }
            pendingStateVersion = version
            hasObservedStateVersionBaseline = true
        }
        return externalRefreshMutex.withLock {
            var refreshed = false
            while (true) {
                val targetVersion = synchronized(stateVersionLock) {
                    val pending = pendingStateVersion
                    if (pending == null || pending <= lastObservedStateVersion) {
                        pendingStateVersion = null
                        null
                    } else {
                        pendingStateVersion = null
                        inFlightStateVersion = pending
                        pending
                    }
                } ?: break
                try {
                    if (!appliedInitialDefaultTab) {
                        loadInitial(applyDefaultTab = true)
                    } else {
                        refresh(includeState = true)
                    }
                    synchronized(stateVersionLock) {
                        if (targetVersion > lastObservedStateVersion) {
                            lastObservedStateVersion = targetVersion
                        }
                        inFlightStateVersion = Long.MIN_VALUE
                    }
                    refreshed = true
                } catch (c: CancellationException) {
                    synchronized(stateVersionLock) {
                        inFlightStateVersion = Long.MIN_VALUE
                        val existing = pendingStateVersion
                        if (existing == null || targetVersion > existing) {
                            pendingStateVersion = targetVersion
                        }
                    }
                    throw c
                }
            }
            refreshed
        }
    }

    fun updateQueryDraft(nextQuery: String) {
        _uiState.update { it.copy(query = nextQuery) }
    }

    suspend fun submitQuery() {
        runQueryInternal(resetList = true)
    }

    suspend fun selectTab(tab: String, ephemeral: Boolean = false) {
        val normalized = when (tab.trim().lowercase(Locale.ROOT)) {
            TAB_ALL -> TAB_ALL
            TAB_PINNED -> TAB_PINNED
            TAB_TEAM -> TAB_TEAM
            else -> shelfNormalizeHexId(tab)
        }
        val prevIsTeam = _uiState.value.isTeamView
        _uiState.update { current ->
            val nextIsTeam = normalized == TAB_TEAM ||
                current.resolvedTabs.byId[normalized]?.tabKind == ShelfTabKind.TEAM
            current.copy(
                activeTab = normalized,
                ephemeralTabId = if (ephemeral && normalized !in setOf(TAB_ALL, TAB_PINNED, TAB_TEAM)) {
                    normalized
                } else {
                    null
                },
                selectedClipIds = if (prevIsTeam != nextIsTeam) emptyList() else current.selectedClipIds
            )
        }
        runQueryInternal(resetList = true)
    }

    suspend fun setTypeFilter(filter: ShelfTypeFilter) {
        _uiState.update { it.copy(typeFilter = filter) }
        runQueryInternal(resetList = true)
    }

    suspend fun togglePinnedOnly() {
        _uiState.update { it.copy(pinnedOnly = !it.pinnedOnly) }
        runQueryInternal(resetList = true)
    }

    suspend fun resetFilters() {
        _uiState.update {
            it.copy(
                query = "",
                typeFilter = ShelfTypeFilter.ALL,
                pinnedOnly = false
            )
        }
        runQueryInternal(resetList = true)
    }

    suspend fun refreshHits(): ShelfHitsResponse? {
        val snap = _uiState.value
        val excludeId = if (snap.isPersonalDeviceTab) snap.activeTab else null
        val args = QuickShelfCodec.encodeHitsArgs(
            query = snap.query,
            spaceScope = snap.effectiveSpaceScope,
            typeFilter = snap.typeFilter,
            excludeDeviceId = excludeId
        )
        val res = runSuspendCatching {
            QuickShelfCodec.parseHitsResponse(transport.request("shelf.hits", args))
        }
        val hitsResp = res.getOrNull() ?: return null
        _uiState.update { current ->
            val byDevice = current.hitCountsByDevice.toMutableMap()
            hitsResp.hits.forEach { byDevice[it.deviceId] = it.hitCount }
            val remote = if (excludeId != null) {
                hitsResp.hits.filter { it.deviceId != excludeId && it.hitCount > 0 }
            } else {
                current.remoteHits
            }
            current.copy(
                hitCountsByDevice = byDevice,
                remoteHits = remote,
                remoteHitTotal = if (excludeId != null) remote.sumOf { it.hitCount } else current.remoteHitTotal
            )
        }
        return hitsResp
    }

    suspend fun loadMore() {
        val current = _uiState.value
        val qr = current.queryResult ?: return
        val cursor = qr.nextCursor ?: return
        if (!qr.hasMore || current.isRefreshing) return
        _uiState.update { it.copy(isRefreshing = true) }
        runQueryInternal(resetList = false, cursor = cursor)
    }

    fun toggleSelectClip(clipId: String) {
        _uiState.update { current ->
            val next = if (clipId in current.selectedClipIds) {
                current.selectedClipIds.filterNot { it == clipId }
            } else if (current.visibleClipsAt(nowMsProvider()).any { it.id == clipId }) {
                current.selectedClipIds + clipId
            } else {
                current.selectedClipIds
            }
            current.copy(selectedClipIds = next)
        }
    }

    fun clearSelection() {
        _uiState.update { it.copy(selectedClipIds = emptyList()) }
    }

    fun toggleRevealTeamItem(teamItemId: String) {
        _uiState.update { current ->
            val next = if (teamItemId in current.revealedTeamItemIds) {
                current.revealedTeamItemIds - teamItemId
            } else {
                current.revealedTeamItemIds + teamItemId
            }
            current.copy(revealedTeamItemIds = next)
        }
    }

    suspend fun togglePinClip(clip: ShelfClip): ShelfPinResponse? {
        if (isBlockedByWorkSafe(clip)) {
            onFeedback("Work Safe is ON · Personal Space locked", true)
            return null
        }
        val targetPinned = !clip.isPinned
        val res = runSuspendCatching {
            QuickShelfCodec.parsePinResponse(
                transport.request(
                    "shelf.clip.pin",
                    QuickShelfCodec.encodePinArgs(itemId = clip.id, pinned = targetPinned)
                )
            )
        }
        return res.fold(
            onSuccess = { pinResp ->
                onFeedback(if (pinResp.pinned) "Clip pinned" else "Clip unpinned", false)
                refresh(includeState = true)
                pinResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't update pin", true)
                null
            }
        )
    }

    suspend fun batchPinClips(itemIds: List<String>, pinned: Boolean): ShelfPinResponse? {
        val allowedIds = filterActionableClipIds(itemIds)
        if (allowedIds.isEmpty()) return null
        val res = runSuspendCatching {
            QuickShelfCodec.parsePinResponse(
                transport.request(
                    "shelf.clip.pin",
                    QuickShelfCodec.encodePinArgs(itemIds = allowedIds, pinned = pinned)
                )
            )
        }
        return res.fold(
            onSuccess = { pinResp ->
                onFeedback(
                    if (pinned) "Pinned ${pinResp.changedCount} clip(s)" else "Unpinned ${pinResp.changedCount} clip(s)",
                    false
                )
                clearSelection()
                refresh(includeState = true)
                pinResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't update pins", true)
                null
            }
        )
    }

    suspend fun copyClip(
        clip: ShelfClip,
        mode: ShelfCopyMode = ShelfCopyMode.DEFAULT,
        burnOtp: Boolean = false
    ): ShelfCopyResponse? {
        if (isBlockedByWorkSafe(clip)) {
            onFeedback("Work Safe is ON · Personal Space locked", true)
            return null
        }
        val spaces = _uiState.value.spaces
        if (spaces.enabled && !clip.isVisibleInSpaces(spaces, nowMsProvider())) {
            onFeedback("Clip is outside the active Space", true)
            return null
        }
        setBusy(clip.id, true)
        val res = runSuspendCatching {
            QuickShelfCodec.parseCopyResponse(
                transport.request(
                    "shelf.clip.copy",
                    QuickShelfCodec.encodeCopyArgs(
                        itemId = clip.id,
                        mode = mode,
                        promote = true,
                        burnOtp = burnOtp
                    )
                )
            )
        }
        setBusy(clip.id, false)
        return res.fold(
            onSuccess = { copyResp ->
                val writeOk = runCatching {
                    clipboardWriter(copyResp.text, copyResp.html, copyResp.sensitive)
                }.isSuccess
                if (writeOk) {
                    val label = when {
                        copyResp.burned -> "Code copied & burned"
                        mode == ShelfCopyMode.DEFAULT -> "Copied"
                        mode == ShelfCopyMode.PLAIN -> "Copied as plain text"
                        mode == ShelfCopyMode.CLEAN_URL -> "Clean URL copied"
                        mode == ShelfCopyMode.MARKDOWN_LINK -> "Markdown link copied"
                        mode == ShelfCopyMode.CODE_FENCE -> "Markdown fence copied"
                        mode == ShelfCopyMode.JSON_PRETTY -> "Pretty JSON copied"
                        mode == ShelfCopyMode.JSON_MINIFY -> "Minified JSON copied"
                        mode == ShelfCopyMode.OCR -> "OCR text copied"
                        mode == ShelfCopyMode.COLOR_HEX -> "HEX color copied"
                        mode == ShelfCopyMode.COLOR_RGB -> "RGB color copied"
                        mode == ShelfCopyMode.COLOR_OKLCH -> "OKLCH color copied"
                        mode == ShelfCopyMode.COLOR_CSS -> "CSS variable copied"
                        else -> "Copied"
                    }
                    onFeedback(label, false)
                    if (copyResp.promoted || copyResp.burned) {
                        refresh(includeState = copyResp.burned)
                    }
                } else {
                    onFeedback("Couldn't write to clipboard", true)
                }
                copyResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't copy clip", true)
                null
            }
        )
    }

    suspend fun copyTeamItem(
        item: ShelfTeamInboxItem,
        mode: ShelfCopyMode = ShelfCopyMode.DEFAULT
    ): ShelfCopyResponse? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseCopyResponse(
                transport.request(
                    "shelf.clip.copy",
                    QuickShelfCodec.encodeCopyArgs(
                        teamItemId = item.teamItemId,
                        mode = mode,
                        promote = false
                    )
                )
            )
        }
        return res.fold(
            onSuccess = { copyResp ->
                val writeOk = runCatching {
                    clipboardWriter(copyResp.text, copyResp.html, copyResp.sensitive || item.markedSensitive)
                }.isSuccess
                if (writeOk) {
                    onFeedback("Copied (Team Inbox isolated)", false)
                } else {
                    onFeedback("Couldn't copy team clip", true)
                }
                copyResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't copy team clip", true)
                null
            }
        )
    }

    suspend fun deleteClips(itemIds: List<String>, localOnly: Boolean = false): ShelfActionResponse? {
        val allowedIds = filterActionableClipIds(itemIds)
        if (allowedIds.isEmpty()) return null
        val res = runSuspendCatching {
            val args = if (allowedIds.size == 1) {
                QuickShelfCodec.encodeActionArgs("delete", itemId = allowedIds.first(), localOnly = localOnly)
            } else {
                QuickShelfCodec.encodeActionArgs("delete", itemIds = allowedIds, localOnly = localOnly)
            }
            QuickShelfCodec.parseActionResponse(transport.request("shelf.clip.action", args))
        }
        return res.fold(
            onSuccess = { actionResp ->
                _uiState.update { current ->
                    current.copy(
                        selectedClipIds = current.selectedClipIds.filterNot { it in allowedIds },
                        lastDeletedClipIds = actionResp.itemIds.ifEmpty { allowedIds }
                    )
                }
                onFeedback(
                    if (allowedIds.size == 1) "Clip removed" else "${allowedIds.size} clips removed",
                    false
                )
                refresh(includeState = true)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't remove clip", true)
                null
            }
        )
    }

    suspend fun restoreDeletedClips(): ShelfActionResponse? {
        val ids = _uiState.value.lastDeletedClipIds
        if (ids.isEmpty()) return null
        val res = runSuspendCatching {
            val args = if (ids.size == 1) {
                QuickShelfCodec.encodeActionArgs("restore", itemId = ids.first())
            } else {
                QuickShelfCodec.encodeActionArgs("restore", itemIds = ids)
            }
            QuickShelfCodec.parseActionResponse(transport.request("shelf.clip.action", args))
        }
        return res.fold(
            onSuccess = { actionResp ->
                _uiState.update { it.copy(lastDeletedClipIds = emptyList()) }
                onFeedback("Restored ${actionResp.affectedCount.coerceAtLeast(1)} clip(s)", false)
                refresh(includeState = true)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't restore clip", true)
                null
            }
        )
    }

    suspend fun moveClipSpace(itemIds: List<String>, targetSpace: ShelfSpaceId): ShelfActionResponse? {
        if (itemIds.isEmpty()) return null
        if (_uiState.value.spaces.enabled && _uiState.value.spaces.workSafe && targetSpace == ShelfSpaceId.PERSONAL) {
            onFeedback("Work Safe is ON · Personal Space locked", true)
            return null
        }
        val allowedIds = filterActionableClipIds(itemIds)
        if (allowedIds.isEmpty()) return null
        val res = runSuspendCatching {
            val args = if (allowedIds.size == 1) {
                QuickShelfCodec.encodeActionArgs("move_space", itemId = allowedIds.first(), spaceId = targetSpace)
            } else {
                QuickShelfCodec.encodeActionArgs("move_space", itemIds = allowedIds, spaceId = targetSpace)
            }
            QuickShelfCodec.parseActionResponse(transport.request("shelf.clip.action", args))
        }
        return res.fold(
            onSuccess = { actionResp ->
                onFeedback("Moved to ${targetSpace.label} Space", false)
                clearSelection()
                refresh(includeState = true)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't move clip", true)
                null
            }
        )
    }

    suspend fun bridgeClipOnce(
        itemId: String,
        targetSpace: ShelfSpaceId,
        ttlSecs: Long = 900L
    ): ShelfActionResponse? {
        if (_uiState.value.spaces.enabled && _uiState.value.spaces.workSafe) {
            onFeedback("Work Safe is ON · Bridging locked", true)
            return null
        }
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs(
                        action = "bridge_space",
                        itemId = itemId,
                        spaceId = targetSpace,
                        ttlSecs = ttlSecs
                    )
                )
            )
        }
        return res.fold(
            onSuccess = { actionResp ->
                val mins = (ttlSecs / 60L).coerceAtLeast(1L)
                onFeedback("Bridged to ${targetSpace.label} (${mins}m)", false)
                refresh(includeState = true)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't bridge clip", true)
                null
            }
        )
    }

    suspend fun syncClipsToPeer(itemIds: List<String>, peerDeviceId: String, peerName: String): ShelfActionResponse? {
        val allowedIds = filterActionableClipIds(itemIds)
        if (allowedIds.isEmpty()) return null
        val res = runSuspendCatching {
            val args = if (allowedIds.size == 1) {
                QuickShelfCodec.encodeActionArgs("sync_to_peer", itemId = allowedIds.first(), peerDeviceId = peerDeviceId)
            } else {
                QuickShelfCodec.encodeActionArgs("sync_to_peer", itemIds = allowedIds, peerDeviceId = peerDeviceId)
            }
            QuickShelfCodec.parseActionResponse(transport.request("shelf.clip.action", args))
        }
        return res.fold(
            onSuccess = { actionResp ->
                val confirmed = actionResp.confirmedCount ?: actionResp.affectedCount
                onFeedback("Sent to $peerName · $confirmed confirmed", false)
                clearSelection()
                refresh(includeState = false)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't send to $peerName", true)
                null
            }
        )
    }

    suspend fun keepClipOffline(itemId: String): ShelfActionResponse? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs("keep_offline", itemId = itemId)
                )
            )
        }
        return res.fold(
            onSuccess = { actionResp ->
                onFeedback("Kept offline on this device", false)
                refresh(includeState = false)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't keep clip offline", true)
                null
            }
        )
    }

    suspend fun burnOtp(itemId: String): ShelfActionResponse? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs("burn_otp", itemId = itemId)
                )
            )
        }
        return res.fold(
            onSuccess = { actionResp ->
                onFeedback("Verification code burned", false)
                refresh(includeState = true)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't burn verification code", true)
                null
            }
        )
    }

    suspend fun dismissOtp(itemId: String, suppressSender: Boolean = true): ShelfActionResponse? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs("dismiss_otp", itemId = itemId, suppressSender = suppressSender)
                )
            )
        }
        return res.fold(
            onSuccess = { actionResp ->
                onFeedback(if (suppressSender) "Dismissed · sender muted" else "Marked as not an OTP", false)
                refresh(includeState = true)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't dismiss verification code", true)
                null
            }
        )
    }

    suspend fun editClipText(itemId: String, text: String, html: String? = null): ShelfActionResponse? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs("edit_text", itemId = itemId, text = text, html = html)
                )
            )
        }
        return res.fold(
            onSuccess = { actionResp ->
                onFeedback("Clip updated", false)
                refresh(includeState = false)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't save edit", true)
                null
            }
        )
    }

    suspend fun setClipTags(itemId: String, tags: List<String>): ShelfActionResponse? {
        val clean = tags.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs("set_tags", itemId = itemId, tags = clean)
                )
            )
        }
        return res.fold(
            onSuccess = { actionResp ->
                onFeedback("Tags updated", false)
                refresh(includeState = false)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't update tags", true)
                null
            }
        )
    }

    suspend fun promoteTeamItem(item: ShelfTeamInboxItem): ShelfActionResponse? {
        val spaces = _uiState.value.spaces
        // Per contract addendum #10: under work_safe, never pass "personal"; default to "work".
        val targetSpace: ShelfSpaceId? = when {
            !spaces.enabled -> null
            spaces.workSafe -> ShelfSpaceId.WORK
            spaces.effectiveScope == ShelfSpaceScope.WORK -> ShelfSpaceId.WORK
            else -> ShelfSpaceId.PERSONAL
        }
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs(
                        action = "promote_team_item",
                        teamItemId = item.teamItemId,
                        spaceId = targetSpace
                    )
                )
            )
        }
        return res.fold(
            onSuccess = { actionResp ->
                onFeedback("Saved to My Clips", false)
                refresh(includeState = true)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't save team clip", true)
                null
            }
        )
    }

    suspend fun dismissTeamItem(item: ShelfTeamInboxItem): ShelfActionResponse? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs("dismiss_team_item", teamItemId = item.teamItemId)
                )
            )
        }
        return res.fold(
            onSuccess = { actionResp ->
                onFeedback("Dismissed from Team Inbox", false)
                refresh(includeState = true)
                actionResp
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't dismiss team clip", true)
                null
            }
        )
    }

    suspend fun markTeamItemRead(item: ShelfTeamInboxItem): ShelfActionResponse? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseActionResponse(
                transport.request(
                    "shelf.clip.action",
                    QuickShelfCodec.encodeActionArgs("mark_team_read", teamItemId = item.teamItemId)
                )
            )
        }
        return res.getOrNull()?.also { refresh(includeState = true) }
    }

    // ---- Tab Preferences ----

    suspend fun getTabPreferences(): ShelfPrefs? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseShelfPrefs(transport.request("shelf.prefs.get", JSONObject()))
        }
        return res.getOrNull()?.also { applyUpdatedPrefs(it) }
    }

    suspend fun updateDevicePref(patch: ShelfDevicePrefPatch): ShelfPrefs? {
        val res = runSuspendCatching {
            val resp = transport.request("shelf.prefs.set_device", QuickShelfCodec.encodeSetDevicePrefArgs(patch))
            QuickShelfCodec.parseShelfPrefs(resp.optJSONObject("prefs"))
        }
        return res.fold(
            onSuccess = { updated ->
                applyUpdatedPrefs(updated)
                refresh(includeState = true)
                updated
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't update tab preference", true)
                null
            }
        )
    }

    suspend fun saveTabPreferences(
        defaultTab: String? = null,
        tabOrder: List<String>? = null,
        hiddenDeviceIds: List<String>? = null,
        devicePrefs: List<ShelfDeviceTabPrefItem>? = null
    ): ShelfPrefs? {
        val res = runSuspendCatching {
            val resp = transport.request(
                "shelf.prefs.save",
                QuickShelfCodec.encodeSavePrefsArgs(
                    defaultTab = defaultTab,
                    tabOrder = tabOrder,
                    hiddenDeviceIds = hiddenDeviceIds,
                    devicePrefs = devicePrefs
                )
            )
            QuickShelfCodec.parseShelfPrefs(resp.optJSONObject("prefs"))
        }
        return res.fold(
            onSuccess = { updated ->
                applyUpdatedPrefs(updated)
                onFeedback("Tab preferences saved", false)
                refresh(includeState = true)
                updated
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't save tab preferences", true)
                null
            }
        )
    }

    suspend fun moveDeviceTab(deviceId: String, delta: Int): ShelfPrefs? {
        val configurable = _uiState.value.resolvedTabs.allConfigurableTabs
        val ids = configurable.map { it.deviceId }.toMutableList()
        val idx = ids.indexOf(shelfNormalizeHexId(deviceId))
        if (idx < 0) return null
        val target = (idx + delta).coerceIn(0, ids.lastIndex)
        if (target == idx) return _uiState.value.prefs
        val moved = ids.removeAt(idx)
        ids.add(target, moved)
        return saveTabPreferences(tabOrder = ids)
    }

    suspend fun resetTabPreferences(deviceId: String? = null): ShelfPrefs? {
        val res = runSuspendCatching {
            val resp = transport.request("shelf.prefs.reset", QuickShelfCodec.encodeResetPrefsArgs(deviceId))
            QuickShelfCodec.parseShelfPrefs(resp.optJSONObject("prefs"))
        }
        return res.fold(
            onSuccess = { updated ->
                applyUpdatedPrefs(updated)
                if (deviceId == null) {
                    _uiState.update { it.copy(activeTab = TAB_ALL, ephemeralTabId = null) }
                    onFeedback("Tab preferences reset", false)
                } else {
                    onFeedback("Device tab reset", false)
                }
                refresh(includeState = true)
                updated
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't reset tab preferences", true)
                null
            }
        )
    }

    // ---- Spaces Scope & Visibility ----

    suspend fun refreshSpaces(): ShelfSpacesInfo? {
        val res = runSuspendCatching {
            QuickShelfCodec.parseSpacesInfo(transport.request("shelf.spaces.get", JSONObject()))
        }
        return res.getOrNull()?.also { updatedSpaces ->
            _uiState.update { current ->
                val nextState = current.state?.copy(spaces = updatedSpaces) ?: return@update current
                val nextResolved = QuickShelfCodec.buildOrderedDeviceTabs(nextState, current.teams)
                val nextTab = resolveActiveTabAfterState(
                    currentTab = current.activeTab,
                    ephemeralTabId = current.ephemeralTabId,
                    prefs = nextState.prefs,
                    resolved = nextResolved,
                    applyDefault = false
                )
                val spaceChanged = current.spaces.enabled != updatedSpaces.enabled ||
                    current.spaces.effectiveScope != updatedSpaces.effectiveScope ||
                    current.spaces.workSafe != updatedSpaces.workSafe
                current.copy(
                    state = nextState,
                    resolvedTabs = nextResolved,
                    activeTab = nextTab,
                    ephemeralTabId = current.ephemeralTabId?.takeIf { id -> id == nextTab },
                    spaceScopeOverride = null,
                    selectedClipIds = if (updatedSpaces.workSafe || nextTab != current.activeTab || spaceChanged) {
                        emptyList()
                    } else {
                        current.selectedClipIds
                    }
                )
            }
        }
    }

    suspend fun setSpaces(
        enabled: Boolean? = null,
        workSafe: Boolean? = null,
        activeScope: ShelfSpaceScope? = null,
        autoDetectAppSpace: Boolean? = null,
        requireBiometricPersonalUnlock: Boolean? = null,
        deviceId: String? = null,
        deviceRole: ShelfDeviceSpaceRole? = null
    ): ShelfSpacesInfo? {
        val currentSpaces = _uiState.value.spaces
        val willBeWorkSafe = workSafe ?: currentSpaces.workSafe
        val willBeEnabled = enabled ?: currentSpaces.enabled
        if (willBeEnabled && willBeWorkSafe && activeScope != null && activeScope != ShelfSpaceScope.WORK) {
            onFeedback("Work Safe is ON · Unlock to view Personal Space", true)
            return null
        }
        val res = runSuspendCatching {
            val resp = transport.request(
                "shelf.spaces.set",
                QuickShelfCodec.encodeSpacesSetArgs(
                    enabled = enabled,
                    workSafe = workSafe,
                    activeScope = activeScope,
                    autoDetectAppSpace = autoDetectAppSpace,
                    requireBiometricPersonalUnlock = requireBiometricPersonalUnlock,
                    deviceId = deviceId,
                    deviceRole = deviceRole
                )
            )
            QuickShelfCodec.parseSpacesInfo(resp)
        }
        return res.fold(
            onSuccess = { updatedSpaces ->
                _uiState.update { current ->
                    val nextState = current.state?.copy(spaces = updatedSpaces)
                    val nextResolved = if (nextState != null) {
                        QuickShelfCodec.buildOrderedDeviceTabs(nextState, current.teams)
                    } else {
                        current.resolvedTabs
                    }
                    val nextTab = if (nextState != null) {
                        resolveActiveTabAfterState(
                            currentTab = current.activeTab,
                            ephemeralTabId = current.ephemeralTabId,
                            prefs = nextState.prefs,
                            resolved = nextResolved,
                            applyDefault = false
                        )
                    } else {
                        current.activeTab
                    }
                    current.copy(
                        state = nextState,
                        resolvedTabs = nextResolved,
                        activeTab = nextTab,
                        ephemeralTabId = current.ephemeralTabId?.takeIf { id -> id == nextTab },
                        spaceScopeOverride = null,
                        selectedClipIds = if (updatedSpaces.workSafe || nextTab != current.activeTab) {
                            emptyList()
                        } else {
                            current.selectedClipIds
                        }
                    )
                }
                refresh(includeState = true)
                updatedSpaces
            },
            onFailure = { err ->
                onFeedback(err.message ?: "Couldn't update Spaces settings", true)
                null
            }
        )
    }

    suspend fun cycleSpaceScope(): ShelfSpacesInfo? {
        val spaces = _uiState.value.spaces
        if (!spaces.enabled) return null
        if (spaces.workSafe) {
            onFeedback("Work Safe is ON · Personal Space locked", true)
            return null
        }
        val order = listOf(ShelfSpaceScope.WORK, ShelfSpaceScope.PERSONAL, ShelfSpaceScope.BOTH)
        val next = order[(order.indexOf(spaces.effectiveScope) + 1) % order.size]
        return setSpaces(activeScope = next)
    }

    // ---- Internals ----

    private suspend fun fetchStateAndTeams(): Result<Pair<ShelfStateResponse, List<ShelfTeamCircle>>> {
        val stateRes = runSuspendCatching {
            QuickShelfCodec.parseStateResponse(
                transport.request("shelf.state", QuickShelfCodec.encodeStateArgs(spaceScope = null))
            )
        }
        if (stateRes.isFailure) {
            return Result.failure(stateRes.exceptionOrNull() ?: IllegalStateException("shelf.state failed"))
        }
        val teams = runSuspendCatching {
            QuickShelfCodec.parseTeamsList(transport.request("teams.list", JSONObject()))
        }.getOrDefault(emptyList())
        return Result.success(stateRes.getOrThrow() to teams)
    }

    private suspend fun runQueryInternal(resetList: Boolean, cursor: String? = null) {
        val myQuerySeq = querySeq.incrementAndGet()
        val snap = _uiState.value
        val includeTeam = snap.isTeamView
        val args = QuickShelfCodec.encodeQueryArgs(
            tab = snap.activeTab,
            query = snap.query,
            typeFilter = snap.typeFilter,
            pinnedOnly = snap.pinnedOnly && snap.activeTab != TAB_PINNED && !snap.isTeamView,
            spaceScope = snap.effectiveSpaceScope,
            sortOrder = snap.sortOrder,
            limit = 80,
            cursor = cursor,
            includeHits = true,
            includeTeamInbox = includeTeam
        )
        val res = runSuspendCatching {
            QuickShelfCodec.parseQueryResponse(transport.request("shelf.query", args))
        }
        if (myQuerySeq != querySeq.get()) return
        res.fold(
            onSuccess = { loaded ->
                _uiState.update { current ->
                    val mergedItems = if (resetList || current.queryResult == null) {
                        loaded.items
                    } else {
                        val seen = current.queryResult.items.mapTo(HashSet()) { it.id }
                        current.queryResult.items + loaded.items.filter { seen.add(it.id) }
                    }
                    val mergedResult = loaded.copy(items = mergedItems)
                    val hitsMap = loaded.deviceHits.associate { it.deviceId to it.hitCount }
                    current.copy(
                        isInitialLoading = false,
                        isRefreshing = false,
                        errorMessage = null,
                        queryResult = mergedResult,
                        hitCountsByDevice = hitsMap,
                        remoteHits = loaded.remoteHits,
                        remoteHitTotal = loaded.remoteHitTotal
                    )
                }
            },
            onFailure = { err ->
                val msg = err.message?.takeIf { it.isNotBlank() } ?: "Couldn't load clips"
                _uiState.update {
                    it.copy(isInitialLoading = false, isRefreshing = false, errorMessage = msg)
                }
            }
        )
    }

    private fun applyUpdatedPrefs(updatedPrefs: ShelfPrefs) {
        _uiState.update { current ->
            val nextState = current.state?.copy(prefs = updatedPrefs) ?: return@update current
            val nextResolved = QuickShelfCodec.buildOrderedDeviceTabs(nextState, current.teams)
            val nextTab = resolveActiveTabAfterState(
                currentTab = current.activeTab,
                ephemeralTabId = current.ephemeralTabId,
                prefs = updatedPrefs,
                resolved = nextResolved,
                applyDefault = false
            )
            current.copy(
                state = nextState,
                resolvedTabs = nextResolved,
                activeTab = nextTab,
                ephemeralTabId = current.ephemeralTabId?.takeIf { id -> id == nextTab }
            )
        }
    }

    private fun resolveActiveTabAfterState(
        currentTab: String,
        ephemeralTabId: String?,
        prefs: ShelfPrefs,
        resolved: ShelfResolvedTabs,
        applyDefault: Boolean
    ): String {
        val candidate = if (applyDefault) prefs.defaultTab else currentTab
        return when (candidate) {
            TAB_ALL, TAB_PINNED -> candidate
            TAB_TEAM -> if (resolved.showTeamInboxTab) TAB_TEAM else TAB_ALL
            else -> {
                val isVisible = resolved.visibleTabs.any { it.deviceId == candidate }
                val isAllowedEphemeral = !applyDefault &&
                    ephemeralTabId == candidate &&
                    candidate in resolved.byId
                if (isVisible || isAllowedEphemeral) candidate else TAB_ALL
            }
        }
    }

    internal fun isBlockedByWorkSafe(clip: ShelfClip): Boolean {
        val spaces = _uiState.value.spaces
        return spaces.enabled && spaces.workSafe && !clip.isVisibleInWorkSafe()
    }

    private fun filterActionableClipIds(itemIds: List<String>): List<String> {
        if (itemIds.isEmpty()) return emptyList()
        val snap = _uiState.value
        val visibleIds = snap.visibleClipsAt(nowMsProvider()).mapTo(HashSet()) { it.id }
        val allowed = itemIds.filter { it in visibleIds }
        if (allowed.isEmpty() && snap.spaces.enabled && snap.spaces.workSafe) {
            onFeedback("Work Safe is ON · Personal Space locked", true)
        }
        return allowed
    }

    private fun setBusy(clipId: String, busy: Boolean) {
        _uiState.update { current ->
            current.copy(
                busyClipIds = if (busy) current.busyClipIds + clipId else current.busyClipIds - clipId
            )
        }
    }
}

// =============================================================================
// 4. Public Entry Point & Polished Material 3 Quick Shelf UI
// =============================================================================

/**
 * Desktop-parity Quick Shelf & Device Tabs screen (PRO-81).
 *
 * Root navigation provides outer title and back chrome; this composable renders scrollable
 * content directly using UniSync's Material 3 theme, palette, typography, and components.
 */
@Composable
fun QuickShelfScreen(
    actions: ClipActions,
    modifier: Modifier = Modifier
) {
    val context = LocalContext.current
    val controller = remember(context, actions) {
        QuickShelfController(
            transport = BridgeShelfWorkspaceTransport,
            clipboardWriter = { text, html, sensitive ->
                context.writeTextClip("UniSync", text, html, sensitive)
            },
            onFeedback = { message, isError ->
                if (isError) actions.rejectFeedback() else actions.confirmFeedback()
                actions.message(message)
            }
        )
    }
    QuickShelfContent(
        controller = controller,
        actions = actions,
        modifier = modifier,
        stateVersionFlow = UniSyncBridge.stateVersion
    )
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun QuickShelfContent(
    controller: QuickShelfController,
    actions: ClipActions,
    modifier: Modifier = Modifier,
    listState: LazyListState = rememberLazyListState(),
    stateVersionFlow: StateFlow<Long> = UniSyncBridge.stateVersion
) {
    val c = UniSyncTheme.colors
    val scope = rememberCoroutineScope()
    val ui by controller.uiState.collectAsState()
    val bridgeVersion by stateVersionFlow.collectAsStateWithLifecycle()
    val engineStatus by UniSyncBridge.status.collectAsStateWithLifecycle()
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }

    val otpConfig by produceState(initialValue = OtpConfig(), bridgeVersion) {
        value = withContext(Dispatchers.IO) {
            runCatching { UniSyncBridge.getOtpConfig() }.getOrNull() ?: OtpConfig()
        }
    }
    val downloadPolicy by produceState<ClipboardDownloadPolicy?>(null, bridgeVersion, engineStatus?.deviceId) {
        value = withContext(Dispatchers.IO) {
            runCatching { UniSyncBridge.clipboardDownloadPolicy().effective }.getOrNull()
        }
    }

    // Initial load & live observation of external stateVersion bumps (Spaces changes,
    // backup.restore, inbox mutations). Capturing the current version before initial load
    // ignores the initial emission while still catching any bump that lands mid-load.
    LaunchedEffect(controller, stateVersionFlow) {
        controller.loadInitial(
            applyDefaultTab = true,
            initialStateVersion = stateVersionFlow.value
        )
        controller.observeStateVersion(stateVersionFlow)
    }

    // Live / debounced search query execution
    var lastSubmittedQuery by remember { mutableStateOf("") }
    LaunchedEffect(ui.query) {
        if (ui.state == null) return@LaunchedEffect
        if (ui.query == lastSubmittedQuery) return@LaunchedEffect
        if (ui.query.isNotEmpty()) delay(150L)
        lastSubmittedQuery = ui.query
        controller.submitQuery()
    }

    val visibleClips = ui.visibleClipsAt(nowMs)

    // Tick clock every second while OTPs are visible, otherwise every 30 s
    val hasActiveOtps = visibleClips.any { it.isOtp } ||
        QuickShelfCodec.enforceSpacesVisibility(ui.queryResult?.activeOtps.orEmpty(), ui.spaces, nowMs).isNotEmpty()
    LaunchedEffect(hasActiveOtps) {
        while (true) {
            delay(if (hasActiveOtps) 1_000L else 30_000L)
            nowMs = System.currentTimeMillis()
        }
    }

    // Sheet & dialog UI state
    var expandedClipId by remember { mutableStateOf<String?>(null) }
    var detailClipId by remember { mutableStateOf<String?>(null) }
    var receiptClipId by remember { mutableStateOf<String?>(null) }
    var quickActionClipId by remember { mutableStateOf<String?>(null) }
    var confirmDeletePinned by remember { mutableStateOf<ShelfClip?>(null) }
    var showTabPrefsSheet by remember { mutableStateOf(false) }
    var showOverflowSheet by remember { mutableStateOf(false) }
    var showSpacesSheet by remember { mutableStateOf(false) }
    var quickDeviceMenuTarget by remember { mutableStateOf<ShelfDeviceTab?>(null) }
    var beamTargetClipIds by remember { mutableStateOf<List<String>?>(null) }

    val peers: List<PeerInfo> = engineStatus?.peers.orEmpty()
    val thisDeviceId: String? = ui.state?.localDeviceId?.takeIf { it.isNotEmpty() }
        ?: engineStatus?.deviceId?.takeIf { it.isNotEmpty() }

    fun raiseLimitAction(item: PasteItem): (() -> Unit)? =
        if (downloadPolicy?.canRaiseLimitFor(item.totalSizeBytes) == true) {
            { actions.raiseDownloadLimitForItem(item) }
        } else {
            null
        }

    fun requestDeleteClip(clip: ShelfClip) {
        if (clip.isPinned) {
            confirmDeletePinned = clip
        } else {
            scope.launch { controller.deleteClips(listOf(clip.id)) }
        }
    }

    fun handleCopyClip(clip: ShelfClip, mode: ShelfCopyMode = ShelfCopyMode.DEFAULT, burnOtp: Boolean = false) {
        if (ui.spaces.enabled && ui.spaces.workSafe && !clip.isVisibleInWorkSafe()) {
            actions.rejectFeedback()
            actions.message("Work Safe is ON · Personal Space locked")
            return
        }
        if (ui.spaces.enabled && !clip.isVisibleInSpaces(ui.spaces, nowMs)) {
            actions.rejectFeedback()
            actions.message("Clip is outside the active Space")
            return
        }
        if (mode == ShelfCopyMode.DEFAULT && clip.pasteItem.isAttachment) {
            actions.copy(clip.pasteItem)
        } else {
            scope.launch { controller.copyClip(clip, mode = mode, burnOtp = burnOtp) }
        }
    }

    val overflowCount = ui.resolvedTabs.hiddenTabs.size +
        ui.resolvedTabs.zeroClipTabs.size +
        ui.resolvedTabs.archivedTabs.size

    Box(modifier = modifier.fillMaxSize()) {
        Column(modifier = Modifier.fillMaxSize()) {
            if (ui.isRefreshing && ui.state != null) {
                LinearProgressIndicator(
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(2.dp),
                    color = c.accent.solid,
                    trackColor = c.surface.overlay
                )
            }

            // 1. Spaces Scope & Work Safe Lock Banner
            if (ui.spaces.enabled) {
                SpacesScopeBanner(
                    spaces = ui.spaces,
                    onSelectScope = { target ->
                        scope.launch { controller.setSpaces(activeScope = target) }
                    },
                    onToggleWorkSafe = { enabled ->
                        scope.launch { controller.setSpaces(workSafe = enabled) }
                    },
                    onOpenSpacesConfig = { showSpacesSheet = true }
                )
            }

            // 2. Search Bar + Device Overflow + Tab Preferences buttons
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = UniSyncSpacing.screen, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                UniSyncSearchField(
                    value = ui.query,
                    onValueChange = { controller.updateQueryDraft(it) },
                    placeholder = ui.activeDeviceTab?.let { "Search ${it.effectiveLabel}…" }
                        ?: "Search shelf or @device…",
                    modifier = Modifier.weight(1f)
                )
                UniSyncIconButton(
                    icon = UniSyncIcons.Rules,
                    contentDescription = "Customize device tabs",
                    onClick = { showTabPrefsSheet = true },
                    tint = c.text.secondary
                )
            }

            // Active device scope chip (one-tap clear back to All)
            ui.activeDeviceTab?.let { dev ->
                ActiveDeviceScopeRow(
                    device = dev,
                    isEphemeral = ui.ephemeralTabId == dev.deviceId,
                    isDark = c.isDark,
                    onClearScope = { scope.launch { controller.selectTab(TAB_ALL) } },
                    onPinEphemeral = {
                        scope.launch {
                            controller.updateDevicePref(
                                ShelfDevicePrefPatch(
                                    deviceId = dev.deviceId,
                                    isPinnedTab = ShelfPatchField.Value(true),
                                    isHidden = ShelfPatchField.Value(false)
                                )
                            )
                        }
                    },
                    onOpenOptions = { quickDeviceMenuTarget = dev }
                )
            }

            // 3. Device Tabs Strip (All / This device / remote Circle & Team devices / Pinned / Team Inbox / +N)
            DeviceTabsStrip(
                ui = ui,
                overflowCount = overflowCount,
                onSelectTab = { tab -> scope.launch { controller.selectTab(tab) } },
                onLongClickDevice = { dev -> quickDeviceMenuTarget = dev },
                onOpenOverflow = { showOverflowSheet = true }
            )

            Spacer(Modifier.height(6.dp))

            // 4. Content Type Filters + Pinned Only Toggle + Spaces Quick Chip
            ShelfFilterStrip(
                selectedType = ui.typeFilter,
                pinnedOnly = ui.pinnedOnly,
                showPinnedToggle = !ui.isTeamView && ui.activeTab != TAB_PINNED,
                spacesEnabled = ui.spaces.enabled,
                workSafe = ui.spaces.workSafe,
                onSelectType = { filter -> scope.launch { controller.setTypeFilter(filter) } },
                onTogglePinnedOnly = { scope.launch { controller.togglePinnedOnly() } },
                onOpenSpaces = { showSpacesSheet = true }
            )

            // 5. Main Scrollable Feed / States
            when {
                ui.isInitialLoading && ui.state == null -> {
                    ShelfLoadingState()
                }

                ui.state == null && ui.errorMessage != null -> {
                    ShelfErrorState(
                        message = ui.errorMessage ?: "Unable to connect to UniSync engine",
                        onRetry = {
                            scope.launch {
                                controller.loadInitial(
                                    applyDefaultTab = true,
                                    initialStateVersion = stateVersionFlow.value
                                )
                            }
                        }
                    )
                }

                else -> {
                    LazyColumn(
                        state = listState,
                        modifier = Modifier
                            .fillMaxSize()
                            .imePadding(),
                        contentPadding = PaddingValues(
                            start = UniSyncSpacing.screen,
                            end = UniSyncSpacing.screen,
                            top = 8.dp,
                            bottom = 32.dp
                        ),
                        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.cardGap)
                    ) {
                        // Inline error recovery banner if we already have cached state
                        ui.errorMessage?.let { err ->
                            item(key = "shelf-error-banner") {
                                InlineRecoveryBanner(
                                    message = err,
                                    onRetry = { scope.launch { controller.refresh(includeState = true) } }
                                )
                            }
                        }

                        // Undo banner after deleting clips
                        if (ui.lastDeletedClipIds.isNotEmpty()) {
                            item(key = "shelf-undo-banner") {
                                UndoDeleteBanner(
                                    count = ui.lastDeletedClipIds.size,
                                    onUndo = { scope.launch { controller.restoreDeletedClips() } }
                                )
                            }
                        }

                        // Multi-select batch actions bar
                        val selectedClips = visibleClips.filter { it.id in ui.selectedClipIds }
                        val selectedIds = selectedClips.map { it.id }
                        if (selectedIds.isNotEmpty() && !ui.isTeamView) {
                            item(key = "shelf-multiselect-bar") {
                                val allPinned = selectedClips.all { it.isPinned }
                                MultiSelectActionBar(
                                    count = selectedIds.size,
                                    allPinned = allPinned,
                                    spacesEnabled = ui.spaces.enabled,
                                    workSafe = ui.spaces.workSafe,
                                    hasOnlinePeers = ui.resolvedTabs.allConfigurableTabs.any {
                                        it.tabKind == ShelfTabKind.PERSONAL && !it.isSelf && it.online
                                    },
                                    onPinAll = {
                                        scope.launch { controller.batchPinClips(selectedIds, !allPinned) }
                                    },
                                    onMoveWork = {
                                        scope.launch { controller.moveClipSpace(selectedIds, ShelfSpaceId.WORK) }
                                    },
                                    onMovePersonal = {
                                        scope.launch { controller.moveClipSpace(selectedIds, ShelfSpaceId.PERSONAL) }
                                    },
                                    onBeam = { beamTargetClipIds = selectedIds },
                                    onDelete = {
                                        scope.launch { controller.deleteClips(selectedIds) }
                                    },
                                    onClear = { controller.clearSelection() }
                                )
                            }
                        }

                        // Live search hit counts + cross-device escape chip
                        if (ui.query.isNotBlank() && ui.queryResult != null) {
                            item(key = "shelf-hit-summary") {
                                SearchHitSummaryBar(
                                    ui = ui,
                                    onSwitchToAll = { scope.launch { controller.selectTab(TAB_ALL) } }
                                )
                            }
                        }

                        // Offline device notice
                        val activeDev = ui.activeDeviceTab
                        if (activeDev != null && !activeDev.online) {
                            item(key = "shelf-offline-device") {
                                OfflineDeviceNotice(device = activeDev)
                            }
                        }

                        // Content: Team Inbox / Team Device vs Personal Clips
                        if (ui.isTeamView) {
                            val teamItems = ui.visibleTeamItems
                            if (teamItems.isEmpty()) {
                                item(key = "shelf-empty-team") {
                                    EmptyTeamInboxCard(
                                        device = ui.activeDeviceTab,
                                        searching = ui.query.isNotBlank(),
                                        onBackToAll = { scope.launch { controller.selectTab(TAB_ALL) } },
                                        onClearSearch = { scope.launch { controller.resetFilters() } }
                                    )
                                }
                            } else {
                                item(key = "shelf-team-section") {
                                    SectionLabel(
                                        if (ui.activeDeviceTab != null) {
                                            "Quarantined · ${ui.activeDeviceTab!!.effectiveLabel} (${teamItems.size})"
                                        } else {
                                            "Team Inbox · Isolated (${teamItems.size})"
                                        }
                                    )
                                }
                                items(teamItems, key = { "team-${it.teamItemId}" }) { teamItem ->
                                    val revealed = teamItem.teamItemId in ui.revealedTeamItemIds
                                    TeamInboxClipCard(
                                        item = teamItem,
                                        revealed = revealed,
                                        nowMs = nowMs,
                                        onToggleReveal = { controller.toggleRevealTeamItem(teamItem.teamItemId) },
                                        onCopy = {
                                            scope.launch {
                                                if (!teamItem.isRead) controller.markTeamItemRead(teamItem)
                                                controller.copyTeamItem(teamItem)
                                            }
                                        },
                                        onPromote = { scope.launch { controller.promoteTeamItem(teamItem) } },
                                        onDismiss = { scope.launch { controller.dismissTeamItem(teamItem) } }
                                    )
                                }
                            }
                        } else {
                            val clips = visibleClips
                            if (clips.isEmpty()) {
                                item(key = "shelf-empty-personal") {
                                    if (ui.isPersonalDeviceTab && ui.query.isNotBlank() && ui.remoteHitTotal > 0) {
                                        CrossDeviceEscapeRailCard(
                                            activeDeviceName = ui.activeDeviceTab?.effectiveLabel ?: "this device",
                                            remoteHits = ui.remoteHits,
                                            totalRemoteHits = ui.remoteHitTotal,
                                            onSearchAll = { scope.launch { controller.selectTab(TAB_ALL) } },
                                            onJumpDevice = { devId ->
                                                val isVisible = ui.resolvedTabs.visibleTabs.any { it.deviceId == devId }
                                                scope.launch { controller.selectTab(devId, ephemeral = !isVisible) }
                                            }
                                        )
                                    } else {
                                        EmptyShelfCard(
                                            activeTab = ui.activeTab,
                                            activeDeviceName = ui.activeDeviceTab?.effectiveLabel,
                                            searching = ui.query.isNotBlank() ||
                                                ui.typeFilter != ShelfTypeFilter.ALL ||
                                                ui.pinnedOnly,
                                            workSafeLocked = ui.spaces.enabled && ui.spaces.workSafe,
                                            onResetFilters = { scope.launch { controller.resetFilters() } },
                                            onSwitchToAll = { scope.launch { controller.selectTab(TAB_ALL) } },
                                            onCaptureNow = actions::captureNow
                                        )
                                    }
                                }
                            } else {
                                item(key = "shelf-clips-section") {
                                    val title = when {
                                        ui.activeTab == TAB_PINNED -> "Pinned clips (${clips.size})"
                                        ui.activeDeviceTab != null -> "${ui.activeDeviceTab!!.effectiveLabel} (${clips.size})"
                                        ui.pinnedOnly -> "Pinned clips (${clips.size})"
                                        else -> "Quick Shelf (${ui.queryResult?.tabHits ?: clips.size})"
                                    }
                                    SectionLabel(title)
                                }
                                items(clips, key = { it.id }) { clip ->
                                    val item = clip.pasteItem
                                    val receiptState = computeDeliveryReceiptState(item, peers, thisDeviceId)
                                    val isExpanded = expandedClipId == clip.id
                                    val isSelected = clip.id in ui.selectedClipIds
                                    val originTab = ui.resolvedTabs.byId[item.originDeviceId]
                                    val devTint = resolveShelfDeviceTint(
                                        originTab?.colorSlot ?: defaultShelfColorSlot(item.originDeviceId),
                                        c.isDark
                                    )

                                    val dismissState = rememberSwipeToDismissBoxState(
                                        confirmValueChange = { value ->
                                            when (value) {
                                                SwipeToDismissBoxValue.StartToEnd -> {
                                                    scope.launch { controller.togglePinClip(clip) }
                                                    false
                                                }
                                                SwipeToDismissBoxValue.EndToStart -> {
                                                    if (clip.isPinned) {
                                                        confirmDeletePinned = clip
                                                    } else {
                                                        scope.launch { controller.deleteClips(listOf(clip.id)) }
                                                    }
                                                    false
                                                }
                                                SwipeToDismissBoxValue.Settled -> false
                                            }
                                        }
                                    )

                                    SwipeToDismissBox(
                                        state = dismissState,
                                        backgroundContent = {
                                            val direction = dismissState.dismissDirection
                                            val isPinSwipe = direction == SwipeToDismissBoxValue.StartToEnd
                                            val bg = when (direction) {
                                                SwipeToDismissBoxValue.StartToEnd -> c.accent.subtle
                                                SwipeToDismissBoxValue.EndToStart -> c.status.danger.solid
                                                SwipeToDismissBoxValue.Settled -> c.surface.canvas
                                            }
                                            val fg = when (direction) {
                                                SwipeToDismissBoxValue.StartToEnd -> c.accent.fg
                                                SwipeToDismissBoxValue.EndToStart -> c.status.danger.onSolid
                                                SwipeToDismissBoxValue.Settled -> c.text.secondary
                                            }
                                            Box(
                                                modifier = Modifier
                                                    .fillMaxSize()
                                                    .clip(RoundedCornerShape(12.dp))
                                                    .background(bg)
                                                    .padding(horizontal = 20.dp),
                                                contentAlignment = if (isPinSwipe) Alignment.CenterStart else Alignment.CenterEnd
                                            ) {
                                                if (direction != SwipeToDismissBoxValue.Settled) {
                                                    Row(
                                                        verticalAlignment = Alignment.CenterVertically,
                                                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                                                    ) {
                                                        Icon(
                                                            imageVector = if (isPinSwipe) UniSyncIcons.Pin else UniSyncIcons.Delete,
                                                            contentDescription = null,
                                                            tint = fg,
                                                            modifier = Modifier.size(20.dp)
                                                        )
                                                        Text(
                                                            text = if (isPinSwipe) {
                                                                if (clip.isPinned) "Unpin" else "Pin"
                                                            } else {
                                                                "Remove"
                                                            },
                                                            style = MaterialTheme.typography.labelLarge,
                                                            color = fg
                                                        )
                                                    }
                                                }
                                            }
                                        }
                                    ) {
                                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                            ShelfClipMetaRibbon(
                                                clip = clip,
                                                deviceTint = devTint,
                                                spacesEnabled = ui.spaces.enabled,
                                                workSafe = ui.spaces.workSafe,
                                                isSelected = isSelected,
                                                selectionMode = ui.selectedClipIds.isNotEmpty(),
                                                nowMs = nowMs,
                                                onToggleSelect = { controller.toggleSelectClip(clip.id) },
                                                onOpenQuickActions = { quickActionClipId = clip.id }
                                            )
                                            if (item.isOtp) {
                                                OtpClipCard(
                                                    item = item,
                                                    thisDeviceId = thisDeviceId,
                                                    nowMs = nowMs,
                                                    maskByDefault = otpConfig.maskByDefault,
                                                    onCopyOtp = {
                                                        handleCopyClip(
                                                            clip,
                                                            mode = ShelfCopyMode.DEFAULT,
                                                            burnOtp = otpConfig.burnAfterPaste
                                                        )
                                                    },
                                                    onCopyAndBurnOtp = {
                                                        handleCopyClip(
                                                            clip,
                                                            mode = ShelfCopyMode.DEFAULT,
                                                            burnOtp = true
                                                        )
                                                    },
                                                    onBurnOtp = { scope.launch { controller.burnOtp(clip.id) } },
                                                    onDismissOtp = {
                                                        scope.launch { controller.dismissOtp(clip.id, suppressSender = true) }
                                                    },
                                                    onOpenDetail = { detailClipId = clip.id },
                                                    receiptState = receiptState,
                                                    onOpenReceipts = { receiptClipId = clip.id },
                                                    expanded = isExpanded,
                                                    onToggleExpand = {
                                                        expandedClipId = if (isExpanded) null else clip.id
                                                    }
                                                )
                                            } else {
                                                ClipCard(
                                                    item = item,
                                                    thisDeviceId = thisDeviceId,
                                                    nowMs = nowMs,
                                                    onCopy = { handleCopyClip(clip, ShelfCopyMode.DEFAULT) },
                                                    onCopyPlain = { handleCopyClip(clip, ShelfCopyMode.PLAIN) },
                                                    onTogglePin = { scope.launch { controller.togglePinClip(clip) } },
                                                    onShare = { actions.share(item) },
                                                    onDelete = { requestDeleteClip(clip) },
                                                    onOpenDetail = { detailClipId = clip.id },
                                                    onActivateEntity = { entity ->
                                                        actions.activateEntity(entity, sourceItem = item)
                                                    },
                                                    receiptState = receiptState,
                                                    onOpenReceipts = { receiptClipId = clip.id },
                                                    expanded = isExpanded,
                                                    onToggleExpand = {
                                                        expandedClipId = if (isExpanded) null else clip.id
                                                    },
                                                    attachmentRequest = actions.attachmentRequest(item),
                                                    onRequestAttachment = { req ->
                                                        if (req == AttachmentRequest.KEEP_OFFLINE) {
                                                            scope.launch { controller.keepClipOffline(clip.id) }
                                                        } else {
                                                            actions.requestAttachment(item, req)
                                                        }
                                                    },
                                                    onRaiseDownloadLimit = raiseLimitAction(item),
                                                    onCopyValue = { value ->
                                                        actions.copyValue(
                                                            value,
                                                            sourceItem = item.takeIf { it.kind() == ClipKind.COLOR }
                                                        )
                                                    },
                                                    onCopyCleanUrl = { handleCopyClip(clip, ShelfCopyMode.CLEAN_URL) },
                                                    onExtractOcr = {
                                                        if (!item.ocrText.isNullOrBlank()) {
                                                            handleCopyClip(clip, ShelfCopyMode.OCR)
                                                        } else {
                                                            actions.extractImageOcr(item)
                                                        }
                                                    }
                                                )
                                            }
                                        }
                                    }
                                }

                                if (ui.queryResult?.hasMore == true) {
                                    item(key = "shelf-load-more") {
                                        OutlinedButton(
                                            onClick = { scope.launch { controller.loadMore() } },
                                            enabled = !ui.isRefreshing,
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .heightIn(min = 48.dp),
                                            shape = CircleShape
                                        ) {
                                            Text("Load more clips", color = c.accent.fg)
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

    // ---- Modal Bottom Sheets & Dialogs ----

    // 1. Clip Detail Sheet (reuses native UniSync detail/edit sheet)
    val detailClip = detailClipId?.let { id -> visibleClips.firstOrNull { it.id == id } }
    if (detailClip != null) {
        val item = detailClip.pasteItem
        val detailReceiptState = computeDeliveryReceiptState(item, peers, thisDeviceId)
        ClipDetailSheet(
            item = item,
            thisDeviceId = thisDeviceId,
            onDismiss = { detailClipId = null },
            onCopy = {
                handleCopyClip(
                    detailClip,
                    mode = ShelfCopyMode.DEFAULT,
                    burnOtp = item.isOtp && otpConfig.burnAfterPaste
                )
                detailClipId = null
            },
            onCopyPlain = {
                handleCopyClip(detailClip, mode = ShelfCopyMode.PLAIN)
                detailClipId = null
            },
            onShare = { actions.share(item) },
            onOpen = { actions.open(item) },
            onSave = { actions.save(item) },
            onTogglePin = { scope.launch { controller.togglePinClip(detailClip) } },
            onDelete = {
                detailClipId = null
                requestDeleteClip(detailClip)
            },
            onSaveEdit = { newText -> scope.launch { controller.editClipText(detailClip.id, newText) } },
            attachmentRequest = actions.attachmentRequest(item),
            onRequestAttachment = { req ->
                if (req == AttachmentRequest.KEEP_OFFLINE) {
                    scope.launch { controller.keepClipOffline(detailClip.id) }
                } else {
                    actions.requestAttachment(item, req)
                }
            },
            onCopyValue = { value ->
                actions.copyValue(value, sourceItem = item.takeIf { it.kind() == ClipKind.COLOR })
            },
            onActivateEntity = { entity -> actions.activateEntity(entity, sourceItem = item) },
            onBurnOtp = if (item.isOtp) {
                {
                    detailClipId = null
                    scope.launch { controller.burnOtp(detailClip.id) }
                }
            } else {
                null
            },
            onDismissOtp = if (item.isOtp) {
                {
                    detailClipId = null
                    scope.launch { controller.dismissOtp(detailClip.id, suppressSender = true) }
                }
            } else {
                null
            },
            receiptState = detailReceiptState,
            onOpenReceipts = {
                detailClipId = null
                receiptClipId = detailClip.id
            },
            onCopyCleanUrl = { handleCopyClip(detailClip, ShelfCopyMode.CLEAN_URL) },
            onRaiseDownloadLimit = raiseLimitAction(item)
        )
    }

    // 2. Delivery Receipts Sheet
    val receiptClip = receiptClipId?.let { id -> visibleClips.firstOrNull { it.id == id } }
    if (receiptClip != null) {
        val item = receiptClip.pasteItem
        val sheetReceiptState = computeDeliveryReceiptState(item, peers, thisDeviceId)
        val breakdown = remember(item, peers, thisDeviceId) {
            buildPeerDeliveryBreakdown(item, peers, thisDeviceId)
        }
        DeliveryReceiptSheet(
            state = sheetReceiptState,
            entries = breakdown,
            onDismiss = { receiptClipId = null },
            onDownload = if (item.isAttachment && !item.blobCached) {
                { actions.requestAttachment(item, AttachmentRequest.DOWNLOAD) }
            } else {
                null
            },
            onKeepOffline = if (item.isAttachment && !item.keptOffline) {
                { scope.launch { controller.keepClipOffline(receiptClip.id) } }
            } else {
                null
            }
        )
    }

    // 3. Quick Shelf Clip Actions Sheet (Smart Copy modes, Space move/bridge, Beam, Pin, Tags, Delete)
    val quickActionClip = quickActionClipId?.let { id -> visibleClips.firstOrNull { it.id == id } }
    quickActionClip?.let { clip ->
        val onlineTargetPeers = ui.resolvedTabs.allConfigurableTabs.filter {
            it.tabKind == ShelfTabKind.PERSONAL && !it.isSelf && it.online
        }
        ClipQuickActionsSheet(
            clip = clip,
            spaces = ui.spaces,
            onlinePeers = onlineTargetPeers,
            isSelected = clip.id in ui.selectedClipIds,
            onDismiss = { quickActionClipId = null },
            onCopyMode = { mode ->
                quickActionClipId = null
                handleCopyClip(clip, mode = mode)
            },
            onTogglePin = {
                quickActionClipId = null
                scope.launch { controller.togglePinClip(clip) }
            },
            onMoveSpace = { spaceId ->
                quickActionClipId = null
                scope.launch { controller.moveClipSpace(listOf(clip.id), spaceId) }
            },
            onBridgeOnce = { targetSpace ->
                quickActionClipId = null
                scope.launch { controller.bridgeClipOnce(clip.id, targetSpace) }
            },
            onSyncToPeer = { peer ->
                quickActionClipId = null
                scope.launch { controller.syncClipsToPeer(listOf(clip.id), peer.deviceId, peer.effectiveLabel) }
            },
            onKeepOffline = {
                quickActionClipId = null
                scope.launch { controller.keepClipOffline(clip.id) }
            },
            onSaveTags = { nextTags ->
                quickActionClipId = null
                scope.launch { controller.setClipTags(clip.id, nextTags) }
            },
            onToggleSelect = {
                quickActionClipId = null
                controller.toggleSelectClip(clip.id)
            },
            onShare = {
                quickActionClipId = null
                actions.share(clip.pasteItem)
            },
            onOpenDetail = {
                quickActionClipId = null
                detailClipId = clip.id
            },
            onDelete = {
                quickActionClipId = null
                requestDeleteClip(clip)
            }
        )
    }

    // 4. Tab Preferences Sheet (reorder, hide/show, pin, default tab, alias, tint, reset)
    if (showTabPrefsSheet) {
        LaunchedEffect(showTabPrefsSheet) {
            controller.getTabPreferences()
        }
        TabPreferencesSheet(
            ui = ui,
            onDismiss = { showTabPrefsSheet = false },
            onSetDefaultTab = { tabId ->
                scope.launch { controller.saveTabPreferences(defaultTab = tabId) }
            },
            onMoveTab = { deviceId, delta ->
                scope.launch { controller.moveDeviceTab(deviceId, delta) }
            },
            onUpdateDevicePref = { patch ->
                scope.launch { controller.updateDevicePref(patch) }
            },
            onSetDeviceSpaceRole = { deviceId, role ->
                scope.launch { controller.setSpaces(deviceId = deviceId, deviceRole = role) }
            },
            onResetDevice = { deviceId ->
                scope.launch { controller.resetTabPreferences(deviceId = deviceId) }
            },
            onResetAll = {
                scope.launch {
                    controller.resetTabPreferences(deviceId = null)
                    showTabPrefsSheet = false
                }
            }
        )
    }

    // 5. Device Overflow Picker Sheet (matching desktop `DeviceOverflowPicker`)
    if (showOverflowSheet) {
        DeviceOverflowSheet(
            ui = ui,
            nowMs = nowMs,
            onDismiss = { showOverflowSheet = false },
            onSelectDevice = { dev, ephemeral ->
                showOverflowSheet = false
                scope.launch { controller.selectTab(dev.deviceId, ephemeral = ephemeral) }
            },
            onTogglePin = { dev ->
                scope.launch {
                    controller.updateDevicePref(
                        ShelfDevicePrefPatch(
                            deviceId = dev.deviceId,
                            isPinnedTab = ShelfPatchField.Value(!dev.isPinnedTab)
                        )
                    )
                }
            },
            onUnhide = { dev ->
                scope.launch {
                    controller.updateDevicePref(
                        ShelfDevicePrefPatch(
                            deviceId = dev.deviceId,
                            isHidden = ShelfPatchField.Value(false)
                        )
                    )
                }
            }
        )
    }

    // 6. Spaces Scope & Visibility Sheet
    if (showSpacesSheet) {
        LaunchedEffect(showSpacesSheet) {
            controller.refreshSpaces()
        }
        SpacesConfigSheet(
            spaces = ui.spaces,
            personalDevices = ui.resolvedTabs.allConfigurableTabs.filter { it.tabKind == ShelfTabKind.PERSONAL },
            onDismiss = { showSpacesSheet = false },
            onSetSpaces = { enabled, workSafe, activeScope, autoDetect, devId, devRole ->
                scope.launch {
                    controller.setSpaces(
                        enabled = enabled,
                        workSafe = workSafe,
                        activeScope = activeScope,
                        autoDetectAppSpace = autoDetect,
                        deviceId = devId,
                        deviceRole = devRole
                    )
                }
            }
        )
    }

    // 7. Quick Device Tab Context Sheet (long-press on any device tab)
    quickDeviceMenuTarget?.let { target ->
        DeviceTabQuickMenuSheet(
            device = target,
            isDefaultTab = ui.prefs.defaultTab == target.deviceId,
            spacesEnabled = ui.spaces.enabled,
            onDismiss = { quickDeviceMenuTarget = null },
            onSaveAlias = { newAlias ->
                quickDeviceMenuTarget = null
                scope.launch {
                    controller.updateDevicePref(
                        ShelfDevicePrefPatch(
                            deviceId = target.deviceId,
                            localAlias = ShelfPatchField.Value(newAlias.trim().ifEmpty { null }),
                            renameSelf = target.isSelf && newAlias.trim().isNotEmpty()
                        )
                    )
                }
            },
            onSetColorSlot = { slot ->
                quickDeviceMenuTarget = null
                scope.launch {
                    controller.updateDevicePref(
                        ShelfDevicePrefPatch(
                            deviceId = target.deviceId,
                            colorSlot = ShelfPatchField.Value(slot)
                        )
                    )
                }
            },
            onTogglePin = {
                quickDeviceMenuTarget = null
                scope.launch {
                    controller.updateDevicePref(
                        ShelfDevicePrefPatch(
                            deviceId = target.deviceId,
                            isPinnedTab = ShelfPatchField.Value(!target.isPinnedTab)
                        )
                    )
                }
            },
            onToggleHide = {
                quickDeviceMenuTarget = null
                scope.launch {
                    controller.updateDevicePref(
                        ShelfDevicePrefPatch(
                            deviceId = target.deviceId,
                            isHidden = ShelfPatchField.Value(!target.isHidden)
                        )
                    )
                }
            },
            onSetAsDefault = {
                quickDeviceMenuTarget = null
                scope.launch { controller.saveTabPreferences(defaultTab = target.deviceId) }
            },
            onSetSpaceRole = { role ->
                quickDeviceMenuTarget = null
                scope.launch { controller.setSpaces(deviceId = target.deviceId, deviceRole = role) }
            },
            onResetDevice = {
                quickDeviceMenuTarget = null
                scope.launch { controller.resetTabPreferences(deviceId = target.deviceId) }
            }
        )
    }

    // 8. Beam Selection to Online Device Dialog
    val visibleIdSet = visibleClips.mapTo(HashSet()) { it.id }
    beamTargetClipIds?.filter { it in visibleIdSet }?.takeIf { it.isNotEmpty() }?.let { ids ->
        val onlinePeers = ui.resolvedTabs.allConfigurableTabs.filter {
            it.tabKind == ShelfTabKind.PERSONAL && !it.isSelf && it.online
        }
        AlertDialog(
            onDismissRequest = { beamTargetClipIds = null },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            shape = RoundedCornerShape(16.dp),
            title = { Text("Send ${ids.size} clip(s) to device") },
            text = {
                if (onlinePeers.isEmpty()) {
                    Text("No other Circle devices are online right now.")
                } else {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        onlinePeers.forEach { peer ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(min = 48.dp)
                                    .clip(RoundedCornerShape(10.dp))
                                    .background(c.surface.overlay)
                                    .clickable(role = Role.Button) {
                                        beamTargetClipIds = null
                                        scope.launch {
                                            controller.syncClipsToPeer(ids, peer.deviceId, peer.effectiveLabel)
                                        }
                                    }
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                PeerAvatarCircle(
                                    icon = peerPlatformIcon(peer.platform),
                                    selected = false,
                                    online = true,
                                    avatarSize = 32.dp
                                )
                                Column(Modifier.weight(1f)) {
                                    Text(peer.effectiveLabel, style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                                    Text(platformLabel(peer.platform), style = UniSyncCaption, color = c.text.secondary)
                                }
                                Icon(Icons.AutoMirrored.Rounded.Send, contentDescription = null, tint = c.accent.fg, modifier = Modifier.size(18.dp))
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { beamTargetClipIds = null }) { Text("Close") }
            }
        )
    }

    // 9. Confirm Delete Pinned Clip Dialog
    confirmDeletePinned?.takeIf { candidate -> visibleClips.any { it.id == candidate.id } }?.let { pinned ->
        AlertDialog(
            onDismissRequest = { confirmDeletePinned = null },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            shape = RoundedCornerShape(16.dp),
            title = { Text("Remove pinned clip?") },
            text = { Text("This clip will be removed from Quick Shelf. You can restore it right away from the Undo banner.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmDeletePinned = null
                        scope.launch { controller.deleteClips(listOf(pinned.id)) }
                    },
                    colors = ButtonDefaults.textButtonColors(contentColor = c.status.danger.fg)
                ) { Text("Remove") }
            },
            dismissButton = {
                TextButton(onClick = { confirmDeletePinned = null }) { Text("Cancel") }
            }
        )
    }
}

// =============================================================================
// 5. UI Components: Spaces Banner, Device Tabs, Search Hits, Team Inbox, Sheets
// =============================================================================

@Composable
private fun SpacesScopeBanner(
    spaces: ShelfSpacesInfo,
    onSelectScope: (ShelfSpaceScope) -> Unit,
    onToggleWorkSafe: (Boolean) -> Unit,
    onOpenSpacesConfig: () -> Unit
) {
    val c = UniSyncTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = UniSyncSpacing.screen, vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        if (spaces.workSafe) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(12.dp))
                    .background(c.e2ee.attention.bg)
                    .border(1.dp, c.e2ee.attention.border, RoundedCornerShape(12.dp))
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Icon(UniSyncIcons.LocalOnly, contentDescription = null, tint = c.e2ee.attention.fg, modifier = Modifier.size(16.dp))
                Column(Modifier.weight(1f)) {
                    Text(
                        text = "Work Safe active",
                        style = MaterialTheme.typography.labelLarge,
                        color = c.e2ee.attention.fg
                    )
                    Text(
                        text = "Personal clips, bridges & personal-only devices are hidden.",
                        style = UniSyncCaption,
                        color = c.text.secondary
                    )
                }
                TextButton(
                    onClick = { onToggleWorkSafe(false) },
                    modifier = Modifier.heightIn(min = 40.dp)
                ) {
                    Text("Unlock", color = c.e2ee.attention.fg)
                }
            }
        }
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            listOf(ShelfSpaceScope.WORK, ShelfSpaceScope.PERSONAL, ShelfSpaceScope.BOTH).forEach { scopeOption ->
                val selected = spaces.effectiveScope == scopeOption
                val locked = spaces.workSafe && scopeOption != ShelfSpaceScope.WORK
                val icon = when (scopeOption) {
                    ShelfSpaceScope.WORK -> Icons.Rounded.Work
                    ShelfSpaceScope.PERSONAL -> Icons.Rounded.Person
                    ShelfSpaceScope.BOTH -> UniSyncIcons.Circle
                }
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = 38.dp)
                        .clip(CircleShape)
                        .background(if (selected) c.accent.subtle else c.surface.overlay)
                        .border(1.dp, if (selected) c.accent.border else c.border.subtle, CircleShape)
                        .clickable(role = Role.RadioButton) { onSelectScope(scopeOption) }
                        .padding(horizontal = 10.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.Center
                ) {
                    Icon(
                        imageVector = if (locked) UniSyncIcons.LocalOnly else icon,
                        contentDescription = null,
                        tint = when {
                            selected -> c.accent.fg
                            locked -> c.text.disabled
                            else -> c.text.secondary
                        },
                        modifier = Modifier.size(14.dp)
                    )
                    Spacer(Modifier.width(5.dp))
                    Text(
                        text = scopeOption.label,
                        style = MaterialTheme.typography.labelMedium,
                        color = when {
                            selected -> c.accent.fg
                            locked -> c.text.disabled
                            else -> c.text.secondary
                        },
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
            UniSyncIconButton(
                icon = if (spaces.workSafe) UniSyncIcons.LocalOnly else Icons.Rounded.LockOpen,
                contentDescription = if (spaces.workSafe) "Disable Work Safe" else "Enable Work Safe",
                onClick = { onToggleWorkSafe(!spaces.workSafe) },
                tint = if (spaces.workSafe) c.e2ee.attention.fg else c.text.secondary,
                iconSize = 18.dp
            )
            UniSyncIconButton(
                icon = UniSyncIcons.Settings,
                contentDescription = "Spaces settings",
                onClick = onOpenSpacesConfig,
                tint = c.text.secondary,
                iconSize = 18.dp
            )
        }
    }
}

@Composable
private fun ActiveDeviceScopeRow(
    device: ShelfDeviceTab,
    isEphemeral: Boolean,
    isDark: Boolean,
    onClearScope: () -> Unit,
    onPinEphemeral: () -> Unit,
    onOpenOptions: () -> Unit
) {
    val c = UniSyncTheme.colors
    val tint = resolveShelfDeviceTint(device.colorSlot, isDark)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = UniSyncSpacing.screen, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Row(
            modifier = Modifier
                .weight(1f, fill = false)
                .clip(CircleShape)
                .background(c.surface.overlay)
                .border(1.dp, tint.copy(alpha = 0.55f), CircleShape)
                .clickable(role = Role.Button, onClick = onOpenOptions)
                .padding(horizontal = 10.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(if (device.online) c.status.success.fg else c.transport.offline)
            )
            Text(
                text = buildString {
                    append(device.effectiveLabel)
                    if (device.tabKind == ShelfTabKind.TEAM && !device.teamName.isNullOrBlank()) {
                        append(" · ").append(device.teamName)
                    }
                },
                style = UniSyncCaption,
                color = c.text.primary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
            if (device.latencyMs != null && device.online) {
                Text(
                    text = "${device.latencyMs.toInt()}ms",
                    style = UniSyncMicro,
                    color = c.text.tertiary
                )
            }
        }
        if (isEphemeral) {
            Row(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(c.accent.subtle)
                    .border(1.dp, c.accent.border, CircleShape)
                    .clickable(role = Role.Button, onClick = onPinEphemeral)
                    .padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Icon(UniSyncIcons.Pin, contentDescription = null, tint = c.accent.fg, modifier = Modifier.size(12.dp))
                Text("Pin tab", style = UniSyncMicro, color = c.accent.fg)
            }
        }
        Row(
            modifier = Modifier
                .clip(CircleShape)
                .background(c.surface.overlay)
                .border(1.dp, c.border.subtle, CircleShape)
                .clickable(role = Role.Button, onClick = onClearScope)
                .padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            Icon(UniSyncIcons.Close, contentDescription = "Clear device filter", tint = c.text.secondary, modifier = Modifier.size(12.dp))
            Text("All", style = UniSyncMicro, color = c.text.secondary)
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun DeviceTabsStrip(
    ui: QuickShelfUiState,
    overflowCount: Int,
    onSelectTab: (String) -> Unit,
    onLongClickDevice: (ShelfDeviceTab) -> Unit,
    onOpenOverflow: () -> Unit
) {
    val c = UniSyncTheme.colors
    val searching = ui.query.isNotBlank()
    val allCount = if (searching) ui.queryResult?.totalHits else ui.state?.totalPersonalClips
    val pinnedCount = if (searching) ui.queryResult?.pinnedHits else ui.state?.pinnedCount
    val teamCount = if (searching) ui.queryResult?.teamHits else ui.state?.unreadTeamInboxCount

    val stripDevices = remember(ui.resolvedTabs.visibleTabs, ui.ephemeralTabId, ui.resolvedTabs.byId) {
        val visible = ui.resolvedTabs.visibleTabs
        val ephem = ui.ephemeralTabId?.let { ui.resolvedTabs.byId[it] }
        if (ephem != null && visible.none { it.deviceId == ephem.deviceId }) {
            visible + ephem
        } else {
            visible
        }
    }

    LazyRow(
        modifier = Modifier
            .fillMaxWidth()
            .selectableGroup(),
        contentPadding = PaddingValues(horizontal = UniSyncSpacing.screen),
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        // Zone A: All anchor
        item(key = "tab-all") {
            ShelfTabPill(
                label = "All",
                count = allCount,
                selected = ui.activeTab == TAB_ALL,
                icon = UniSyncIcons.Circle,
                iconTint = if (ui.activeTab == TAB_ALL) c.accent.fg else c.text.secondary,
                showOnlineDot = false,
                online = true,
                pinned = false,
                hasOtp = false,
                teamMonogram = null,
                onClick = { onSelectTab(TAB_ALL) }
            )
        }

        // Zone B: Personal + merged Team Member device tabs
        items(stripDevices, key = { "tab-${it.deviceId}" }) { dev ->
            val isSelected = ui.activeTab == dev.deviceId
            val devTint = resolveShelfDeviceTint(dev.colorSlot, c.isDark)
            val count = if (searching) {
                ui.hitCountsByDevice[dev.deviceId] ?: 0
            } else if (dev.tabKind == ShelfTabKind.TEAM) {
                dev.inboxItemCount
            } else {
                dev.totalClips
            }
            val label = if (dev.isSelf && dev.localAlias == null) "This device" else dev.effectiveLabel
            ShelfTabPill(
                label = label,
                count = count.takeIf { it > 0 || searching },
                selected = isSelected,
                icon = if (dev.tabKind == ShelfTabKind.TEAM) Icons.Rounded.Groups else peerPlatformIcon(dev.platform),
                iconTint = if (dev.online) devTint else devTint.copy(alpha = 0.55f),
                showOnlineDot = true,
                online = dev.online,
                pinned = dev.isPinnedTab,
                hasOtp = dev.hasActiveOtp,
                teamMonogram = if (dev.tabKind == ShelfTabKind.TEAM) dev.teamMonogram else null,
                accentRing = devTint,
                onClick = { onSelectTab(dev.deviceId) },
                onLongClick = { onLongClickDevice(dev) }
            )
        }

        // Zone C: Pinned utility tab
        item(key = "tab-pinned") {
            ShelfTabPill(
                label = "Pinned",
                count = pinnedCount?.takeIf { it > 0 || searching },
                selected = ui.activeTab == TAB_PINNED,
                icon = UniSyncIcons.Pin,
                iconTint = if (ui.activeTab == TAB_PINNED) c.accent.fg else c.text.secondary,
                showOnlineDot = false,
                online = true,
                pinned = false,
                hasOtp = false,
                teamMonogram = null,
                onClick = { onSelectTab(TAB_PINNED) }
            )
        }

        // Zone C: Team Inbox (progressively disclosed, isolated from personal clips)
        if (ui.resolvedTabs.showTeamInboxTab) {
            item(key = "tab-team") {
                ShelfTabPill(
                    label = "Team Inbox",
                    count = teamCount?.takeIf { it > 0 },
                    selected = ui.activeTab == TAB_TEAM,
                    icon = Icons.Rounded.Groups,
                    iconTint = if (ui.activeTab == TAB_TEAM) c.e2ee.syncing.fg else c.text.secondary,
                    showOnlineDot = false,
                    online = true,
                    pinned = false,
                    hasOtp = false,
                    teamMonogram = null,
                    accentRing = c.e2ee.syncing.fg,
                    onClick = { onSelectTab(TAB_TEAM) }
                )
            }
        }

        // +N Overflow Device Picker button
        if (overflowCount > 0 || ui.resolvedTabs.allConfigurableTabs.size > 2) {
            item(key = "tab-overflow") {
                Row(
                    modifier = Modifier
                        .heightIn(min = 40.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(c.surface.overlay)
                        .border(1.dp, c.border.default, RoundedCornerShape(10.dp))
                        .clickable(role = Role.Button, onClick = onOpenOverflow)
                        .padding(horizontal = 10.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    Text(
                        text = if (overflowCount > 0) "+$overflowCount" else "All devices",
                        style = MaterialTheme.typography.labelMedium,
                        color = c.text.secondary
                    )
                    Icon(UniSyncIcons.Expand, contentDescription = "More devices", tint = c.text.secondary, modifier = Modifier.size(16.dp))
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ShelfTabPill(
    label: String,
    count: Int?,
    selected: Boolean,
    icon: ImageVector,
    iconTint: Color,
    showOnlineDot: Boolean,
    online: Boolean,
    pinned: Boolean,
    hasOtp: Boolean,
    teamMonogram: String?,
    accentRing: Color? = null,
    onClick: () -> Unit,
    onLongClick: (() -> Unit)? = null
) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(10.dp)
    val bg = if (selected) c.accent.subtle else c.surface.overlay
    val borderColor = when {
        selected -> accentRing ?: c.accent.border
        else -> c.border.subtle
    }
    Row(
        modifier = Modifier
            .heightIn(min = 40.dp)
            .clip(shape)
            .background(bg)
            .border(if (selected) 1.5.dp else 1.dp, borderColor, shape)
            .combinedClickable(
                role = Role.Tab,
                onClick = onClick,
                onLongClick = onLongClick
            )
            .padding(horizontal = 10.dp, vertical = 6.dp)
            .semantics {
                contentDescription = buildString {
                    append(label)
                    if (showOnlineDot) append(if (online) ", online" else ", offline")
                    if (count != null) append(", $count items")
                    if (selected) append(", selected")
                }
            },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        Box(contentAlignment = Alignment.BottomEnd) {
            Icon(icon, contentDescription = null, tint = iconTint, modifier = Modifier.size(16.dp))
            if (showOnlineDot) {
                Box(
                    modifier = Modifier
                        .size(6.dp)
                        .clip(CircleShape)
                        .background(if (online) c.status.success.fg else c.transport.offline)
                )
            }
        }
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge,
            color = if (selected) c.accent.fg else c.text.primary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis
        )
        if (!teamMonogram.isNullOrBlank()) {
            UniSyncPill(text = teamMonogram, style = PillStyle.INFO)
        }
        if (pinned) {
            Icon(UniSyncIcons.Pin, contentDescription = "Pinned tab", tint = c.text.tertiary, modifier = Modifier.size(11.dp))
        }
        if (hasOtp) {
            Box(
                modifier = Modifier
                    .size(6.dp)
                    .clip(CircleShape)
                    .background(c.e2ee.attention.fg)
            )
        }
        if (count != null) {
            Box(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(if (selected) c.accent.solid.copy(alpha = 0.22f) else c.surface.raised)
                    .padding(horizontal = 6.dp, vertical = 1.dp)
            ) {
                Text(
                    text = count.toString(),
                    style = UniSyncMicro,
                    color = if (selected) c.accent.fg else c.text.secondary
                )
            }
        }
    }
}

@Composable
private fun ShelfFilterStrip(
    selectedType: ShelfTypeFilter,
    pinnedOnly: Boolean,
    showPinnedToggle: Boolean,
    spacesEnabled: Boolean,
    workSafe: Boolean,
    onSelectType: (ShelfTypeFilter) -> Unit,
    onTogglePinnedOnly: () -> Unit,
    onOpenSpaces: () -> Unit
) {
    val c = UniSyncTheme.colors
    LazyRow(
        modifier = Modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = UniSyncSpacing.screen),
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        if (!spacesEnabled) {
            item(key = "filter-spaces-off") {
                FilterChip(
                    selected = false,
                    onClick = onOpenSpaces,
                    label = { Text("Spaces", style = MaterialTheme.typography.labelMedium) },
                    leadingIcon = {
                        Icon(
                            imageVector = if (workSafe) UniSyncIcons.LocalOnly else Icons.Rounded.Work,
                            contentDescription = null,
                            modifier = Modifier.size(15.dp)
                        )
                    },
                    shape = RoundedCornerShape(8.dp),
                    colors = FilterChipDefaults.filterChipColors(
                        containerColor = c.surface.overlay,
                        labelColor = c.text.secondary,
                        iconColor = c.text.secondary
                    ),
                    border = FilterChipDefaults.filterChipBorder(
                        enabled = true,
                        selected = false,
                        borderColor = c.border.default
                    )
                )
            }
        }
        if (showPinnedToggle) {
            item(key = "filter-pinned-only") {
                FilterChip(
                    selected = pinnedOnly,
                    onClick = onTogglePinnedOnly,
                    label = { Text("Pinned only", style = MaterialTheme.typography.labelMedium) },
                    leadingIcon = {
                        Icon(UniSyncIcons.Pin, contentDescription = null, modifier = Modifier.size(15.dp))
                    },
                    shape = RoundedCornerShape(8.dp),
                    colors = FilterChipDefaults.filterChipColors(
                        containerColor = c.surface.overlay,
                        labelColor = c.text.secondary,
                        iconColor = c.text.secondary,
                        selectedContainerColor = c.accent.subtle,
                        selectedLabelColor = c.accent.fg,
                        selectedLeadingIconColor = c.accent.fg
                    ),
                    border = FilterChipDefaults.filterChipBorder(
                        enabled = true,
                        selected = pinnedOnly,
                        borderColor = c.border.default,
                        selectedBorderColor = c.accent.border
                    )
                )
            }
        }
        items(ShelfTypeFilter.entries, key = { "type-${it.wireValue}" }) { opt ->
            val selected = opt == selectedType
            FilterChip(
                selected = selected,
                onClick = { onSelectType(opt) },
                label = { Text(opt.label, style = MaterialTheme.typography.labelMedium) },
                leadingIcon = if (selected) {
                    { Icon(UniSyncIcons.Check, contentDescription = null, modifier = Modifier.size(15.dp)) }
                } else {
                    null
                },
                shape = RoundedCornerShape(8.dp),
                colors = FilterChipDefaults.filterChipColors(
                    containerColor = c.surface.overlay,
                    labelColor = c.text.secondary,
                    iconColor = c.text.secondary,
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

@Composable
private fun SearchHitSummaryBar(
    ui: QuickShelfUiState,
    onSwitchToAll: () -> Unit
) {
    val c = UniSyncTheme.colors
    val qr = ui.queryResult ?: return
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(c.surface.base)
            .border(1.dp, c.border.subtle, RoundedCornerShape(10.dp))
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween
    ) {
        val activeLabel = ui.activeDeviceTab?.effectiveLabel
            ?: when (ui.activeTab) {
                TAB_PINNED -> "Pinned"
                TAB_TEAM -> "Team Inbox"
                else -> "All devices"
            }
        Text(
            text = "${qr.tabHits} hit${if (qr.tabHits == 1) "" else "s"} in $activeLabel · ${qr.totalHits} total",
            style = UniSyncCaption,
            color = c.text.secondary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f)
        )
        if (ui.isPersonalDeviceTab && ui.remoteHitTotal > 0 && ui.visibleClips.isNotEmpty()) {
            Spacer(Modifier.width(8.dp))
            Row(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(c.accent.subtle)
                    .border(1.dp, c.accent.border, CircleShape)
                    .clickable(role = Role.Button, onClick = onSwitchToAll)
                    .padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = "+${ui.remoteHitTotal} elsewhere · All",
                    style = UniSyncMicro,
                    color = c.accent.fg
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CrossDeviceEscapeRailCard(
    activeDeviceName: String,
    remoteHits: List<ShelfDeviceHitCount>,
    totalRemoteHits: Int,
    onSearchAll: () -> Unit,
    onJumpDevice: (String) -> Unit
) {
    val c = UniSyncTheme.colors
    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = c.surface.raised,
        borderColor = c.accent.border
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(
                text = "No matches in $activeDeviceName",
                style = MaterialTheme.typography.titleSmall,
                color = c.text.primary
            )
            Text(
                text = "Found $totalRemoteHits matching clip${if (totalRemoteHits == 1) "" else "s"} on other devices:",
                style = MaterialTheme.typography.bodySmall,
                color = c.text.secondary
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                remoteHits.take(4).forEach { hit ->
                    Row(
                        modifier = Modifier
                            .clip(CircleShape)
                            .background(c.surface.overlay)
                            .border(1.dp, c.border.default, CircleShape)
                            .clickable(role = Role.Button) { onJumpDevice(hit.deviceId) }
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text(hit.deviceName, style = MaterialTheme.typography.labelMedium, color = c.text.primary)
                        UniSyncPill(text = hit.hitCount.toString(), style = PillStyle.ACCENT, uppercase = false)
                    }
                }
            }
            Button(
                onClick = onSearchAll,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 44.dp),
                shape = CircleShape,
                colors = ButtonDefaults.buttonColors(
                    containerColor = c.accent.solid,
                    contentColor = c.accent.onSolid
                )
            ) {
                Text("Search All ($totalRemoteHits)")
            }
        }
    }
}

@Composable
private fun ShelfClipMetaRibbon(
    clip: ShelfClip,
    deviceTint: Color,
    spacesEnabled: Boolean,
    workSafe: Boolean,
    isSelected: Boolean,
    selectionMode: Boolean,
    nowMs: Long,
    onToggleSelect: () -> Unit,
    onOpenQuickActions: () -> Unit
) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        Box(
            modifier = Modifier
                .width(12.dp)
                .height(3.dp)
                .clip(CircleShape)
                .background(deviceTint)
        )
        if (spacesEnabled) {
            UniSyncPill(
                text = clip.spaceId.label,
                style = if (clip.spaceId == ShelfSpaceId.WORK) PillStyle.INFO else PillStyle.NEUTRAL,
                uppercase = false
            )
            if (!workSafe && clip.isActivelyBridged(nowMs)) {
                val minsLeft = clip.bridgedExpiresAtMs?.let { ((it - nowMs) / 60_000L).coerceAtLeast(1L) }
                UniSyncPill(
                    text = if (minsLeft != null) "Bridged · ${minsLeft}m" else "Bridged",
                    style = PillStyle.WARNING,
                    uppercase = false
                )
            }
        }
        Spacer(Modifier.weight(1f))
        Row(
            modifier = Modifier
                .clip(CircleShape)
                .clickable(role = Role.Checkbox, onClick = onToggleSelect)
                .padding(horizontal = 6.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            Icon(
                imageVector = if (isSelected) Icons.Rounded.CheckBox else Icons.Rounded.CheckBoxOutlineBlank,
                contentDescription = if (isSelected) "Deselect clip" else "Select clip",
                tint = if (isSelected) c.accent.fg else if (selectionMode) c.text.secondary else c.text.tertiary,
                modifier = Modifier.size(16.dp)
            )
        }
        Row(
            modifier = Modifier
                .clip(CircleShape)
                .background(c.surface.overlay)
                .border(1.dp, c.border.subtle, CircleShape)
                .clickable(role = Role.Button, onClick = onOpenQuickActions)
                .padding(horizontal = 8.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            Icon(UniSyncIcons.Rules, contentDescription = null, tint = c.text.secondary, modifier = Modifier.size(12.dp))
            Text("Actions", style = UniSyncMicro, color = c.text.secondary)
        }
    }
}

@Composable
private fun TeamInboxClipCard(
    item: ShelfTeamInboxItem,
    revealed: Boolean,
    nowMs: Long,
    onToggleReveal: () -> Unit,
    onCopy: () -> Unit,
    onPromote: () -> Unit,
    onDismiss: () -> Unit
) {
    val c = UniSyncTheme.colors
    val shielded = item.markedSensitive && !revealed
    val thumb = rememberThumbnailBitmap("team-${item.teamItemId}", item.thumbnailB64)

    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = c.surface.raised,
        borderColor = c.e2ee.syncing.border,
        onClick = { if (shielded) onToggleReveal() else onCopy() }
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                UniSyncPill(text = item.teamCircleMonogram, style = PillStyle.INFO)
                Text(
                    text = item.teamCircleName,
                    style = MaterialTheme.typography.labelMedium,
                    color = c.e2ee.syncing.fg,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                if (!item.isRead) {
                    UniSyncPill(text = "New", style = PillStyle.ACCENT, uppercase = false)
                }
                Text(
                    text = relativeTime(item.receivedAtMs, nowMs),
                    style = UniSyncCaption,
                    color = c.text.tertiary
                )
            }

            if (shielded) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(8.dp))
                        .background(c.e2ee.attention.bg)
                        .border(1.dp, c.e2ee.attention.border, RoundedCornerShape(8.dp))
                        .clickable(role = Role.Button, onClick = onToggleReveal)
                        .padding(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Icon(UniSyncIcons.Warning, contentDescription = null, tint = c.e2ee.attention.fg, modifier = Modifier.size(18.dp))
                    Column(Modifier.weight(1f)) {
                        Text("Shielded sensitive clip", style = MaterialTheme.typography.labelLarge, color = c.e2ee.attention.fg)
                        Text("Tap to reveal preview before copying", style = UniSyncCaption, color = c.text.secondary)
                    }
                    Icon(UniSyncIcons.Visibility, contentDescription = "Reveal", tint = c.e2ee.attention.fg, modifier = Modifier.size(18.dp))
                }
            } else {
                if (thumb != null) {
                    Image(
                        bitmap = thumb,
                        contentDescription = item.fileName ?: "Team image",
                        contentScale = ContentScale.Crop,
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(120.dp)
                            .clip(RoundedCornerShape(8.dp))
                    )
                }
                Text(
                    text = item.fileName ?: item.previewText,
                    style = if (item.isCodeSnippet) UniSyncCode else MaterialTheme.typography.bodyMedium,
                    color = c.text.primary,
                    maxLines = 4,
                    overflow = TextOverflow.Ellipsis
                )
                if (!item.note.isNullOrBlank()) {
                    Text(
                        text = "Note: ${item.note}",
                        style = UniSyncCaption,
                        color = c.text.secondary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Text(
                    text = "${item.senderDisplayName} · ${item.senderDeviceName} · ${formatBytes(item.totalSizeBytes)}",
                    style = UniSyncCaption,
                    color = c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                if (item.markedSensitive) {
                    UniSyncIconButton(
                        icon = if (revealed) UniSyncIcons.VisibilityOff else UniSyncIcons.Visibility,
                        contentDescription = if (revealed) "Hide sensitive clip" else "Reveal sensitive clip",
                        onClick = onToggleReveal,
                        iconSize = 18.dp
                    )
                }
                UniSyncIconButton(
                    icon = UniSyncIcons.Copy,
                    contentDescription = "Copy team clip",
                    onClick = onCopy,
                    tint = c.accent.fg,
                    iconSize = 18.dp
                )
                TextButton(
                    onClick = onPromote,
                    enabled = item.promotedPasteId == null,
                    modifier = Modifier.heightIn(min = 40.dp)
                ) {
                    Text(
                        text = if (item.promotedPasteId != null) "Saved" else "Save",
                        color = if (item.promotedPasteId != null) c.text.tertiary else c.e2ee.syncing.fg
                    )
                }
                UniSyncIconButton(
                    icon = UniSyncIcons.Close,
                    contentDescription = "Dismiss team clip",
                    onClick = onDismiss,
                    tint = c.text.tertiary,
                    iconSize = 18.dp
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun MultiSelectActionBar(
    count: Int,
    allPinned: Boolean,
    spacesEnabled: Boolean,
    workSafe: Boolean,
    hasOnlinePeers: Boolean,
    onPinAll: () -> Unit,
    onMoveWork: () -> Unit,
    onMovePersonal: () -> Unit,
    onBeam: () -> Unit,
    onDelete: () -> Unit,
    onClear: () -> Unit
) {
    val c = UniSyncTheme.colors
    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = c.accent.subtle,
        borderColor = c.accent.border
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Text(
                    text = "$count clip${if (count == 1) "" else "s"} selected",
                    style = MaterialTheme.typography.titleSmall,
                    color = c.accent.fg
                )
                TextButton(onClick = onClear) {
                    Text("Clear", color = c.accent.fg)
                }
            }
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                OutlinedButton(onClick = onPinAll, shape = CircleShape) {
                    Icon(UniSyncIcons.Pin, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text(if (allPinned) "Unpin" else "Pin")
                }
                if (spacesEnabled) {
                    OutlinedButton(onClick = onMoveWork, shape = CircleShape) {
                        Text("→ Work")
                    }
                    if (!workSafe) {
                        OutlinedButton(onClick = onMovePersonal, shape = CircleShape) {
                            Text("→ Personal")
                        }
                    }
                }
                if (hasOnlinePeers) {
                    OutlinedButton(onClick = onBeam, shape = CircleShape) {
                        Icon(Icons.AutoMirrored.Rounded.Send, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text("Send")
                    }
                }
                OutlinedButton(
                    onClick = onDelete,
                    shape = CircleShape,
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = c.status.danger.fg)
                ) {
                    Icon(UniSyncIcons.Delete, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(4.dp))
                    Text("Remove")
                }
            }
        }
    }
}

@Composable
private fun InlineRecoveryBanner(message: String, onRetry: () -> Unit) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .background(c.surface.overlay)
            .border(1.dp, c.status.danger.fg.copy(alpha = 0.45f), RoundedCornerShape(12.dp))
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Icon(UniSyncIcons.Warning, contentDescription = null, tint = c.status.danger.fg, modifier = Modifier.size(18.dp))
        Text(
            text = message,
            style = MaterialTheme.typography.bodySmall,
            color = c.text.primary,
            modifier = Modifier.weight(1f),
            maxLines = 2,
            overflow = TextOverflow.Ellipsis
        )
        TextButton(onClick = onRetry) {
            Text("Retry", color = c.accent.fg)
        }
    }
}

@Composable
private fun UndoDeleteBanner(count: Int, onUndo: () -> Unit) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .minimumInteractiveComponentSize()
            .clip(CircleShape)
            .background(c.accent.subtle)
            .border(1.dp, c.accent.border, CircleShape)
            .clickable(role = Role.Button, onClick = onUndo)
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Icon(UniSyncIcons.Syncing, contentDescription = null, tint = c.accent.fg, modifier = Modifier.size(16.dp))
        Text(
            text = "Removed $count clip${if (count == 1) "" else "s"}",
            style = UniSyncCaption,
            color = c.accent.fg,
            modifier = Modifier.weight(1f)
        )
        Text("Undo", style = MaterialTheme.typography.labelLarge, color = c.accent.fg)
    }
}

@Composable
private fun OfflineDeviceNotice(device: ShelfDeviceTab) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(10.dp))
            .background(c.surface.overlay)
            .border(1.dp, c.border.subtle, RoundedCornerShape(10.dp))
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Box(
            modifier = Modifier
                .size(8.dp)
                .clip(CircleShape)
                .background(c.transport.offline)
        )
        Text(
            text = "${device.effectiveLabel} is offline · Cached clips stay readable; remote files wait until online.",
            style = UniSyncCaption,
            color = c.text.secondary
        )
    }
}

@Composable
private fun ShelfLoadingState() {
    val c = UniSyncTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center
    ) {
        CircularProgressIndicator(color = c.accent.solid, modifier = Modifier.size(36.dp))
        Spacer(Modifier.height(12.dp))
        Text("Loading Quick Shelf…", style = MaterialTheme.typography.bodyMedium, color = c.text.secondary)
    }
}

@Composable
private fun ShelfErrorState(message: String, onRetry: () -> Unit) {
    val c = UniSyncTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center
    ) {
        Icon(UniSyncIcons.Warning, contentDescription = null, tint = c.status.danger.fg, modifier = Modifier.size(44.dp))
        Spacer(Modifier.height(12.dp))
        Text("Quick Shelf unavailable", style = MaterialTheme.typography.titleMedium, color = c.text.primary)
        Spacer(Modifier.height(6.dp))
        Text(
            text = message,
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary,
            textAlign = TextAlign.Center
        )
        Spacer(Modifier.height(16.dp))
        Button(
            onClick = onRetry,
            shape = CircleShape,
            colors = ButtonDefaults.buttonColors(
                containerColor = c.accent.solid,
                contentColor = c.accent.onSolid
            ),
            modifier = Modifier.heightIn(min = 48.dp)
        ) {
            Text("Retry")
        }
    }
}

@Composable
private fun EmptyTeamInboxCard(
    device: ShelfDeviceTab?,
    searching: Boolean,
    onBackToAll: () -> Unit,
    onClearSearch: () -> Unit
) {
    val c = UniSyncTheme.colors
    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 16.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Icon(Icons.Rounded.Groups, contentDescription = null, tint = c.text.tertiary, modifier = Modifier.size(40.dp))
            Text(
                text = if (searching) "No matching team clips" else "Team Inbox is clear",
                style = MaterialTheme.typography.titleSmall,
                color = c.text.primary
            )
            Text(
                text = device?.let { "No quarantined team clips from ${it.effectiveLabel} yet." }
                    ?: "Accepted Team Circle bundles stay isolated here until you save them to My Clips.",
                style = MaterialTheme.typography.bodySmall,
                color = c.text.secondary,
                textAlign = TextAlign.Center
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (searching) {
                    OutlinedButton(onClick = onClearSearch, shape = CircleShape) { Text("Clear search") }
                }
                OutlinedButton(onClick = onBackToAll, shape = CircleShape) { Text("Back to All") }
            }
        }
    }
}

@Composable
private fun EmptyShelfCard(
    activeTab: String,
    activeDeviceName: String?,
    searching: Boolean,
    workSafeLocked: Boolean,
    onResetFilters: () -> Unit,
    onSwitchToAll: () -> Unit,
    onCaptureNow: () -> Unit
) {
    val c = UniSyncTheme.colors
    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 20.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Icon(
                imageVector = if (activeTab == TAB_PINNED) UniSyncIcons.Pin else UniSyncIcons.Clipboard,
                contentDescription = null,
                tint = c.text.tertiary,
                modifier = Modifier.size(42.dp)
            )
            Text(
                text = when {
                    searching -> "No matching clips"
                    activeTab == TAB_PINNED -> "No pinned clips yet"
                    activeDeviceName != null -> "No clips from $activeDeviceName"
                    workSafeLocked -> "No Work clips yet"
                    else -> "Quick Shelf is empty"
                },
                style = MaterialTheme.typography.titleSmall,
                color = c.text.primary
            )
            Text(
                text = when {
                    searching -> "Try clearing your search or switching device tabs."
                    activeTab == TAB_PINNED -> "Swipe right on any clip or use Actions to pin favorites here."
                    workSafeLocked -> "Work Safe hides Personal clips. Copy work content or unlock Work Safe."
                    else -> "Copy anything on this phone or a paired device — it appears here encrypted."
                },
                style = MaterialTheme.typography.bodySmall,
                color = c.text.secondary,
                textAlign = TextAlign.Center
            )
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (searching) {
                    OutlinedButton(onClick = onResetFilters, shape = CircleShape) { Text("Reset filters") }
                }
                if (activeTab != TAB_ALL) {
                    OutlinedButton(onClick = onSwitchToAll, shape = CircleShape) { Text("All devices") }
                }
                if (!searching && activeTab == TAB_ALL) {
                    Button(
                        onClick = onCaptureNow,
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = c.accent.solid,
                            contentColor = c.accent.onSolid
                        )
                    ) { Text("Capture now") }
                }
            }
        }
    }
}

// =============================================================================
// 6. Modal Bottom Sheets: Tab Preferences, Overflow Picker, Spaces, Quick Actions
// =============================================================================

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun TabPreferencesSheet(
    ui: QuickShelfUiState,
    onDismiss: () -> Unit,
    onSetDefaultTab: (String) -> Unit,
    onMoveTab: (String, Int) -> Unit,
    onUpdateDevicePref: (ShelfDevicePrefPatch) -> Unit,
    onSetDeviceSpaceRole: (String, ShelfDeviceSpaceRole) -> Unit,
    onResetDevice: (String) -> Unit,
    onResetAll: () -> Unit
) {
    val c = UniSyncTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var editingDeviceId by remember { mutableStateOf<String?>(null) }
    var aliasDraft by remember { mutableStateOf("") }
    var confirmResetAll by remember { mutableStateOf(false) }

    val configurable = ui.resolvedTabs.allConfigurableTabs
    val defaultChoices = remember(configurable, ui.resolvedTabs.showTeamInboxTab) {
        buildList {
            add(TAB_ALL to "All")
            add(TAB_PINNED to "Pinned")
            if (ui.resolvedTabs.showTeamInboxTab) add(TAB_TEAM to "Team Inbox")
            configurable.filter { !it.isHidden }.forEach { dev ->
                add(dev.deviceId to if (dev.isSelf && dev.localAlias == null) "This device" else dev.effectiveLabel)
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = c.surface.base,
        contentColor = c.text.primary,
        scrimColor = c.scrim,
        dragHandle = { BottomSheetDefaults.DragHandle(color = c.border.strong) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = UniSyncSpacing.screen)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Column(Modifier.weight(1f)) {
                    Text("Tab preferences", style = MaterialTheme.typography.titleMedium, color = c.text.primary)
                    Text(
                        "Reorder, pin, hide, tint, or set your default Quick Shelf tab.",
                        style = UniSyncCaption,
                        color = c.text.secondary
                    )
                }
                UniSyncIconButton(UniSyncIcons.Close, "Close tab preferences", onClick = onDismiss)
            }

            // Default tab selector
            SectionLabel("Default opening tab")
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                defaultChoices.forEach { (tabId, tabLabel) ->
                    val selected = ui.prefs.defaultTab == tabId
                    FilterChip(
                        selected = selected,
                        onClick = { onSetDefaultTab(tabId) },
                        label = { Text(tabLabel, style = MaterialTheme.typography.labelMedium) },
                        leadingIcon = {
                            Icon(
                                imageVector = if (selected) Icons.Rounded.Star else Icons.Rounded.StarOutline,
                                contentDescription = null,
                                modifier = Modifier.size(15.dp)
                            )
                        },
                        shape = RoundedCornerShape(8.dp),
                        colors = FilterChipDefaults.filterChipColors(
                            containerColor = c.surface.overlay,
                            labelColor = c.text.secondary,
                            selectedContainerColor = c.accent.subtle,
                            selectedLabelColor = c.accent.fg,
                            selectedLeadingIconColor = c.accent.fg
                        )
                    )
                }
            }

            // Device tabs order, pin, visibility, alias, tint
            SectionLabel("Device tabs (${configurable.size})")
            if (configurable.isEmpty()) {
                Text("No devices paired yet.", style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
            } else {
                UniSyncCard(
                    modifier = Modifier.fillMaxWidth(),
                    contentPadding = PaddingValues(vertical = 4.dp)
                ) {
                    configurable.forEachIndexed { idx, dev ->
                        if (idx > 0) SettingsDivider()
                        val devTint = resolveShelfDeviceTint(dev.colorSlot, c.isDark)
                        val isEditing = editingDeviceId == dev.deviceId
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                PeerAvatarCircle(
                                    icon = if (dev.tabKind == ShelfTabKind.TEAM) Icons.Rounded.Groups else peerPlatformIcon(dev.platform),
                                    selected = dev.isPinnedTab,
                                    online = dev.online,
                                    avatarSize = 32.dp,
                                    cutoutColor = c.surface.raised
                                )
                                Column(Modifier.weight(1f)) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                                    ) {
                                        Text(
                                            text = if (dev.isSelf && dev.localAlias == null) "This device" else dev.effectiveLabel,
                                            style = MaterialTheme.typography.labelLarge,
                                            color = if (dev.isHidden) c.text.tertiary else c.text.primary,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                        if (dev.tabKind == ShelfTabKind.TEAM && !dev.teamName.isNullOrBlank()) {
                                            UniSyncPill(dev.teamName, style = PillStyle.INFO, uppercase = false)
                                        }
                                    }
                                    Text(
                                        text = buildString {
                                            append(if (dev.online) "Online" else "Offline")
                                            if (dev.isHidden) append(" · Hidden")
                                            if (dev.isPinnedTab) append(" · Pinned")
                                            if (dev.tabKind == ShelfTabKind.TEAM && !dev.memberName.isNullOrBlank()) {
                                                append(" · ").append(dev.memberName)
                                            }
                                        },
                                        style = UniSyncCaption,
                                        color = c.text.secondary
                                    )
                                }
                                // Move up / down
                                UniSyncIconButton(
                                    icon = Icons.Rounded.KeyboardArrowUp,
                                    contentDescription = "Move ${dev.effectiveLabel} up",
                                    onClick = { if (idx > 0) onMoveTab(dev.deviceId, -1) },
                                    tint = if (idx > 0) c.text.secondary else c.text.disabled,
                                    iconSize = 20.dp
                                )
                                UniSyncIconButton(
                                    icon = Icons.Rounded.KeyboardArrowDown,
                                    contentDescription = "Move ${dev.effectiveLabel} down",
                                    onClick = { if (idx < configurable.lastIndex) onMoveTab(dev.deviceId, 1) },
                                    tint = if (idx < configurable.lastIndex) c.text.secondary else c.text.disabled,
                                    iconSize = 20.dp
                                )
                            }

                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                OutlinedButton(
                                    onClick = {
                                        onUpdateDevicePref(
                                            ShelfDevicePrefPatch(
                                                deviceId = dev.deviceId,
                                                isPinnedTab = ShelfPatchField.Value(!dev.isPinnedTab)
                                            )
                                        )
                                    },
                                    shape = CircleShape,
                                    modifier = Modifier.heightIn(min = 36.dp),
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                ) {
                                    Icon(UniSyncIcons.Pin, contentDescription = null, modifier = Modifier.size(14.dp))
                                    Spacer(Modifier.width(4.dp))
                                    Text(if (dev.isPinnedTab) "Unpin" else "Pin", style = MaterialTheme.typography.labelMedium)
                                }
                                OutlinedButton(
                                    onClick = {
                                        onUpdateDevicePref(
                                            ShelfDevicePrefPatch(
                                                deviceId = dev.deviceId,
                                                isHidden = ShelfPatchField.Value(!dev.isHidden)
                                            )
                                        )
                                    },
                                    shape = CircleShape,
                                    modifier = Modifier.heightIn(min = 36.dp),
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                ) {
                                    Icon(
                                        imageVector = if (dev.isHidden) UniSyncIcons.Visibility else UniSyncIcons.VisibilityOff,
                                        contentDescription = null,
                                        modifier = Modifier.size(14.dp)
                                    )
                                    Spacer(Modifier.width(4.dp))
                                    Text(if (dev.isHidden) "Show" else "Hide", style = MaterialTheme.typography.labelMedium)
                                }
                                OutlinedButton(
                                    onClick = {
                                        if (isEditing) {
                                            editingDeviceId = null
                                        } else {
                                            editingDeviceId = dev.deviceId
                                            aliasDraft = dev.localAlias ?: dev.displayName
                                        }
                                    },
                                    shape = CircleShape,
                                    modifier = Modifier.heightIn(min = 36.dp),
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(10.dp)
                                            .clip(CircleShape)
                                            .background(devTint)
                                    )
                                    Spacer(Modifier.width(5.dp))
                                    Text(if (isEditing) "Done" else "Style", style = MaterialTheme.typography.labelMedium)
                                }
                            }

                            if (isEditing) {
                                Column(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(10.dp))
                                        .background(c.surface.recess)
                                        .padding(10.dp),
                                    verticalArrangement = Arrangement.spacedBy(10.dp)
                                ) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                                    ) {
                                        OutlinedTextField(
                                            value = aliasDraft,
                                            onValueChange = { aliasDraft = it },
                                            singleLine = true,
                                            label = { Text("Tab alias") },
                                            colors = uniSyncFieldColors(),
                                            modifier = Modifier.weight(1f)
                                        )
                                        Button(
                                            onClick = {
                                                val clean = aliasDraft.trim()
                                                onUpdateDevicePref(
                                                    ShelfDevicePrefPatch(
                                                        deviceId = dev.deviceId,
                                                        localAlias = ShelfPatchField.Value(clean.ifEmpty { null }),
                                                        renameSelf = dev.isSelf && clean.isNotEmpty()
                                                    )
                                                )
                                                editingDeviceId = null
                                            },
                                            shape = CircleShape
                                        ) { Text("Save") }
                                    }

                                    Text("Hardware tint", style = UniSyncCaption, color = c.text.secondary)
                                    DeviceTintSwatchesRow(
                                        selectedSlot = dev.colorSlot,
                                        isDark = c.isDark,
                                        onSelectSlot = { slot ->
                                            onUpdateDevicePref(
                                                ShelfDevicePrefPatch(
                                                    deviceId = dev.deviceId,
                                                    colorSlot = ShelfPatchField.Value(slot)
                                                )
                                            )
                                        }
                                    )

                                    if (ui.spaces.enabled && dev.tabKind == ShelfTabKind.PERSONAL) {
                                        Text("Space role", style = UniSyncCaption, color = c.text.secondary)
                                        SegmentedControl(
                                            options = ShelfDeviceSpaceRole.entries.toList(),
                                            selected = dev.spaceRole,
                                            label = { it.label },
                                            onSelect = { role -> onSetDeviceSpaceRole(dev.deviceId, role) }
                                        )
                                    }

                                    TextButton(
                                        onClick = {
                                            editingDeviceId = null
                                            onResetDevice(dev.deviceId)
                                        }
                                    ) {
                                        Icon(Icons.Rounded.RestartAlt, contentDescription = null, modifier = Modifier.size(16.dp))
                                        Spacer(Modifier.width(4.dp))
                                        Text("Reset this tab", color = c.text.secondary)
                                    }
                                }
                            }
                        }
                    }
                }
            }

            OutlinedButton(
                onClick = { confirmResetAll = true },
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
                shape = CircleShape,
                colors = ButtonDefaults.outlinedButtonColors(contentColor = c.status.danger.fg)
            ) {
                Icon(Icons.Rounded.RestartAlt, contentDescription = null, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(8.dp))
                Text("Reset all tab preferences")
            }

            Spacer(Modifier.height(8.dp))
        }
    }

    if (confirmResetAll) {
        AlertDialog(
            onDismissRequest = { confirmResetAll = false },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            shape = RoundedCornerShape(16.dp),
            title = { Text("Reset all tab preferences?") },
            text = { Text("Restores default tab order, shows hidden tabs, clears custom aliases and tints, and sets default tab to All.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmResetAll = false
                        onResetAll()
                    },
                    colors = ButtonDefaults.textButtonColors(contentColor = c.status.danger.fg)
                ) { Text("Reset") }
            },
            dismissButton = {
                TextButton(onClick = { confirmResetAll = false }) { Text("Cancel") }
            }
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DeviceTintSwatchesRow(
    selectedSlot: Int,
    isDark: Boolean,
    onSelectSlot: (Int) -> Unit
) {
    val c = UniSyncTheme.colors
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        SHELF_DEVICE_TINTS.forEach { spec ->
            val swatchColor = if (isDark) spec.dark else spec.light
            val isSelected = selectedSlot == spec.slot
            Box(
                modifier = Modifier
                    .size(34.dp)
                    .clip(CircleShape)
                    .border(
                        BorderStroke(2.dp, if (isSelected) c.text.primary else Color.Transparent),
                        CircleShape
                    )
                    .padding(3.dp)
                    .clip(CircleShape)
                    .background(swatchColor)
                    .clickable(role = Role.RadioButton) { onSelectSlot(spec.slot) }
                    .semantics { contentDescription = "${spec.name} tint" + if (isSelected) ", selected" else "" },
                contentAlignment = Alignment.Center
            ) {
                if (isSelected) {
                    Icon(UniSyncIcons.Check, contentDescription = null, tint = c.surface.canvas, modifier = Modifier.size(14.dp))
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DeviceOverflowSheet(
    ui: QuickShelfUiState,
    nowMs: Long,
    onDismiss: () -> Unit,
    onSelectDevice: (ShelfDeviceTab, Boolean) -> Unit,
    onTogglePin: (ShelfDeviceTab) -> Unit,
    onUnhide: (ShelfDeviceTab) -> Unit
) {
    val c = UniSyncTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var filterQuery by remember { mutableStateOf("") }
    var archivedExpanded by remember { mutableStateOf(false) }

    val q = filterQuery.trim().lowercase(Locale.ROOT)
    fun matches(d: ShelfDeviceTab): Boolean =
        q.isEmpty() ||
            d.effectiveLabel.lowercase(Locale.ROOT).contains(q) ||
            d.rawDeviceName.lowercase(Locale.ROOT).contains(q) ||
            d.platform.lowercase(Locale.ROOT).contains(q) ||
            (d.teamName?.lowercase(Locale.ROOT)?.contains(q) == true) ||
            (d.memberName?.lowercase(Locale.ROOT)?.contains(q) == true)

    val personalVisible = ui.resolvedTabs.visibleTabs.filter { it.tabKind == ShelfTabKind.PERSONAL && matches(it) }
    val onlinePersonal = personalVisible.filter { it.online }
    val offlinePersonal = personalVisible.filter { !it.online }
    val teamVisible = ui.resolvedTabs.visibleTabs.filter { it.tabKind == ShelfTabKind.TEAM && matches(it) }
    val zeroClip = ui.resolvedTabs.zeroClipTabs.filter(::matches)
    val hidden = ui.resolvedTabs.hiddenTabs.filter(::matches)
    val archived = ui.resolvedTabs.archivedTabs.filter(::matches)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = c.surface.base,
        contentColor = c.text.primary,
        scrimColor = c.scrim,
        dragHandle = { BottomSheetDefaults.DragHandle(color = c.border.strong) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = UniSyncSpacing.screen)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Text("Devices (${ui.resolvedTabs.byId.size})", style = MaterialTheme.typography.titleMedium, color = c.text.primary)
                UniSyncIconButton(UniSyncIcons.Close, "Close devices picker", onClick = onDismiss)
            }

            UniSyncSearchField(
                value = filterQuery,
                onValueChange = { filterQuery = it },
                placeholder = "Filter devices or teammates…"
            )

            if (onlinePersonal.isNotEmpty()) {
                SectionLabel("Online (${onlinePersonal.size})")
                onlinePersonal.forEach { d ->
                    DeviceOverflowPickerRow(
                        dev = d,
                        active = ui.activeTab == d.deviceId,
                        subtitle = buildString {
                            append(platformLabel(d.platform))
                            append(" · ${d.totalClips} clip${if (d.totalClips == 1) "" else "s"}")
                            d.latencyMs?.let { append(" · ${it.toInt()} ms") }
                        },
                        ephemeral = false,
                        showUnhide = false,
                        onSelectDevice = onSelectDevice,
                        onTogglePin = onTogglePin,
                        onUnhide = onUnhide
                    )
                }
            }

            if (offlinePersonal.isNotEmpty()) {
                SectionLabel("Offline with clips (${offlinePersonal.size})")
                offlinePersonal.forEach { d ->
                    DeviceOverflowPickerRow(
                        dev = d,
                        active = ui.activeTab == d.deviceId,
                        subtitle = "${platformLabel(d.platform)} · ${d.totalClips} clips" +
                            (d.lastSeenMs?.let { " · ${relativeTime(it, nowMs)}" } ?: ""),
                        ephemeral = false,
                        showUnhide = false,
                        onSelectDevice = onSelectDevice,
                        onTogglePin = onTogglePin,
                        onUnhide = onUnhide
                    )
                }
            }

            if (teamVisible.isNotEmpty()) {
                SectionLabel("Team devices (${teamVisible.size})")
                teamVisible.forEach { d ->
                    DeviceOverflowPickerRow(
                        dev = d,
                        active = ui.activeTab == d.deviceId,
                        subtitle = listOfNotNull(
                            d.teamName,
                            d.memberName,
                            if (d.online) "Online" else "Offline",
                            if (d.inboxItemCount > 0) "${d.inboxItemCount} inbox" else null
                        ).joinToString(" · "),
                        ephemeral = false,
                        showUnhide = false,
                        onSelectDevice = onSelectDevice,
                        onTogglePin = onTogglePin,
                        onUnhide = onUnhide
                    )
                }
            }

            if (zeroClip.isNotEmpty()) {
                SectionLabel("Connected · No clips yet (${zeroClip.size})")
                zeroClip.forEach { d ->
                    DeviceOverflowPickerRow(
                        dev = d,
                        active = ui.activeTab == d.deviceId,
                        subtitle = "${platformLabel(d.platform)} · ${if (d.online) "Ready" else "Offline"}",
                        ephemeral = true,
                        showUnhide = false,
                        onSelectDevice = onSelectDevice,
                        onTogglePin = onTogglePin,
                        onUnhide = onUnhide
                    )
                }
            }

            if (hidden.isNotEmpty()) {
                SectionLabel("Hidden tabs (${hidden.size})")
                hidden.forEach { d ->
                    DeviceOverflowPickerRow(
                        dev = d,
                        active = ui.activeTab == d.deviceId,
                        subtitle = "${if (d.online) "Online" else "Offline"} · Hidden from tab strip",
                        ephemeral = true,
                        showUnhide = true,
                        onSelectDevice = onSelectDevice,
                        onTogglePin = onTogglePin,
                        onUnhide = onUnhide
                    )
                }
            }

            if (archived.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 44.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(c.surface.overlay)
                        .clickable(role = Role.Button) { archivedExpanded = !archivedExpanded }
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Icon(Icons.Rounded.Archive, contentDescription = null, tint = c.text.secondary, modifier = Modifier.size(16.dp))
                        Text("Archived devices (${archived.size})", style = MaterialTheme.typography.labelLarge, color = c.text.secondary)
                    }
                    Icon(
                        imageVector = if (archivedExpanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                        contentDescription = null,
                        tint = c.text.secondary
                    )
                }
                if (archivedExpanded) {
                    archived.forEach { d ->
                        DeviceOverflowPickerRow(
                            dev = d,
                            active = ui.activeTab == d.deviceId,
                            subtitle = "${platformLabel(d.platform)} · Archived · ${d.totalClips} historical clips",
                            ephemeral = true,
                            showUnhide = false,
                            onSelectDevice = onSelectDevice,
                            onTogglePin = onTogglePin,
                            onUnhide = onUnhide
                        )
                    }
                }
            }

            if (onlinePersonal.isEmpty() && offlinePersonal.isEmpty() && teamVisible.isEmpty() &&
                zeroClip.isEmpty() && hidden.isEmpty() && archived.isEmpty()
            ) {
                Text(
                    text = "No devices match \"$filterQuery\"",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.tertiary,
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = 16.dp),
                    textAlign = TextAlign.Center
                )
            }

            Spacer(Modifier.height(12.dp))
        }
    }
}

@Composable
private fun DeviceOverflowPickerRow(
    dev: ShelfDeviceTab,
    active: Boolean,
    subtitle: String,
    ephemeral: Boolean,
    showUnhide: Boolean,
    onSelectDevice: (ShelfDeviceTab, Boolean) -> Unit,
    onTogglePin: (ShelfDeviceTab) -> Unit,
    onUnhide: (ShelfDeviceTab) -> Unit
) {
    val c = UniSyncTheme.colors
    val tint = resolveShelfDeviceTint(dev.colorSlot, c.isDark)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 52.dp)
            .clip(RoundedCornerShape(10.dp))
            .background(if (active) c.accent.subtle else c.surface.raised)
            .border(1.dp, if (active) c.accent.border else c.border.subtle, RoundedCornerShape(10.dp))
            .clickable(role = Role.Button) { onSelectDevice(dev, ephemeral) }
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        PeerAvatarCircle(
            icon = if (dev.tabKind == ShelfTabKind.TEAM) Icons.Rounded.Groups else peerPlatformIcon(dev.platform),
            selected = active,
            online = dev.online,
            avatarSize = 34.dp,
            cutoutColor = if (active) c.accent.subtle else c.surface.raised
        )
        Column(Modifier.weight(1f)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Box(
                    modifier = Modifier
                        .size(7.dp)
                        .clip(CircleShape)
                        .background(tint)
                )
                Text(
                    text = if (dev.isSelf && dev.localAlias == null) "This device" else dev.effectiveLabel,
                    style = MaterialTheme.typography.labelLarge,
                    color = if (active) c.accent.fg else c.text.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            Text(subtitle, style = UniSyncCaption, color = c.text.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (showUnhide) {
            TextButton(onClick = { onUnhide(dev) }) { Text("Show", color = c.accent.fg) }
        } else if (!dev.isRevoked) {
            UniSyncIconButton(
                icon = UniSyncIcons.Pin,
                contentDescription = if (dev.isPinnedTab) "Unpin tab" else "Pin tab",
                onClick = { onTogglePin(dev) },
                tint = if (dev.isPinnedTab) c.accent.fg else c.text.tertiary,
                iconSize = 18.dp
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SpacesConfigSheet(
    spaces: ShelfSpacesInfo,
    personalDevices: List<ShelfDeviceTab>,
    onDismiss: () -> Unit,
    onSetSpaces: (
        enabled: Boolean?,
        workSafe: Boolean?,
        activeScope: ShelfSpaceScope?,
        autoDetect: Boolean?,
        deviceId: String?,
        deviceRole: ShelfDeviceSpaceRole?
    ) -> Unit
) {
    val c = UniSyncTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = c.surface.base,
        contentColor = c.text.primary,
        scrimColor = c.scrim,
        dragHandle = { BottomSheetDefaults.DragHandle(color = c.border.strong) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = UniSyncSpacing.screen)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Column(Modifier.weight(1f)) {
                    Text("UniSync Spaces", style = MaterialTheme.typography.titleMedium, color = c.text.primary)
                    Text("Separate Work and Personal clips & devices.", style = UniSyncCaption, color = c.text.secondary)
                }
                UniSyncIconButton(UniSyncIcons.Close, "Close Spaces", onClick = onDismiss)
            }

            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                SettingRow(
                    title = "Enable Spaces",
                    subtitle = "Scope device tabs and clips to Work, Personal, or Both.",
                    trailing = {
                        UniSyncSwitch(
                            checked = spaces.enabled,
                            onCheckedChange = { onSetSpaces(it, null, null, null, null, null) }
                        )
                    }
                )
                if (spaces.enabled) {
                    SettingsDivider()
                    SettingRow(
                        title = "Work Safe Lock",
                        subtitle = "Strictly hides Personal clips and personal-only devices.",
                        trailing = {
                            UniSyncSwitch(
                                checked = spaces.workSafe,
                                onCheckedChange = { onSetSpaces(null, it, null, null, null, null) }
                            )
                        }
                    )
                    SettingsDivider()
                    SettingRow(
                        title = "Auto-detect app space",
                        subtitle = "Route newly captured clips using app space rules.",
                        trailing = {
                            UniSyncSwitch(
                                checked = spaces.autoDetectAppSpace,
                                onCheckedChange = { onSetSpaces(null, null, null, it, null, null) }
                            )
                        }
                    )
                }
            }

            if (spaces.enabled) {
                SectionLabel("Active space scope")
                SegmentedControl(
                    options = listOf(ShelfSpaceScope.WORK, ShelfSpaceScope.PERSONAL, ShelfSpaceScope.BOTH),
                    selected = spaces.effectiveScope,
                    label = { it.label },
                    onSelect = { onSetSpaces(null, null, it, null, null, null) }
                )

                if (personalDevices.isNotEmpty()) {
                    SectionLabel("Device space roles")
                    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                        personalDevices.forEachIndexed { idx, dev ->
                            if (idx > 0) SettingsDivider()
                            Column(
                                modifier = Modifier.padding(vertical = 8.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                Text(
                                    text = if (dev.isSelf && dev.localAlias == null) "This device" else dev.effectiveLabel,
                                    style = MaterialTheme.typography.labelLarge,
                                    color = c.text.primary
                                )
                                SegmentedControl(
                                    options = ShelfDeviceSpaceRole.entries.toList(),
                                    selected = spaces.deviceRoles[dev.deviceId] ?: dev.spaceRole,
                                    label = { it.label },
                                    onSelect = { role -> onSetSpaces(null, null, null, null, dev.deviceId, role) }
                                )
                            }
                        }
                    }
                }
            }

            Spacer(Modifier.height(12.dp))
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun ClipQuickActionsSheet(
    clip: ShelfClip,
    spaces: ShelfSpacesInfo,
    onlinePeers: List<ShelfDeviceTab>,
    isSelected: Boolean,
    onDismiss: () -> Unit,
    onCopyMode: (ShelfCopyMode) -> Unit,
    onTogglePin: () -> Unit,
    onMoveSpace: (ShelfSpaceId) -> Unit,
    onBridgeOnce: (ShelfSpaceId) -> Unit,
    onSyncToPeer: (ShelfDeviceTab) -> Unit,
    onKeepOffline: () -> Unit,
    onSaveTags: (List<String>) -> Unit,
    onToggleSelect: () -> Unit,
    onShare: () -> Unit,
    onOpenDetail: () -> Unit,
    onDelete: () -> Unit
) {
    val c = UniSyncTheme.colors
    val item = clip.pasteItem
    val kind = item.kind()
    val text = item.displayText()
    var tagsDraft by remember(clip.id, item.tags) { mutableStateOf(item.tags.joinToString(", ")) }
    val hasJson = remember(text, kind) {
        (kind == ClipKind.TEXT || kind == ClipKind.CODE) && summarizeJsonLocally(text) != null
    }
    val smartCopyModes = remember(clip, kind, hasJson) {
        buildList {
            add(ShelfCopyMode.DEFAULT)
            when (kind) {
                ClipKind.URL -> {
                    if (hasTrackingParams(text)) add(ShelfCopyMode.CLEAN_URL)
                    add(ShelfCopyMode.MARKDOWN_LINK)
                }
                ClipKind.CODE -> {
                    add(ShelfCopyMode.PLAIN)
                    add(ShelfCopyMode.CODE_FENCE)
                }
                ClipKind.RICH -> add(ShelfCopyMode.PLAIN)
                ClipKind.COLOR -> {
                    add(ShelfCopyMode.COLOR_HEX)
                    add(ShelfCopyMode.COLOR_RGB)
                    add(ShelfCopyMode.COLOR_OKLCH)
                    add(ShelfCopyMode.COLOR_CSS)
                }
                ClipKind.IMAGE -> {
                    if (!item.ocrText.isNullOrBlank()) add(ShelfCopyMode.OCR)
                }
                else -> Unit
            }
            if (hasJson) {
                add(ShelfCopyMode.JSON_PRETTY)
                add(ShelfCopyMode.JSON_MINIFY)
            }
        }.distinct()
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = c.surface.base,
        contentColor = c.text.primary,
        scrimColor = c.scrim,
        dragHandle = { BottomSheetDefaults.DragHandle(color = c.border.strong) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = UniSyncSpacing.screen)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = "Quick actions · ${kind.label}",
                style = MaterialTheme.typography.titleMedium,
                color = c.text.primary
            )

            SectionLabel("Smart copy")
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                smartCopyModes.forEachIndexed { idx, mode ->
                    if (idx == 0) {
                        Button(
                            onClick = { onCopyMode(mode) },
                            shape = CircleShape,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid
                            )
                        ) {
                            Icon(UniSyncIcons.Copy, contentDescription = null, modifier = Modifier.size(16.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(mode.label)
                        }
                    } else {
                        OutlinedButton(onClick = { onCopyMode(mode) }, shape = CircleShape) {
                            Text(mode.label)
                        }
                    }
                }
            }

            if (spaces.enabled && !(spaces.workSafe && clip.spaceId == ShelfSpaceId.WORK)) {
                SectionLabel("Spaces (${clip.spaceId.label})")
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    if (clip.spaceId != ShelfSpaceId.WORK) {
                        OutlinedButton(onClick = { onMoveSpace(ShelfSpaceId.WORK) }, shape = CircleShape) {
                            Text("Move to Work")
                        }
                    }
                    if (clip.spaceId != ShelfSpaceId.PERSONAL && !spaces.workSafe) {
                        OutlinedButton(onClick = { onMoveSpace(ShelfSpaceId.PERSONAL) }, shape = CircleShape) {
                            Text("Move to Personal")
                        }
                    }
                    if (!spaces.workSafe) {
                        val targetBridge = if (clip.spaceId == ShelfSpaceId.WORK) {
                            ShelfSpaceId.PERSONAL
                        } else {
                            ShelfSpaceId.WORK
                        }
                        OutlinedButton(onClick = { onBridgeOnce(targetBridge) }, shape = CircleShape) {
                            Text("Bridge to ${targetBridge.label} (15m)")
                        }
                    }
                }
            }

            if (onlinePeers.isNotEmpty()) {
                SectionLabel("Beam to device")
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    onlinePeers.forEach { peer ->
                        OutlinedButton(onClick = { onSyncToPeer(peer) }, shape = CircleShape) {
                            Icon(Icons.AutoMirrored.Rounded.Send, contentDescription = null, modifier = Modifier.size(15.dp))
                            Spacer(Modifier.width(6.dp))
                            Text(peer.effectiveLabel)
                        }
                    }
                }
            }

            SectionLabel("Tags")
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                OutlinedTextField(
                    value = tagsDraft,
                    onValueChange = { tagsDraft = it },
                    singleLine = true,
                    label = { Text("Comma-separated tags") },
                    colors = uniSyncFieldColors(),
                    modifier = Modifier.weight(1f)
                )
                Button(
                    onClick = {
                        val parsed = tagsDraft.split(',').map { it.trim() }.filter { it.isNotEmpty() }.distinct()
                        onSaveTags(parsed)
                    },
                    shape = CircleShape
                ) { Text("Save") }
            }

            SectionLabel("Clip controls")
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                OutlinedButton(onClick = onTogglePin, shape = CircleShape) {
                    Icon(UniSyncIcons.Pin, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text(if (clip.isPinned) "Unpin" else "Pin")
                }
                OutlinedButton(onClick = onToggleSelect, shape = CircleShape) {
                    Text(if (isSelected) "Deselect" else "Select")
                }
                OutlinedButton(onClick = onShare, shape = CircleShape) {
                    Icon(UniSyncIcons.Share, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Share")
                }
                if (item.isAttachment && !item.keptOffline) {
                    OutlinedButton(onClick = onKeepOffline, shape = CircleShape) {
                        Icon(UniSyncIcons.Cached, contentDescription = null, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Keep offline")
                    }
                }
                OutlinedButton(onClick = onOpenDetail, shape = CircleShape) {
                    Icon(UniSyncIcons.Edit, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Inspect / Edit")
                }
                OutlinedButton(
                    onClick = onDelete,
                    shape = CircleShape,
                    colors = ButtonDefaults.outlinedButtonColors(contentColor = c.status.danger.fg)
                ) {
                    Icon(UniSyncIcons.Delete, contentDescription = null, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Remove")
                }
            }

            Spacer(Modifier.height(12.dp))
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DeviceTabQuickMenuSheet(
    device: ShelfDeviceTab,
    isDefaultTab: Boolean,
    spacesEnabled: Boolean,
    onDismiss: () -> Unit,
    onSaveAlias: (String) -> Unit,
    onSetColorSlot: (Int) -> Unit,
    onTogglePin: () -> Unit,
    onToggleHide: () -> Unit,
    onSetAsDefault: () -> Unit,
    onSetSpaceRole: (ShelfDeviceSpaceRole) -> Unit,
    onResetDevice: () -> Unit
) {
    val c = UniSyncTheme.colors
    var aliasDraft by remember(device.deviceId) { mutableStateOf(device.localAlias ?: device.displayName) }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = c.surface.base,
        contentColor = c.text.primary,
        scrimColor = c.scrim,
        dragHandle = { BottomSheetDefaults.DragHandle(color = c.border.strong) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = UniSyncSpacing.screen)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(device.effectiveLabel, style = MaterialTheme.typography.titleMedium, color = c.text.primary)

            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                OutlinedTextField(
                    value = aliasDraft,
                    onValueChange = { aliasDraft = it },
                    singleLine = true,
                    label = { Text(if (device.isSelf) "Device name" else "Local alias") },
                    colors = uniSyncFieldColors(),
                    modifier = Modifier.weight(1f)
                )
                Button(onClick = { onSaveAlias(aliasDraft) }, shape = CircleShape) {
                    Text("Save")
                }
            }

            SectionLabel("Hardware tint")
            DeviceTintSwatchesRow(
                selectedSlot = device.colorSlot,
                isDark = c.isDark,
                onSelectSlot = onSetColorSlot
            )

            if (spacesEnabled && device.tabKind == ShelfTabKind.PERSONAL) {
                SectionLabel("Device space role")
                SegmentedControl(
                    options = ShelfDeviceSpaceRole.entries.toList(),
                    selected = device.spaceRole,
                    label = { it.label },
                    onSelect = onSetSpaceRole
                )
            }

            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                SettingRow(
                    title = if (device.isPinnedTab) "Unpin device tab" else "Pin device tab",
                    onClick = onTogglePin,
                    trailing = { Icon(UniSyncIcons.Pin, contentDescription = null, tint = c.accent.fg) }
                )
                SettingsDivider()
                SettingRow(
                    title = if (isDefaultTab) "Default opening tab" else "Set as default opening tab",
                    onClick = if (isDefaultTab) null else onSetAsDefault,
                    trailing = {
                        Icon(
                            imageVector = if (isDefaultTab) Icons.Rounded.Star else Icons.Rounded.StarOutline,
                            contentDescription = null,
                            tint = if (isDefaultTab) c.accent.fg else c.text.secondary
                        )
                    }
                )
                SettingsDivider()
                SettingRow(
                    title = if (device.isHidden) "Show tab in strip" else "Hide tab from strip",
                    onClick = onToggleHide,
                    trailing = {
                        Icon(
                            imageVector = if (device.isHidden) UniSyncIcons.Visibility else UniSyncIcons.VisibilityOff,
                            contentDescription = null,
                            tint = c.text.secondary
                        )
                    }
                )
                SettingsDivider()
                SettingRow(
                    title = "Reset tab preferences",
                    onClick = onResetDevice,
                    trailing = { Icon(Icons.Rounded.RestartAlt, contentDescription = null, tint = c.text.secondary) }
                )
            }

            Spacer(Modifier.height(12.dp))
        }
    }
}
