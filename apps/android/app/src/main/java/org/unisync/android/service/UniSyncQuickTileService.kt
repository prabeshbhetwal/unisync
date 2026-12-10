package org.unisync.android.service

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import org.unisync.android.ui.ClipboardGrabActivity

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

    override fun onStartListening() {
        super.onStartListening()
        qsTile?.apply {
            state = Tile.STATE_ACTIVE
            label = "Sync Clipboard"
            updateTile()
        }
    }

    override fun onClick() {
        super.onClick()
        val intent = quickTileCaptureIntent(this)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            val pi = PendingIntent.getActivity(
                this,
                0,
                intent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            )
            startActivityAndCollapse(pi)
        } else {
            @Suppress("DEPRECATION")
            startActivityAndCollapse(intent)
        }
    }
}
