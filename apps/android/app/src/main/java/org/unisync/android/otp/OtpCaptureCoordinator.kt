package org.unisync.android.otp

import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.unisync.android.nativebridge.OtpCaptureRequest
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs
import java.security.SecureRandom

/**
 * Coordinates transient in-memory OTP extraction from Android capture layers
 * (NotificationListenerService and opt-in SMS BroadcastReceiver) into the native Rust engine.
 *
 * Privacy invariant: NEVER logs or persists raw SMS, email, or notification bodies.
 */
object OtpCaptureCoordinator {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private const val BROADCAST_LIMIT_MS = 9_000L
    private val random = SecureRandom()

    private val _redactionDetected = MutableStateFlow(false)
    val redactionDetected: StateFlow<Boolean> = _redactionDetected.asStateFlow()

    @Volatile
    internal var captureDispatcherForTesting: ((OtpCaptureRequest) -> Unit)? = null

    fun recordRedactionDetected(context: Context) {
        _redactionDetected.value = true
        UniSyncPrefs.setOtpRedactionDetected(context, true)
    }

    fun clearRedactionDetected(context: Context) {
        _redactionDetected.value = false
        UniSyncPrefs.setOtpRedactionDetected(context, false)
    }

    fun syncConfigPrefs(context: Context, config: OtpConfig) {
        UniSyncPrefs.setOtpSyncEnabled(context, config.enabled)
        UniSyncPrefs.setOtpMaskByDefault(context, config.maskByDefault)
        UniSyncPrefs.setOtpBurnAfterPaste(context, config.burnAfterPaste)
        UniSyncPrefs.setOtpAutoCopyIncoming(context, config.autoCopyIncoming)
    }

    /**
     * Submits a transient [OtpCaptureRequest] to the Rust OTP engine on a background thread.
     * Ensures [UniSyncForegroundService] is started when a local profile exists.
     */
    fun submit(context: Context, request: OtpCaptureRequest) {
        val appContext = context.applicationContext
        if (!UniSyncPrefs.otpSyncEnabled(appContext)) return
        if (request.rawText.isBlank()) return

        captureDispatcherForTesting?.let { sink ->
            sink(request)
            return
        }

        scope.launch { capture(appContext, request) }
    }

    /** Android allows a broadcast about ten seconds. Work still running after that carries on. */
    internal fun submitFromBroadcast(context: Context, requests: List<OtpCaptureRequest>, finish: () -> Unit) {
        val appContext = context.applicationContext
        captureDispatcherForTesting?.let { sink ->
            requests.forEach(sink)
            finish()
            return
        }
        scope.launch {
            val work = scope.launch {
                requests.forEach { capture(appContext, it, announceBlockedStart = true) }
            }
            try {
                withTimeoutOrNull(BROADCAST_LIMIT_MS) { work.join() }
            } finally {
                finish()
            }
        }
    }

    /**
     * Resumes sync when needed, unless the user stopped it, then hands the text to the engine.
     * [announceBlockedStart] tells the user when Android refuses to start sync from the background.
     */
    internal suspend fun capture(
        context: Context,
        request: OtpCaptureRequest,
        announceBlockedStart: Boolean = false
    ) {
        if (!UniSyncForegroundService.hasProfile(context)) return
        if (!UniSyncForegroundService.resumeIfAllowed(context, announceBlockedStart)) return
        if (!UniSyncForegroundService.awaitEngine()) return
        withContext(Dispatchers.IO) { runCatching { UniSyncBridge.captureOtp(request) } }
    }

    /**
     * Runs a local diagnostic test SMS through the real Rust `extract_otp` + Circle sync pipeline
     * so users and QA can verify end-to-end OTP capture immediately.
     */
    suspend fun runDiagnosticTestCapture(context: Context): Result<PasteItem?> = withContext(Dispatchers.IO) {
        val appContext = context.applicationContext
        if (!UniSyncForegroundService.hasProfile(appContext)) {
            return@withContext Result.failure(IllegalStateException("UniSync profile is not initialized yet."))
        }
        if (!UniSyncForegroundService.resumeIfAllowed(appContext) || !UniSyncForegroundService.awaitEngine()) {
            return@withContext Result.failure(IllegalStateException("Sync is off. Start it, then try again."))
        }
        val code = (100_000 + random.nextInt(900_000)).toString()
        val request = OtpCaptureRequest(
            rawText = "Your UniSync verification code is $code. It expires in 5 minutes.",
            title = "UniSync Test",
            sender = "UniSync Diagnostics",
            appId = appContext.packageName,
            appName = "OTP Health Check",
            channel = OtpChannel.SMS,
            receivedAtMs = System.currentTimeMillis()
        )
        UniSyncBridge.captureOtp(request)
    }
}
