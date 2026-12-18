package org.unisync.android.ui.screens

import android.content.ActivityNotFoundException
import android.content.ContentResolver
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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asExecutor
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.DataInputStream
import java.io.File
import java.io.IOException
import java.io.Serializable
import java.nio.file.Files
import java.nio.file.StandardOpenOption

private data class VaultImport(val id: String, val file: File, val bytes: Long)
private data class VaultExport(val file: File, val bytes: Long) : Serializable
private class BackupNotice(val text: String) : Exception()

private fun File.discardStagedBackup() {
    Dispatchers.IO.asExecutor().execute { runCatching { delete() } }
}

private fun backupLocked() = UniSyncBridge.workspace("backup.status").getBoolean("work_safe")

@Composable
fun VaultBackupScreen(actions: ClipActions, modifier: Modifier = Modifier) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current.applicationContext
    val activity = LocalActivity.current
    val focus = LocalFocusManager.current
    val scope = rememberCoroutineScope()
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
    var progress by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var success by remember { mutableStateOf<String?>(null) }
    val busy = progress != null || pendingExport != null

    DisposableEffect(activity) {
        val window = activity?.window
        val flag = WindowManager.LayoutParams.FLAG_SECURE
        val alreadySecure = ((window?.attributes?.flags ?: 0) and flag) != 0
        if (!alreadySecure) window?.addFlags(flag)
        onDispose {
            if (!alreadySecure) window?.clearFlags(flag)
            selected?.file?.discardStagedBackup()
            if (activity?.isChangingConfigurations != true) pendingExport?.file?.discardStagedBackup()
        }
    }

    fun clearSecret() {
        focus.clearFocus()
        passphrase = ""
        repeated = ""
    }

    fun reportFailure(message: String) {
        error = message
        success = null
        actions.rejectFeedback()
    }

    LaunchedEffect(ready, retry) {
        if (ready) {
            error = null
            try {
                workSafe = withContext(Dispatchers.IO) { backupLocked() }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                error = "Couldn’t check vault access."
            }
        }
        if (!ready || workSafe == true) {
            clearSecret()
            confirming = false
            selected?.file?.discardStagedBackup()
            selected = null
        }
    }

    fun perform(label: String, fallback: String, block: suspend () -> Unit) {
        progress = label
        error = null
        success = null
        scope.launch {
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
                progress = null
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
                    success = "Encrypted backup saved · ${formatBytes(encrypted.bytes)}"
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
                    selected = copy
                    copy = null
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
                val bytes = withContext(Dispatchers.IO) {
                    val result = UniSyncBridge.workspace("backup.export", JSONObject().put("passphrase", secret))
                    file = File(result.getString("path"))
                    result.getLong("bytes")
                }
                val encrypted = checkNotNull(file)
                pendingExport = VaultExport(encrypted, bytes)
                save.launch(encrypted.name)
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
            val count = withContext(Dispatchers.IO) {
                val args = JSONObject().put("id", source.id).put("passphrase", secret).put("confirmMerge", true)
                val result = UniSyncBridge.workspace("backup.restore", args)
                if (result.optBoolean("mergeInterrupted")) {
                    throw BackupNotice("Merge interrupted. Some clips may have been restored.")
                }
                result.getInt("imported")
            }
            source.file.discardStagedBackup()
            selected = null
            success = when (count) {
                0 -> "No clips needed to be added or updated."
                1 -> "Restored 1 clip."
                else -> "Restored $count clips."
            }
            actions.confirmFeedback()
        }
    }

    if (confirming && ready && workSafe == false) {
        AlertDialog(
            onDismissRequest = { confirming = false },
            title = { Text("Merge backup into this vault?") },
            text = {
                Text("Newer versions of matching clips may update your history. Other clips and paired devices stay in place. Only restore a backup you trust.")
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
                    error = null
                    success = null
                    restoring = next
                }
            },
            modifier = Modifier.fillMaxWidth()
        )
        SettingsGroup(if (restoring) "Restore history" else "Encrypted archive", UniSyncIcons.LocalOnly) {
            Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    if (restoring) "Choose a .unisync backup from desktop or mobile. New clips go into Personal, even if they came from Work."
                    else "Save history from all Spaces and cached attachments in a .unisync file. Space assignments, pairings and device keys aren’t included.",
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
                        error = null
                        success = null
                    }
                    if (!restoring) {
                        BackupPassphraseField("Confirm passphrase", repeated, !busy) { repeated = it }
                    }
                    val hint = when {
                        tooLong -> "Use a passphrase of up to 4096 bytes."
                        mismatch -> "Passphrases don’t match."
                        !restoring -> "Use several unrelated words or a password manager. UniSync can’t recover a lost passphrase."
                        else -> null
                    }
                    if (hint != null) Text(
                        hint, style = MaterialTheme.typography.bodySmall,
                        color = if (mismatch || tooLong) c.status.danger.fg else c.text.secondary
                    )
                    Button(
                        enabled = !busy && passphrase.isNotBlank() && !tooLong && (restoring || repeated == passphrase),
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

@Composable
private fun BackupPassphraseField(label: String, text: String, enabled: Boolean, onChange: (String) -> Unit) {
    OutlinedTextField(
        value = text,
        onValueChange = onChange,
        label = { Text(label) },
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
        singleLine = true,
        enabled = enabled,
        shape = RoundedCornerShape(8.dp),
        colors = uniSyncFieldColors(),
        modifier = Modifier.fillMaxWidth()
    )
}

private const val BACKUP_LIMIT = "This backup exceeds the 64 MiB mobile limit. Use UniSync desktop."
private const val LOCKED = "Work Safe is on. Turn it off in Spaces to use a full vault backup."

private fun pickerResolver(context: Context, uri: Uri): ContentResolver {
    require(uri.scheme == ContentResolver.SCHEME_CONTENT && !uri.authority.isNullOrEmpty())
    require(uri.authority?.substringAfterLast('@') != "${context.packageName}.fileprovider")
    return context.contentResolver
}

// Don't use a document provider's filename, path or reported size. Pin a bounded
// encrypted copy so the provider cannot switch files after the merge prompt.
private fun stageBackup(context: Context, uri: Uri): VaultImport {
    val resolver = pickerResolver(context, uri)
    val stage = UniSyncBridge.workspace("backup.prepare")
    val file = File(stage.getString("path"))
    val limit = stage.getLong("maxBytes")
    var created = false
    try {
        var bytes = 0L
        DataInputStream(checkNotNull(resolver.openInputStream(uri))).use { input ->
            val header = ByteArray(8)
            input.readFully(header)
            require(header.contentEquals("UNISYNC1".encodeToByteArray()))
            Files.newOutputStream(file.toPath(), StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE).use { output ->
                created = true
                output.write(header)
                bytes = header.size.toLong()
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    val count = input.read(buffer)
                    if (count < 0) break
                    require(count > 0)
                    bytes += count
                    if (bytes > limit) throw BackupNotice(BACKUP_LIMIT)
                    output.write(buffer, 0, count)
                }
            }
        }
        require(bytes >= 64)
        return VaultImport(stage.getString("id"), file, bytes)
    } catch (failure: Exception) {
        if (created) file.delete()
        throw failure
    }
}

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
