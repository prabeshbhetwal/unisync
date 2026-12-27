package org.unisync.android.ui

import android.content.Context
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowToast
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.state.VaultWork
import org.unisync.android.ui.state.isVaultBackup
import org.unisync.android.ui.theme.UniSyncPrefs

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class VaultRestoreTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val context: Context = ApplicationProvider.getApplicationContext()

    private fun file(content: String) = Uri.fromFile(folder.newFile().apply { writeText(content) })

    @Test
    fun firstRunRestoreTellsAnExportedBackupFromADeviceArchive() {
        assertTrue(isVaultBackup(context, file("UNISYNC1 encrypted clips")))
        assertFalse(isVaultBackup(context, file("age-encryption.org/v1")))
        assertFalse(isVaultBackup(context, file("UNI")))
    }

    @Test
    fun aFailedFirstRestoreLeavesSetupOpenAndUpgradesNeverSeeIt() {
        val profile = UniSyncForegroundService.profileDirectory(context)
        try {
            assertTrue(profile.mkdirs())
            assertTrue("a phone set up by an earlier version", UniSyncForegroundService.hasProfile(context))

            UniSyncPrefs.setSetupUnfinished(context, true)
            assertFalse(UniSyncForegroundService.hasProfile(context))

            assertTrue(AndroidMigrationModel().startFresh(context))
            assertTrue(UniSyncForegroundService.hasProfile(context))
        } finally {
            profile.deleteRecursively()
            UniSyncPrefs.prefs(context).edit().clear().commit()
        }
    }

    @Test
    fun aResultIsAnnouncedOnlyWhenItsScreenWasLeft() {
        VaultWork.visible = true
        VaultWork.success = "Restored 2 clips."
        VaultWork.announceIfLeft(context)
        assertNull(ShadowToast.getTextOfLatestToast())

        VaultWork.progress = "Verifying and merging…"
        VaultWork.leave()
        assertEquals("Restored 2 clips.", VaultWork.success)
        VaultWork.progress = null
        VaultWork.announceIfLeft(context)
        assertEquals("Restored 2 clips.", ShadowToast.getTextOfLatestToast())
        assertNull(VaultWork.success)
    }
}
