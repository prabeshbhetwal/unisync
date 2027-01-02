package org.unisync.android.ui.screens

import android.content.ClipData
import android.content.Context
import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import org.unisync.android.ui.components.SecureWindow
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import org.unisync.android.clipboard.LocalAttachment
import org.unisync.android.clipboard.writeOwnedClip
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.absoluteTime
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.relativeTime
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.File

private enum class InboxTab { INBOX, HISTORY }

private fun JSONObject.rows(key: String): List<JSONObject> {
    val array = optJSONArray(key) ?: return emptyList()
    return List(array.length()) { array.getJSONObject(it) }
}

private fun JSONObject.optional(key: String): String? =
    if (isNull(key)) null else optString(key).takeIf { it.isNotBlank() }

internal class InboxItem(json: JSONObject) {
    val id = json.getString("id")
    val kind = json.getString("kind")
    val size = formatBytes(json.getLong("bytes"))
    val sensitive = json.getBoolean("sensitive")
    val title = json.optional("title") ?: if (sensitive) "Sensitive item" else kind
    val read = json.optBoolean("read")
    val saved = json.optBoolean("saved")
}

internal class Delivery(json: JSONObject) {
    val id = json.getString("id")
    val teamId = json.getString("teamId")
    val team = json.getString("team")
    val sender = json.getString("sender")
    val device = json.getString("device")
    val time = json.getLong("time")
    val expires = json.optLong("expires").takeIf { it > 0 }
    val note = json.optional("note")
    val items = json.rows("items").map(::InboxItem)
    val size = formatBytes(json.optLong("bytes"))
    val count = json.optInt("count")
    val accepted = json.optInt("accepted")
    val receipt = json.optional("receipt")
    val status = when (val status = json.optString("status")) {
        "accepted_verified" -> "Received"
        "streaming" -> "Receiving"
        "awaiting_consent" -> "Awaiting consent"
        else -> status.replace('_', ' ').replaceFirstChar { it.uppercase() }
    }

    fun args(item: InboxItem? = null) = JSONObject().put("dispatchId", id).put("teamId", teamId).apply {
        if (item != null) put("itemId", item.id) else put("offeredAt", time)
    }

    fun matches(other: Delivery) = id == other.id && teamId == other.teamId && time == other.time
}

internal data class InboxSnapshot(
    val offers: List<Delivery> = emptyList(),
    val bundles: List<Delivery> = emptyList(),
    val history: List<Delivery> = emptyList(),
    val canPromote: Boolean = false
)

internal object TeamInboxWire {
    fun parseSnapshot(data: JSONObject): InboxSnapshot = InboxSnapshot(
        offers = data.rows("offers").map(::Delivery),
        bundles = data.rows("bundles").map(::Delivery),
        history = data.rows("history").map(::Delivery),
        canPromote = data.optBoolean("canPromote")
    )

    fun respondArgs(delivery: Delivery, acceptedItemIds: Set<String>?): JSONObject =
        delivery.args()
            .put("action", if (acceptedItemIds == null) "decline" else "accept")
            .put("itemIds", JSONArray(acceptedItemIds.orEmpty().toList()))

    fun promoteArgs(delivery: Delivery, item: InboxItem): JSONObject =
        delivery.args(item).put("consent", true).put("reveal", item.sensitive)

    fun dismissArgs(delivery: Delivery, item: InboxItem): JSONObject =
        delivery.args(item)
}

private data class InboxDetail(val delivery: Delivery, val item: InboxItem, val body: JSONObject, val image: ImageBitmap?)
private data class InboxPrompt(val title: String, val message: String, val confirm: String, val run: () -> Unit)

private suspend fun inboxRequest(op: String, args: JSONObject = JSONObject()) = withContext(Dispatchers.IO) {
    UniSyncBridge.workspace("inbox.$op", args)
}

private fun previewImage(encoded: String): ImageBitmap? {
    val bytes = Base64.decode(encoded, Base64.DEFAULT)
    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    if (options.outWidth <= 0 || options.outHeight <= 0) return null
    options.inJustDecodeBounds = false
    while (maxOf(options.outWidth, options.outHeight) / options.inSampleSize.coerceAtLeast(1) > 1200) {
        options.inSampleSize = options.inSampleSize.coerceAtLeast(1) * 2
    }
    return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)?.asImageBitmap()
}

