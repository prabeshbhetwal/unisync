package org.unisync.android.ui.theme

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import org.unisync.android.BuildConfig
import org.unisync.android.security.AndroidKeystoreVault
import java.util.Locale

/** `theme ∈ { system (default), light, dark }` — DESIGN.md $3.1. */
enum class ThemeMode(val label: String) {
    SYSTEM("System"),
    DARK("Dark"),
    LIGHT("Light");

    companion object {
        fun fromName(name: String?): ThemeMode =
            entries.firstOrNull { it.name == name } ?: SYSTEM
    }
}

/** `edgeTimelineSide ∈ { right (default), left }` — PRO-86 Wave 2 scroll-only Edge Timeline. */
enum class EdgeTimelineSide(val label: String) {
    RIGHT("Right edge"),
    LEFT("Left edge");

    companion object {
        fun fromName(name: String?): EdgeTimelineSide =
            entries.firstOrNull { it.name == name } ?: RIGHT
    }
}

/** `accent ∈ { indigo (default), teal, sky, violet, emerald, amber }` — DESIGN.md $3.6. */
enum class AccentName(val label: String) {
    INDIGO("Blue"),
    TEAL("Teal"),
    SKY("Sky"),
    VIOLET("Violet"),
    EMERALD("Green"),
    AMBER("Amber");

    companion object {
        fun fromName(name: String?): AccentName =
            entries.firstOrNull { it.name == name } ?: INDIGO
    }
}

/**
 * Formats a friendly default Android device name without repeating the manufacturer prefix
 * (e.g. `("Google", "Google Pixel 9") -> "Google Pixel 9"`, `("samsung", "SM-S928B") -> "Samsung SM-S928B"`).
 */
fun defaultDeviceName(
    manufacturer: String = Build.MANUFACTURER.orEmpty(),
    model: String = Build.MODEL.orEmpty()
): String {
    val cleanManufacturer = manufacturer.trim()
    val cleanModel = model.trim()
    if (cleanModel.isEmpty()) {
        return cleanManufacturer.replaceFirstChar {
            if (it.isLowerCase()) it.titlecase(Locale.ROOT) else it.toString()
        }.ifEmpty { "Android device" }
    }
    if (cleanManufacturer.isEmpty()) return cleanModel
    if (cleanModel.startsWith(cleanManufacturer, ignoreCase = true)) return cleanModel
    val prettyManufacturer = cleanManufacturer.replaceFirstChar {
        if (it.isLowerCase()) it.titlecase(Locale.ROOT) else it.toString()
    }
    return "$prettyManufacturer $cleanModel"
}

/** A relay address and the token that belongs to it. */
class SavedRelay(val url: String, val token: String)

/**
 * Plain `SharedPreferences("UniSyncPrefs")` access. Safe to call from non-Compose code
 * (e.g. [org.unisync.android.ime.UniSyncImeService] and [org.unisync.android.service.UniSyncForegroundService]).
 * Sensitive secrets (such as the offline relay access token) are encrypted via [AndroidKeystoreVault].
 */
object UniSyncPrefs {
    const val FILE_NAME = "UniSyncPrefs"

