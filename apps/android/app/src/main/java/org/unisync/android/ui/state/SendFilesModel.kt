package org.unisync.android.ui.state

import android.content.Context
import android.net.Uri
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.notEnoughSpace
import org.unisync.android.clipboard.offerToRecipients
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs

internal data class SendFeedback(val started: Boolean, val message: String, val retryIds: List<String>?)
internal data class AutoAcceptResult(val error: String?)

/** Keep one in-flight picker result across tab changes and activity recreation. */
internal class SendFilesModel(
    private val configureTransfers: (Boolean, String) -> JSONObject = UniSyncBridge::configureTransfers,
    private val saveAutoAccept: (Context, Boolean) -> Boolean = UniSyncPrefs::setAutoAcceptTransfers
) : ViewModel() {
    var sending by mutableStateOf(false)
        private set
    var feedback by mutableStateOf<SendFeedback?>(null)
        private set

    fun acknowledge() { feedback = null }

    var configuringTransfers by mutableStateOf(false)
        private set
    var autoAcceptResult by mutableStateOf<AutoAcceptResult?>(null)
        private set

    fun acknowledgeAutoAcceptResult() { autoAcceptResult = null }

    fun setAutoAccept(context: Context, enabled: Boolean, downloadDir: String) {
        if (configuringTransfers || autoAcceptResult != null) return
        val app = context.applicationContext
        configuringTransfers = true
        viewModelScope.launch {
            try {
                // Keep the native change and its saved value ordered with service startup.
                val error = withContext(UniSyncForegroundService.nativeLifecycleDispatcher) {
                    val previous = UniSyncPrefs.autoAcceptTransfers(app)
                    if (previous == enabled) return@withContext null
                    configure(enabled, downloadDir)?.let { return@withContext it }
                    if (runCatching { saveAutoAccept(app, enabled) }.getOrDefault(false)) return@withContext null

                    // A failed commit may already have changed the in-memory SharedPreferences value.
                    val restored = runCatching { saveAutoAccept(app, previous) }.getOrDefault(false)
                    if (configure(previous, downloadDir) == null && restored) {
                        "Couldn't save auto-accept. The previous setting was restored."
                    } else {
                        "Couldn't restore auto-accept. Restart sync and check the setting."
                    }
                }
                autoAcceptResult = AutoAcceptResult(error)
            } finally {
                configuringTransfers = false
            }
        }
    }

    private fun configure(enabled: Boolean, downloadDir: String): String? {
        val response = runCatching { configureTransfers(enabled, downloadDir) }.getOrNull()
        if (response?.optBoolean("ok") == true && response.optJSONObject("data")?.optBoolean("updated") == true) {
            return null
        }
        return (response?.opt("error") as? String)?.takeIf { it.isNotBlank() }
            ?: "Couldn't change auto-accept. Check that sync is running and try again."
    }

    fun send(context: Context, uris: List<Uri>, targets: List<String>, note: String) {
        if (sending || feedback != null || uris.isEmpty() || targets.isEmpty()) return
        val app = context.applicationContext
        sending = true
        viewModelScope.launch {
            try {
                feedback = withContext(Dispatchers.IO) { offer(app, uris, targets, note) }
            } finally {
                sending = false
            }
        }
    }

    private suspend fun offer(context: Context, uris: List<Uri>, targets: List<String>, note: String): SendFeedback {
        notEnoughSpace(context, uris)?.let { return SendFeedback(false, it, null) }
        val coroutine = currentCoroutineContext()
        val stage = try {
            SendStageManager.stageUris(context, uris) { coroutine.ensureActive() }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
        if (stage == null || stage.stagedPaths.isEmpty()) {
            return SendFeedback(false, "Couldn't read the selected files. Try picking them again.", null)
        }
        val paired = runCatching { UniSyncBridge.getStatus() }.getOrNull()?.peers
        if (paired == null || !coroutine.isActive) {
            SendStageManager.bindOrDiscard(stage.stageDir, emptyMap())
            coroutine.ensureActive()
            return SendFeedback(false, "Couldn't check paired devices. Try again when sync is running.", null)
        }
        val result = stage.offerToRecipients(targets, paired, note)
        SendStageManager.refreshTransfers(context)
        val names = paired.filterNot { it.isSelf }.associate { it.deviceId to it.deviceName }
        val message = buildList {
            if (result.started > 0) {
                add(if (result.started == 1) "Started sending to 1 device" else "Started sending to ${result.started} devices")
            }
            if (result.failed.isNotEmpty()) {
                val failures = result.failed.map { names[it] ?: "Unpaired device" }
                add("Couldn't send to ${failures.joinToString()}")
            }
            if (result.unconfirmed > 0) add("Check recent transfers before retrying")
            if (stage.failedCount > 0) add("Skipped ${stage.failedCount} unreadable file(s)")
        }.joinToString(". ")
        return SendFeedback(result.started > 0, message, result.failed.filter { it in names })
    }
}
