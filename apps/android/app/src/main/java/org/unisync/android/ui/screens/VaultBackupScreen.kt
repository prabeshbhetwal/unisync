package org.unisync.android.ui.screens

import android.content.ActivityNotFoundException
import android.content.Context
import android.database.Cursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.system.Os
import android.system.OsConstants
import android.view.WindowManager
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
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
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.BACKUP_LIMIT
import org.unisync.android.ui.state.BackupNotice
import org.unisync.android.ui.state.VaultImport
import org.unisync.android.ui.state.VaultWork
import org.unisync.android.ui.state.discardStagedBackup
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.mergeVaultBackup
import org.unisync.android.ui.state.pickerResolver
import org.unisync.android.ui.state.skippedNote
import org.unisync.android.ui.state.stageBackup
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.File
import java.io.IOException
import java.io.Serializable

private data class VaultExport(val file: File, val bytes: Long, val skipped: String = "") : Serializable
private fun backupLocked() = UniSyncBridge.workspace("backup.status").getBoolean("work_safe")

@Composable
fun VaultBackupScreen(actions: ClipActions, modifier: Modifier = Modifier) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current.applicationContext
    val activity = LocalActivity.current
    val focus = LocalFocusManager.current
    val engineState by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()
    val ready = engineState == UniSyncForegroundService.EngineState.READY
    var workSafe by remember(ready) { mutableStateOf<Boolean?>(null) }
    var retry by remember { mutableStateOf(false) }
    var restoring by rememberSaveable { mutableStateOf(false) }
    // Never put passphrases in saved instance state or the picker intent.
    var passphrase by remember { mutableStateOf("") }
    var repeated by remember { mutableStateOf("") }
    var selected by remember { mutableStateOf<VaultImport?>(null) }
    var pendingExport by rememberSaveable { mutableStateOf<VaultExport?>(null) }
    var confirming by remember { mutableStateOf(false) }
    val progress = VaultWork.progress
    val error = VaultWork.error
    val success = VaultWork.success
    val busy = progress != null || pendingExport != null

    DisposableEffect(activity) {
        val window = activity?.window
        val flag = WindowManager.LayoutParams.FLAG_SECURE
        val alreadySecure = ((window?.attributes?.flags ?: 0) and flag) != 0
        if (!alreadySecure) window?.addFlags(flag)
        VaultWork.visible = true
        onDispose {
            if (!alreadySecure) window?.clearFlags(flag)
            // A restore that is still running deletes its own file when it ends.
            if (VaultWork.progress == null) selected?.file?.discardStagedBackup()
            VaultWork.leave()
            if (activity?.isChangingConfigurations != true) pendingExport?.file?.discardStagedBackup()
        }
    }

    fun clearSecret() {
        focus.clearFocus()
        passphrase = ""
        repeated = ""
    }

    fun reportFailure(message: String) {
        VaultWork.error = message
        VaultWork.success = null
        actions.rejectFeedback()
    }

    LaunchedEffect(ready, retry) {
        if (ready) {
            try {
                workSafe = withContext(Dispatchers.IO) { backupLocked() }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                VaultWork.error = "Couldn’t check vault access."
            }
        }
        if (!ready || workSafe == true) {
            clearSecret()
            confirming = false
            if (VaultWork.progress == null) selected?.file?.discardStagedBackup()
            selected = null
        }
    }

    fun perform(label: String, fallback: String, block: suspend () -> Unit) {
        VaultWork.progress = label
        VaultWork.error = null
        VaultWork.success = null
        VaultWork.scope.launch {
            try {
                block()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                // Provider errors can include user paths. Only show known safe messages.
                val message = when {
                    failure is BackupNotice -> failure.text
                    failure is ActivityNotFoundException -> "Couldn’t open the file picker."
                    failure.message?.contains("Work Safe") == true -> LOCKED
                    failure.message?.contains("Another backup") == true -> "Another backup is in progress."
                    failure.message?.contains("64 MiB") == true -> BACKUP_LIMIT
                    else -> fallback
                }
                if (message == LOCKED) workSafe = true
                reportFailure(message)
            } finally {
                VaultWork.progress = null
                VaultWork.announceIfLeft(context)
            }
        }
    }

    val save = rememberLauncherForActivityResult(
        ActivityResultContracts.CreateDocument("application/octet-stream")
    ) { uri ->
        val encrypted = pendingExport
        pendingExport = null
        if (uri == null) {
            encrypted?.file?.discardStagedBackup()
        } else if (encrypted == null) {
            reportFailure("Export interrupted. Create a new backup.")
        } else {
            perform("Saving backup…", "Couldn’t save the backup. Discard any incomplete file and try another location.") {
                try {
                    withContext(Dispatchers.IO) {
                        if (backupLocked()) throw BackupNotice(LOCKED)
                        saveBackup(context, encrypted, uri)
                    }
                    VaultWork.success = "Encrypted backup saved · ${formatBytes(encrypted.bytes)}${if (encrypted.skipped.isEmpty()) "" else ".${encrypted.skipped}"}"
                    actions.confirmFeedback()
                } finally {
                    encrypted.file.discardStagedBackup()
                }
            }
        }
    }
    val chooseBackup = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            clearSecret()
            selected?.file?.discardStagedBackup()
            selected = null
            perform("Reading backup…", "Couldn’t open this file. Choose a UniSync vault backup.") {
                var copy: VaultImport? = null
                try {
                    withContext(Dispatchers.IO) { copy = stageBackup(context, uri) }
                    if (VaultWork.visible) {
                        selected = copy
                        copy = null
                    }
                } finally {
                    copy?.file?.discardStagedBackup()
                }
            }
        }
    }

    fun export() {
        val secret = passphrase
        clearSecret()
        perform("Encrypting history…", "Couldn’t create a backup. Check available space and try again.") {
            var file: File? = null
            try {
                val result = withContext(Dispatchers.IO) {
                    UniSyncBridge.workspace("backup.export", JSONObject().put("passphrase", secret))
                        .also { file = File(it.getString("path")) }
                }
                val encrypted = checkNotNull(file)
                pendingExport = VaultExport(encrypted, result.getLong("bytes"), skippedNote(result))
                try {
                    save.launch(encrypted.name)
                } catch (_: IllegalStateException) {
                    throw BackupNotice("The backup wasn’t saved because its screen was closed. Export it again.")
                }
                file = null
            } finally {
                if (file != null) {
                    pendingExport = null
                    file?.discardStagedBackup()
                }
            }
        }
    }

    fun restore() {
        confirming = false
        val source = selected ?: return
        val secret = passphrase
        clearSecret()
        perform("Verifying and merging…", "Couldn’t restore. Check the passphrase and backup file.") {
            try {
                val restored = withContext(Dispatchers.IO) { mergeVaultBackup(source, secret) }
                source.file.discardStagedBackup()
                selected = null
                VaultWork.success = restored.message
            } finally {
                if (!VaultWork.visible) source.file.discardStagedBackup()
            }
            actions.confirmFeedback()
        }
    }

    if (confirming && ready && workSafe == false) {
        AlertDialog(
            onDismissRequest = { confirming = false },
            title = { Text("Merge backup into this vault?") },
            text = {
                Text("Newer versions of matching clips may update your history. Clips go back to the space they came from. Older backups don’t record it, so those clips go into Personal. Other clips and paired devices stay in place. Only restore a backup you trust.")
            },
            confirmButton = { TextButton(onClick = { restore() }) { Text("Merge clips") } },
            dismissButton = { TextButton(onClick = { confirming = false }) { Text("Cancel") } },
            containerColor = c.surface.floating
        )
    }

    Column(
        modifier.imePadding().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)
    ) {
        if (!ready || workSafe != false) {
            when {
                !ready -> Text("Wait for the vault to open before backing up or restoring.")
                workSafe == true -> Text(LOCKED)
                error != null -> {
                    Text(error.orEmpty(), color = c.status.danger.fg)
                    TextButton(onClick = { retry = !retry }) { Text("Try again") }
                }
                else -> LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            }
            return@Column
        }
        SegmentedControl(
            options = listOf(false, true),
            selected = restoring,
            label = { if (it) "Restore" else "Export" },
            onSelect = { next ->
                if (!busy && next != restoring) {
                    clearSecret()
                    selected?.file?.discardStagedBackup()
                    selected = null
                    VaultWork.error = null
                    VaultWork.success = null
                    restoring = next
                }
            },
            modifier = Modifier.fillMaxWidth()
        )
        SettingsGroup(if (restoring) "Restore history" else "Encrypted archive", UniSyncIcons.LocalOnly) {
            Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    if (restoring) "Choose a .unisync backup from desktop or mobile. Clips go back to the space they came from. Older backups don’t record it, so those clips go into Personal."
                    else "Save history from all Spaces and cached attachments in a .unisync file. Pairings and device keys aren’t included.",
                    color = c.text.secondary, style = MaterialTheme.typography.bodyMedium
                )
                if (restoring) {
                    OutlinedButton(
                        onClick = {
                            try {
                                chooseBackup.launch(arrayOf("*/*"))
                            } catch (_: Exception) {
                                reportFailure("Couldn’t open the file picker.")
                            }
                        },
                        enabled = !busy,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    ) {
                        Text(selected?.let { "Change backup · ${formatBytes(it.bytes)}" } ?: "Choose backup file")
                    }
                }
                if (!restoring || selected != null) {
                    val mismatch = !restoring && repeated.isNotEmpty() && passphrase != repeated
                    val tooLong = passphrase.length > 4096 || passphrase.toByteArray().size > 4096
                    BackupPassphraseField(if (restoring) "Backup passphrase" else "New passphrase", passphrase, !busy) {
                        passphrase = it
                        VaultWork.error = null
                        VaultWork.success = null
                    }
                    if (!restoring) {
                        BackupPassphraseField("Confirm passphrase", repeated, !busy) { repeated = it }
                    }
                    // Older backups may have a shorter one, so only a new passphrase has a minimum.
                    val tooShort = !restoring && passphrase.length < MIN_NEW_PASSPHRASE
                    val hint = when {
                        tooLong -> "Use a passphrase of up to 4096 bytes."
                        tooShort && passphrase.isNotEmpty() -> "Use at least $MIN_NEW_PASSPHRASE characters."
                        mismatch -> "Passphrases don’t match."
                        !restoring -> "Use several unrelated words or a password manager. UniSync can’t recover a lost passphrase."
                        else -> null
                    }
                    if (hint != null) Text(
                        hint, style = MaterialTheme.typography.bodySmall,
                        color = if (mismatch || tooLong) c.status.danger.fg else c.text.secondary
                    )
                    Button(
                        enabled = !busy && passphrase.isNotBlank() && !tooLong && !tooShort && (restoring || repeated == passphrase),
                        onClick = {
                            if (restoring) {
                                focus.clearFocus()
                                confirming = true
                            } else export()
                        },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    ) { Text(if (restoring) "Restore backup" else "Export encrypted backup") }
                }
                if (busy) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
                (progress ?: error ?: success)?.let { notice ->
                    Text(
                        notice, style = MaterialTheme.typography.bodyMedium,
                        color = when {
                            error != null -> c.status.danger.fg
                            success != null -> c.status.success.fg
                            else -> c.text.secondary
                        },
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite }
                    )
                }
            }
        }
        Text("For archives larger than 64 MiB, use UniSync desktop.", color = c.text.tertiary, style = MaterialTheme.typography.bodySmall)
    }
}

