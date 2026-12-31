package org.unisync.android.ui.components

import android.animation.ValueAnimator
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.nativebridge.DetectedEntity
import org.unisync.android.nativebridge.DetectedEntityKind
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.state.formatOtpCode
import org.unisync.android.ui.state.formatOtpCountdown
import org.unisync.android.ui.state.maskOtpCode
import org.unisync.android.ui.state.otpRemainingSeconds
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncCode
import org.unisync.android.ui.theme.UniSyncTheme

private fun channelIcon(channel: OtpChannel): ImageVector = when (channel) {
    OtpChannel.SMS -> UniSyncIcons.Sms
    OtpChannel.EMAIL, OtpChannel.IMAP -> UniSyncIcons.Email
    OtpChannel.NOTIFICATION -> UniSyncIcons.Notifications
    OtpChannel.CLIPBOARD -> UniSyncIcons.Clipboard
    OtpChannel.SHORTCUT -> UniSyncIcons.Capture
}

/**
 * Bespoke OTP Smart Card for ephemeral verification codes:
 * service/channel badge, masked/unmasked monospace code with reveal toggle,
 * live countdown timer, and a separate confirmation for copying and deleting.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun OtpClipCard(
    item: PasteItem,
    thisDeviceId: String?,
    nowMs: Long,
    maskByDefault: Boolean,
    onCopyOtp: () -> Unit,
    onOpenDetail: () -> Unit,
    modifier: Modifier = Modifier,
    onCopyAndBurnOtp: (() -> Unit)? = null,
    receiptState: DeliveryReceiptState = DeliveryReceiptState.Local,
    onOpenReceipts: () -> Unit = {},
    expanded: Boolean = false,
    onToggleExpand: () -> Unit
) {
    val otp = item.otpInfo ?: return
    val c = UniSyncTheme.colors
    var revealed by remember(item.id, maskByDefault) { mutableStateOf(!maskByDefault) }
    val canCopyAndDelete = item.codeCanBeBurned && onCopyAndBurnOtp != null
    var confirmCopyAndDelete by remember(item.id, expanded, canCopyAndDelete) { mutableStateOf(false) }
    val remote = thisDeviceId != null && item.originDeviceId != thisDeviceId
    val serviceTitle = otp.serviceName?.takeIf { it.isNotBlank() } ?: "Verification code"
    val remainingSecs = otpRemainingSeconds(item.codeExpiresAtMs, nowMs)
    val countdownText = formatOtpCountdown(item.codeExpiresAtMs, nowMs)
    val countdownStyle = when {
        remainingSecs == null -> PillStyle.ACCENT
        remainingSecs <= 30L -> PillStyle.DANGER
        remainingSecs <= 90L -> PillStyle.WARNING
        else -> PillStyle.ACCENT
    }
    val shownCode = if (revealed) formatOtpCode(otp.code) else maskOtpCode(otp.code)
    val a11ySummary = buildString {
        append(if (otp.serviceName.isNullOrBlank()) "Verification code from " else "$serviceTitle verification code from ")
        append(otp.channel.displayLabel)
        if (remote) append(" on ").append(item.originDeviceName)
        append(", expires in ").append(countdownText)
    }
    val accessibilityActions = listOfNotNull(
        CustomAccessibilityAction("Copy code") { onCopyOtp(); true },
        CustomAccessibilityAction(if (expanded) "Fewer actions" else "More actions") { onToggleExpand(); true },
        CustomAccessibilityAction("Copy and delete") { confirmCopyAndDelete = true; true }
            .takeIf { expanded && canCopyAndDelete },
        CustomAccessibilityAction(if (revealed) "Hide code" else "Show code") {
            revealed = !revealed
            true
        },
        CustomAccessibilityAction("Delivery receipts") { onOpenReceipts(); true },
        CustomAccessibilityAction("Details") { onOpenDetail(); true }
    )
    val animatorsEnabled = ValueAnimator.areAnimatorsEnabled()
    val motionModifier = if (animatorsEnabled) {
        Modifier.animateContentSize(
            animationSpec = spring(dampingRatio = 0.85f, stiffness = 500f)
        )
    } else {
        Modifier
    }

    UniSyncCard(
        modifier = modifier
            .fillMaxWidth()
            .then(motionModifier)
            .semantics { customActions = accessibilityActions },
        containerColor = c.surface.raised,
        borderColor = c.accent.border,
        onClick = onToggleExpand,
        onLongClick = onOpenDetail
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Row(
                    modifier = Modifier
                        .weight(1f)
                        .clearAndSetSemantics { contentDescription = a11ySummary },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Icon(
                        imageVector = UniSyncIcons.OtpKey,
                        contentDescription = null,
                        tint = c.accent.fg,
                        modifier = Modifier.size(18.dp)
                    )
                    Text(
                        text = serviceTitle,
                        style = MaterialTheme.typography.titleSmall,
                        color = c.text.primary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f)
                    )
                    UniSyncPill(
                        text = otp.channel.displayLabel,
                        style = PillStyle.NEUTRAL,
                        icon = channelIcon(otp.channel),
                        uppercase = false
                    )
                    UniSyncPill(
                        text = countdownText,
                        style = countdownStyle,
                        uppercase = false
                    )
                }
                DeliveryReceiptBadge(state = receiptState, onClick = onOpenReceipts)
            }

            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(10.dp))
                    .background(c.surface.overlay)
                    .border(1.dp, c.border.subtle, RoundedCornerShape(10.dp))
                    .padding(start = 14.dp, end = 6.dp, top = 8.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = shownCode,
                    style = MaterialTheme.typography.headlineMedium.copy(
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.SemiBold,
                        fontSize = 26.sp,
                        letterSpacing = 0.sp
                    ),
                    color = c.text.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                UniSyncIconButton(
                    icon = if (revealed) UniSyncIcons.VisibilityOff else UniSyncIcons.Visibility,
                    contentDescription = if (revealed) "Hide verification code" else "Show verification code",
                    onClick = { revealed = !revealed },
                    tint = c.text.secondary
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                val metaParts = buildList {
                    otp.senderLabel?.takeIf { it.isNotBlank() && !it.equals(serviceTitle, ignoreCase = true) }?.let { add(it) }
                    add((if (remote) "↓ " else "") + item.originDeviceName.ifBlank { "This phone" })
                }
                Text(
                    text = metaParts.joinToString(" · "),
                    style = UniSyncCaption,
                    color = c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                if (otp.consumedAtMs != null) {
                    UniSyncPill("Used", style = PillStyle.SUCCESS, uppercase = false)
                }
            }

            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(RoundedCornerShape(10.dp))
                    .background(c.surface.recess)
                    .border(1.dp, c.border.subtle, RoundedCornerShape(10.dp))
                    .padding(10.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                if (expanded) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "Live countdown · expires in $countdownText",
                            style = UniSyncCaption,
                            color = c.text.secondary
                        )
                        Text(
                            text = deliveryReceiptPillLabel(receiptState),
                            style = UniSyncCaption,
                            color = c.text.tertiary
                        )
                    }
                }
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Button(
                        onClick = onCopyOtp,
                        shape = CircleShape,
                        colors = ButtonDefaults.buttonColors(
                            containerColor = c.accent.solid,
                            contentColor = c.accent.onSolid
                        ),
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) {
                        Icon(
                            UniSyncIcons.Copy,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp)
                        )
                        Spacer(Modifier.size(6.dp))
                        Text("Copy code", style = MaterialTheme.typography.labelLarge)
                    }
                    TextButton(onClick = onToggleExpand, modifier = Modifier.heightIn(min = 48.dp)) {
                        Text(if (expanded) "Fewer actions" else "More actions", color = c.text.secondary)
                    }
                    if (expanded) {
                        UniSyncIconButton(UniSyncIcons.More, "Details", onOpenDetail)
                    }
                }
                if (expanded && canCopyAndDelete) {
                    HorizontalDivider(color = c.border.subtle)
                    TextButton(
                        onClick = { confirmCopyAndDelete = true },
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    ) {
                        Icon(UniSyncIcons.Delete, null, tint = c.status.danger.fg, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.size(8.dp))
                        Text("Copy and delete", color = c.status.danger.fg)
                    }
                }
            }
        }
    }
    if (expanded && confirmCopyAndDelete && item.codeCanBeBurned && onCopyAndBurnOtp != null) {
        ConfirmCopyAndDeleteCode(onCopyAndBurnOtp) { confirmCopyAndDelete = false }
    }
}

@Composable
internal fun ConfirmCopyAndDeleteCode(onConfirm: () -> Unit, onDismiss: () -> Unit) {
    ConfirmDialog(
        title = "Copy and delete this code?",
        text = "After copying, UniSync will permanently delete this code from this device and paired devices.",
        confirmLabel = "Copy and delete code",
        onConfirm = onConfirm,
        onDismiss = onDismiss
    )
}

private fun entityIcon(kind: DetectedEntityKind): ImageVector = when (kind) {
    DetectedEntityKind.OTP -> UniSyncIcons.OtpKey
    DetectedEntityKind.EMAIL -> UniSyncIcons.Email
    DetectedEntityKind.PHONE -> UniSyncIcons.Call
    DetectedEntityKind.TRACKING_NUMBER -> UniSyncIcons.Tracking
    DetectedEntityKind.JWT -> UniSyncIcons.Privacy
    DetectedEntityKind.UUID -> UniSyncIcons.Tag
    DetectedEntityKind.JSON -> UniSyncIcons.TypeCode
    DetectedEntityKind.COLOR -> UniSyncIcons.TypeColor
    DetectedEntityKind.URL -> UniSyncIcons.Open
}

/**
 * Compact actionable entity chips shown on Web & Contacts and Dev & Design cards.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SmartEntityChipsRow(
    entities: List<DetectedEntity>,
    onActivate: (DetectedEntity) -> Unit,
    modifier: Modifier = Modifier
) {
    val actionable = remember(entities) {
        entities.filter { it.kind != DetectedEntityKind.OTP && it.kind != DetectedEntityKind.COLOR }.take(4)
    }
    if (actionable.isEmpty()) return
    val c = UniSyncTheme.colors
    FlowRow(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        actionable.forEach { entity ->
            val hasAction = !entity.actionUrl.isNullOrBlank()
            Row(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(if (hasAction) c.accent.subtle else c.surface.overlay)
                    .border(1.dp, if (hasAction) c.accent.border else c.border.subtle, CircleShape)
                    .heightIn(min = 48.dp)
                    .clickable(role = Role.Button) { onActivate(entity) }
                    .padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Icon(
                    imageVector = entityIcon(entity.kind),
                    contentDescription = null,
                    tint = if (hasAction) c.accent.fg else c.text.secondary,
                    modifier = Modifier.size(13.dp)
                )
                Text(
                    text = entity.label,
                    style = UniSyncCaption,
                    color = if (hasAction) c.accent.fg else c.text.secondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }
    }
}

/**
 * Decoded JWT Claims inspection box rendered locally inside Dev & Design detail view.
 */
