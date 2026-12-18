package org.unisync.android.ui.components

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.unisync.android.R

/** Use the desktop artwork unchanged, independent of the selected UI theme. */
@Composable
fun UniSyncMark(size: Dp = 32.dp, modifier: Modifier = Modifier) {
    Image(
        painter = painterResource(R.drawable.unisync_mark),
        contentDescription = "UniSync",
        modifier = modifier.size(size)
    )
}
