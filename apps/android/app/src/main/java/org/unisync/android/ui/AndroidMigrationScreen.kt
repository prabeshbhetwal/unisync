package org.unisync.android.ui

import android.content.ActivityNotFoundException
import android.content.Context
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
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
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncMark
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.theme.UniSyncTheme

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

    fun reportError(message: String) {
        error = message
    }

    fun startFresh(context: Context): Boolean {
        if (restoring) return false
        val profile = UniSyncForegroundService.profileDirectory(context)
        return if (profile.mkdirs() || profile.isDirectory) {
            completed = true
            true
        } else {
            error = "The UniSync profile folder could not be created"
            false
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
internal fun AndroidMigrationScreen(
    model: AndroidMigrationModel,
    onReady: () -> Unit,
    onBack: (() -> Unit)? = null
) {
    val c = UniSyncTheme.colors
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
    if (onBack != null) {
        BackHandler(enabled = !model.restoring, onBack = onBack)
    }

    Surface(
        modifier = Modifier.fillMaxSize(),
        color = c.surface.canvas,
        contentColor = c.text.primary
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .safeDrawingPadding()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp)
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                if (onBack != null) {
                    UniSyncIconButton(
                        icon = UniSyncIcons.ArrowBack,
                        contentDescription = "Back to setup",
                        onClick = { if (!model.restoring) onBack() },
                        tint = c.text.primary
                    )
                }
                UniSyncMark(size = 40.dp)
                Text(
                    "Restore backup",
                    style = MaterialTheme.typography.titleLarge,
                    color = c.text.primary
                )
            }

            Text(
                "Restore an encrypted backup to keep your clipboard history and paired devices.",
                style = MaterialTheme.typography.bodyMedium,
                color = c.text.secondary
            )

            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    OutlinedButton(
                        onClick = {
                            try {
                                picker.launch(arrayOf("*/*"))
                            } catch (_: ActivityNotFoundException) {
                                model.reportError("No file picker is available on this device.")
                            }
                        },
                        enabled = !model.restoring,
                        shape = CircleShape,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp)
                    ) {
                        Text(
                            if (archive == null) "Choose backup file" else "Change backup file",
                            color = c.text.primary
                        )
                    }

                    if (archive != null) {
                        OutlinedTextField(
                            value = passphrase,
                            onValueChange = { passphrase = it },
                            label = { Text("Backup passphrase") },
                            visualTransformation = PasswordVisualTransformation(),
                            singleLine = true,
                            enabled = !model.restoring,
                            shape = RoundedCornerShape(8.dp),
                            colors = uniSyncFieldColors(),
                            modifier = Modifier.fillMaxWidth()
                        )
                        Button(
                            enabled = passphrase.isNotEmpty() && !model.restoring,
                            shape = CircleShape,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp),
                            onClick = {
                                val selected = archive ?: return@Button
                                model.restore(context.applicationContext, selected, passphrase)
                                passphrase = ""
                            }
                        ) {
                            if (model.restoring) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(18.dp),
                                    strokeWidth = 2.dp,
                                    color = c.accent.onSolid
                                )
                                Spacer(Modifier.size(8.dp))
                            }
                            Text(if (model.restoring) "Restoring…" else "Restore backup")
                        }
                    }

                    model.error?.let { err ->
                        Text(
                            err,
                            style = MaterialTheme.typography.bodySmall,
                            color = c.status.danger.fg
                        )
                    }
                }
            }

            Spacer(Modifier.height(4.dp))
            OutlinedButton(
                onClick = {
                    if (onBack != null) onBack() else model.startFresh(context)
                },
                enabled = !model.restoring,
                shape = CircleShape,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
            ) {
                Text(
                    if (onBack != null) "Back to new setup" else "Start without a backup",
                    color = c.text.primary
                )
            }
        }
    }
}
