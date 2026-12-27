package org.unisync.android.ui.screens

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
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
@Composable
fun QrScannerScreen(
    onScanned: (String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val view = LocalView.current

    var granted by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED
        )
    }
    var deniedOnce by remember { mutableStateOf(false) }

    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        granted = ok
        if (!ok) deniedOnce = true
    }

    BackHandler(onBack = onDismiss)

    if (!granted) {
        Surface(
            modifier = modifier.fillMaxSize(),
            color = c.surface.canvas,
            contentColor = c.text.primary
        ) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .statusBarsPadding()
                    .navigationBarsPadding()
                    .padding(UniSyncSpacing.screen),
                verticalArrangement = Arrangement.SpaceBetween
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    UniSyncIconButton(
                        icon = UniSyncIcons.Close,
                        contentDescription = "Close scanner",
                        onClick = onDismiss,
                        tint = c.text.primary
                    )
                    Text("Scan QR code", Modifier.asHeading(), style = MaterialTheme.typography.titleLarge, color = c.text.primary)
                }

                UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        GlyphCircle(UniSyncIcons.Camera, tint = c.accent.fg, size = 56.dp)
                        Text(
                            "Camera access for QR pairing",
                            style = MaterialTheme.typography.titleMedium,
                            color = c.text.primary,
                            textAlign = TextAlign.Center
                        )
                        Text(
                            if (deniedOnce) {
                                "Camera permission was denied. You can enable it in Android Settings or paste the pairing link manually in Join a Circle."
                            } else {
                                "UniSync uses the camera only while scanning a pairing QR code on your other device. Frames stay on this phone and are never stored."
                            },
                            style = MaterialTheme.typography.bodyMedium,
                            color = c.text.secondary,
                            textAlign = TextAlign.Center
                        )
                        Spacer(Modifier.height(4.dp))
                        Button(
                            onClick = { launcher.launch(Manifest.permission.CAMERA) },
                            shape = CircleShape,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                        ) {
                            Text(if (deniedOnce) "Try camera access again" else "Allow camera")
                        }
                        OutlinedButton(
                            onClick = onDismiss,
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
        modifier = modifier
    )
}

@Composable
private fun CameraScannerViewport(
    onScanned: (String) -> Unit,
    onDismiss: () -> Unit,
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
    var hint by remember { mutableStateOf("Point at the QR code on your other device") }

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
                                    if (trimmed.startsWith("unisync://")) {
                                        if (decodedOnce.compareAndSet(false, true)) {
                                            mainExecutor.execute { onScanned(trimmed) }
                                        }
                                    } else {
                                        mainExecutor.execute { hint = "That QR code isn't a UniSync pairing link" }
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
                    hint = "Couldn't open the camera. Paste the pairing link instead."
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
                .statusBarsPadding()
                .padding(horizontal = 12.dp, vertical = 12.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Box(
                modifier = Modifier
                    .clip(CircleShape)
                    .background(Color(0xFF0B0D12).copy(alpha = 0.65f))
            ) {
                UniSyncIconButton(
                    icon = UniSyncIcons.Close,
                    contentDescription = "Close scanner",
                    onClick = onDismiss,
                    tint = Color.White
                )
            }
            if (hasFlash) {
                Box(
                    modifier = Modifier
                        .clip(CircleShape)
                        .background(Color(0xFF0B0D12).copy(alpha = 0.65f))
                ) {
                    UniSyncIconButton(
                        icon = if (torchOn) UniSyncIcons.FlashOn else UniSyncIcons.FlashOff,
                        contentDescription = if (torchOn) "Turn off torch" else "Turn on torch",
                        onClick = {
                            val next = !torchOn
                            torchOn = next
                            camera?.cameraControl?.enableTorch(next)
                        },
                        tint = if (torchOn) c.accent.fg else Color.White
                    )
                }
            }
        }

        // Instruction pill below reticle
        Box(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .navigationBarsPadding()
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