@Composable
fun JwtDecodedClaimsCard(entity: DetectedEntity, modifier: Modifier = Modifier) {
    val c = UniSyncTheme.colors
    val parsedMeta = remember(entity.metadata) {
        entity.metadata?.let { raw -> runCatching { JSONObject(raw) }.getOrNull() }
    }
    if (parsedMeta == null) return
    val alg = parsedMeta.optString("alg").takeIf { it.isNotBlank() && it != "null" }
    val sub = parsedMeta.optString("sub").takeIf { it.isNotBlank() && it != "null" }
    val iss = parsedMeta.optString("iss").takeIf { it.isNotBlank() && it != "null" }
    val exp = parsedMeta.optString("exp").takeIf { it.isNotBlank() && it != "null" }
    val expired = parsedMeta.optBoolean("expired", false)

    UniSyncCard(modifier = modifier.fillMaxWidth(), containerColor = c.surface.raised) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Icon(UniSyncIcons.Privacy, contentDescription = null, tint = c.accent.fg, modifier = Modifier.size(16.dp))
            Text(
                "Decoded JWT claims",
                style = MaterialTheme.typography.titleSmall,
                color = c.text.primary,
                modifier = Modifier.weight(1f)
            )
            UniSyncPill(
                // Only the expiry date is checked here, never the signature.
                text = if (expired) "Expired" else "Not expired",
                style = if (expired) PillStyle.DANGER else PillStyle.NEUTRAL,
                uppercase = false
            )
        }
        Spacer(Modifier.size(6.dp))
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            alg?.let { Text("alg: $it", style = UniSyncCode, color = c.text.secondary) }
            iss?.let { Text("iss: $it", style = UniSyncCode, color = c.text.secondary) }
            sub?.let { Text("sub: $it", style = UniSyncCode, color = c.text.secondary) }
            exp?.let { Text("exp: $it", style = UniSyncCode, color = c.text.secondary) }
            if (alg == null && iss == null && sub == null && exp == null) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(6.dp))
                        .background(c.surface.overlay)
                        .padding(8.dp)
                ) {
                    Text(entity.label, style = UniSyncCode, color = c.text.secondary)
                }
            }
        }
    }
}
