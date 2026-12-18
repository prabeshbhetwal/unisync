package org.unisync.android.clipboard

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ImageTextTest {
    @Test fun samplesBothOrientationsAndRejectsInvalidDimensions() {
        assertEquals(1, ImageText.sampleSize(2048, 100))
        assertEquals(2, ImageText.sampleSize(100, 2049))
        assertEquals(4, ImageText.sampleSize(4160, 3120))
        assertEquals(1048576, ImageText.sampleSize(Int.MAX_VALUE, 1))
        assertThrows(IllegalArgumentException::class.java) { ImageText.sampleSize(-1, 1) }
    }

    @Test fun bundledModelInstallsOfflineAndRepairsInterruptedOrCorruptWrites() {
        val context = RuntimeEnvironment.getApplication()
        val root = ImageText.installModel(context)
        assertEquals(context.noBackupFilesDir, root.parentFile)
        val model = File(root, "tessdata/eng.traineddata")
        val original = model.readBytes()
        model.writeText("incomplete")
        ImageText.installModel(context)
        assertEquals(true, original.contentEquals(model.readBytes()))
        model.writeBytes(ByteArray(original.size))
        ImageText.installModel(context)
        assertEquals(true, original.contentEquals(model.readBytes()))
    }
}
