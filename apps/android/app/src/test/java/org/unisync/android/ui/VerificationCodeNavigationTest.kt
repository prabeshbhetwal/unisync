package org.unisync.android.ui

import android.content.Intent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.otp.OtpNotificationManager
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.screens.CodeEmptyState
import org.unisync.android.ui.screens.codeEmptyState
import org.unisync.android.ui.screens.findNotifiedCode
import org.unisync.android.ui.screens.softwareUpdatesIndex

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h900dp")
class VerificationCodeNavigationTest {
    @Test
    fun notificationOnlyOpensTheMatchingActiveCode() {
        val base = PasteItem("plain", "device", "Test device", 10, "Text", "", null, false, null, false, emptyList(), 0, null, false)
        val target = base.copy(id = "target", expiresAtMs = 30, otpInfo = OtpInfo("123456", "123456"))
        val other = target.copy(id = "other")
        val intent = Intent().putExtra(OtpNotificationManager.EXTRA_OPEN_CODE_ID, target.id)

        val id = MainActivity.extractOpenCodeId(intent, UniSyncForegroundService.TAB_CODES)
        assertEquals(target.id, id)
        assertNull(MainActivity.extractOpenCodeId(intent, UniSyncForegroundService.TAB_SEND))
        assertEquals(target, findNotifiedCode(listOf(other, target, base), requireNotNull(id), 20))
        assertNull(findNotifiedCode(listOf(other, target), target.id, 30))
        assertNull(findNotifiedCode(listOf(base), base.id, 10))
    }

    @Test
    fun emptyCodeStateSeparatesFiltersSetupAndNoCodes() {
        assertEquals(CodeEmptyState.FILTERED, codeEmptyState(true, true, true))
        assertEquals(CodeEmptyState.SETUP, codeEmptyState(false, false, true))
        assertEquals(CodeEmptyState.SETUP, codeEmptyState(false, true, false))
        assertEquals(CodeEmptyState.EMPTY, codeEmptyState(false, true, true))
    }

    @Test
    fun topBarNamesDevicesAndTeam() {
        assertEquals("Devices", topBarTitle(AppTab.CIRCLE))
        assertEquals("Team", topBarTitle(AppTab.TEAMS))
        assertEquals("UniSync", topBarTitle(AppTab.CLIPBOARD))
    }

    @Test
    fun updatesSectionPositionFollowsTheItemsBeforeIt() {
        assertEquals(2, softwareUpdatesIndex(listOf("Search", "Appearance", "Software updates", "Devices")))
        assertEquals(1, softwareUpdatesIndex(listOf("Search", "Software updates", "Devices")))
        assertEquals(-1, softwareUpdatesIndex(listOf("Search", "Devices")))
    }
}
