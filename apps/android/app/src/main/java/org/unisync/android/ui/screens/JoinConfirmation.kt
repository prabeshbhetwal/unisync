package org.unisync.android.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.theme.UniSyncTheme

/** What joining another device would do. Nothing is sent before the user has agreed to it. */
internal data class JoinReview(
    val title: String,
    val leavesCircle: Boolean,
    val otherMembers: Int,
    /** The Circle this describes. Joining fails if it changed since. */
    val circle: String
) {
    val message: String
        get() = buildString {
            append("Your clipboard history will sync with this device. Only join a device you own.")
            if (leavesCircle) {
                append(" This phone will leave its current Circle and stop syncing with ")
                append(if (otherMembers == 1) "1 other device." else "$otherMembers other devices.")
            }
        }

    companion object {
        /** Throws with a message for the user when the link can't be used. */
        fun from(response: JSONObject, address: String?): JoinReview {
            val details = response.takeIf { it.optBoolean("ok") }?.optJSONObject("data")
                ?: throw IllegalArgumentException(
                    if (address != null || response.optString("error") == "engine not started") {
                        "UniSync isn't ready yet. Try again."
                    } else {
                        "This pairing link can't be read. Ask for a new link or QR code."
                    }
                )
            require(!details.optBoolean("expired")) { "This pairing link has expired. Create a new one on the other device." }
            val name = if (details.isNull("device_name")) "" else details.optString("device_name")
            return JoinReview(
                title = when {
                    address != null -> "Join the device at $address?"
                    name.isNotBlank() -> "Join “$name”?"
                    else -> "Join a device that didn’t give a readable name?"
                },
                leavesCircle = details.getBoolean("leaves_circle"),
                otherMembers = details.getInt("other_circle_members"),
                circle = details.getString("circle")
            )
        }
    }
}

/**
 * The Circle changed after the user agreed, so they need to see the new details.
 * shortcut: matched by text, until the engine returns a code for this error.
 */
internal fun circleChanged(response: JSONObject?): Boolean =
    response?.optString("error").orEmpty().startsWith("Your Circle changed.")

internal suspend fun reviewJoin(link: String? = null, address: String? = null): Result<JoinReview> =
    withContext(Dispatchers.IO) {
        runCatching { JoinReview.from(UniSyncBridge.pairingJoinDetails(link.orEmpty()), address) }
    }

@Composable
internal fun JoinConfirmationDialog(review: JoinReview, onJoin: () -> Unit, onCancel: () -> Unit) {
    val c = UniSyncTheme.colors
    AlertDialog(
        onDismissRequest = onCancel,
        containerColor = c.surface.floating,
        titleContentColor = c.text.primary,
        textContentColor = c.text.secondary,
        shape = RoundedCornerShape(16.dp),
        title = { Text(review.title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(review.message)
                Text("Then approve this phone on the other device.")
            }
        },
        confirmButton = {
            TextButton(onClick = onJoin) {
                Text(if (review.leavesCircle) "Leave and join" else "Join", color = c.accent.fg)
            }
        },
        dismissButton = {
            TextButton(onClick = onCancel) { Text("Cancel", color = c.text.primary) }
        }
    )
}
