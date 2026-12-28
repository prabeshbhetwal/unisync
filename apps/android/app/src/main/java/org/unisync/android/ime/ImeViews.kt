package org.unisync.android.ime

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.RippleDrawable
import android.text.TextUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.ui.theme.ReceiptTokens
import org.unisync.android.ui.theme.UniSyncExtendedColors

/** Compose token color -> `@ColorInt` for the View-based keyboard. */
internal fun Color.argb(): Int = toArgb()

internal fun Context.dp(value: Float): Int =
    TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, value, resources.displayMetrics).toInt()

internal fun Context.dp(value: Int): Int = dp(value.toFloat())

/** Rounded rect fill with optional 1 dp hairline stroke. */
internal fun Context.roundedBg(fill: Int, radiusDp: Float, strokeColor: Int? = null): GradientDrawable =
    GradientDrawable().apply {
        shape = GradientDrawable.RECTANGLE
        cornerRadius = dp(radiusDp).toFloat()
        setColor(fill)
        if (strokeColor != null) setStroke(dp(1), strokeColor)
    }

/** Rounded background with a touch ripple so every tappable surface gives feedback. */
internal fun Context.rippleBg(fill: Int, radiusDp: Float, strokeColor: Int?, ripple: Int): RippleDrawable =
    RippleDrawable(
        ColorStateList.valueOf(ripple),
        roundedBg(fill, radiusDp, strokeColor),
        roundedBg(0xFFFFFFFF.toInt(), radiusDp, null)
    )

internal fun Context.imeLabel(
    text: String,
    sizeSp: Float,
    color: Int,
    bold: Boolean = false,
    mono: Boolean = false
): TextView = TextView(this).apply {
    this.text = text
    setTextColor(color)
    setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp)
    includeFontPadding = false
    typeface = when {
        mono -> Typeface.MONOSPACE
        bold -> Typeface.create("sans-serif-medium", Typeface.NORMAL)
        else -> Typeface.DEFAULT
    }
}

/** Pill button meeting Android's 48 dp minimum touch target height. */
internal fun Context.pillButton(
    text: String,
    textColor: Int,
    fill: Int,
    stroke: Int?,
    ripple: Int,
    onClick: () -> Unit
): TextView = imeLabel(text, 13f, textColor, bold = true).apply {
    gravity = Gravity.CENTER
    minHeight = dp(48)
    minWidth = dp(48)
    setPadding(dp(16), dp(8), dp(16), dp(8))
    background = rippleBg(fill, 24f, stroke, ripple)
    isClickable = true
    isFocusable = true
    contentDescription = text
    setOnClickListener { onClick() }
}

internal fun Context.hairline(color: Int): View = View(this).apply {
    setBackgroundColor(color)
    layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(1))
}

/**
 * Compact circular delivery receipt tint dot drawn with the View canvas using
 * `UniSyncExtendedColors.receipt.{local,online,limit,all}` — zero hardcoded colors.
 */
internal class ReceiptDotView(
    context: Context,
    private val state: DeliveryReceiptState,
    tokens: ReceiptTokens
) : View(context) {
    private val tone = when (state) {
        is DeliveryReceiptState.Local -> tokens.local
        is DeliveryReceiptState.Online -> tokens.online
        is DeliveryReceiptState.SizeLimit -> tokens.limit
        is DeliveryReceiptState.AllDevices -> tokens.all
    }
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = tone.bg.argb()
    }
    private val ringPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = tone.ring.argb()
        strokeWidth = context.dp(1f).coerceAtLeast(1).toFloat()
        if (state is DeliveryReceiptState.SizeLimit) {
            val dash = context.dp(2f).coerceAtLeast(2).toFloat()
            pathEffect = DashPathEffect(floatArrayOf(dash, dash * 0.75f), 0f)
        }
    }
    private val inkPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = tone.ink.argb()
        strokeWidth = context.dp(1.1f).coerceAtLeast(1).toFloat()
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val glyphPath = Path()

    override fun onDraw(canvas: Canvas) {
        val w = width.toFloat()
        val h = height.toFloat()
        if (w <= 0f || h <= 0f) return
        val cx = w / 2f
        val cy = h / 2f
        val r = (minOf(w, h) - ringPaint.strokeWidth) / 2f
        if (state is DeliveryReceiptState.AllDevices || state is DeliveryReceiptState.SizeLimit) {
            canvas.drawCircle(cx, cy, r, fillPaint)
        }
        canvas.drawCircle(cx, cy, r, ringPaint)
        glyphPath.reset()
        when (state) {
            is DeliveryReceiptState.Local -> {
                glyphPath.moveTo(w * 0.27f, h * 0.53f)
                glyphPath.lineTo(w * 0.44f, h * 0.70f)
                glyphPath.lineTo(w * 0.74f, h * 0.34f)
                canvas.drawPath(glyphPath, inkPaint)
            }
            is DeliveryReceiptState.Online, is DeliveryReceiptState.AllDevices -> {
                glyphPath.moveTo(w * 0.16f, h * 0.54f)
                glyphPath.lineTo(w * 0.33f, h * 0.70f)
                glyphPath.lineTo(w * 0.61f, h * 0.34f)
                glyphPath.moveTo(w * 0.42f, h * 0.54f)
                glyphPath.lineTo(w * 0.59f, h * 0.70f)
                glyphPath.lineTo(w * 0.86f, h * 0.34f)
                canvas.drawPath(glyphPath, inkPaint)
            }
            is DeliveryReceiptState.SizeLimit -> {
                canvas.drawLine(w * 0.5f, h * 0.24f, w * 0.5f, h * 0.74f, inkPaint)
                glyphPath.moveTo(w * 0.31f, h * 0.56f)
                glyphPath.lineTo(w * 0.5f, h * 0.75f)
                glyphPath.lineTo(w * 0.69f, h * 0.56f)
                canvas.drawPath(glyphPath, inkPaint)
            }
        }
    }
}

