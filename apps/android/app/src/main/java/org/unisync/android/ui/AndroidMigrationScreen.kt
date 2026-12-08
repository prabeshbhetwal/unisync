package org.unisync.android.ui

import android.content.Context
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService

internal class AndroidMigrationModel : ViewModel() {
    var restoring by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var completed by mutableStateOf(false)
        private set

    fun clearError() {
        error = null
    }

    fun startFresh(context: Context) {
        if (restoring || completed) return
        val profile = UniSyncForegroundService.profileDirectory(context)
        if (profile.mkdirs() || profile.isDirectory) {
            completed = true
        } else {
            error = "The UniSync profile folder could not be created"
        }
    }

    fun restore(context: Context, archive: Uri, passphrase: String) {
        if (restoring || completed) return
        restoring = true
        clearError()
        viewModelScope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    val descriptor = checkNotNull(context.contentResolver.openFileDescriptor(archive, "r")) {
                        "The backup file could not be opened"
                    }
                    descriptor.use {
                        val profile = UniSyncForegroundService.profileDirectory(context)
                        val response = UniSyncBridge.restoreMigration(it, profile.absolutePath, passphrase)
                        check(response.optBoolean("ok")) { response.optString("error", "Restore failed") }
                    }
                }
            }
            restoring = false
            result.onSuccess { completed = true }.onFailure {
                error = it.localizedMessage ?: "Restore failed"
            }
        }
    }
}

@Composable
internal fun AndroidMigrationScreen(model: AndroidMigrationModel, onReady: () -> Unit) {
    val context = LocalContext.current
    var archive by rememberSaveable { mutableStateOf<Uri?>(null) }
    var passphrase by remember { mutableStateOf("") }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            archive = uri
            model.clearError()
        }
    }
    LaunchedEffect(model.completed) {
        if (model.completed) onReady()
    }

    Column(
        modifier = Modifier.fillMaxSize().safeDrawingPadding()
            .verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text("Set up UniSync", style = MaterialTheme.typography.headlineMedium)
        Text("Restore an encrypted Android migration backup to keep your clipboard history and Device Circle.")
        OutlinedButton(onClick = { picker.launch(arrayOf("*/*")) }, enabled = !model.restoring) {
            Text(if (archive == null) "Choose migration backup" else "Change migration backup")
        }
        if (archive != null) {
            OutlinedTextField(
                value = passphrase,
                onValueChange = { passphrase = it },
                label = { Text("Migration passphrase") },
                visualTransformation = PasswordVisualTransformation(),
                singleLine = true,
                enabled = !model.restoring,
                modifier = Modifier.fillMaxWidth(),
            )
            Button(
                enabled = passphrase.isNotEmpty() && !model.restoring,
                onClick = {
                    val selected = archive ?: return@Button
                    model.restore(context.applicationContext, selected, passphrase)
                    passphrase = ""
                },
            ) {
                Text(if (model.restoring) "Restoring…" else "Restore backup")
            }
        }
        model.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        OutlinedButton(onClick = { model.startFresh(context) }, enabled = !model.restoring) {
            Text("Start without a backup")
        }
    }
}