    const val KEY_THEME_MODE = "themeMode"
    const val KEY_ACCENT = "accent"
    const val KEY_ONBOARDING_DONE = "onboardingDone"
    const val KEY_GUIDE_VERSION = "onboarding.guideVersion"
    private const val KEY_SETUP_UNFINISHED = "setupUnfinished"
    const val KEY_AUTOMATIC_CLIPBOARD_SYNC = "automaticClipboardSync"
    const val KEY_SCREENSHOTS = "saveNewScreenshots"
    const val KEY_COPY_SCREENSHOTS = "copyNewScreenshots"
    const val KEY_SHARE_SCREENSHOTS = "shareNewScreenshots"
    const val KEY_PASTE_INCOMING_CLIPS = "pasteIncomingClips"
    const val KEY_STOPPED_BY_USER = "stoppedByUser"
    const val KEY_REMOTE_ARRIVALS = "remoteArrivalBanners"
    const val KEY_LINK_PREVIEWS = "linkTitlePreviews"
    const val KEY_SHIZUKU_CAPTURE = "shizukuCapture"
    const val KEY_AUTO_CAPTURE_ON_OPEN = "autoCaptureOnOpen"
    const val KEY_LOCAL_ONLY_DELETES = "localOnlyDeletes"
    const val KEY_CONFIRM_CLIP_DELETE = "confirmClipDelete"
    const val KEY_RELAY_URL = "relayUrl"
    const val KEY_RELAY_TOKEN_ENC = "relayTokenEnc"
    const val KEY_RELAY_ACTIVE = "relayActive"
    const val KEY_AUTO_ACCEPT_TRANSFERS = "autoAcceptTransfers"
    const val KEY_DEVICE_NAME = "deviceName"
    const val KEY_TILE_REQUESTED = "tileRequested"
    const val KEY_LAST_CAPTURED_TS = "lastCapturedTs"
    const val KEY_LAST_CAPTURED_HASH = "lastCapturedHash"
    private const val KEY_LAST_IMAGE_HASH = "lastImageHash"
    const val KEY_LAST_OBSERVED_ZERO_TS_HASH = "lastObservedZeroTsHash"
    const val KEY_LAST_OBSERVED_ZERO_TS_MS = "lastObservedZeroTsMs"
    const val KEY_OTP_SYNC_ENABLED = "otpSyncEnabled"
    const val KEY_OTP_SMS_FALLBACK_ENABLED = "otpSmsFallbackEnabled"
    const val KEY_OTP_REDACTION_DETECTED = "otpRedactionDetected"
    const val KEY_OTP_MASK_BY_DEFAULT = "otpMaskByDefault"
    const val KEY_OTP_BURN_AFTER_PASTE = "otpBurnAfterPaste"
    const val KEY_OTP_AUTO_COPY_INCOMING = "otpAutoCopyIncoming"
    const val KEY_EDGE_TIMELINE_SIDE = "edgeTimelineSide"

    fun prefs(context: Context): SharedPreferences =
        context.applicationContext.getSharedPreferences(FILE_NAME, Context.MODE_PRIVATE)

    fun themeMode(context: Context): ThemeMode =
        ThemeMode.fromName(prefs(context).getString(KEY_THEME_MODE, null))

    fun setThemeMode(context: Context, mode: ThemeMode) {
        prefs(context).edit().putString(KEY_THEME_MODE, mode.name).apply()
    }

    fun accent(context: Context): AccentName =
        AccentName.fromName(prefs(context).getString(KEY_ACCENT, null))

    fun setAccent(context: Context, accent: AccentName) {
        prefs(context).edit().putString(KEY_ACCENT, accent.name).apply()
    }

    fun onboardingDone(context: Context): Boolean =
        prefs(context).getBoolean(KEY_ONBOARDING_DONE, false)

    fun setOnboardingDone(context: Context, done: Boolean) {
        val edit = prefs(context).edit().putBoolean(KEY_ONBOARDING_DONE, done)
        if (done) edit.putString(KEY_GUIDE_VERSION, BuildConfig.VERSION_NAME)
        edit.apply()
    }

    /**
     * True while a first-run restore has made the profile folder but has not succeeded. Phones set up
     * before this was recorded have a folder and no entry, so they count as finished.
     */
    fun setupUnfinished(context: Context): Boolean = prefs(context).getBoolean(KEY_SETUP_UNFINISHED, false)

    fun setSetupUnfinished(context: Context, unfinished: Boolean) {
        prefs(context).edit().apply {
            if (unfinished) putBoolean(KEY_SETUP_UNFINISHED, true) else remove(KEY_SETUP_UNFINISHED)
        }.commit()
    }

    fun automaticClipboardSync(context: Context): Boolean =
        prefs(context).getBoolean(KEY_AUTOMATIC_CLIPBOARD_SYNC, true)

