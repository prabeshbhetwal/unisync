package org.unisync.android.ui.screens

import android.content.Context
import android.util.AtomicFile
import android.view.WindowManager
import androidx.activity.compose.LocalActivity
import androidx.compose.runtime.DisposableEffect
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.security.AndroidKeystoreVault
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.FileNotFoundException

// Keep saved secrets out of Compose state (including generated data class toString).
private data class MailForm(
    val host: String = "",
    val port: String = "993",
    val username: String = "",
    val mailbox: String = "INBOX",
    val idle: Boolean = true
) {
    fun sameLogin(other: MailForm?) = other != null && host.trim() == other.host &&
        port.trim().toIntOrNull() == other.port.toIntOrNull() && username.trim() == other.username
}

private fun JSONObject.form() = MailForm(
    getString("host"), getInt("port").toString(), getString("username"),
    getString("mailbox"), getBoolean("use_idle")
)

private data class MailStatus(
    val saved: MailForm? = null,
    val running: Boolean = false,
    val connecting: Boolean = false,
    val lastError: String? = null,
    val otpEnabled: Boolean = false,
    val hasAccount: Boolean = false,
    val pause: String? = null,
    val unavailable: Boolean = false
)

private class MailProblem(val explanation: String) : Exception()

private object MailVault {
    private const val ALIAS = "org.unisync.android.email_codes_v1"
    private fun file(context: Context) = AtomicFile(context.noBackupFilesDir.resolve("email-codes.v1"))

    fun hasAccount(context: Context): Boolean {
        val base = file(context).baseFile
        return base.exists() || context.noBackupFilesDir.resolve("email-codes.v1.bak").exists()
    }

    fun load(context: Context): JSONObject? {
        val vault = file(context)
        val sealed = try {
            vault.readFully()
        } catch (e: FileNotFoundException) {
            if (!vault.baseFile.exists()) return null
            throw e
        }
        check(AndroidKeystoreVault.hasKey(ALIAS))
        val bytes = AndroidKeystoreVault.decrypt(sealed, ALIAS)
        return try {
            JSONObject(bytes.decodeToString())
        } finally {
            bytes.fill(0)
        }
    }

    fun save(context: Context, account: JSONObject) {
        val bytes = account.toString().encodeToByteArray()
        val sealed = try {
            AndroidKeystoreVault.encrypt(bytes, ALIAS)
        } finally {
            bytes.fill(0)
        }
        val vault = file(context)
        val out = vault.startWrite()
        try {
            out.write(sealed)
            vault.finishWrite(out)
        } catch (e: Exception) {
            vault.failWrite(out)
            throw e
        }
        // AtomicFile may report a failed rename only through the system log.
        check(vault.readFully().contentEquals(sealed))
    }

    fun clear(context: Context) {
        val vault = file(context)
        vault.delete()
        AndroidKeystoreVault.deleteKey(ALIAS)
        check(!hasAccount(context))
    }
}

private val mailLock = Mutex()
// Guarded by mailLock. A later verification or removal supersedes older network requests.
private var revision = 0L

private fun JSONObject.pauseReason(): String? = when {
    getBoolean("work_only") -> "Email codes are unavailable on Work-only devices."
    getBoolean("work_safe") -> "Paused while Work Safe is active."
    else -> null
}

internal object MailCodes {
    suspend fun resume(context: Context): Unit = withContext(Dispatchers.IO) {
        mailLock.withLock {
            try {
                if (!MailVault.hasAccount(context)) return@withLock
                val state = UniSyncBridge.workspace("mail.state")
                if (state.pauseReason() != null || !state.getBoolean("otp_enabled")) return@withLock
                val account = MailVault.load(context) ?: return@withLock
                if (account.optBoolean("enabled")) UniSyncBridge.workspace("mail.resume", account)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // Fail closed. Never log account data or the native response.
            }
        }
    }
}