/** Compact circular color swatch dot for color clips inside the 44 dp IME strip. */
internal class ColorDotView(
    context: Context,
    fillArgb: Int,
    strokeArgb: Int
) : View(context) {
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
        color = fillArgb
    }
    private val strokePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = strokeArgb
        strokeWidth = context.dp(1).coerceAtLeast(1).toFloat()
    }

    override fun onDraw(canvas: Canvas) {
        val r = (minOf(width, height) - strokePaint.strokeWidth) / 2f
        if (r <= 0f) return
        val cx = width / 2f
        val cy = height / 2f
        canvas.drawCircle(cx, cy, r, fillPaint)
        canvas.drawCircle(cx, cy, r, strokePaint)
    }
}

/**
 * Compact pill chip for the UniSync IME strip,
 * surfacing circular receipt dots, color swatches, and dynamic smart verb badges (`Burn`,
 * `Download PDF`, `Clean`).
 */
internal fun Context.imeStripChip(
    colors: UniSyncExtendedColors,
    receiptState: DeliveryReceiptState,
    primaryText: String,
    smartTag: String? = null,
    smartTagColor: Int? = null,
    swatchColor: Int? = null,
    mono: Boolean = false,
    accentFill: Boolean = false,
    contentDescriptionText: String = primaryText,
    onClick: () -> Unit
): LinearLayout {
    val fill = when {
        receiptState is DeliveryReceiptState.SizeLimit -> colors.receipt.limit.bg.argb()
        accentFill -> colors.accent.subtle.argb()
        else -> colors.surface.raised.argb()
    }
    val stroke = when {
        receiptState is DeliveryReceiptState.SizeLimit -> colors.receipt.limit.ring.argb()
        accentFill -> colors.accent.border.argb()
        else -> colors.border.subtle.argb()
    }
    val textColor = when {
        receiptState is DeliveryReceiptState.SizeLimit -> colors.receipt.limit.ink.argb()
        else -> colors.text.primary.argb()
    }
    return LinearLayout(this).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        // The pill is drawn 30 dp high inside a 48 dp touch target, and grows with the text size.
        minimumHeight = dp(48)
        background = InsetDrawable(rippleBg(fill, 15f, stroke, colors.accent.ring.argb()), 0, dp(9), 0, dp(9))
        setPadding(dp(10), dp(12), dp(10), dp(12))
        isClickable = true
        isFocusable = true
        contentDescription = contentDescriptionText
        layoutParams = LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.WRAP_CONTENT,
            LinearLayout.LayoutParams.WRAP_CONTENT
        ).apply { rightMargin = dp(6) }
        setOnClickListener { onClick() }

        if (swatchColor != null) {
            addView(
                ColorDotView(this@imeStripChip, swatchColor, colors.border.default.argb()).apply {
                    layoutParams = LinearLayout.LayoutParams(dp(10), dp(10)).apply {
                        rightMargin = dp(6)
                    }
                }
            )
        } else {
            addView(
                ReceiptDotView(this@imeStripChip, receiptState, colors.receipt).apply {
                    layoutParams = LinearLayout.LayoutParams(dp(11), dp(11)).apply {
                        rightMargin = dp(6)
                    }
                }
            )
        }

        addView(
            imeLabel(primaryText, 11.5f, textColor, bold = accentFill, mono = mono).apply {
                maxLines = 1
                ellipsize = TextUtils.TruncateAt.END
                maxWidth = dp(124)
            }
        )

        if (!smartTag.isNullOrBlank()) {
            addView(
                imeLabel(
                    smartTag,
                    10.5f,
                    smartTagColor ?: colors.accent.fg.argb(),
                    bold = true
                ).apply {
                    maxLines = 1
                    setPadding(dp(6), 0, 0, 0)
                }
            )
        }

        if (swatchColor != null) {
            addView(
                ReceiptDotView(this@imeStripChip, receiptState, colors.receipt).apply {
                    layoutParams = LinearLayout.LayoutParams(dp(10), dp(10)).apply {
                        leftMargin = dp(6)
                    }
                }
            )
        }
    }
}
