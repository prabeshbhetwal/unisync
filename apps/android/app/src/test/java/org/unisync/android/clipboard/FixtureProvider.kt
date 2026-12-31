package org.unisync.android.clipboard

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.pm.ProviderInfo
import android.database.MatrixCursor
import android.net.Uri
import androidx.core.content.FileProvider
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowContentResolver
import org.robolectric.util.ReflectionHelpers
import java.io.File

// AndroidX caches the roots by authority. Attach the real provider to this
// test's data directory before asking for a URI so tests can run in any order.
internal fun attachFileProvider(context: Context) {
    val authority = fileProviderAuthority(context)
    val info = requireNotNull(context.packageManager.resolveContentProvider(authority, 0))
    val provider = FileProvider()
    provider.attachInfo(context, info)
    ShadowContentResolver.registerProviderInternal(authority, provider)
}

// AndroidX Core 1.15 compares canonical paths with a literal '/' boundary.
// Normalize the host separator before the real FileProvider checks both paths.
@Implements(FileProvider::class, isInAndroidSdk = false)
class HostFileProvider {
    companion object {
        @JvmStatic
        @Implementation
        fun removeTrailingSlash(path: String): String = Shadow.directlyOn(
            FileProvider::class.java, "removeTrailingSlash",
            ReflectionHelpers.ClassParameter.from(String::class.java, path.replace(File.separatorChar, '/'))
        )
    }
}

/** Serves [provider] under a test-only content authority. */
internal fun registerProvider(context: Context, provider: ContentProvider, name: String = "fixtures") {
    provider.attachInfo(context, ProviderInfo().apply {
        authority = name
        packageName = context.packageName
        applicationInfo = context.applicationInfo
        exported = true
    })
    ShadowContentResolver.registerProviderInternal(name, provider)
}

internal abstract class FixtureProvider : ContentProvider() {
    override fun onCreate() = true
    override fun query(
        uri: Uri, projection: Array<out String>?, selection: String?,
        selectionArgs: Array<out String>?, sortOrder: String?
    ): MatrixCursor? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
}