    fun screenshots(context: Context) = getBoolean(context, KEY_SCREENSHOTS, false)
    fun copyScreenshots(context: Context) = getBoolean(context, KEY_COPY_SCREENSHOTS, false)
    fun shareScreenshots(context: Context) = getBoolean(context, KEY_SHARE_SCREENSHOTS, false)

    /** Whether a new copy from another device replaces this phone's clipboard. */
    fun pasteIncomingClips(context: Context): Boolean =
        prefs(context).getBoolean(KEY_PASTE_INCOMING_CLIPS, true)

    fun shizukuCapture(context: Context): Boolean =
        getBoolean(context, KEY_SHIZUKU_CAPTURE, false)

    fun setAutomaticClipboardSync(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_AUTOMATIC_CLIPBOARD_SYNC, enabled).apply()
    }

    fun autoCaptureOnOpen(context: Context): Boolean =
        prefs(context).getBoolean(KEY_AUTO_CAPTURE_ON_OPEN, true)

    fun setAutoCaptureOnOpen(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_AUTO_CAPTURE_ON_OPEN, enabled).apply()
    }

    fun relayUrl(context: Context): String =
        prefs(context).getString(KEY_RELAY_URL, "").orEmpty().trim()

    fun tileAdded(context: Context): Boolean = prefs(context).getBoolean(KEY_TILE_REQUESTED, false)

    /** Set by the tile service, which is told when the tile is added or removed. */
    fun setTileAdded(context: Context, added: Boolean) {
        prefs(context).edit().putBoolean(KEY_TILE_REQUESTED, added).apply()
    }

    fun relayActive(context: Context): Boolean =
        prefs(context).getBoolean(KEY_RELAY_ACTIVE, false) && relayUrl(context).isNotBlank()

    fun setRelayActive(context: Context, active: Boolean) {
        prefs(context).edit().putBoolean(KEY_RELAY_ACTIVE, active).apply()
    }

    /**
     * Saves the relay address and its access token in one write, so neither is ever stored with the
     * other's old value. A null [token] keeps the saved one. The token is encrypted via
     * [AndroidKeystoreVault] and never stored as plain text.
     */
    fun setRelay(context: Context, url: String, token: String?): Boolean = runCatching {
        val edit = prefs(context).edit().putString(KEY_RELAY_URL, url.trim())
        val trimmed = token?.trim()
        if (trimmed != null) {
            if (trimmed.isEmpty()) edit.remove(KEY_RELAY_TOKEN_ENC)
            else edit.putString(KEY_RELAY_TOKEN_ENC, AndroidKeystoreVault.encryptString(trimmed))
        }
        edit.commit()
    }.getOrDefault(false)

    /** The saved relay address with the token entered for it, read together. The token is empty when unreadable. */
    fun relay(context: Context): SavedRelay {
        val saved = prefs(context).all
        val encoded = (saved[KEY_RELAY_TOKEN_ENC] as? String).orEmpty()
        return SavedRelay(
            url = (saved[KEY_RELAY_URL] as? String).orEmpty().trim(),
            token = if (encoded.isBlank()) "" else runCatching { AndroidKeystoreVault.decryptString(encoded) }.getOrDefault("")
        )
    }

    fun hasRelayToken(context: Context): Boolean =
        !prefs(context).getString(KEY_RELAY_TOKEN_ENC, null).isNullOrBlank()

    fun autoAcceptTransfers(context: Context): Boolean =
        prefs(context).getBoolean(KEY_AUTO_ACCEPT_TRANSFERS, true)

    fun setAutoAcceptTransfers(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_AUTO_ACCEPT_TRANSFERS, enabled).apply()
    }

    fun deviceName(context: Context): String =
        prefs(context).getString(KEY_DEVICE_NAME, null)?.trim()?.takeIf { it.isNotEmpty() }
            ?: defaultDeviceName()

    fun setDeviceName(context: Context, name: String) {
        val trimmed = name.trim()
        prefs(context).edit().apply {
            if (trimmed.isEmpty()) remove(KEY_DEVICE_NAME) else putString(KEY_DEVICE_NAME, trimmed)
        }.apply()
    }

    fun lastCapturedTimestamp(context: Context): Long =
        prefs(context).getLong(KEY_LAST_CAPTURED_TS, 0L)

    fun lastCapturedHash(context: Context): String =
        prefs(context).getString(KEY_LAST_CAPTURED_HASH, "").orEmpty()

    fun lastImageHash(context: Context): String? = prefs(context).getString(KEY_LAST_IMAGE_HASH, null)

    fun setLastCaptured(context: Context, timestamp: Long, contentHash: String, imageHash: String? = null) {
        prefs(context).edit()
            .putLong(KEY_LAST_CAPTURED_TS, timestamp)
            .putString(KEY_LAST_CAPTURED_HASH, contentHash)
            .putString(KEY_LAST_IMAGE_HASH, imageHash)
            .apply()
    }

    fun lastObservedZeroTsHash(context: Context): String =
        prefs(context).getString(KEY_LAST_OBSERVED_ZERO_TS_HASH, "").orEmpty()

    fun lastObservedZeroTsMs(context: Context): Long =
        prefs(context).getLong(KEY_LAST_OBSERVED_ZERO_TS_MS, 0L)

    fun setLastObservedZeroTs(context: Context, contentHash: String, observedAtMs: Long) {
        prefs(context).edit()
            .putString(KEY_LAST_OBSERVED_ZERO_TS_HASH, contentHash)
            .putLong(KEY_LAST_OBSERVED_ZERO_TS_MS, observedAtMs)
            .apply()
    }

    fun otpSyncEnabled(context: Context): Boolean =
        prefs(context).getBoolean(KEY_OTP_SYNC_ENABLED, true)

    fun setOtpSyncEnabled(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_OTP_SYNC_ENABLED, enabled).apply()
    }

    fun otpSmsFallbackEnabled(context: Context): Boolean =
        prefs(context).getBoolean(KEY_OTP_SMS_FALLBACK_ENABLED, false)

    fun setOtpSmsFallbackEnabled(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_OTP_SMS_FALLBACK_ENABLED, enabled).apply()
    }

    fun otpRedactionDetected(context: Context): Boolean =
        prefs(context).getBoolean(KEY_OTP_REDACTION_DETECTED, false)

    fun setOtpRedactionDetected(context: Context, detected: Boolean) {
        prefs(context).edit().putBoolean(KEY_OTP_REDACTION_DETECTED, detected).apply()
    }

    fun otpMaskByDefault(context: Context): Boolean =
        prefs(context).getBoolean(KEY_OTP_MASK_BY_DEFAULT, false)

    fun setOtpMaskByDefault(context: Context, masked: Boolean) {
        prefs(context).edit().putBoolean(KEY_OTP_MASK_BY_DEFAULT, masked).apply()
    }

    fun otpBurnAfterPaste(context: Context): Boolean =
        prefs(context).getBoolean(KEY_OTP_BURN_AFTER_PASTE, false)

    fun setOtpBurnAfterPaste(context: Context, burn: Boolean) {
        prefs(context).edit().putBoolean(KEY_OTP_BURN_AFTER_PASTE, burn).apply()
    }

    fun otpAutoCopyIncoming(context: Context): Boolean =
        prefs(context).getBoolean(KEY_OTP_AUTO_COPY_INCOMING, true)

    fun setOtpAutoCopyIncoming(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_OTP_AUTO_COPY_INCOMING, enabled).apply()
    }

    fun edgeTimelineSide(context: Context): EdgeTimelineSide =
        EdgeTimelineSide.fromName(prefs(context).getString(KEY_EDGE_TIMELINE_SIDE, null))

    fun setEdgeTimelineSide(context: Context, side: EdgeTimelineSide) {
        prefs(context).edit().putString(KEY_EDGE_TIMELINE_SIDE, side.name).apply()
    }

    fun getBoolean(context: Context, key: String, default: Boolean): Boolean =
        prefs(context).getBoolean(key, default)

    fun setBoolean(context: Context, key: String, value: Boolean) {
        prefs(context).edit().putBoolean(key, value).apply()
    }

    fun getString(context: Context, key: String, default: String): String =
        prefs(context).getString(key, default) ?: default

    fun setString(context: Context, key: String, value: String) {
        prefs(context).edit().putString(key, value).apply()
    }

    /**
     * Resolves the active palette for non-Compose surfaces (IME). [systemDark] is the
     * current `Configuration.UI_MODE_NIGHT_YES` state of the context drawing the surface.
     */
    fun resolveColors(context: Context, systemDark: Boolean): UniSyncExtendedColors {
        val dark = when (themeMode(context)) {
            ThemeMode.SYSTEM -> systemDark
            ThemeMode.DARK -> true
            ThemeMode.LIGHT -> false
        }
        return PaperGraphite.apply(UniSyncPalettes.extended(dark = dark, accentName = accent(context)))
    }
}

