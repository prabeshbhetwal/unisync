package org.unisync.android.ui

import android.app.Activity
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.service.UniSyncForegroundService

/** The tile uses an explicitly requested focused transient task to read Android's clipboard. */
class ClipboardGrabActivity : ComponentActivity() {

    private var handled = false
    private var timeoutJob: Job? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.setWindowAnimations(0)
        disableTransition(open = true)
        if (!UniSyncForegroundService.hasProfile(this)) {
            handled = true
            startActivity(
                Intent(this, MainActivity::class.java).addFlags(
                    Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
                )
            )
            finishTransient()
            return
        }
        // Warm up the background engine while the shade collapses. If Android defers foreground
        // service start until window focus, onWindowFocusChanged retries without opening MainActivity.
        if (UniSyncForegroundService.isStoppedByUser(this)) {
            showSyncOff()
            return
        }
        UniSyncForegroundService.resumeIfAllowed(this)

        // Failsafe timer: if Android never delivers window focus (e.g. lockscreen or shade edge case),
        // dismiss the invisible transient activity so it never stays stuck blocking touches.
        timeoutJob = lifecycleScope.launch {
            delay(focusTimeoutMs)
            if (!handled && !isFinishing) {
                handled = true
                finishTransient()
            }
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || handled) return
        if (UniSyncForegroundService.isStoppedByUser(this)) {
            showSyncOff()
            return
        }
        handled = true
        timeoutJob?.cancel()
        lifecycleScope.launch {
            try {
                if (!hasWindowFocus()) return@launch
                val result = try {
                    val initial = ClipboardCapture.read(this@ClipboardGrabActivity)
                    val (clip, readResult) = ClipboardCapture.retryEmptyRead(
                        this@ClipboardGrabActivity,
                        initial,
                        ::hasWindowFocus
                    )
                    when {
                        clip == null -> readResult
                        UniSyncForegroundService.isStoppedByUser(this@ClipboardGrabActivity) -> {
                            showSyncOff()
                            return@launch
                        }
                        !UniSyncForegroundService.resumeIfAllowed(this@ClipboardGrabActivity) -> CaptureResult.UNAVAILABLE
                        else -> ClipboardCapture.capture(this@ClipboardGrabActivity, clip, "Quick Tile")
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    CaptureResult.FAILED
                }
                Toast.makeText(applicationContext, result.message, Toast.LENGTH_SHORT).show()
            } finally {
                finishTransient()
            }
        }
    }

    private fun showSyncOff() {
        handled = true
        Toast.makeText(this, "Sync is off. Turn it on in UniSync to capture clips.", Toast.LENGTH_SHORT).show()
        finishTransient()
    }

    private fun finishTransient() {
        timeoutJob?.cancel()
        if (!isFinishing) finishAndRemoveTask()
        disableTransition(open = false)
    }

    private fun disableTransition(open: Boolean) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            overrideActivityTransition(
                if (open) Activity.OVERRIDE_TRANSITION_OPEN else Activity.OVERRIDE_TRANSITION_CLOSE,
                0,
                0
            )
        } else {
            @Suppress("DEPRECATION")
            overridePendingTransition(0, 0)
        }
    }

    companion object {
        internal const val DEFAULT_FOCUS_TIMEOUT_MS = 3_000L

        @Volatile
        internal var focusTimeoutMs: Long = DEFAULT_FOCUS_TIMEOUT_MS
    }
}
