package org.unisync.android.service

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import androidx.core.service.quicksettings.PendingIntentActivityWrapper
import androidx.core.service.quicksettings.TileServiceCompat
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.ClipboardGrabActivity
import org.unisync.android.ui.state.buildE2eeChip
import org.unisync.android.ui.theme.UniSyncPrefs

internal fun quickTileCaptureIntent(context: Context): Intent =
    Intent(context, ClipboardGrabActivity::class.java).apply {
        addFlags(
            Intent.FLAG_ACTIVITY_NEW_TASK or
                Intent.FLAG_ACTIVITY_CLEAR_TASK or
                Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS or
                Intent.FLAG_ACTIVITY_NO_ANIMATION
        )
    }

/**
 * Layer 1b: Android Quick Settings Tile ("Sync Clipboard") — one tap from the
 * notification shade immediately captures & E2EE-syncs the current Android clipboard.
 */
class UniSyncQuickTileService : TileService() {

    override fun onTileAdded() {
        super.onTileAdded()
        UniSyncPrefs.setTileAdded(this, true)
    }

    override fun onTileRemoved() {
        super.onTileRemoved()
        UniSyncPrefs.setTileAdded(this, false)
    }

    override fun onStartListening() {
        super.onStartListening()
        // Android only calls this for a tile that is in Quick Settings.
        UniSyncPrefs.setTileAdded(this, true)
        refreshTileState()
    }

    private fun refreshTileState() {
        val tile = qsTile ?: return
        val hasProfile = UniSyncForegroundService.hasProfile(this)
        val engineState = UniSyncForegroundService.engineState.value
        val active = hasProfile && engineState == UniSyncForegroundService.EngineState.READY
        tile.state = if (active) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
        tile.label = "Sync clipboard"
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            tile.subtitle = when {
                !hasProfile -> "Set up UniSync"
                UniSyncForegroundService.isStoppedByUser(this) -> "Sync is off"
                engineState == UniSyncForegroundService.EngineState.READY -> {
                    val status = UniSyncBridge.status.value
                    val relay = UniSyncBridge.relayConfigured.value || UniSyncPrefs.relayActive(this)
                    buildE2eeChip(status, syncing = false, relayConfigured = relay).label
                }
                engineState == UniSyncForegroundService.EngineState.STARTING -> "Starting…"
                else -> "Tap to capture"
            }
        }
        tile.updateTile()
    }

    override fun onClick() {
        super.onClick()
        val launchGrab = {
            val intent = quickTileCaptureIntent(this)
            val wrapper = PendingIntentActivityWrapper(
                this,
                0,
                intent,
                PendingIntent.FLAG_UPDATE_CURRENT,
                false
            )
            TileServiceCompat.startActivityAndCollapse(this, wrapper)
        }
        if (isLocked) {
            unlockAndRun(launchGrab)
        } else {
            launchGrab()
        }
    }
}
