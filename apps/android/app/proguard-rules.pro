# UniSync Android R8 / ProGuard rules
# Keep all JNI entry points, native callbacks, hardware keystore bridge, Compose, CameraX, and ZXing.

# Offline OCR calls these Java wrappers by name from JNI.
-keep class com.googlecode.tesseract.android.** { *; }
-keep class com.googlecode.leptonica.android.** { *; }

# Rust JNI bridge (libunisync_ffi.so calls into UniSyncBridge and NativeCallback)
-keep class org.unisync.android.nativebridge.UniSyncBridge {
    native <methods>;
    public <methods>;
    public <fields>;
}
-keep interface org.unisync.android.nativebridge.NativeCallback {
    *;
}
-keep class * implements org.unisync.android.nativebridge.NativeCallback {
    *;
}

# Hardware-backed Android Keystore vault (used by UniSyncPrefs and Wave 2 Rust JNI wiring)
-keep class org.unisync.android.security.AndroidKeystoreVault {
    *;
}
-keep interface org.unisync.android.security.VaultKeyProvider {
    *;
}

# Keep Kotlin metadata & coroutines intrinsics used by reflection/Compose
-keepattributes Signature,InnerClasses,EnclosingMethod,RuntimeVisibleAnnotations
-keep class kotlin.Metadata { *; }

# Jetpack Compose & Material 3
-keepclassmembers class * {
    @androidx.compose.runtime.Composable <methods>;
}

# CameraX (FOSS QR scanner)
-keep class androidx.camera.** { *; }
-keep interface androidx.camera.** { *; }

# ZXing QR encoder & decoder
-keep class com.google.zxing.** { *; }

# Keep Android service/activity/receiver entry points referenced from manifest
# Shizuku loads this Binder implementation from our APK by name in a separate process.
-keep class org.unisync.android.shizuku.bridge.ClipboardUserService { *; }
-keep class org.unisync.android.shizuku.bridge.IClipboard** { *; }
-keep class org.unisync.android.ui.MainActivity { *; }
-keep class org.unisync.android.ui.ShareActivity { *; }
-keep class org.unisync.android.ui.ClipboardGrabActivity { *; }
-keep class org.unisync.android.service.UniSyncForegroundService { *; }
-keep class org.unisync.android.service.UniSyncQuickTileService { *; }
-keep class org.unisync.android.service.BootReceiver { *; }
-keep class org.unisync.android.ime.UniSyncImeService { *; }
-keep class org.unisync.android.otp.UniSyncNotificationListenerService { *; }
-keep class org.unisync.android.otp.OtpSmsReceiver { *; }
-keep class org.unisync.android.otp.OtpNotificationActionReceiver { *; }
