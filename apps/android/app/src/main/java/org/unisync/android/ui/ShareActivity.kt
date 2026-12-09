package org.unisync.android.ui

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.viewModels
import androidx.lifecycle.ViewModel
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.sharePayload
import org.unisync.android.service.UniSyncForegroundService

/** Keep the transient activity alive until its share URI grants have been used. */
class ShareActivity : ComponentActivity() {
    private val model by viewModels<ShareCaptureModel>()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE)
        window.attributes = window.attributes.apply { alpha = 0f }
        window.setWindowAnimations(0)
        if (intent.action != Intent.ACTION_SEND && intent.action != Intent.ACTION_SEND_MULTIPLE) {
            finish()
            return
        }
        lifecycleScope.launch {
            val result = model.result.filterNotNull().first()
            Toast.makeText(applicationContext, result.message, Toast.LENGTH_SHORT).show()
            finish()
        }
    }

    override fun onResume() {
        super.onResume()
        if (!isFinishing) model.submit(applicationContext, intent)
    }
}

internal class ShareCaptureModel : ViewModel() {
    val result = MutableStateFlow<CaptureResult?>(null)
    private var started = false

    fun submit(context: Context, intent: Intent) {
        if (started) return
        started = true
        viewModelScope.launch {
            val payload = runCatching { intent.sharePayload() }.getOrNull()
            result.value = when {
                payload == null -> CaptureResult.FAILED
                payload.sensitive -> CaptureResult.SKIPPED
                payload.attachments.isEmpty() && payload.text.isEmpty() -> CaptureResult.EMPTY
                !UniSyncForegroundService.start(context) -> CaptureResult.UNAVAILABLE
                else -> ClipboardCapture.capture(context, payload, "Android Share")
            }
        }
    }
}
