package org.unisync.android.ui

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.ui.state.PendingDeleteQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class PendingDeleteQueueTest {
    private fun testQueue(
        remove: (String, Boolean) -> Boolean,
        restore: (String) -> Boolean,
        windowMs: Long = 60_000L,
        nowMs: () -> Long = System::currentTimeMillis
    ) = PendingDeleteQueue(windowMs, nowMs).apply {
        engineDelete = { id, local, _, _ -> if (remove(id, local)) JSONObject().put("id", id) else null }
        engineRestore = { id, revision -> check(revision.getString("id") == id); restore(id) }
    }

    @Test
    fun undoDuringNativeDeleteRestoresOnceAfterItReturns() {
        val events = LinkedBlockingQueue<String>()
        val release = CountDownLatch(1)
        val queue = testQueue(
            remove = { id, local ->
                events.add("deleting $id $local")
                check(release.await(5, TimeUnit.SECONDS))
                events.add("deleted $id")
            },
            restore = { events.add("restored $it") }
        )
        val undo = queue.schedule("old", localOnly = true)
        try {
            assertEquals("deleting old true", events.poll(5, TimeUnit.SECONDS))
            queue.undoAll()
            queue.undo("old", undo) // The snackbar is still visible after tapping Recently removed.
            assertTrue(queue.pending.value.isEmpty())
            assertTrue(events.isEmpty())
        } finally {
            release.countDown()
        }
        assertEquals("deleted old", events.poll(5, TimeUnit.SECONDS))
        assertEquals("restored old", events.poll(5, TimeUnit.SECONDS))
        assertTrue(events.isEmpty())
    }

    @Test
    fun newerDeleteWaitsForRestorationAndIgnoresStaleSnackbar() {
        val restoring = CountDownLatch(1)
        val release = CountDownLatch(1)
        val deleted = LinkedBlockingQueue<String>()
        val queue = testQueue(
            remove = { id, _ -> deleted.add(id) },
            restore = {
                restoring.countDown()
                release.await(5, TimeUnit.SECONDS)
            }
        )
        val old = queue.schedule("clip", localOnly = false)
        try {
            assertEquals("clip", deleted.poll(5, TimeUnit.SECONDS))
            queue.undo("clip", old)
            assertTrue(restoring.await(5, TimeUnit.SECONDS))
            queue.schedule("clip", localOnly = false)
            queue.undo("clip", old)
            assertTrue("clip" in queue.pending.value)
            // Unrelated clips can proceed while the first restoration is blocked.
            queue.schedule("other", localOnly = false)
            assertEquals("other", deleted.poll(5, TimeUnit.SECONDS))
        } finally {
            release.countDown()
        }
        assertEquals("clip", deleted.poll(5, TimeUnit.SECONDS))
        assertEquals(setOf("clip", "other"), queue.pending.value.keys)
        queue.undoAll()
    }

    @Test
    fun refusedDeleteNeverRestoresEvenWhenUndoWasRequested() = runBlocking {
        val started = CountDownLatch(1)
        val release = CountDownLatch(1)
        val restored = CountDownLatch(1)
        val queue = testQueue(
            remove = { _, _ ->
                started.countDown()
                release.await(5, TimeUnit.SECONDS)
                false
            },
            restore = { restored.countDown(); true }
        )
        val error = async(start = CoroutineStart.UNDISPATCHED) { queue.failures.first() }
        val undo = queue.schedule("old", localOnly = false)
        assertTrue(started.await(5, TimeUnit.SECONDS))
        queue.undo("old", undo)
        release.countDown()
        assertEquals("Couldn’t remove this clip. Check its original Space.", withTimeout(5_000) { error.await() })
        assertEquals(1L, restored.count)
        assertTrue(queue.pending.value.isEmpty())
    }

    @Test
    fun undoCancelsAQueuedDeleteBeforeTheNativeWrite() = runBlocking {
        val restoring = CountDownLatch(1)
        val release = CountDownLatch(1)
        val deletes = AtomicLong()
        val queue = testQueue(
            remove = { _, _ -> deletes.incrementAndGet(); true },
            restore = {
                restoring.countDown()
                release.await(5, TimeUnit.SECONDS)
            }
        )
        val first = checkNotNull(queue.schedule("clip", localOnly = false))
        withTimeout(5_000) { first.removed.await() }
        queue.undo("clip", first)
        assertTrue(restoring.await(5, TimeUnit.SECONDS))
        val second = checkNotNull(queue.schedule("clip", localOnly = false))
        queue.undo("clip", second)
        release.countDown()
        assertEquals(null, withTimeout(5_000) { second.removed.await() })
        assertEquals(1L, deletes.get())
        assertTrue(queue.pending.value.isEmpty())
    }

    @Test
    fun expiredUndoCannotSkipADeleteWaitingForThePreviousRestore() {
        val clock = AtomicLong(1_000)
        val restoring = CountDownLatch(1)
        val release = CountDownLatch(1)
        val removed = LinkedBlockingQueue<String>()
        val queue = testQueue(
            remove = { id, _ -> removed.add(id) },
            restore = {
                restoring.countDown()
                release.await(5, TimeUnit.SECONDS)
            },
            nowMs = clock::get
        )
        val first = queue.schedule("clip", localOnly = false)
        try {
            assertEquals("clip", removed.poll(5, TimeUnit.SECONDS))
            queue.undo("clip", first)
            assertTrue(restoring.await(5, TimeUnit.SECONDS))
            val second = queue.schedule("clip", localOnly = false)
            clock.addAndGet(60_000)
            queue.undo("clip", second)
        } finally {
            release.countDown()
        }
        assertEquals("clip", removed.poll(5, TimeUnit.SECONDS))
    }

    @Test
    fun expiredUndoCannotRestoreAnOldDeletion() = runBlocking {
        val restored = CountDownLatch(1)
        val queue = testQueue(
            remove = { _, _ -> true },
            restore = { restored.countDown(); true },
            windowMs = 10L
        )
        val undo = queue.schedule("old", localOnly = false)
        withTimeout(5_000) { queue.pending.first { it.isEmpty() } }
        queue.undo("old", undo)
        assertFalse(restored.await(100, TimeUnit.MILLISECONDS))
    }
}