// A FileProvider URI needs to survive switching to the paste destination. Only a
// successful clipboard write gets that short lifetime. Everything else is discarded.
private object InboxImages {
    private val cleanup = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private data class Published(val file: File, val dispatchId: String, val itemId: String)
    @Volatile private var published: Published? = null
    private val staging = mutableSetOf<File>()

    private fun directory(context: Context) = File(context.cacheDir, "clipboard-items/team")

    fun sweep(context: Context, deliveries: List<Delivery>? = null, replace: Boolean = false) {
        val current = published
        if (current != null && (replace || deliveries?.none { bundle ->
                bundle.id == current.dispatchId && bundle.items.any { it.id == current.itemId }
            } == true)) {
            published = null
        }
        val folder = directory(context)
        // Never remove a copy still being written, even during a rapid screen change.
        cleanup.launch {
            synchronized(staging) {
                folder.listFiles()?.forEach { file ->
                    if (file.isFile && file != published?.file && file !in staging) file.delete()
                }
            }
        }
    }

    suspend fun copy(context: Context, encoded: String, shown: InboxDetail, stillVisible: () -> Boolean): Boolean {
        var temporary: File? = null
        var committed = false
        sweep(context)
        try {
            val clip = withContext(Dispatchers.IO) {
                val bytes = Base64.decode(encoded, Base64.DEFAULT)
                val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
                val mime = checkNotNull(options.outMimeType)
                check(options.outWidth > 0 && options.outHeight > 0 && mime.startsWith("image/"))
                val extension = mime.substringAfter('/').filter(Char::isLetterOrDigit).ifEmpty { "png" }
                val folder = directory(context).apply { mkdirs() }
                val file = synchronized(staging) {
                    File.createTempFile("image-", ".$extension", folder).also {
                        staging.add(it)
                        temporary = it
                    }
                }
                file.writeBytes(bytes)
                ClipData("Team image", arrayOf(mime), ClipData.Item(LocalAttachment(file, mime).uri(context)))
            }
            if (!stillVisible()) return false
            val recheck = shown.delivery.args(shown.item).put("consent", true)
                .put("reveal", shown.item.sensitive).put("checkOnly", true)
            if (!inboxRequest("copy", recheck).getBoolean("allowed")) return false
            val remaining = shown.delivery.expires?.let { it - System.currentTimeMillis() } ?: 60_000L
            if (!stillVisible() || remaining <= 0L) return false
            context.writeOwnedClip(clip, sensitive = shown.item.sensitive)
            val copy = Published(checkNotNull(temporary), shown.delivery.id, shown.item.id)
            published = copy
            committed = true
            cleanup.launch {
                delay(minOf(60_000L, remaining))
                copy.file.delete()
            }
            sweep(context)
            return true
        } finally {
            temporary?.let { file ->
                withContext(NonCancellable + Dispatchers.IO) {
                    synchronized(staging) { staging.remove(file) }
                    if (!committed) file.delete()
                }
            }
        }
    }
}