private fun mailStatus(context: Context): MailStatus {
    val state = UniSyncBridge.workspace("mail.state")
    val base = MailStatus(
        running = state.getBoolean("running"),
        connecting = state.optBoolean("connecting"),
        lastError = state.optString("last_error").takeUnless { it.isEmpty() || it == "null" },
        otpEnabled = state.getBoolean("otp_enabled"),
        pause = state.pauseReason(),
        hasAccount = MailVault.hasAccount(context)
    )
    // A paused screen can offer removal without decrypting account metadata.
    if (base.pause != null || !base.hasAccount) return base
    return try {
        val saved = checkNotNull(MailVault.load(context))
        check(saved.getString("device_id") == state.getString("device_id"))
        check(saved.getBoolean("enabled") && saved.getString("password").isNotEmpty())
        base.copy(saved = saved.form())
    } catch (_: Exception) {
        base.copy(unavailable = true)
    }
}

private suspend fun verifyMail(context: Context, form: MailForm, password: String, save: Boolean): String {
    val (account, attempt) = mailLock.withLock {
        val state = UniSyncBridge.workspace("mail.state")
        state.pauseReason()?.let { throw MailProblem(it) }
        val device = state.getString("device_id")
        val secret = password.ifEmpty {
            val saved = MailVault.load(context)
            if (saved == null || !saved.getBoolean("enabled") ||
                saved.getString("device_id") != device || !form.sameLogin(saved.form())
            ) {
                throw MailProblem("Enter an app password for this server and username.")
            }
            saved.getString("password")
        }
        val request = JSONObject()
            .put("device_id", device).put("enabled", save)
            .put("host", form.host.trim()).put("port", form.port.trim().toInt())
            .put("username", form.username.trim()).put("password", secret)
            .put("mailbox", form.mailbox.trim().ifEmpty { "INBOX" })
            .put("use_tls", true).put("use_idle", form.idle)
        revision++
        request to revision
    }

    // Native verification is bounded but blocking. Never serialize other actions behind it.
    currentCoroutineContext().ensureActive()
    val result = UniSyncBridge.workspace("mail.test", account)
    currentCoroutineContext().ensureActive()
    return mailLock.withLock {
        if (attempt != revision) throw MailProblem("Account settings changed. Try again.")
        val latest = UniSyncBridge.workspace("mail.state")
        latest.pauseReason()?.let { throw MailProblem(it) }
        if (latest.getString("device_id") != account.getString("device_id")) {
            throw MailProblem("Device profile changed. Reopen email codes.")
        }
        if (!result.getBoolean("verified")) throw MailProblem(result.getString("issue"))
        val mode = if (form.idle && result.getBoolean("supports_idle")) "Checks for new mail automatically" else "Checks for new mail every so often"
        if (!save) return@withLock "Connected · ${result.getInt("unseen_count")} unread · $mode"
        if (!latest.getBoolean("otp_enabled")) throw MailProblem("Turn on Find verification codes before saving.")
        currentCoroutineContext().ensureActive()
        try {
            MailVault.save(context, account)
        } catch (_: Exception) {
            throw MailProblem("Couldn’t save the account securely. Unlock your device and retry.")
        }
        currentCoroutineContext().ensureActive()
        val started = UniSyncBridge.workspace("mail.start", account)
        if (started.getBoolean("running")) "Email codes enabled · $mode"
        else started.pauseReason() ?: started.optString("last_error").takeUnless { it.isEmpty() || it == "null" }
            ?: "Account saved. Checking the mail connection."
    }
}

private fun forgetMail(context: Context) {
    revision++
    val stopped = runCatching { UniSyncBridge.workspace("mail.stop") }.isSuccess
    try {
        MailVault.clear(context)
    } catch (_: Exception) {
        throw MailProblem("Couldn’t confirm removal. Unlock your device and try again.")
    }
    if (!stopped) throw MailProblem("Account removed. Restart UniSync to make sure mail checks have stopped.")
}

