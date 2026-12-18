package org.unisync.android.ui.screens

import android.content.Context
import android.util.AtomicFile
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
        port.toIntOrNull() == other.port.toIntOrNull() && username.trim() == other.username
}

private fun JSONObject.form() = MailForm(
    getString("host"), getInt("port").toString(), getString("username"),
    getString("mailbox"), getBoolean("use_idle")
)

private data class MailStatus(
    val saved: MailForm? = null,
    val running: Boolean = false,
    val otpEnabled: Boolean = false,
    val unavailable: Boolean = false
)

private class MailProblem(val explanation: String) : Exception()

private object MailVault {
    private const val ALIAS = "org.unisync.android.email_codes_v1"
    private fun file(context: Context) = AtomicFile(context.noBackupFilesDir.resolve("email-codes.v1"))

    fun load(context: Context): JSONObject? {
        val vault = file(context)
        val sealed = try {
            vault.readFully()
        } catch (e: FileNotFoundException) {
            if (!vault.baseFile.exists()) return null
            throw e
        }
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
        check(!vault.baseFile.exists())
    }
}

private val mailLock = Mutex()

internal object MailCodes {
    /** Called after native startup and OTP switch changes. No network access without consent. */
    suspend fun resume(context: Context): Unit = withContext(Dispatchers.IO) {
        mailLock.withLock {
            try {
                val account = MailVault.load(context) ?: return@withLock
                if (account.optBoolean("enabled")) UniSyncBridge.workspace("mail.resume", account)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // Fail closed. The screen offers recovery without logging vault or bridge errors.
            }
        }
    }
}

private fun mailStatus(context: Context): MailStatus {
    val state = UniSyncBridge.workspace("mail.state")
    val saved = try {
        MailVault.load(context)?.let {
            check(it.getString("device_id") == state.getString("device_id"))
            check(it.getBoolean("enabled") && it.getString("password").isNotEmpty())
            it.form()
        }
    } catch (_: Exception) {
        return MailStatus(unavailable = true)
    }
    return MailStatus(saved, state.getBoolean("running"), state.getBoolean("otp_enabled"))
}

private suspend fun verifyMail(context: Context, form: MailForm, password: String, save: Boolean): String {
    val state = UniSyncBridge.workspace("mail.state")
    val device = state.getString("device_id")
    val secret = password.ifEmpty {
        // Re-check against the actual encrypted record, not just the displayed form.
        val saved = MailVault.load(context)
        if (saved == null || saved.getString("device_id") != device || !form.sameLogin(saved.form())) {
            throw MailProblem("Enter an app password for this server and username.")
        }
        saved.getString("password")
    }
    val account = JSONObject()
        .put("device_id", device).put("enabled", save)
        .put("host", form.host.trim()).put("port", form.port.toInt())
        .put("username", form.username.trim()).put("password", secret)
        .put("mailbox", form.mailbox.trim().ifEmpty { "INBOX" })
        .put("use_tls", true).put("use_idle", form.idle)
    val result = UniSyncBridge.workspace("mail.test", account)
    if (!result.getBoolean("verified")) throw MailProblem(result.getString("issue"))
    val mode = if (form.idle && result.getBoolean("supports_idle")) "IMAP IDLE ready" else "Polling"
    if (!save) return "Connected · ${result.getInt("unseen_count")} unread · $mode"

    currentCoroutineContext().ensureActive()
    val latest = UniSyncBridge.workspace("mail.state")
    if (!latest.getBoolean("otp_enabled") || latest.getString("device_id") != device) {
        throw MailProblem("Check your device profile and enable OTP Sync before saving.")
    }
    try {
        MailVault.save(context, account)
    } catch (_: Exception) {
        throw MailProblem("Couldn’t save the account securely. Unlock your device and retry.")
    }
    if (!UniSyncBridge.workspace("mail.start", account).getBoolean("running")) {
        return "Account saved. Turn on OTP Sync to start checking mail."
    }
    return "Email codes enabled · $mode"
}

