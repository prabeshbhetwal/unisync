package org.unisync.android.ui.components

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.unisync.android.ui.theme.EdgeTimelineSide
import org.unisync.android.ui.theme.UniSyncTheme

/**
 * PRO-86 Wave 2 — scroll-only Edge Timeline for Clipboard history.
 * Pure math lives here so JUnit can verify it without Compose or the native engine.
 */
object EdgeTimelineLogic {
    /** The timeline stays fully visible while scrolling, then fades out ~1 s after the last scroll. */
    const val FADE_DELAY_MS = 1_000L
    const val FADE_DURATION_MS = 300

    /** Alpha for the timeline chrome given scroll activity and the clock. */
    fun alpha(isScrolling: Boolean, lastScrollStopMs: Long, nowMs: Long): Float =
        when {
            isScrolling -> 1f
            nowMs - lastScrollStopMs >= FADE_DELAY_MS -> 0f
            else -> 1f
        }

    /** Whether the timeline should be composed at all (avoids work once fully faded). */
    fun visible(isScrolling: Boolean, lastScrollStopMs: Long, nowMs: Long): Boolean =
        isScrolling || nowMs - lastScrollStopMs < FADE_DELAY_MS + FADE_DURATION_MS

    /**
     * Thumb height as a fraction of the track, clamped so short lists still show a grabbable thumb
     * and single-screen lists fill the track (which hides the timeline as unnecessary).
     */
    fun thumbFraction(visibleItems: Int, totalItems: Int): Float {
        if (totalItems <= 0 || visibleItems <= 0) return 1f
        return (visibleItems.toFloat() / totalItems.toFloat()).coerceIn(0.08f, 1f)
    }

    /** Thumb offset as a 0..1 fraction of the free track (track minus thumb). */
    fun offsetFraction(firstVisibleItem: Int, visibleItems: Int, totalItems: Int): Float {
        val maxFirst = totalItems - visibleItems
        if (maxFirst <= 0) return 0f
        return (firstVisibleItem.toFloat() / maxFirst.toFloat()).coerceIn(0f, 1f)
    }

    /** The timeline only appears when the history actually overflows the viewport. */
    fun needed(visibleItems: Int, totalItems: Int): Boolean = totalItems > visibleItems && totalItems > 0
}

/**
 * A thin scroll-scrub rail pinned to the preferred [side] of the Clipboard feed. It appears only
 * while the list is scrolling (or scrubbing) and fades out ~1 s after scrolling stops.
 */
@Composable
fun EdgeTimeline(
    listState: LazyListState,
    side: EdgeTimelineSide,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    var lastScrollStopMs by remember { mutableLongStateOf(0L) }
    val isScrolling = listState.isScrollInProgress

    LaunchedEffect(isScrolling) {
        if (isScrolling) {
            nowMs = System.currentTimeMillis()
        } else {
            lastScrollStopMs = System.currentTimeMillis()
            // Tick once past the fade window so the rail composes away cleanly.
            delay(EdgeTimelineLogic.FADE_DELAY_MS + EdgeTimelineLogic.FADE_DURATION_MS)
            nowMs = System.currentTimeMillis()
        }
    }

    val layoutInfo = listState.layoutInfo
    val totalItems = layoutInfo.totalItemsCount
    val visibleItems = layoutInfo.visibleItemsInfo.size
    if (!EdgeTimelineLogic.needed(visibleItems, totalItems)) return
    if (!EdgeTimelineLogic.visible(isScrolling, lastScrollStopMs, nowMs)) return

    val targetAlpha = EdgeTimelineLogic.alpha(isScrolling, lastScrollStopMs, nowMs)
    val alpha by animateFloatAsState(
        targetValue = targetAlpha,
        animationSpec = tween(EdgeTimelineLogic.FADE_DURATION_MS),
        label = "edge-timeline-alpha"
    )

    val thumbFraction = EdgeTimelineLogic.thumbFraction(visibleItems, totalItems)
    val offsetFraction = EdgeTimelineLogic.offsetFraction(listState.firstVisibleItemIndex, visibleItems, totalItems)
    val density = LocalDensity.current
    val trackHeight = layoutInfo.viewportSize.height.let { with(density) { it.toDp() } }
    val thumbHeight = trackHeight * thumbFraction
    val thumbOffset = (trackHeight - thumbHeight) * offsetFraction

    val alignment = if (side == EdgeTimelineSide.LEFT) Alignment.CenterStart else Alignment.CenterEnd
    Box(
        modifier = modifier
            .fillMaxSize()
            .alpha(alpha),
        contentAlignment = alignment
    ) {
        Box(
            modifier = Modifier
                .fillMaxHeight()
                .width(14.dp)
                .padding(vertical = 96.dp),
            contentAlignment = Alignment.TopCenter
        ) {
            Box(
                modifier = Modifier
                    .fillMaxHeight()
                    .width(3.dp)
                    .clip(CircleShape)
                    .background(c.border.default)
            )
            Box(
                modifier = Modifier
                    .padding(top = thumbOffset)
                    .height(thumbHeight)
                    .width(5.dp)
                    .clip(CircleShape)
                    .background(c.accent.solid)
            )
        }
    }
}
