package org.unisync.android.ui.components

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.view.WindowManager
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.common.BitMatrix
import com.google.zxing.qrcode.QRCodeWriter
import com.google.zxing.qrcode.decoder.ErrorCorrectionLevel
import org.unisync.android.ui.theme.UniSyncPin
import org.unisync.android.ui.theme.UniSyncTheme

private const val PIN_LENGTH = 6

internal tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

/** One 6-digit box: `surface.sunken`, radius md, `pin` style (DESIGN.md §6 PIN display). */
@Composable
private fun PinBox(
    digit: Char?,
    highlighted: Boolean,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(8.dp)
    // Large text needs a taller box, not a box that keeps its shape and clips the digit.
    val fontScale = LocalDensity.current.fontScale
    val size = if (fontScale > 1.3f) Modifier.heightIn(min = 48.dp).padding(vertical = 6.dp)
    else Modifier.heightIn(min = 48.dp, max = 60.dp).aspectRatio(0.8f)
    Box(
        modifier = modifier
            .then(size)
            .clip(shape)
            .background(c.surface.sunken)
            .border(
                BorderStroke(if (highlighted) 2.dp else 1.dp, if (highlighted) c.accent.solid else c.border.default),
                shape
            ),
        contentAlignment = Alignment.Center
    ) {
        Text(
            text = digit?.toString() ?: "",
            style = UniSyncPin.copy(fontSize = 28.sp),
            color = c.text.primary,
            textAlign = TextAlign.Center
        )
    }
}

/** Read-only 6-digit PIN display (acceptor side): wider 12 dp gap after digit 3. */
@Composable
fun PinDisplay(pin: String, modifier: Modifier = Modifier) {
    SecureWindow()
    val digits = pin.filter { it.isDigit() }.take(PIN_LENGTH)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .semantics { contentDescription = "Pairing PIN ${digits.toList().joinToString(" ")}" },
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        for (i in 0 until PIN_LENGTH) {
            if (i == 3) Spacer(Modifier.width(6.dp))
            PinBox(digit = digits.getOrNull(i), highlighted = false, modifier = Modifier.weight(1f))
        }
    }
}

/**
 * 6-digit PIN entry: one invisible numeric text field drives six visual boxes, so typing
 * auto-advances and keyboard clipboard suggestions paste-fill all digits at once.
 */
@Composable
fun PinInput(value: String, onValueChange: (String) -> Unit, modifier: Modifier = Modifier) {
    val focusRequester = remember { FocusRequester() }
    var focused by remember { mutableStateOf(false) }
    val digits = value.filter { it.isDigit() }.take(PIN_LENGTH)
    BasicTextField(
        value = digits,
        onValueChange = { raw -> onValueChange(raw.filter { ch -> ch.isDigit() }.take(PIN_LENGTH)) },
        modifier = modifier
            .fillMaxWidth()
            .focusRequester(focusRequester)
            .onFocusChanged { focused = it.isFocused }
            .semantics {
                contentDescription = "6-digit pairing PIN"
                stateDescription = "${digits.length} of $PIN_LENGTH digits entered"
            },
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        textStyle = TextStyle(color = Color.Transparent),
        cursorBrush = SolidColor(Color.Transparent),
        decorationBox = { innerTextField ->
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .clickable { focusRequester.requestFocus() }
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    val active = digits.length.coerceAtMost(PIN_LENGTH - 1)
                    for (i in 0 until PIN_LENGTH) {
                        if (i == 3) Spacer(Modifier.width(6.dp))
                        PinBox(
                            digit = digits.getOrNull(i),
                            highlighted = focused && i == active,
                            modifier = Modifier.weight(1f)
                        )
                    }
                }
                Box(Modifier.size(1.dp).alpha(0f)) { innerTextField() }
            }
        }
    )
}

private fun encodeQr(text: String): BitMatrix? = runCatching {
    val hints = mapOf<EncodeHintType, Any>(
        EncodeHintType.ERROR_CORRECTION to ErrorCorrectionLevel.H,
        EncodeHintType.MARGIN to 0,
        EncodeHintType.CHARACTER_SET to "UTF-8"
    )
    QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, hints)
}.getOrNull()

/**
 * QR card: always a white plate (even in dark mode) with a 16 dp quiet zone, radius lg,
 * modules `#0B0D12`, brand mark centered (error correction H) — DESIGN.md §6.
 * Automatically boosts window brightness to 100% while visible for fast camera scanning
 * and restores the previous brightness immediately on disposal.
 */
@Composable
fun QrCodeCard(
    content: String,
    modifier: Modifier = Modifier,
    size: Dp = 240.dp,
    description: String = "QR code for pairing"
) {
    SecureWindow()
    val context = LocalContext.current
    DisposableEffect(Unit) {
        val window = context.findActivity()?.window
        val previousBrightness = window?.attributes?.screenBrightness
        if (window != null) {
            window.attributes = window.attributes.apply {
                screenBrightness = WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_FULL
            }
        }
        onDispose {
            if (window != null && previousBrightness != null) {
                window.attributes = window.attributes.apply {
                    screenBrightness = previousBrightness
                }
            }
        }
    }

    val matrix = remember(content) { encodeQr(content) }
    val plate = RoundedCornerShape(12.dp)
    Box(
        modifier = modifier
            .size(size)
            .clip(plate)
            .background(Color.White)
            .padding(16.dp)
            .semantics { contentDescription = description },
        contentAlignment = Alignment.Center
    ) {
        if (matrix == null) {
            Text(
                text = "QR unavailable — copy the link instead",
                style = MaterialTheme.typography.bodySmall,
                color = Color(0xFF17191E),
                textAlign = TextAlign.Center
            )
        } else {
            val modules = matrix.width
            Canvas(modifier = Modifier.fillMaxWidth().aspectRatio(1f)) {
                val cell = this.size.width / modules
                val path = Path()
                for (y in 0 until modules) {
                    for (x in 0 until modules) {
                        if (matrix.get(x, y)) {
                            path.addRect(Rect(Offset(x * cell, y * cell), Size(cell + 0.5f, cell + 0.5f)))
                        }
                    }
                }
                drawPath(path, color = Color(0xFF0B0D12))
            }
            Box(
                modifier = Modifier
                    .clip(RoundedCornerShape(10.dp))
                    .background(Color.White)
                    .padding(4.dp)
            ) {
                UniSyncMark(size = 36.dp)
            }
        }
    }
}
