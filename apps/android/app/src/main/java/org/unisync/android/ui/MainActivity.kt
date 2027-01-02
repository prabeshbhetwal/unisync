package org.unisync.android.ui

import android.content.ClipboardManager
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.compose.ui.graphics.toArgb
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.canAutoCaptureOnFocus
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.otp.OtpNotificationManager
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.screens.TeamsScreenModel
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncTheme
import org.unisync.android.ui.theme.rememberUniSyncPrefsState
import org.unisync.android.ui.theme.resolveDarkTheme

/**
 * Single-activity Compose host. UI lives in `ui/UniSyncApp.kt` plus the `ui/screens`,
 * `ui/components` and `ui/state` packages; the theme in `ui/theme` (Encrypted Precision, DESIGN.md §10).
 */
class MainActivity : ComponentActivity() {
    private val teams by viewModels<TeamsScreenModel>()
    private var profileReady by mutableStateOf(false)
    private var requestedTab by mutableStateOf<String?>(null)
    private var requestedCodeId by mutableStateOf<String?>(null)
    private val migration by viewModels<AndroidMigrationModel>()
    private var resumed = false
    private var emptyReadRetry: Job? = null
    private val clipboardListener = ClipboardManager.OnPrimaryClipChangedListener { captureWhileFocused() }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val systemDark = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
            Configuration.UI_MODE_NIGHT_YES
        if (savedInstanceState == null) teams.receiveInviteIntent(intent, ignoreHistory = true)
        val initialCanvas = UniSyncPrefs.resolveColors(this, systemDark).surface.canvas
        window.setBackgroundDrawable(ColorDrawable(initialCanvas.toArgb()))
        requestedTab = if (savedInstanceState == null) {
            extractOpenTab(intent, ignoreLaunchedFromHistory = true)
        } else {
            savedInstanceState.getString(UniSyncForegroundService.EXTRA_OPEN_TAB)
        }
        requestedCodeId = if (savedInstanceState == null) extractOpenCodeId(intent, requestedTab)
            else savedInstanceState.getString(OtpNotificationManager.EXTRA_OPEN_CODE_ID)
        startProfile(justSetUp = false)

        clipboardManager(this).addPrimaryClipChangedListener(clipboardListener)

        setContent {
            val prefs = rememberUniSyncPrefsState()
            val dark = resolveDarkTheme(prefs.themeMode)
            var showMigration by rememberSaveable { mutableStateOf(false) }

            // Edge-to-edge with transparent bars; icon contrast follows the in-app theme.
            DisposableEffect(dark) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { dark },
                    navigationBarStyle = SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { dark }
                )
                onDispose { }
            }

            if (showMigration && !profileReady) {
                UniSyncTheme(themeMode = prefs.themeMode, accent = prefs.accent) {
                    AndroidMigrationScreen(
                        model = migration,
                        onReady = {
                            teams.clearJoin()
                            showMigration = false
                            prefs.updateOnboardingDone(true)
                            startProfile(justSetUp = true)
                        },
                        onBack = { showMigration = false }
                    )
                }
            } else {
                UniSyncApp(
                    prefs = prefs,
                    profileReady = profileReady,
                    requestedTab = requestedTab,
                    requestedCodeId = requestedCodeId,
                    onConsumeRequestedTab = {
                        requestedTab = null
                        requestedCodeId = null
                        intent?.removeExtra(OtpNotificationManager.EXTRA_OPEN_CODE_ID)
                        intent?.removeExtra(UniSyncForegroundService.EXTRA_OPEN_TAB)
                    },
                    onEnsureProfile = {
                        if (!profileReady) {
                            migration.startFresh(this)
                            startProfile(justSetUp = true)
                        }
                    },
                    onOpenMigration = if (!profileReady) ({ showMigration = true }) else null
                )
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        // Only a request still waiting for Compose should survive recreation.
        requestedTab?.let { outState.putString(UniSyncForegroundService.EXTRA_OPEN_TAB, it) }
        requestedCodeId?.let { outState.putString(OtpNotificationManager.EXTRA_OPEN_CODE_ID, it) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        teams.receiveInviteIntent(intent, ignoreHistory = false)
        extractOpenTab(intent, ignoreLaunchedFromHistory = false)?.let { tab ->
            requestedCodeId = extractOpenCodeId(intent, tab)
            requestedTab = tab
        }
    }

    companion object {
        internal fun extractOpenCodeId(intent: Intent?, tab: String?): String? =
            if (tab == UniSyncForegroundService.TAB_CODES) {
                intent?.getStringExtra(OtpNotificationManager.EXTRA_OPEN_CODE_ID)
                    ?.takeIf { it.isNotBlank() && it.length <= 256 }
            } else null

        internal fun extractOpenTab(intent: Intent?, ignoreLaunchedFromHistory: Boolean): String? {
            if (intent == null) return null
            if (ignoreLaunchedFromHistory && (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
                return null
            }
            return intent.getStringExtra(UniSyncForegroundService.EXTRA_OPEN_TAB)
                ?.trim()
                ?.takeIf { it.isNotEmpty() }
        }
    }

    private fun startProfile(justSetUp: Boolean) {
        profileReady = UniSyncForegroundService.hasProfile(this)
        // Opening or rotating the app must not undo Stop.
        if (profileReady) {
            if (justSetUp) UniSyncForegroundService.start(this) else UniSyncForegroundService.resumeIfAllowed(this)
        }
        captureWhileFocused()
        reportClipboardFocus()
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        captureWhileFocused()
        reportClipboardFocus()
    }

    override fun onPause() {
        resumed = false
        emptyReadRetry?.cancel()
        reportClipboardFocus()
        super.onPause()
    }

    override fun onDestroy() {
        clipboardManager(this).removePrimaryClipChangedListener(clipboardListener)
        super.onDestroy()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) captureWhileFocused()
        else emptyReadRetry?.cancel()
        reportClipboardFocus()
    }

    private fun reportClipboardFocus() {
        UniSyncForegroundService.reportMainClipboardFocus(resumed && hasWindowFocus() && profileReady)
    }

    private fun captureEnabled() = canAutoCaptureOnFocus(
        automaticSync = UniSyncPrefs.automaticClipboardSync(this),
        autoCaptureOnOpen = UniSyncPrefs.autoCaptureOnOpen(this)
    )

    private fun canAutoCapture(): Boolean =
        resumed && hasWindowFocus() && profileReady && captureEnabled()

    private fun captureWhileFocused() {
        if (!canAutoCapture()) return
        val initial = ClipboardCapture.read(this)
        val (clip, result) = initial
        if (clip == null && result == CaptureResult.EMPTY) {
            if (emptyReadRetry?.isActive == true) return
            emptyReadRetry = lifecycleScope.launch {
                val (retry, _) = ClipboardCapture.retryEmptyRead(this@MainActivity, initial, ::canAutoCapture)
                if (retry != null && canAutoCapture()) {
                    ClipboardCapture.capture(this@MainActivity, retry, "Android clipboard", ::captureEnabled)
                }
            }
        } else {
            emptyReadRetry?.cancel()
            if (clip != null) lifecycleScope.launch {
                if (!canAutoCapture()) return@launch
                ClipboardCapture.capture(this@MainActivity, clip, "Android clipboard", ::captureEnabled)
            }
        }
    }
}
