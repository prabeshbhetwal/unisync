package org.unisync.android.clipboard

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.pm.ProviderInfo
import android.database.MatrixCursor
import android.net.Uri
import org.robolectric.shadows.ShadowContentResolver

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