private const val MIN_NEW_PASSPHRASE = 12

@Composable
private fun BackupPassphraseField(label: String, text: String, enabled: Boolean, onChange: (String) -> Unit) {
    var shown by remember { mutableStateOf(false) }
    OutlinedTextField(
        value = text,
        onValueChange = onChange,
        label = { Text(label) },
        visualTransformation = if (shown) VisualTransformation.None else PasswordVisualTransformation(),
        trailingIcon = {
            UniSyncIconButton(
                icon = if (shown) UniSyncIcons.VisibilityOff else UniSyncIcons.Visibility,
                contentDescription = if (shown) "Hide passphrase" else "Show passphrase",
                onClick = { shown = !shown },
                enabled = enabled
            )
        },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
        singleLine = true,
        enabled = enabled,
        shape = RoundedCornerShape(8.dp),
        colors = uniSyncFieldColors(),
        modifier = Modifier.fillMaxWidth()
    )
}

private const val LOCKED = "Work Safe is on. Turn it off in Spaces to use a full vault backup."

private const val NEW_DOCUMENT = "Choose a new, empty file in a writable location."

private fun saveBackup(context: Context, encrypted: VaultExport, uri: Uri) {
    val resolver = pickerResolver(context, uri)
    val expected = encrypted.bytes
    require(expected in 64L..(64L * 1024 * 1024))
    // Only called with a fresh CreateDocument result. A provider may truncate
    // on opening "w", so never use that mode for a non-empty or unknown size.
    val reported = try {
        resolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { cursor ->
            val index = cursor.getColumnIndex(OpenableColumns.SIZE)
            if (index >= 0 && cursor.moveToFirst() && cursor.getType(index) == Cursor.FIELD_TYPE_INTEGER) {
                cursor.getLong(index)
            } else null
        }
    } catch (_: RuntimeException) {
        null
    }
    if (reported != null && reported > 0) throw BackupNotice(NEW_DOCUMENT)
    encrypted.file.inputStream().use { input ->
        check(input.channel.size() == expected)
        // Prefer checking the opened descriptor before any write. Stream-only
        // providers can reject read/write access.
        val readWrite = try {
            resolver.openFileDescriptor(uri, "rw")
        } catch (failure: Exception) {
            if (failure !is IOException && failure !is SecurityException &&
                failure !is UnsupportedOperationException && failure !is IllegalArgumentException
            ) throw failure
            null
        }
        val fd = readWrite ?: run {
            if (reported != 0L) throw BackupNotice(NEW_DOCUMENT)
            checkNotNull(resolver.openFileDescriptor(uri, "w"))
        }
        ParcelFileDescriptor.AutoCloseOutputStream(fd).use { output ->
            try {
                val stat = Os.fstat(fd.fileDescriptor)
                val regular = OsConstants.S_ISREG(stat.st_mode)
                val stream = OsConstants.S_ISFIFO(stat.st_mode) || OsConstants.S_ISSOCK(stat.st_mode)
                val empty = if (regular) stat.st_size == 0L else stream && reported == 0L
                if (!empty) throw BackupNotice(NEW_DOCUMENT)
                check(input.copyTo(output, 64 * 1024) == expected)
                output.flush()
                if (regular) {
                    Os.fsync(fd.fileDescriptor)
                    check(Os.fstat(fd.fileDescriptor).st_size == expected)
                } else if (fd.canDetectErrors()) {
                    fd.checkError()
                }
            } catch (failure: Exception) {
                runCatching { fd.closeWithError("Backup export interrupted") }
                throw failure
            }
        }
    }
}
