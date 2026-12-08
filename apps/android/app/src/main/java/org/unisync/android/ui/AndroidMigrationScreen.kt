package org.unisync.android.ui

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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.UniSyncBridge

@Composable
internal fun AndroidMigrationScreen(onReady: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var archive by rememberSaveable { mutableStateOf<Uri?>(null) }
    var passphrase by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var restoring by remember { mutableStateOf(false) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            archive = uri
            error = null
        }
    }

    Column(
        modifier = Modifier.fillMaxSize().safeDrawingPadding()
            .verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text("Set up UniSync", style = MaterialTheme.typography.headlineMedium)
        Text("Restore an encrypted Android migration backup to keep your clipboard history and Device Circle.")
        OutlinedButton(onClick = { picker.launch(arrayOf("*/*")) }, enabled = !restoring) {
            Text(if (archive == null) "Choose migration backup" else "Change migration backup")
        }
        if (archive != null) {
            OutlinedTextField(
                value = passphrase,
                onValueChange = { passphrase = it },
                label = { Text("Migration passphrase") },
                visualTransformation = PasswordVisualTransformation(),
                singleLine = true,
                enabled = !restoring,
                modifier = Modifier.fillMaxWidth(),
            )
            Button(
                enabled = passphrase.isNotEmpty() && !restoring,
                onClick = {
                    val selected = archive ?: return@Button
                    val secret = passphrase
                    restoring = true
                    error = null
                    scope.launch {
                        val result = withContext(Dispatchers.IO) {
                            runCatching {
                                val descriptor = checkNotNull(context.contentResolver.openFileDescriptor(selected, "r")) {
                                    "The backup file could not be opened"
                                }
                                descriptor.use {
                                    val dataDir = context.filesDir.resolve("unisync-data").absolutePath
                                    val response = UniSyncBridge.restoreMigration(it, dataDir, secret)
                                    check(response.optBoolean("ok")) { response.optString("error", "Restore failed") }
                                }
                            }
                        }
                        restoring = false
                        passphrase = ""
                        result.onSuccess { onReady() }.onFailure {
                            error = it.localizedMessage ?: "Restore failed"
                        }
                    }
                },
            ) {
                Text(if (restoring) "Restoring…" else "Restore backup")
            }
        }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
        OutlinedButton(onClick = onReady, enabled = !restoring) {
            Text("Start without a backup")
        }
    }
}