private fun forgetMail(context: Context) {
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
    // Never use rememberSaveable for credentials.
    var password by remember { mutableStateOf("") }
    var pending by remember { mutableStateOf<MailAction?>(null) }
    var notice by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var confirmForget by remember { mutableStateOf(false) }

    suspend fun perform(action: MailAction) {
        if (pending != null) return
        pending = action
        focus.clearFocus()
        error = null
        notice = null
        try {
            val (next, message) = withContext(Dispatchers.IO) {
                mailLock.withLock {
                    val result = when (action) {
                        MailAction.LOAD -> null
                        MailAction.TEST, MailAction.SAVE -> verifyMail(context, form, password, action == MailAction.SAVE)
                        MailAction.FORGET -> {
                            forgetMail(context)
                            "Email codes turned off. Account removed."
                        }
                    }
                    mailStatus(context) to result
                }
            }
            status = next
            if (action != MailAction.TEST) {
                form = next.saved ?: MailForm()
                password = ""
            }
            if (next.unavailable) {
                error = "Couldn’t open the saved account for this profile. Unlock your device and retry, or remove the account."
            } else {
                notice = message
                if (message != null) actions.confirmFeedback()
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            error = (e as? MailProblem)?.explanation ?: "Can’t reach UniSync. Check that the sync service is running and retry."
            if (action == MailAction.LOAD || action == MailAction.FORGET || e !is MailProblem) {
                password = ""
                status = null
            }
            if (action != MailAction.LOAD) actions.rejectFeedback()
        } finally {
            pending = null
        }
    }

    LaunchedEffect(engine) { perform(MailAction.LOAD) }
    fun submit(action: MailAction) { scope.launch { perform(action) } }
    fun edit(next: MailForm) {
        form = next
        error = null
        notice = null
    }

    val state = status
    val ready = pending == null
    val portValid = form.port.toIntOrNull()?.let { it in 1..65535 } == true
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
                subtitle = "UniSync scans short previews on this device without marking mail as read. Codes and service details sync to your Circle.",
                trailing = {
                    UniSyncPill(
                        when {
                            state == null || state.unavailable -> "—"
                            state.running -> "On"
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
        if (state != null && !state.unavailable) {
            SettingsGroup("IMAP account", UniSyncIcons.LocalOnly) {
                SettingRow(
                    title = "Secure connection · TLS",
                    subtitle = "Use your provider’s IMAP app password. The account is encrypted with Android Keystore on this device."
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
                        MailField("Port", form.port, ready, KeyboardType.Number, Modifier.weight(1f)) {
                            if (it.length <= 5 && it.all(Char::isDigit)) edit(form.copy(port = it))
                        }
                    }
                    if (!portValid) {
                        Text("Enter a port from 1 to 65535.", color = colors.status.danger.fg)
                    }
                }
                SettingRow(
                    title = "Use IMAP IDLE",
                    subtitle = "Wait for new mail when supported. Otherwise check every 15 seconds.",
                    modifier = Modifier.toggleable(
                        value = form.idle, enabled = ready, role = Role.Switch,
                        onValueChange = { edit(form.copy(idle = it)) }
                    ),
                    trailing = { UniSyncSwitch(form.idle, onCheckedChange = null, enabled = ready) }
                )
            }
            if (!state.otpEnabled) {
                Text("Turn on Cross-device OTP Sync in Settings to enable mail checks.", color = colors.status.warning.fg)
            }
        }
        if (!ready) LinearProgressIndicator(Modifier.fillMaxWidth())
        (error ?: notice)?.let {
            Text(
                it, modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                color = if (error == null) colors.status.success.fg else colors.status.danger.fg,
                style = MaterialTheme.typography.bodyMedium
            )
        }
        if (state != null && !state.unavailable) {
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
        } else if (ready) {
            OutlinedButton(onClick = { submit(MailAction.LOAD) }, modifier = Modifier.fillMaxWidth()) { Text("Retry") }
        }
        if (state?.saved != null || state?.running == true || state?.unavailable == true || (state == null && error != null)) {
            TextButton(onClick = { confirmForget = true }, enabled = ready, modifier = Modifier.fillMaxWidth()) {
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
    change: (String) -> Unit
) {
    OutlinedTextField(
        value = value,
        onValueChange = change,
        enabled = enabled,
        singleLine = true,
        label = { Text(label) },
        modifier = modifier.fillMaxWidth(),
        keyboardOptions = KeyboardOptions(keyboardType = type, autoCorrectEnabled = false),
        visualTransformation = if (type == KeyboardType.Password) PasswordVisualTransformation() else VisualTransformation.None,
        colors = uniSyncFieldColors(),
        shape = RoundedCornerShape(10.dp)
    )
}
