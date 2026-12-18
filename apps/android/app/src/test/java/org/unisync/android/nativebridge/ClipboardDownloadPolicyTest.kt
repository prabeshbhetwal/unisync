package org.unisync.android.nativebridge

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ClipboardDownloadPolicyTest {
    @Test
    fun customSizeUsesExactBytesAndCannotAccidentallyEnableUnlimited() {
        assertEquals(104_857_600L, DEFAULT_LIMIT_BYTES)
        assertEquals(317L * 1_048_576 + 524_288, "317,5".asLimitBytes())
        for (bytes in listOf(1L, 1024L, DEFAULT_LIMIT_BYTES, 251L * 1_048_576 + 1, UNLIMITED_ATTACHMENT_BYTES - 1)) {
            assertEquals(bytes, bytes.asMiB().asLimitBytes())
        }
        for (value in listOf("", "0", "-1", "NaN", "1e6", "2.3.4", "0.0000001", "8589934592", UNLIMITED_ATTACHMENT_BYTES.asMiB())) {
            assertNull(value.asLimitBytes())
        }
    }

    @Test
    fun onlyARealLimitCanBeRaised() {
        val limited = ClipboardDownloadPolicy(ClipboardDownloadMode.SIZE_LIMIT, DEFAULT_LIMIT_BYTES)
        assertFalse(limited.canRaiseLimitFor(DEFAULT_LIMIT_BYTES))
        assertTrue(limited.canRaiseLimitFor(DEFAULT_LIMIT_BYTES + 1))
        val unlimited = limited.copy(limitBytes = UNLIMITED_ATTACHMENT_BYTES)
        assertTrue(unlimited.unlimited)
        assertTrue(unlimited.allowsTextPaste)
        assertFalse(unlimited.canRaiseLimitFor(Long.MAX_VALUE))
        for (mode in listOf(ClipboardDownloadMode.OFF, ClipboardDownloadMode.TEXT_ONLY)) {
            val policy = ClipboardDownloadPolicy(mode)
            assertFalse(policy.unlimited)
            assertFalse(policy.canRaiseLimitFor(DEFAULT_LIMIT_BYTES + 1))
        }
    }
}
