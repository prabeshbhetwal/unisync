package org.unisync.android.ui

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.unisync.android.ui.state.PendingDeleteQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong

class PendingDeleteQueueTest {
    @Test
    fun undoDuringNativeDeleteRestoresOnceAfterItReturns() {
        val events = LinkedBlockingQueue<String>()
        val release = CountDownLatch(1)
        val queue = PendingDeleteQueue(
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
            undo() // The snackbar is still visible after tapping Recently removed.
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
        val queue = PendingDeleteQueue(
            remove = { id, _ -> deleted.add(id) },
            restore = {
                restoring.countDown()
                release.await(5, TimeUnit.SECONDS)
            }
        )
        val old = queue.schedule("clip", localOnly = false)
        try {
            assertEquals("clip", deleted.poll(5, TimeUnit.SECONDS))
            old()
            assertTrue(restoring.await(5, TimeUnit.SECONDS))
            queue.schedule("clip", localOnly = false)
            old()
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
        val queue = PendingDeleteQueue(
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
        undo()
        release.countDown()
        assertEquals("Couldn't remove this clip", withTimeout(5_000) { error.await() })
        assertEquals(1L, restored.count)
        assertTrue(queue.pending.value.isEmpty())
    }

    @Test
    fun expiredUndoCannotSkipADeleteWaitingForThePreviousRestore() {
        val clock = AtomicLong(1_000)
        val restoring = CountDownLatch(1)
        val release = CountDownLatch(1)
        val removed = LinkedBlockingQueue<String>()
        val queue = PendingDeleteQueue(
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
            first()
            assertTrue(restoring.await(5, TimeUnit.SECONDS))
            val second = queue.schedule("clip", localOnly = false)
            clock.addAndGet(60_000)
            second()
        } finally {
            release.countDown()
        }
        assertEquals("clip", removed.poll(5, TimeUnit.SECONDS))
    }

    @Test
    fun expiredUndoCannotRestoreAnOldDeletion() = runBlocking {
        val restored = CountDownLatch(1)
        val queue = PendingDeleteQueue(
            remove = { _, _ -> true },
            restore = { restored.countDown(); true },
            windowMs = 10L
        )
        val undo = queue.schedule("old", localOnly = false)
        withTimeout(5_000) { queue.pending.first { it.isEmpty() } }
        undo()
        assertFalse(restored.await(100, TimeUnit.MILLISECONDS))
    }
}