private enum class MailAction { LOAD, TEST, SAVE, FORGET }

@Composable
fun MailCodesScreen(actions: ClipActions, modifier: Modifier = Modifier) {
    val context = LocalContext.current.applicationContext
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    val colors = UniSyncTheme.colors
    val engine by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()
    var status by remember { mutableStateOf<MailStatus?>(null) }
    var form by remember { mutableStateOf(MailForm()) }
    // Leaving to create an app password must not clear what was typed. Only the password goes.
    var formEdited by remember { mutableStateOf(false) }
    // Never use rememberSaveable for credentials.
    var password by remember { mutableStateOf("") }
    var pending by remember { mutableStateOf<MailAction?>(null) }
    var notice by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var confirmForget by remember { mutableStateOf(false) }

    var active by remember { mutableStateOf(true) }
    var job by remember { mutableStateOf<Job?>(null) }
    var generation by remember { mutableStateOf(0L) }
    val engineReady = engine == UniSyncForegroundService.EngineState.READY
    val version by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    val window = LocalActivity.current?.window

    fun reset() {
        generation++
        if (pending != MailAction.FORGET) job?.cancel()
        job = null
        pending = null
        password = ""
        status = null
        confirmForget = false
        notice = null
        error = null
    }

    fun submit(action: MailAction) {
        if (!active || !engineReady || pending == MailAction.FORGET) return
        if (pending != null && action != MailAction.FORGET) return
        if (action == MailAction.FORGET) {
            job?.cancel()
            password = ""
            form = MailForm()
            formEdited = false
        }
        generation++
        val current = generation
        val draft = form
        val input = password
        pending = action
        focus.clearFocus()
        error = null
        notice = null
        job = scope.launch {
            try {
                val message = when (action) {
                    MailAction.LOAD -> null
                    MailAction.TEST, MailAction.SAVE -> withContext(Dispatchers.IO) {
                        verifyMail(context, draft, input, action == MailAction.SAVE)
                    }
                    MailAction.FORGET -> withContext(NonCancellable + Dispatchers.IO) {
                        mailLock.withLock { forgetMail(context) }
                        "Email codes turned off. Account removed."
                    }
                }
                val next = withContext(Dispatchers.IO) { mailLock.withLock { mailStatus(context) } }
                if (current != generation) return@launch
                status = next
                if (action == MailAction.LOAD && formEdited && next.pause == null && !next.unavailable) {
                    password = ""
                } else if (action != MailAction.TEST || next.pause != null || next.unavailable) {
                    form = next.saved ?: MailForm()
                    formEdited = false
                    password = ""
                }
                if (next.unavailable) {
                    error = "Couldn’t open the saved account for this profile. Unlock your device and retry, or remove the account."
                } else {
                    notice = if (next.pause == null || action == MailAction.FORGET) message else null
                    if (message != null) actions.confirmFeedback()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (current != generation) return@launch
                val refreshed = withContext(Dispatchers.IO) {
                    mailLock.withLock {
                        runCatching { mailStatus(context) }.getOrElse {
                            MailStatus(unavailable = true, hasAccount = MailVault.hasAccount(context))
                        }
                    }
                }
                if (current != generation) return@launch
                status = refreshed
                if (refreshed.pause != null || refreshed.unavailable || action == MailAction.FORGET) {
                    password = ""
                    form = MailForm()
                    formEdited = false
                }
                error = (e as? MailProblem)?.explanation ?: "Can’t reach UniSync. Check that the sync service is running and retry."
                if (action != MailAction.LOAD) actions.rejectFeedback()
            } finally {
                if (current == generation) pending = null
            }
        }
    }

    DisposableEffect(window) {
        val flag = WindowManager.LayoutParams.FLAG_SECURE
        val added = window != null && (window.attributes.flags and flag) == 0
        if (added) window?.addFlags(flag)
        onDispose {
            reset()
            if (added) window?.clearFlags(flag)
        }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) {
        active = false
        reset()
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { active = true }
    LaunchedEffect(engine, active) {
        reset()
        if (active && engineReady) submit(MailAction.LOAD)
    }
    LaunchedEffect(version, status != null) {
        if (!active || !engineReady || status?.unavailable != false) return@LaunchedEffect
        val pause = withContext(Dispatchers.IO) {
            runCatching { UniSyncBridge.workspace("mail.state").pauseReason() }
                .getOrDefault("Can’t verify Personal Space access.")
        }
        if (pause != status?.pause && pending != MailAction.FORGET) {
            reset()
            submit(MailAction.LOAD)
        }
    }
    LaunchedEffect(active, engineReady, status?.saved, status?.pause) {
        if (!active || !engineReady || status?.saved == null || status?.pause != null) return@LaunchedEffect
        while (true) {
            delay(3_000)
            val watcher = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.workspace("mail.state") }.getOrNull()
            } ?: continue
            status = status?.copy(
                running = watcher.optBoolean("running"),
                connecting = watcher.optBoolean("connecting"),
                lastError = watcher.optString("last_error").takeUnless { it.isEmpty() || it == "null" },
                pause = watcher.pauseReason(),
            )
        }
    }
    fun edit(next: MailForm) {
        form = next
        formEdited = true
        error = null
        notice = null
    }

    val state = status.takeIf { active && engineReady }
    val ready = pending == null && engineReady && active
    val portValid = form.port.trim().toIntOrNull()?.let { it in 1..65535 } == true
    val canReuse = form.sameLogin(state?.saved)
    val valid = ready && portValid && form.host.isNotBlank() && form.username.isNotBlank() &&
        (password.isNotEmpty() || canReuse)

    Column(
        modifier.imePadding().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)
    ) {
        SettingsGroup("Email verification", UniSyncIcons.Email) {
            SettingRow(
                title = "Check unread mail",
                subtitle = "UniSync scans unread messages on this device without marking them as read. Codes sync to Personal Space only. Checks pause in Work Safe and on Work-only devices.",
                trailing = {
                    UniSyncPill(
                        when {
                            !engineReady -> "Waiting"
                            state == null -> "Checking"
                            state.pause != null -> "Paused"
                            state.unavailable -> "Unavailable"
                            state.running -> "On"
                            state.connecting -> "Connecting"
                            state.lastError != null -> "Needs attention"
                            state.saved != null -> "Paused"
                            else -> "Off"
                        },
                        style = if (state?.running == true) PillStyle.SUCCESS else PillStyle.NEUTRAL
                    )
                }
            )
            SettingsDivider()
            SettingRow(
                title = "Background checks",
                subtitle = "Checks run while the sync service is active. Android battery restrictions can delay delivery."
            )
        }
        state?.pause?.let { Text(it, color = colors.status.warning.fg) }
        state?.lastError?.let { Text(it, color = colors.status.warning.fg) }
        if (state != null && !state.unavailable && state.pause == null) {
            SettingsGroup("IMAP account", UniSyncIcons.LocalOnly) {
                SettingRow(
                    title = "Direct TLS · usually port 993",
                    subtitle = "STARTTLS on port 143 isn’t supported. Use an app password. Android Keystore protects the account on this device."
                )
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    MailField("IMAP server", form.host, ready, KeyboardType.Uri) { edit(form.copy(host = it)) }
                    MailField("Username or email", form.username, ready, KeyboardType.Email) { edit(form.copy(username = it)) }
                    MailField(
                        if (canReuse && password.isEmpty()) "App password · saved" else "App password",
                        password, ready, KeyboardType.Password
                    ) {
                        password = it
                        edit(form)
                    }
                    if (canReuse) {
                        Text(
                            "Leave blank to keep your saved app password.",
                            color = colors.text.secondary, style = MaterialTheme.typography.bodySmall
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        MailField("Mailbox", form.mailbox, ready, KeyboardType.Text, Modifier.weight(1.6f)) {
                            edit(form.copy(mailbox = it))
                        }
                        MailField("Port", form.port, ready, KeyboardType.Number, Modifier.weight(1f), invalid = !portValid) {
                            val port = it.trim()
                            if (port.length <= 5 && port.all { digit -> digit in '0'..'9' }) edit(form.copy(port = port))
                        }
                    }
                }
                SettingRow(
                    title = "Check for new mail automatically",
                    subtitle = "Wait for new mail when supported. Otherwise check every 15 seconds.",
                    modifier = Modifier.toggleable(
                        value = form.idle, enabled = ready, role = Role.Switch,
                        onValueChange = { edit(form.copy(idle = it)) }
                    ),
                    trailing = { UniSyncSwitch(form.idle, onCheckedChange = null, enabled = ready) }
                )
            }
            if (!state.otpEnabled) {
                Text("Turn on Find verification codes in Settings to check mail.", color = colors.status.warning.fg)
            }
        }
        if (pending != null || engine == UniSyncForegroundService.EngineState.STARTING) LinearProgressIndicator(Modifier.fillMaxWidth())
        (error ?: notice)?.let {
            Text(
                it, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                color = if (error == null) colors.status.success.fg else colors.status.danger.fg,
                style = MaterialTheme.typography.bodyMedium
            )
        }
        if (state != null && !state.unavailable && state.pause == null) {
            OutlinedButton(onClick = { submit(MailAction.TEST) }, enabled = valid, modifier = Modifier.fillMaxWidth()) {
                Text(if (pending == MailAction.TEST) "Testing…" else "Test connection")
            }
            Button(
                onClick = { submit(MailAction.SAVE) },
                enabled = valid && state.otpEnabled,
                modifier = Modifier.fillMaxWidth()
            ) {
                Text(when {
                    pending == MailAction.SAVE -> "Verifying…"
                    state.saved == null -> "Verify and enable"
                    else -> "Verify and save changes"
                })
            }
        } else if (ready && state?.unavailable == true) {
            OutlinedButton(onClick = { submit(MailAction.LOAD) }, modifier = Modifier.fillMaxWidth()) { Text("Retry") }
        }
        if (state?.hasAccount == true || state?.running == true) {
            TextButton(onClick = { confirmForget = true }, enabled = pending != MailAction.FORGET, modifier = Modifier.fillMaxWidth()) {
                Text("Turn off and remove account", color = colors.status.danger.fg)
            }
        }
    }

    if (confirmForget) {
        AlertDialog(
            onDismissRequest = { confirmForget = false },
            title = { Text("Turn off email codes?") },
            text = { Text("This stops mail checks and removes the saved account from this device. Messages in your mailbox are unchanged.") },
            confirmButton = {
                TextButton(onClick = {
                    confirmForget = false
                    submit(MailAction.FORGET)
                }) {
                    Text("Remove account", color = colors.status.danger.fg)
                }
            },
            dismissButton = { TextButton(onClick = { confirmForget = false }) { Text("Cancel") } }
        )
    }
}

@Composable
private fun MailField(
    label: String,
    value: String,
    enabled: Boolean,
    type: KeyboardType,
    modifier: Modifier = Modifier,
    invalid: Boolean = false,
    change: (String) -> Unit
) {
    OutlinedTextField(
        value = value,
        onValueChange = change,
        enabled = enabled,
        singleLine = true,
        isError = invalid,
        supportingText = if (invalid) { { Text("Enter a port from 1 to 65535.") } } else null,
        label = { Text(label) },
        modifier = modifier.fillMaxWidth(),
        keyboardOptions = KeyboardOptions(keyboardType = type, autoCorrectEnabled = false),
        visualTransformation = if (type == KeyboardType.Password) PasswordVisualTransformation() else VisualTransformation.None,
        colors = uniSyncFieldColors(),
        shape = RoundedCornerShape(10.dp)
    )
}
