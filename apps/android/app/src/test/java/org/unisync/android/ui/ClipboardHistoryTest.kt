package org.unisync.android.ui

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.ui.screens.ClipboardHistory
import org.unisync.android.ui.screens.ShelfWorkspaceTransport
import org.unisync.android.ui.state.ClipFilter

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ClipboardHistoryTest {
    private fun image(id: Int) = JSONObject().put("id", "image-$id")
        .put("primary_type", "Image").put("blob_cached", false)
        .put("ocr_text", "Synthetic receipt $id").put("space_id", "work")

    private fun page(items: List<JSONObject>, cursor: String? = null) = JSONObject()
        .put("items", JSONArray(items)).put("next_cursor", cursor).put("has_more", cursor != null)
        .put("spaces_enabled", true).put("effective_space", "work")

    @Test
    fun searchesSyncedImageTextUnderDeviceAndLensAcrossPages() = runBlocking {
        val peer = "a".repeat(32)
        val history = ClipboardHistory("receipt", ClipFilter.MEDIA, peer) { op, args ->
            assertEquals("shelf.query", op)
            assertEquals("receipt", args.getString("query"))
            assertEquals(peer, args.getString("tab"))
            assertEquals("media", args.getString("smart_lens"))
            assertEquals("pinned_first", args.getString("sort_order"))
            assertFalse(args.getBoolean("include_hits"))
            val start = args.optString("cursor").removePrefix("scan.").toIntOrNull() ?: 0
            val end = minOf(241, start + args.getInt("limit"))
            page((start until end).map(::image), if (end < 241) "scan.$end" else null)
        }
        history.load()
        repeat(3) { history.load(append = true) }
        assertFalse(history.hasMore)
        val clips = history.visibleItems(0)
        assertEquals(241, clips.size)
        assertEquals("Synthetic receipt 240", clips.last().ocrText)
        assertFalse(clips.last().blobCached)
        history.load()
        assertEquals(clips, history.visibleItems(0))
    }

    @Test
    fun appliesTheContentTypeAndPinnedFilterBeforePaging() = runBlocking {
        val history = ClipboardHistory("", ClipFilter.IMAGES, null, pinnedOnly = true) { _, args ->
            assertEquals("image", args.getString("type_filter"))
            assertTrue(args.getBoolean("pinned_only"))
            assertFalse(args.has("smart_lens"))
            page(listOf(image(1).put("is_pinned", true)))
        }
        history.load()
        assertEquals(listOf("image-1"), history.visibleItems(0).map { it.id })
    }

    @Test
    fun liveGrantsExpireAndPageFromAnotherSpaceCannotBeMerged() = runBlocking {
        val history = ClipboardHistory("", ClipFilter.PINNED, null) { _, args ->
            assertTrue(args.getBoolean("pinned_only"))
            if (args.has("cursor")) {
                page(listOf(image(80))).put("work_safe", true)
            } else {
                val granted = image(0).put("space_id", "personal")
                    .put("is_bridged", true).put("bridged_expires_at_ms", 500)
                page(listOf(granted) + (1..79).map(::image), "next")
            }
        }
        history.load()
        assertEquals(80, history.visibleItems(499).size)
        assertEquals(79, history.visibleItems(500).size)
        history.load(append = true)
        assertTrue(history.failed)
        assertTrue(history.visibleItems(500).isEmpty())
    }

    @Test
    fun latePageCannotReplaceRefreshedHistory() = runBlocking {
        val waiting = CompletableDeferred<Unit>()
        val resume = CompletableDeferred<Unit>()
        val transport = ShelfWorkspaceTransport { _, args ->
            when {
                args.has("cursor") -> {
                    waiting.complete(Unit)
                    resume.await()
                    page(listOf(image(81)))
                }
                waiting.isCompleted -> page(listOf(image(90)))
                else -> page((1..80).map(::image), "next")
            }
        }
        val history = ClipboardHistory("", ClipFilter.ALL, null, transport = transport)
        history.load()
        val pending = launch { history.load(append = true) }
        withTimeout(5_000) { waiting.await() }
        history.load()
        resume.complete(Unit)
        pending.join()
        assertEquals("image-90", history.visibleItems(0).single().id)
    }

    @Test
    fun firstLoadWaitsForProfileStartupAndQueriesOnlyTheLatestSearch() = runBlocking {
        val starting = CompletableDeferred<Unit>()
        val ready = CompletableDeferred<Unit>()
        val queries = mutableListOf<String>()
        val history = ClipboardHistory("", ClipFilter.ALL, null, awaitStartup = {
            starting.complete(Unit)
            ready.await()
        }) { _, args ->
            queries.add(args.getString("query"))
            page(listOf(image(42)))
        }
        val initial = launch { history.load() }
        withTimeout(5_000) { starting.await() }
        assertTrue(history.loading)
        assertFalse(history.failed)
        assertTrue(queries.isEmpty())
        val search = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { history.search("capture") }
        ready.complete(Unit)
        initial.join()
        search.join()
        assertEquals(listOf("capture"), queries)
        assertFalse(history.failed)
        assertFalse(history.loading)
        assertEquals("image-42", history.visibleItems(0).single().id)
    }

    @Test
    fun missingNativeBridgeFailsClosedAndRetryStartsAtTheHead() = runBlocking {
        var available = false
        val history = ClipboardHistory("", ClipFilter.ALL, null) { _, args ->
            assertFalse(args.has("cursor"))
            if (!available) throw UnsatisfiedLinkError()
            page(listOf(image(1)))
        }
        history.load()
        assertTrue(history.failed)
        assertTrue(history.visibleItems(0).isEmpty())
        available = true
        history.load()
        assertFalse(history.failed)
        assertEquals("image-1", history.visibleItems(0).single().id)
    }

    @Test
    fun failedRefreshKeepsClipsButNotForAnotherSearch() = runBlocking {
        var available = true
        val history = ClipboardHistory("", ClipFilter.ALL, null) { _, _ ->
            check(available) { "Vault is busy" }
            page(listOf(image(1)))
        }
        history.load()
        available = false
        history.load()
        assertTrue(history.failed)
        assertEquals("image-1", history.visibleItems(0).single().id)
        history.search("receipt")
        assertTrue(history.failed)
        assertTrue(history.visibleItems(0).isEmpty())
    }
}