/** Compose-observable mirror of [UniSyncPrefs]; every setter persists immediately. */
@Stable
class UniSyncPrefsState(private val appContext: Context) {
    var themeMode by mutableStateOf(UniSyncPrefs.themeMode(appContext))
        private set
    var accent by mutableStateOf(UniSyncPrefs.accent(appContext))
        private set
    var onboardingDone by mutableStateOf(UniSyncPrefs.onboardingDone(appContext))
        private set
    var remoteArrivals by mutableStateOf(UniSyncPrefs.getBoolean(appContext, UniSyncPrefs.KEY_REMOTE_ARRIVALS, true))
        private set
    var linkPreviews by mutableStateOf(UniSyncPrefs.getBoolean(appContext, UniSyncPrefs.KEY_LINK_PREVIEWS, false))
        private set
    var automaticClipboardSync by mutableStateOf(UniSyncPrefs.automaticClipboardSync(appContext))
        private set
    var screenshots by mutableStateOf(UniSyncPrefs.screenshots(appContext))
        private set
    var copyScreenshots by mutableStateOf(UniSyncPrefs.copyScreenshots(appContext))
        private set
    var shareScreenshots by mutableStateOf(UniSyncPrefs.shareScreenshots(appContext))
        private set
    var pasteIncomingClips by mutableStateOf(UniSyncPrefs.pasteIncomingClips(appContext))
        private set
    var shizukuCapture by mutableStateOf(UniSyncPrefs.shizukuCapture(appContext))
        private set
    var autoCaptureOnOpen by mutableStateOf(UniSyncPrefs.autoCaptureOnOpen(appContext))
        private set
    var localOnlyDeletes by mutableStateOf(
        UniSyncPrefs.getBoolean(appContext, UniSyncPrefs.KEY_LOCAL_ONLY_DELETES, false)
    )
        private set
    var confirmClipDelete by mutableStateOf(
        UniSyncPrefs.getBoolean(appContext, UniSyncPrefs.KEY_CONFIRM_CLIP_DELETE, true)
    )
        private set
    var relayUrl by mutableStateOf(UniSyncPrefs.relayUrl(appContext))
        private set
    var relayActive by mutableStateOf(UniSyncPrefs.relayActive(appContext))
        private set
    var hasRelayToken by mutableStateOf(UniSyncPrefs.hasRelayToken(appContext))
        private set
    var autoAcceptTransfers by mutableStateOf(UniSyncPrefs.autoAcceptTransfers(appContext))
        private set
    var deviceName by mutableStateOf(UniSyncPrefs.deviceName(appContext))
        private set
    var tileRequested by mutableStateOf(
        UniSyncPrefs.getBoolean(appContext, UniSyncPrefs.KEY_TILE_REQUESTED, false)
    )
        private set
    var otpSmsFallbackEnabled by mutableStateOf(UniSyncPrefs.otpSmsFallbackEnabled(appContext))
        private set
    var edgeTimelineSide by mutableStateOf(UniSyncPrefs.edgeTimelineSide(appContext))
        private set