internal data class InboxSenderFilter(
    val teamId: String,
    val sender: String?,
    val device: String?,
    val label: String
) {
    fun matches(teamId: String, sender: String, device: String): Boolean =
        this.teamId == teamId && (this.sender == null || this.sender == sender) &&
            (this.device == null || this.device == device)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TeamInboxScreen(
    actions: ClipActions,
    modifier: Modifier = Modifier,
    initialSender: InboxSenderFilter? = null
) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var tab by remember { mutableStateOf(InboxTab.INBOX) }
    var team by remember { mutableStateOf<String?>(null) }
    var senderCleared by androidx.compose.runtime.saveable.rememberSaveable(initialSender) { mutableStateOf(false) }
    val senderFilter = initialSender.takeUnless { senderCleared }
    var snapshot by remember { mutableStateOf(InboxSnapshot()) }
    var detail by remember { mutableStateOf<InboxDetail?>(null) }
    var inspected by remember { mutableStateOf<Delivery?>(null) }
    var prompt by remember { mutableStateOf<InboxPrompt?>(null) }
    var busy by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(true) }
    var failed by remember { mutableStateOf(false) }
    var actionError by remember { mutableStateOf<String?>(null) }
    var refresh by remember { mutableIntStateOf(0) }

    val version by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    var showTeamSetup by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }
    var hasMembership by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(version, refresh, showTeamSetup) {
        if (showTeamSetup) return@LaunchedEffect
        hasMembership = try {
            teamsCall("state").getJSONArray("teams").length() > 0
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
    }
    if (showTeamSetup) TeamSetupDialog { showTeamSetup = false }
    var privacyEpoch by remember { mutableIntStateOf(0) }

    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) {
        privacyEpoch++
        prompt = null
        detail = null
        inspected = null
    }

    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { InboxImages.sweep(context) }
    DisposableEffect(context) {
        InboxImages.sweep(context)
        onDispose { InboxImages.sweep(context) }
    }

    LaunchedEffect(lifecycle, tab, refresh, busy, version) {
        if (busy) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                try {
                    val data = inboxRequest(if (tab == InboxTab.INBOX) "list" else "history")
                    snapshot = TeamInboxWire.parseSnapshot(data)
                    inspected = inspected?.takeIf { shown -> snapshot.offers.any { it.matches(shown) } }
                    detail = detail?.let { shown ->
                        val bundle = snapshot.bundles.firstOrNull { it.matches(shown.delivery) } ?: return@let null
                        bundle.items.firstOrNull { it.id == shown.item.id && it.sensitive == shown.item.sensitive }
                            ?.let { shown.copy(delivery = bundle, item = it) }
                    }
                    if (tab == InboxTab.INBOX) InboxImages.sweep(context, snapshot.bundles)
                    failed = false
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    failed = true
                    // Keep redacted rows through transient outages, but don't keep a
                    // revealed item on screen when its membership can't be verified.
                    detail = null
                    inspected = null
                    prompt = null
                }
                loading = false
                val expiry = (snapshot.offers + snapshot.bundles).mapNotNull { it.expires }.minOrNull()
                val untilExpiry = expiry?.minus(System.currentTimeMillis()) ?: 30_000L
                val interval = if (detail != null || inspected != null) 8_000L else 30_000L
                delay(if (failed) 8_000L else untilExpiry.coerceIn(1_000L, interval))
            }
        }
    }

    fun perform(block: suspend () -> Unit) {
        if (busy) return
        busy = true
        actionError = null
        scope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (error: Exception) {
                actions.rejectFeedback()
                val message = (error as? IllegalStateException)?.message
                    ?: "Couldn’t complete that action. Refresh the inbox and try again."
                if (detail == null) actions.message(message) else actionError = message
            } finally {
                busy = false
                refresh++
            }
        }
    }

    fun save(delivery: Delivery, selected: List<InboxItem>) {
        if (!snapshot.canPromote) return
        val label = if (selected.size == 1) "this item" else "these ${selected.size} items"
        prompt = InboxPrompt("Save to Personal?", "Add $label to your personal history. Your paired devices may sync a copy.", "Save") {
            perform {
                var missing = false
                for (item in selected) {
                    val result = inboxRequest("promote", TeamInboxWire.promoteArgs(delivery, item))
                    if (!result.optBoolean("attachmentAvailable", true)) missing = true
                }
                detail = null
                actions.confirmFeedback()
                actions.message(if (missing) "Saved to Personal. Some attachments are unavailable." else "Saved to Personal")
            }
        }
    }

    fun respond(delivery: Delivery, ids: Set<String>?) {
        perform {
            inboxRequest("respond", TeamInboxWire.respondArgs(delivery, ids))
            inspected = null
            actions.confirmFeedback()
            actions.message(if (ids == null) "Offer declined" else "Accepted. Items appear here after verification.")
        }
    }

    fun view(delivery: Delivery, item: InboxItem) {
        perform {
            val epoch = privacyEpoch
            val data = inboxRequest("view", delivery.args(item).put("reveal", item.sensitive))
            val image = withContext(Dispatchers.Default) { data.optional("image")?.let(::previewImage) }
            if (data.has("image")) data.put("image", true) // Release the encoded image after downsampling.
            if (epoch == privacyEpoch && lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) {
                snapshot = snapshot.copy(canPromote = data.optBoolean("canPromote"))
                detail = InboxDetail(delivery, item, data, image)
            }
        }
    }

    val teams = (snapshot.offers + snapshot.bundles + snapshot.history).associate { it.teamId to it.team }
    val selected = team?.takeIf { it in teams }
    fun includes(delivery: Delivery): Boolean =
        (selected == null || selected == delivery.teamId) &&
            (senderFilter?.matches(delivery.teamId, delivery.sender, delivery.device) != false)

    val offers = snapshot.offers.filter(::includes)
    val bundles = snapshot.bundles.filter(::includes)
    val history = snapshot.history.filter(::includes)
    val unread = bundles.sumOf { d -> d.items.count { !it.read } }

    LazyColumn(
        modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = UniSyncSpacing.screen, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        item {
            SegmentedControl(InboxTab.entries, tab, { if (it == InboxTab.INBOX) "Inbox" else "History" }, {
                if (tab != it && !busy) {
                    tab = it
                    team = null
                    inspected = null
                    snapshot = InboxSnapshot()
                    loading = true
                }
            }, Modifier.fillMaxWidth())
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    if (tab == InboxTab.INBOX) "Accepting keeps items here. Only Copy or Save moves them out."
                    else "Recent incoming transfers, including declined offers.",
                    Modifier.weight(1f), color = UniSyncTheme.colors.text.secondary, style = MaterialTheme.typography.bodySmall
                )
                TextButton(enabled = !busy, onClick = { loading = true; refresh++ }) { Text("Refresh") }
            }
            if (senderFilter != null) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("From ${senderFilter.label}", modifier = Modifier.weight(1f))
                    TextButton(onClick = { senderCleared = true }) { Text("Clear filter") }
                }
            } else if (teams.size > 1) {
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(selected == null, { team = null }, { Text("All teams") })
                    teams.forEach { (id, name) ->
                        FilterChip(selected == id, { team = id }, { Text(name) })
                    }
                }
            }
            if (hasMembership == false) {
                TextButton(onClick = { showTeamSetup = true }) { Text("Create or join a team") }
            }
            if (busy || loading) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
        if (failed) {
            item { Text("Couldn’t refresh your inbox. Try again.", color = MaterialTheme.colorScheme.error) }
        } else if (!loading && offers.isEmpty() && bundles.isEmpty() && history.isEmpty()) {
            item {
                UniSyncCard(Modifier.fillMaxWidth()) {
                    Icon(UniSyncIcons.ShieldIdle, null, tint = UniSyncTheme.colors.accent.fg)
                    Text(when {
                        hasMembership == false -> "No teams yet"
                        senderFilter != null -> "No items match this sender"
                        tab == InboxTab.INBOX -> "You’re all caught up"
                        else -> "No transfers yet"
                    }, Modifier.padding(top = 8.dp), style = MaterialTheme.typography.titleMedium)
                    if (hasMembership != false && senderFilter == null) {
                        Text("Items your teammates send to this device will appear here.", style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
        }
        if (offers.isNotEmpty()) item { SectionLabel("Awaiting your decision · ${offers.size}") }
        items(offers, key = { "offer-${it.id}" }) { offer ->
            val revealed = inspected?.takeIf { it.id == offer.id }
            OfferCard(revealed ?: offer, revealed != null, busy, onInspect = {
                if (revealed != null) inspected = null
                else perform {
                    val epoch = privacyEpoch
                    val data = inboxRequest("inspectOffer", offer.args().put("reveal", true))
                    if (privacyEpoch == epoch && lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) inspected = Delivery(data)
                }
            }, onAccept = { respond(offer, it) }, onDecline = {
                prompt = InboxPrompt("Decline this offer?", "None of these items will be received.", "Decline") { respond(offer, null) }
            })
        }
        if (bundles.isNotEmpty()) item { SectionLabel("Received · $unread unread") }
        items(bundles, key = { "bundle-${it.id}" }) { delivery ->
            UniSyncCard(Modifier.fillMaxWidth()) {
                DeliveryHeader(delivery)
                delivery.items.forEach { item ->
                    HorizontalDivider(Modifier.padding(vertical = 6.dp))
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f).clickable(enabled = !busy, role = Role.Button) {
                            view(delivery, item)
                        }.padding(vertical = 8.dp)) {
                            Text(item.title, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleSmall)
                            Text("${item.kind} · ${item.size}" + if (item.saved) " · Saved" else if (!item.read) " · Unread" else "",
                                style = MaterialTheme.typography.bodySmall, color = UniSyncTheme.colors.text.secondary)
                        }
                        TextButton(enabled = !busy, onClick = { view(delivery, item) }) {
                            Text(if (item.sensitive) "Inspect" else "View")
                        }
                        if (!item.read) {
                            IconButton(enabled = !busy, onClick = {
                                perform {
                                    inboxRequest("read", delivery.args(item))
                                    actions.message("Marked as read")
                                }
                            }) { Icon(UniSyncIcons.Check, contentDescription = "Mark as read") }
                        }
                    }
                }
                val unsaved = delivery.items.filterNot { it.saved }
                if (snapshot.canPromote && unsaved.size > 1 && unsaved.none { it.sensitive }) {
                    OutlinedButton(onClick = { save(delivery, unsaved) }, enabled = !busy, modifier = Modifier.fillMaxWidth()) {
                        Text("Save all to Personal")
                    }
                }
            }
        }
        items(history, key = { "past-${it.id}" }) { past ->
            UniSyncCard(Modifier.fillMaxWidth()) {
                DeliveryHeader(past)
                UniSyncPill(past.status, style = if (past.status == "Received") PillStyle.SUCCESS else PillStyle.NEUTRAL)
                Text(if (past.status == "Received") "${past.accepted} of ${past.count} received · ${past.size} offered"
                    else "${past.count} offered · ${past.size}", style = MaterialTheme.typography.bodySmall)
                if (past.receipt != null) Text("Delivery verified", style = MaterialTheme.typography.labelSmall)
            }
        }
    }

    if (inspected != null || detail != null) SecureWindow()
    detail?.let { shown ->
        val delivery = shown.delivery
        val item = shown.item
        ModalBottomSheet(
            onDismissRequest = { detail = null },
            containerColor = UniSyncTheme.colors.surface.base,
            contentColor = UniSyncTheme.colors.text.primary
        ) {
            Column(Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState())
                .padding(horizontal = UniSyncSpacing.screen).padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("${item.kind} · ${item.size}", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                    UniSyncIconButton(UniSyncIcons.Close, "Close", { detail = null })
                }
                Text("${delivery.sender} · ${delivery.team} · ${absoluteTime(delivery.time)}", style = MaterialTheme.typography.bodySmall)
                if (item.sensitive) UniSyncPill("Sensitive item", style = PillStyle.WARNING, icon = UniSyncIcons.ShieldIdle)
                shown.body.optional("note")?.let { Text(it, style = MaterialTheme.typography.bodyMedium) }
                shown.image?.let { Image(it, "Shared image", Modifier.fillMaxWidth().heightIn(max = 340.dp)) }
                if (shown.image == null && shown.body.has("image")) Text("This image can’t be previewed on this device.")
                shown.body.optional("notice")?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                actionError?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                val text = shown.body.optional("text") ?: shown.body.optional("preview") ?: shown.body.optional("ocr")
                if (text != null) {
                    Text(text, Modifier.fillMaxWidth(),
                        fontFamily = if (shown.body.optBoolean("code")) FontFamily.Monospace else FontFamily.Default)
                }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (shown.body.optBoolean("canCopy")) {
                    Button(modifier = Modifier.fillMaxWidth(), enabled = !busy, onClick = {
                        perform {
                            val data = inboxRequest("copy", delivery.args(item).put("consent", true).put("reveal", item.sensitive))
                            fun current() = detail === shown && lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) &&
                                (delivery.expires == null || delivery.expires > System.currentTimeMillis())
                            if (!current()) return@perform
                            val image = data.optional("image")
                            val copied = if (image != null) {
                                InboxImages.copy(context, image, shown, ::current)
                            } else {
                                context.writeTextClip("UniSync", data.getString("text"), sensitive = item.sensitive)
                                InboxImages.sweep(context, replace = true)
                                true
                            }
                            if (copied) {
                                detail = null
                                actions.confirmFeedback()
                                actions.message(if (image != null) "Image copied for up to one minute" else "Copied")
                            }
                        }
                    }) {
                        Text(when (item.kind) {
                            "Image" -> "Copy image"
                            "File" -> "Copy file names"
                            else -> "Copy text"
                        })
                    }
                }
                if (!item.saved && !snapshot.canPromote) {
                    Text("Personal is unavailable in this Space or on this device.", style = MaterialTheme.typography.bodySmall)
                } else {
                    OutlinedButton(onClick = { save(delivery, listOf(item)) }, enabled = !busy && !item.saved, modifier = Modifier.fillMaxWidth()) {
                        Text(if (item.saved) "Saved" else "Save to Personal")
                    }
                }
                TextButton(enabled = !busy, modifier = Modifier.fillMaxWidth(), onClick = {
                    prompt = InboxPrompt("Dismiss from inbox?", "This removes the item from your inbox. Saved copies will stay in Personal.", "Dismiss") {
                        perform {
                            inboxRequest("dismiss", delivery.args(item))
                            detail = null
                            actions.message("Dismissed from Team Inbox")
                        }
                    }
                }) { Text("Dismiss from inbox", color = MaterialTheme.colorScheme.error) }
            }
        }
    }

    prompt?.let { dialog ->
        AlertDialog(onDismissRequest = { prompt = null }, title = { Text(dialog.title) }, text = { Text(dialog.message) },
            confirmButton = { TextButton(onClick = { prompt = null; dialog.run() }) { Text(dialog.confirm) } },
            dismissButton = { TextButton(onClick = { prompt = null }) { Text("Cancel") } })
    }
}

