package org.unisync.android.ui.screens

import android.Manifest
import androidx.activity.compose.BackHandler
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import org.unisync.android.ui.components.LocalDockInset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.components.GlyphCircle
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.rememberPermissionRequest
import org.unisync.android.ui.state.UniSyncHaptics
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean

/**
 * 100% FOSS CameraX + ZXing QR Scanner for `unisync://pair/v1/…` pairing links (DESIGN.md §10.6).
 * Presents a contextual camera rationale before launching the system permission prompt,
 * draws a 240 dp accent reticle, and supports a torch toggle.
 */
internal fun qrCameraPermissionMessage(teamInvite: Boolean, denied: Boolean): String = when {
    teamInvite && denied ->
        "Camera permission was denied. Enable it in Android Settings or paste the link in Join team."
    teamInvite ->
        "UniSync uses the camera to scan the team owner’s invite. Frames stay on this phone and are never stored."
    denied ->
        "Camera permission was denied. You can enable it in Android Settings or paste the pairing link manually in Devices."
    else ->
        "UniSync uses the camera only while scanning a pairing QR code on your other device. Frames stay on this phone and are never stored."
}

@Composable
fun QrScannerScreen(
    onScanned: (String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    teamInvite: Boolean = false,
    onPasteLink: () -> Unit = onDismiss
) {
    val c = UniSyncTheme.colors
    val view = LocalView.current
    val camera = rememberPermissionRequest(Manifest.permission.CAMERA)

    BackHandler(onBack = onDismiss)

    if (!camera.granted) {
        Surface(
            modifier = modifier.fillMaxSize(),
            color = c.surface.canvas,
            contentColor = c.text.primary
        ) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .verticalScroll(rememberScrollState())
                    .padding(bottom = LocalDockInset.current)
                    .padding(UniSyncSpacing.screen),
                verticalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    UniSyncIconButton(
                        icon = UniSyncIcons.Close,
                        contentDescription = "Close scanner",
                        onClick = onDismiss,
                        tint = c.text.primary
                    )
                    Text(if (teamInvite) "Scan team QR" else "Scan QR code", Modifier.asHeading(), style = MaterialTheme.typography.titleLarge, color = c.text.primary)
                }

                UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        GlyphCircle(UniSyncIcons.Camera, tint = c.accent.fg, size = 56.dp)
                        Text(
                            if (teamInvite) "Camera access for team invites" else "Camera access for QR pairing",
                            style = MaterialTheme.typography.titleMedium,
                            color = c.text.primary,
                            textAlign = TextAlign.Center
                        )
                        Text(
                            qrCameraPermissionMessage(teamInvite, camera.denied),
                            style = MaterialTheme.typography.bodyMedium,
                            color = c.text.secondary,
                            textAlign = TextAlign.Center
                        )
                        Spacer(Modifier.height(4.dp))
                        Button(
                            onClick = camera.request,
                            shape = CircleShape,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                        ) {
                            Text(
                                when {
                                    camera.blocked -> "Open Settings"
                                    camera.denied -> "Try camera access again"
                                    else -> "Allow camera"
                                }
                            )
                        }
                        OutlinedButton(
                            onClick = onPasteLink,
                            shape = CircleShape,
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                        ) {
                            Text("Paste link instead", color = c.text.primary)
                        }
                    }
                }
                Spacer(Modifier.height(16.dp))
            }
        }
        return
    }

    CameraScannerViewport(
        onScanned = { uri ->
            UniSyncHaptics.confirm(view)
            onScanned(uri)
        },
        onDismiss = onDismiss,
        teamInvite = teamInvite,
        onPasteLink = onPasteLink,
        modifier = modifier
    )
}

