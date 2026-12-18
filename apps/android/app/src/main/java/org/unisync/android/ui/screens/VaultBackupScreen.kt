package org.unisync.android.ui.screens

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.system.Os
import android.system.OsConstants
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
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.DataInputStream
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardOpenOption

private data class VaultImport(val id: String, val file: File, val bytes: Long)
private class BackupNotice(val text: String) : Exception()

@Composable
fun VaultBackupScreen(actions: ClipActions, modifier: Modifier = Modifier) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current.applicationContext
    val activity = LocalActivity.current
    val focus = LocalFocusManager.current
    val scope = rememberCoroutineScope()
    var restoring by rememberSaveable { mutableStateOf(false) }
    // Never put passphrases in saved instance state or the picker intent.
    var passphrase by remember { mutableStateOf("") }
    var repeated by remember { mutableStateOf("") }
    var selected by remember { mutableStateOf<VaultImport?>(null) }
    var pendingExport by rememberSaveable { mutableStateOf<File?>(null) }
    var confirming by remember { mutableStateOf(false) }
    var progress by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var success by remember { mutableStateOf<String?>(null) }
    val busy = progress != null || pendingExport != null

    DisposableEffect(Unit) {
        onDispose {
            selected?.file?.delete()
            if (activity?.isChangingConfigurations != true) pendingExport?.delete()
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
                    failure.message?.contains("Work Safe") == true ->
                        "Work Safe is on. Turn it off in Spaces to use a full vault backup."
                    failure.message?.contains("Another backup") == true -> "Another backup is in progress."
                    failure.message?.contains("64 MiB") == true -> BACKUP_LIMIT
                    failure.message?.contains("Merge interrupted") == true ->
                        "Merge interrupted. Some clips may have been restored."
                    else -> fallback
                }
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
            encrypted?.delete()
        } else if (encrypted == null) {
            reportFailure("Export interrupted. Create a new backup.")
        } else {
            perform("Saving backup…", "Couldn’t save the backup. Discard any incomplete file and try another location.") {
                try {
                    val bytes = withContext(Dispatchers.IO) { saveBackup(context, encrypted, uri) }
                    success = "Encrypted backup saved · ${formatBytes(bytes)}"
                    actions.confirmFeedback()
                } finally {
                    encrypted.delete()
                }
            }
        }
    }
    val chooseBackup = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            clearSecret()
            selected?.file?.delete()
            selected = null
            perform("Reading backup…", "Couldn’t open this file. Choose a UniSync vault backup.") {
                var copy: VaultImport? = null
                try {
                    withContext(Dispatchers.IO) { copy = stageBackup(context, uri) }
                    selected = copy
                    copy = null
                } finally {
                    copy?.file?.delete()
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
                withContext(Dispatchers.IO) {
                    val result = UniSyncBridge.workspace("backup.export", JSONObject().put("passphrase", secret))
                    file = File(result.getString("path"))
                }
                val encrypted = checkNotNull(file)
                pendingExport = encrypted
                save.launch(encrypted.name)
                file = null
            } finally {
                if (file != null) {
                    pendingExport = null
                    file?.delete()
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
                UniSyncBridge.workspace("backup.restore", args).getInt("imported")
            }
            source.file.delete()
            selected = null
            success = when (count) {
                0 -> "No clips needed to be added or updated."
                1 -> "Restored 1 clip."
                else -> "Restored $count clips."
            }
            actions.confirmFeedback()
        }
    }

    if (confirming) {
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
        SegmentedControl(
            options = listOf(false, true),
            selected = restoring,
            label = { if (it) "Restore" else "Export" },
            onSelect = { next ->
                if (!busy && next != restoring) {
                    clearSecret()
                    selected?.file?.delete()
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
                        !restoring -> "Use a strong passphrase and keep it safe. UniSync can’t recover it."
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

private fun saveBackup(context: Context, encrypted: File, uri: Uri): Long {
    val resolver = pickerResolver(context, uri)
    val expected = encrypted.length()
    require(expected >= 64)
    // "rw" avoids truncating a pre-existing document before we can check it.
    val fd = checkNotNull(resolver.openFileDescriptor(uri, "rw"))
    ParcelFileDescriptor.AutoCloseOutputStream(fd).use { output ->
        val stat = Os.fstat(fd.fileDescriptor)
        if (!OsConstants.S_ISREG(stat.st_mode) || stat.st_size != 0L) {
            throw BackupNotice("Choose a new, empty file in a writable location.")
        }
        encrypted.inputStream().use { input -> check(input.copyTo(output) == expected) }
        output.flush()
        check(Os.fstat(fd.fileDescriptor).st_size == expected)
    }
    return expected
}
