package org.unisync.android.ime

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.util.AttributeSet
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import org.unisync.android.ui.theme.AccentName
import org.unisync.android.ui.theme.UniSyncPalettes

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
        bold -> Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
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

/** The "Linked Clipboards" mark (assets/icon.svg, 512 grid) drawn with the Android canvas. */
internal class MarkView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
    defStyleAttr: Int = 0
) : View(context, attrs, defStyleAttr) {

    constructor(context: Context, from: Int, via: Int, to: Int) : this(context) {
        setBrandColors(from, via, to)
    }

    private var gradient: LinearGradient = UniSyncPalettes.extended(dark = true, accentName = AccentName.INDIGO).brand.let { b ->
        buildGradient(b.from.argb(), b.via.argb(), b.to.argb())
    }

    private fun buildGradient(from: Int, via: Int, to: Int): LinearGradient = LinearGradient(
        56f, 40f, 456f, 472f,
        intArrayOf(from, via, to),
        floatArrayOf(0f, 0.5f, 1f),
        Shader.TileMode.CLAMP
    )

    private val tile = Paint(Paint.ANTI_ALIAS_FLAG).apply { shader = gradient }
    private val white = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = 0xFFFFFFFF.toInt()
        style = Paint.Style.STROKE
        strokeWidth = 40f
        strokeJoin = Paint.Join.ROUND
    }
    private val whiteFill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xFFFFFFFF.toInt() }
    private val gap = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 64f
        strokeJoin = Paint.Join.ROUND
        shader = gradient
    }

    fun setBrandColors(from: Int, via: Int, to: Int) {
        gradient = buildGradient(from, via, to)
        tile.shader = gradient
        gap.shader = gradient
        invalidate()
    }

    private val cardA = RectF(128f, 122f, 304f, 330f)
    private val cardB = RectF(208f, 186f, 384f, 394f)
    private val clip = RectF(172f, 94f, 260f, 146f)
    private val squircle = Path().apply {
        moveTo(256f, 0f)
        cubicTo(437f, 0f, 512f, 75f, 512f, 256f)
        cubicTo(512f, 437f, 437f, 512f, 256f, 512f)
        cubicTo(75f, 512f, 0f, 437f, 0f, 256f)
        cubicTo(0f, 75f, 75f, 0f, 256f, 0f)
        close()
    }
    private val crossBottom = Path().apply { addCircle(208f, 330f, 50f, Path.Direction.CW) }
    private val crossTop = Path().apply { addCircle(304f, 186f, 50f, Path.Direction.CW) }
    private val stem = Path().apply {
        moveTo(249f, 262.4f)
        lineTo(263f, 262.4f)
        lineTo(266f, 284f)
        lineTo(246f, 284f)
        close()
    }

    override fun onDraw(canvas: Canvas) {
        val s = minOf(width, height) / 512f
        canvas.save()
        canvas.scale(s, s)
        canvas.drawPath(squircle, tile)
        canvas.drawRoundRect(cardA, 44f, 44f, white)
        canvas.drawRoundRect(cardB, 44f, 44f, white)

        canvas.save()
        canvas.clipPath(crossBottom)
        canvas.drawRoundRect(cardB, 44f, 44f, gap)
        canvas.drawRoundRect(cardB, 44f, 44f, white)
        canvas.restore()

        canvas.save()
        canvas.clipPath(crossTop)
        canvas.drawRoundRect(cardA, 44f, 44f, gap)
        canvas.drawRoundRect(cardA, 44f, 44f, white)
        canvas.restore()

        canvas.drawRoundRect(clip, 26f, 26f, whiteFill)
        canvas.drawCircle(256f, 248f, 16f, whiteFill)
        canvas.drawPath(stem, whiteFill)
        canvas.restore()
    }
}