@Composable
private fun CameraScannerViewport(
    onScanned: (String) -> Unit,
    onDismiss: () -> Unit,
    teamInvite: Boolean,
    onPasteLink: () -> Unit,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val mainExecutor = remember(context) { ContextCompat.getMainExecutor(context) }
    val analysisExecutor = remember { Executors.newSingleThreadExecutor() }
    val decodedOnce = remember { AtomicBoolean(false) }

    var camera by remember { mutableStateOf<Camera?>(null) }
    var torchOn by remember { mutableStateOf(false) }
    var hasFlash by remember { mutableStateOf(false) }
    var cameraFailed by remember { mutableStateOf(false) }
    var hint by remember {
        mutableStateOf(if (teamInvite) "Point at the team owner’s invite QR code" else "Point at the QR code on your other device")
    }

    val previewView = remember(context) {
        PreviewView(context).apply {
            implementationMode = PreviewView.ImplementationMode.COMPATIBLE
            scaleType = PreviewView.ScaleType.FILL_CENTER
        }
    }

    DisposableEffect(lifecycleOwner, previewView) {
        val future = ProcessCameraProvider.getInstance(context)
        var provider: ProcessCameraProvider? = null
        future.addListener(
            {
                runCatching {
                    val camProvider = future.get()
                    provider = camProvider
                    val preview = Preview.Builder().build().also {
                        it.surfaceProvider = previewView.surfaceProvider
                    }
                    val analyzer = ImageAnalysis.Builder()
                        .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                        .build()
                        .also { analysis ->
                            val qrReader = createQrReader()
                            analysis.setAnalyzer(analysisExecutor) { image ->
                                decodeQrFrame(image, qrReader)?.let { raw ->
                                    val trimmed = raw.trim()
                                    val valid = if (teamInvite) teamInviteLink(trimmed) != null else trimmed.startsWith("unisync://")
                                    if (valid) {
                                        if (decodedOnce.compareAndSet(false, true)) {
                                            mainExecutor.execute { onScanned(trimmed) }
                                        }
                                    } else {
                                        mainExecutor.execute {
                                            hint = if (teamInvite) "That QR code isn’t a UniSync team invite"
                                                else "That QR code isn't a UniSync pairing link"
                                        }
                                    }
                                }
                            }
                        }
                    camProvider.unbindAll()
                    val bound = camProvider.bindToLifecycle(
                        lifecycleOwner,
                        CameraSelector.DEFAULT_BACK_CAMERA,
                        preview,
                        analyzer
                    )
                    camera = bound
                    hasFlash = bound.cameraInfo.hasFlashUnit()
                }.onFailure {
                    cameraFailed = true
                    hint = if (teamInvite) "Couldn’t open the camera. Paste the team invite link instead."
                        else "Couldn't open the camera. Paste the pairing link instead."
                }
            },
            mainExecutor
        )
        onDispose {
            runCatching {
                camera?.cameraControl?.enableTorch(false)
                provider?.unbindAll()
            }
            analysisExecutor.shutdown()
        }
    }

    if (teamInvite && cameraFailed) {
        Column(
            modifier.fillMaxSize().padding(24.dp),
            verticalArrangement = Arrangement.Center,
            horizontalAlignment = Alignment.CenterHorizontally
        ) {
            Text(hint)
            OutlinedButton(onClick = onPasteLink) { Text("Paste link instead") }
            OutlinedButton(onClick = onDismiss) { Text("Close scanner") }
        }
        return
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(Color(0xFF0B0D12))
    ) {
        AndroidView(
            factory = { previewView },
            modifier = Modifier.fillMaxSize()
        )

        // Semi-transparent scrim with crisp 240 dp rounded cut-out and accent corner reticle.
        val accentColor = c.accent.solid
        val scrimColor = c.scrim
        Canvas(
            modifier = Modifier
                .fillMaxSize()
                .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
        ) {
            val reticlePx = 240.dp.toPx().coerceAtMost(size.minDimension * 0.78f)
            val left = (size.width - reticlePx) / 2f
            val top = (size.height - reticlePx) / 2f
            val radius = 24.dp.toPx()

            drawRect(color = scrimColor)
            drawRoundRect(
                color = Color.Transparent,
                topLeft = Offset(left, top),
                size = Size(reticlePx, reticlePx),
                cornerRadius = CornerRadius(radius, radius),
                blendMode = BlendMode.Clear
            )

            // Subtle white hairline border around cutout
            drawRoundRect(
                color = Color.White.copy(alpha = 0.25f),
                topLeft = Offset(left, top),
                size = Size(reticlePx, reticlePx),
                cornerRadius = CornerRadius(radius, radius),
                style = Stroke(width = 1.dp.toPx())
            )

            // 4 crisp accent corner brackets
            val stroke = 4.dp.toPx()
            val arm = 32.dp.toPx()
            val cap = StrokeCap.Round
            // Top-left
            drawLine(accentColor, Offset(left, top + arm), Offset(left, top + radius / 2f), stroke, cap)
            drawLine(accentColor, Offset(left + radius / 2f, top), Offset(left + arm, top), stroke, cap)
            // Top-right
            drawLine(accentColor, Offset(left + reticlePx - arm, top), Offset(left + reticlePx - radius / 2f, top), stroke, cap)
            drawLine(accentColor, Offset(left + reticlePx, top + radius / 2f), Offset(left + reticlePx, top + arm), stroke, cap)
            // Bottom-left
            drawLine(accentColor, Offset(left, top + reticlePx - arm), Offset(left, top + reticlePx - radius / 2f), stroke, cap)
            drawLine(accentColor, Offset(left + radius / 2f, top + reticlePx), Offset(left + arm, top + reticlePx), stroke, cap)
            // Bottom-right
            drawLine(accentColor, Offset(left + reticlePx - arm, top + reticlePx), Offset(left + reticlePx - radius / 2f, top + reticlePx), stroke, cap)
            drawLine(accentColor, Offset(left + reticlePx, top + reticlePx - arm), Offset(left + reticlePx, top + reticlePx - radius / 2f), stroke, cap)
        }

        // Top controls (Close + Torch toggle)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Box(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(Color(0xFF0B0D12))
            ) {
                UniSyncIconButton(
                    icon = UniSyncIcons.Close,
                    contentDescription = "Close scanner",
                    onClick = onDismiss,
                    tint = Color.White
                )
            }
            if (teamInvite) {
                Text(
                    "Scan team QR",
                    Modifier.weight(1f).padding(horizontal = 8.dp).asHeading(),
                    color = Color.White,
                    style = MaterialTheme.typography.titleMedium,
                    textAlign = TextAlign.Center
                )
            }
            if (hasFlash) {
                Box(
                    modifier = Modifier
                        .clip(CircleShape)
                        .background(Color(0xFF0B0D12))
                ) {
                    UniSyncIconButton(
                        icon = if (torchOn) UniSyncIcons.FlashOn else UniSyncIcons.FlashOff,
                        contentDescription = if (torchOn) "Turn off torch" else "Turn on torch",
                        onClick = {
                            val next = !torchOn
                            torchOn = next
                            camera?.cameraControl?.enableTorch(next)
                        },
                        tint = Color.White
                    )
                }
            }
        }

        // Instruction pill below reticle
        Box(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .then(if (LocalDockInset.current > 0.dp) Modifier.padding(bottom = LocalDockInset.current)
                    else Modifier.navigationBarsPadding())
                .padding(horizontal = 24.dp, vertical = 32.dp)
                .clip(RoundedCornerShape(16.dp))
                .background(Color(0xFF0B0D12).copy(alpha = 0.78f))
                .padding(horizontal = 16.dp, vertical = 12.dp)
        ) {
            Text(
                text = hint,
                style = MaterialTheme.typography.bodyMedium,
                color = Color.White,
                textAlign = TextAlign.Center
            )
        }
    }
}

private fun createQrReader(): MultiFormatReader = MultiFormatReader().apply {
    setHints(
        mapOf(
            DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
            DecodeHintType.TRY_HARDER to true
        )
    )
}

private fun decodeQrFrame(image: ImageProxy, reader: MultiFormatReader): String? {
    return try {
        val plane = image.planes.firstOrNull() ?: return null
        val buffer = plane.buffer
        val data = ByteArray(buffer.remaining())
        buffer.get(data)
        val width = image.width
        val height = image.height
        val rowStride = plane.rowStride
        val yBytes = if (rowStride == width) {
            data
        } else {
            ByteArray(width * height).also { compact ->
                for (row in 0 until height) {
                    val srcOffset = row * rowStride
                    if (srcOffset + width <= data.size) {
                        System.arraycopy(data, srcOffset, compact, row * width, width)
                    }
                }
            }
        }
        val source = PlanarYUVLuminanceSource(yBytes, width, height, 0, 0, width, height, false)
        val bitmap = BinaryBitmap(HybridBinarizer(source))
        reader.decodeWithState(bitmap).text
    } catch (_: Exception) {
        null
    } finally {
        reader.reset()
        image.close()
    }
}