@Composable
private fun DeliveryHeader(delivery: Delivery) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(delivery.sender, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(relativeTime(delivery.time), style = MaterialTheme.typography.labelSmall, color = UniSyncTheme.colors.text.secondary)
    }
    Text("${delivery.team} · ${delivery.device}", style = MaterialTheme.typography.bodySmall, color = UniSyncTheme.colors.accent.fg)
    delivery.note?.let { Text(it, Modifier.padding(top = 6.dp), style = MaterialTheme.typography.bodyMedium) }
    delivery.expires?.let { Text("Expires ${absoluteTime(it)}", style = MaterialTheme.typography.bodySmall) }
    Spacer(Modifier.height(6.dp))
}

@Composable
internal fun OfferCard(
    offer: Delivery, revealed: Boolean, busy: Boolean, onInspect: () -> Unit,
    onAccept: (Set<String>) -> Unit, onDecline: () -> Unit
) {
    // Saved, so an item the user unticked stays unticked after scrolling or rotating.
    var unticked by rememberSaveable(offer.id, offer.teamId, offer.time, offer.items.map { it.id }) {
        mutableStateOf(emptyList<String>())
    }
    val chosen = offer.items.map { it.id }.toSet() - unticked.toSet()
    UniSyncCard(Modifier.fillMaxWidth(), borderColor = UniSyncTheme.colors.accent.border) {
        DeliveryHeader(offer)
        if (offer.items.any { it.sensitive }) {
            TextButton(onClick = onInspect, enabled = !busy) {
                Text(if (revealed) "Hide sensitive previews" else "Inspect sensitive previews")
            }
        }
        offer.items.forEach { item ->
            Row(Modifier.fillMaxWidth().toggleable(item.id in chosen, enabled = !busy, role = Role.Checkbox) {
                unticked = if (it) unticked - item.id else unticked + item.id
            }.padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Checkbox(checked = item.id in chosen, onCheckedChange = null, enabled = !busy, colors = CheckboxDefaults.colors(uncheckedColor = UniSyncTheme.colors.border.control))
                Column(Modifier.weight(1f).padding(start = 12.dp)) {
                    Text(item.title, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleSmall)
                    Text("${item.kind} · ${item.size}" + if (item.sensitive) " · Sensitive" else "",
                        color = UniSyncTheme.colors.text.secondary, style = MaterialTheme.typography.bodySmall)
                }
            }
        }
        Row(Modifier.fillMaxWidth().padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(onClick = onDecline, enabled = !busy) { Text("Decline", color = MaterialTheme.colorScheme.error) }
            Button(onClick = { onAccept(chosen) }, enabled = !busy && chosen.isNotEmpty(), modifier = Modifier.weight(1f)) {
                Text(if (offer.items.size == 1) "Accept" else "Accept ${chosen.size} of ${offer.items.size}")
            }
        }
    }
}
