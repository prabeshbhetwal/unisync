package org.unisync.android.ui

import android.content.Context
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.BuildConfig
import org.unisync.android.ui.theme.UniSyncPrefs

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class UpgradeGuideTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val prefs get() = UniSyncPrefs.prefs(context)

    @Test
    fun finishingSetupSeedsInstalledVersionIncludingMigration() {
        UniSyncPrefs.setOnboardingDone(context, true)
        assertEquals(BuildConfig.VERSION_NAME, prefs.getString(UniSyncPrefs.KEY_GUIDE_VERSION, null))
        assertTrue(takeUpgradeTips(prefs, BuildConfig.VERSION_NAME).isEmpty())
    }

    @Test
    fun existingProfileGetsOnlyMobileChangesOnceEvenAfterDowngrade() {
        prefs.edit().putBoolean(UniSyncPrefs.KEY_ONBOARDING_DONE, true).apply()
        assertEquals(listOf("attachment-limit"), takeUpgradeTips(prefs, "0.9.0").map { it.id })
        for (version in listOf("0.9.0", "0.9.1", "0.8.0", "0.9.1")) {
            assertTrue(takeUpgradeTips(prefs, version).isEmpty())
        }
        assertEquals("0.9.1", prefs.getString(UniSyncPrefs.KEY_GUIDE_VERSION, null))
    }

    @Test
    fun skippedVersionsIncludeOnlyChangesThroughInstalledBuild() {
        val tips = androidTips + listOf(
            UpgradeTip("second", "0.10.0", "Second", "New"),
            UpgradeTip("later", "1.0.0", "Later", "Future")
        )
        assertTrue(takeUpgradeTips(prefs, "0.8.0", tips).isEmpty())
        assertTrue(takeUpgradeTips(prefs, "dev", tips).isEmpty())
        assertEquals(listOf("attachment-limit", "second"), takeUpgradeTips(prefs, "0.10.1", tips).map { it.id })
        assertEquals(listOf("mobile-workspace"), takeUpgradeTips(prefs, "0.11.0", tips).map { it.id })
        assertTrue(takeUpgradeTips(prefs, "0.11.0", tips).isEmpty())
        assertEquals(listOf("later"), takeUpgradeTips(prefs, "1.0.0", tips).map { it.id })
    }
}
