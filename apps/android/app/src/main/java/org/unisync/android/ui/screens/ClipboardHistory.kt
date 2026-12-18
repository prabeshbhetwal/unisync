package org.unisync.android.ui.screens

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.state.ClipFilter

/** One search and its opaque keyset cursor. Filters must run before the engine cuts the page. */
internal class ClipboardHistory(
    private val query: String,
    private val filter: ClipFilter,
    private val peerId: String?,
    private val transport: ShelfWorkspaceTransport = BridgeShelfWorkspaceTransport
) {
    private var page by mutableStateOf<ShelfQueryResponse?>(null)
    private var generation = 0L
    var loading by mutableStateOf(true)
        private set
    var failed by mutableStateOf(false)
        private set
    val hasMore get() = page?.nextCursor != null
    val hasGrants get() = page?.items?.any { it.isBridged } == true

    fun visibleItems(nowMs: Long): List<PasteItem> {
        val current = page ?: return emptyList()
        return QuickShelfCodec.enforceSpacesVisibility(current.items, current.scope(), nowMs)
            .map { it.pasteItem }
    }

    private fun ShelfQueryResponse.scope() = ShelfSpacesInfo(
        enabled = spacesEnabled, effectiveScope = effectiveSpace, workSafe = workSafe
    )

    suspend fun load(append: Boolean = false) {
        if (append && (loading || !hasMore)) return
        val request = ++generation
        val previous = page.takeIf { append }
        loading = true
        failed = false
        try {
            // Refresh the loaded depth after edits, without combining old and new snapshots.
            val count = if (append) 80 else maxOf(80, page?.items?.size ?: 0)
            val result = withContext(Dispatchers.IO) {
                val items = previous?.items.orEmpty().toMutableList()
                val seen = items.mapTo(HashSet()) { it.id }
                var remaining = count
                var cursor = previous?.nextCursor
                var scope = previous?.scope()
                var batch: ShelfQueryResponse
                do {
                    val args = QuickShelfCodec.encodeQueryArgs(
                        query = query, tab = peerId ?: TAB_ALL, smartLens = filter.smartLens,
                        pinnedOnly = filter == ClipFilter.PINNED, sortOrder = "pinned_first",
                        cursor = cursor, limit = remaining.coerceAtMost(500), includeHits = false
                    )
                    batch = QuickShelfCodec.parseQueryResponse(transport.request("shelf.query", args))
                    check(scope == null || scope == batch.scope())
                    scope = batch.scope()
                    check(batch.nextCursor == null || batch.nextCursor != cursor)
                    items.addAll(batch.items.filter { seen.add(it.id) })
                    remaining -= batch.items.size
                    cursor = batch.nextCursor
                } while (cursor != null && remaining > 0 && batch.items.isNotEmpty() && !append)
                batch.copy(items = items)
            }
            if (generation == request) page = result
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            if (e !is Exception && e !is UnsatisfiedLinkError) throw e
            if (generation == request) {
                page = null
                failed = true
            }
        } finally {
            if (generation == request) loading = false
        }
    }
}