    fun updateThemeMode(mode: ThemeMode) {
        themeMode = mode
        UniSyncPrefs.setThemeMode(appContext, mode)
    }

    fun updateAccent(value: AccentName) {
        accent = value
        UniSyncPrefs.setAccent(appContext, value)
    }

    fun updateOnboardingDone(done: Boolean) {
        onboardingDone = done
        UniSyncPrefs.setOnboardingDone(appContext, done)
    }

    fun updateRemoteArrivals(value: Boolean) {
        remoteArrivals = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_REMOTE_ARRIVALS, value)
    }

    fun updateLinkPreviews(value: Boolean) {
        linkPreviews = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_LINK_PREVIEWS, value)
    }

    fun updateAutomaticClipboardSync(value: Boolean) {
        automaticClipboardSync = value
        UniSyncPrefs.setAutomaticClipboardSync(appContext, value)
    }

    fun updateScreenshots(value: Boolean) {
        screenshots = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_SCREENSHOTS, value)
        if (!value) {
            updateCopyScreenshots(false)
            updateShareScreenshots(false)
        }
    }

    fun updateCopyScreenshots(value: Boolean) {
        copyScreenshots = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_COPY_SCREENSHOTS, value)
    }

    fun updateShareScreenshots(value: Boolean) {
        shareScreenshots = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_SHARE_SCREENSHOTS, value)
    }

    fun updatePasteIncomingClips(value: Boolean) {
        pasteIncomingClips = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_PASTE_INCOMING_CLIPS, value)
    }

    fun updateShizukuCapture(value: Boolean) {
        shizukuCapture = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_SHIZUKU_CAPTURE, value)
    }

    fun updateAutoCaptureOnOpen(value: Boolean) {
        autoCaptureOnOpen = value
        UniSyncPrefs.setAutoCaptureOnOpen(appContext, value)
    }

    fun updateLocalOnlyDeletes(value: Boolean) {
        if (localOnlyDeletes == value) return
        // Consent to skip confirmation applies only to the scope the user saw.
        localOnlyDeletes = value
        confirmClipDelete = true
        UniSyncPrefs.prefs(appContext).edit()
            .putBoolean(UniSyncPrefs.KEY_LOCAL_ONLY_DELETES, value)
            .putBoolean(UniSyncPrefs.KEY_CONFIRM_CLIP_DELETE, true)
            .apply()
    }

    fun updateConfirmClipDelete(value: Boolean) {
        confirmClipDelete = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_CONFIRM_CLIP_DELETE, value)
    }

    fun updateRelay(url: String, token: String?): Boolean {
        val ok = UniSyncPrefs.setRelay(appContext, url, token)
        relayUrl = UniSyncPrefs.relayUrl(appContext)
        hasRelayToken = UniSyncPrefs.hasRelayToken(appContext)
        return ok
    }

    fun updateRelayActive(active: Boolean) {
        relayActive = active && relayUrl.isNotBlank()
        UniSyncPrefs.setRelayActive(appContext, relayActive)
    }

    internal fun readRelay(): SavedRelay = UniSyncPrefs.relay(appContext)

    fun updateAutoAcceptTransfers(enabled: Boolean) {
        autoAcceptTransfers = enabled
        UniSyncPrefs.setAutoAcceptTransfers(appContext, enabled)
    }

    fun updateDeviceName(name: String) {
        UniSyncPrefs.setDeviceName(appContext, name)
        deviceName = UniSyncPrefs.deviceName(appContext)
    }

    fun updateTileRequested(value: Boolean) {
        tileRequested = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_TILE_REQUESTED, value)
    }

    fun updateOtpSmsFallbackEnabled(value: Boolean) {
        otpSmsFallbackEnabled = value
        UniSyncPrefs.setOtpSmsFallbackEnabled(appContext, value)
    }

    fun updateEdgeTimelineSide(value: EdgeTimelineSide) {
        edgeTimelineSide = value
        UniSyncPrefs.setEdgeTimelineSide(appContext, value)
    }
}

@Composable
fun rememberUniSyncPrefsState(): UniSyncPrefsState {
    val context = LocalContext.current.applicationContext
    return remember { UniSyncPrefsState(context) }
}
