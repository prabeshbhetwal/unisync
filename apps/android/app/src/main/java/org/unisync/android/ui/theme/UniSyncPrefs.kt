package org.unisync.android.ui.theme

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext

/** `theme ∈ { system (default), light, dark }` — DESIGN.md §3.1. */
enum class ThemeMode(val label: String) {
    SYSTEM("System"),
    DARK("Dark"),
    LIGHT("Light");

    companion object {
        fun fromName(name: String?): ThemeMode =
            entries.firstOrNull { it.name == name } ?: SYSTEM
    }
}

/** `accent ∈ { indigo (default), teal, sky, violet, emerald, amber }` — DESIGN.md §3.6. */
enum class AccentName(val label: String) {
    INDIGO("Indigo"),
    TEAL("Teal"),
    SKY("Sky"),
    VIOLET("Violet"),
    EMERALD("Emerald"),
    AMBER("Amber");

    companion object {
        fun fromName(name: String?): AccentName =
            entries.firstOrNull { it.name == name } ?: INDIGO
    }
}

/**
 * Plain `SharedPreferences("UniSyncPrefs")` access. Safe to call from non-Compose code
 * (e.g. [org.unisync.android.ime.UniSyncImeService] which draws with classic Views).
 */
object UniSyncPrefs {
    const val FILE_NAME = "UniSyncPrefs"

    const val KEY_THEME_MODE = "themeMode"
    const val KEY_ACCENT = "accent"
    const val KEY_ONBOARDING_DONE = "onboardingDone"
    const val KEY_AUTOMATIC_CLIPBOARD_SYNC = "automaticClipboardSync"
    const val KEY_AUTO_CAPTURE_ON_OPEN = "autoCaptureOnOpen"
    const val KEY_LOCAL_ONLY_DELETES = "localOnlyDeletes"
    const val KEY_RELAY_URL = "relayUrl"
    const val KEY_TILE_REQUESTED = "tileRequested"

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
        prefs(context).edit().putBoolean(KEY_ONBOARDING_DONE, done).apply()
    }

    fun automaticClipboardSync(context: Context): Boolean =
        prefs(context).getBoolean(KEY_AUTOMATIC_CLIPBOARD_SYNC, true)

    fun setAutomaticClipboardSync(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_AUTOMATIC_CLIPBOARD_SYNC, enabled).apply()
    }

    fun autoCaptureOnOpen(context: Context): Boolean =
        prefs(context).getBoolean(KEY_AUTO_CAPTURE_ON_OPEN, true)

    fun setAutoCaptureOnOpen(context: Context, enabled: Boolean) {
        prefs(context).edit().putBoolean(KEY_AUTO_CAPTURE_ON_OPEN, enabled).apply()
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
        return UniSyncPalettes.extended(dark = dark, accentName = accent(context))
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
    var automaticClipboardSync by mutableStateOf(UniSyncPrefs.automaticClipboardSync(appContext))
        private set
    var autoCaptureOnOpen by mutableStateOf(UniSyncPrefs.autoCaptureOnOpen(appContext))
        private set
    var localOnlyDeletes by mutableStateOf(
        UniSyncPrefs.getBoolean(appContext, UniSyncPrefs.KEY_LOCAL_ONLY_DELETES, false)
    )
        private set
    var relayUrl by mutableStateOf(
        UniSyncPrefs.getString(appContext, UniSyncPrefs.KEY_RELAY_URL, "")
    )
        private set
    var tileRequested by mutableStateOf(
        UniSyncPrefs.getBoolean(appContext, UniSyncPrefs.KEY_TILE_REQUESTED, false)
    )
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

    fun updateAutomaticClipboardSync(value: Boolean) {
        automaticClipboardSync = value
        UniSyncPrefs.setAutomaticClipboardSync(appContext, value)
    }

    fun updateAutoCaptureOnOpen(value: Boolean) {
        autoCaptureOnOpen = value
        UniSyncPrefs.setAutoCaptureOnOpen(appContext, value)
    }

    fun updateLocalOnlyDeletes(value: Boolean) {
        localOnlyDeletes = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_LOCAL_ONLY_DELETES, value)
    }

    fun updateRelayUrl(value: String) {
        relayUrl = value
        UniSyncPrefs.setString(appContext, UniSyncPrefs.KEY_RELAY_URL, value)
    }

    fun updateTileRequested(value: Boolean) {
        tileRequested = value
        UniSyncPrefs.setBoolean(appContext, UniSyncPrefs.KEY_TILE_REQUESTED, value)
    }
}

@Composable
fun rememberUniSyncPrefsState(): UniSyncPrefsState {
    val context = LocalContext.current.applicationContext
    return remember { UniSyncPrefsState(context) }
}
