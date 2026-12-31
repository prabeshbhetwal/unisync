package org.unisync.android.shizuku.bridge

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import android.content.res.AssetFileDescriptor
import android.net.Uri
import android.os.DeadObjectException
import android.os.IBinder
import android.os.ParcelFileDescriptor
import android.os.PersistableBundle
import android.os.Process
import android.os.TransactionTooLargeException
import android.os.SystemClock
import android.text.SpannableString
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowClipboardManager
import org.robolectric.util.ReflectionHelpers
import org.robolectric.shadows.ShadowProcess
import org.unisync.android.BuildConfig
import org.unisync.android.clipboard.OWN_CLIP_EXTRA
import org.unisync.android.clipboard.SENSITIVE_EXTRA
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34, 35])
class ClipboardBridgeTest {
    private val app = RuntimeEnvironment.getApplication()
    private val clipboard = app.getSystemService(ClipboardManager::class.java)
    private val photo = Uri.parse("content://gallery.example/42")
    private var unlocked = true
    private var opened = 0
    private var beforeReturn: () -> Unit = {}
    private val callback = Callback()
    private val monitor = ClipboardMonitor(
        clipboard = { clipboard },
        unlocked = { unlocked },
        openImage = {
            opened++
            beforeReturn()
            if (it.uri == photo) {
                val file = File(app.cacheDir, "fixture").apply { writeText("fixture") }
                ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
            } else null
        },
        now = SystemClock::uptimeMillis // Robolectric uses uptime for setPrimaryClip.
    )

    @After
    fun cleanUp() = monitor.stop()

    @Test
    fun reservedTransactionAndNoAppProcessFallback() {
        assertEquals(16777115, IClipboardBridge.Stub.TRANSACTION_destroy)
        assertFalse(ClipboardUserService().start(callback))
    }

    @Test
    fun shellUsesItsOwnAppOpsAndProviderAttribution() {
        val shell = "com.android.shell"
        ShadowProcess.setUid(Process.SHELL_UID)
        shadowOf(app.packageManager).installPackage(PackageInfo().apply {
            packageName = shell
            applicationInfo = ApplicationInfo().apply {
                packageName = shell
                uid = Process.SHELL_UID
            }
            requestedPermissions = arrayOf("android.permission.READ_CLIPBOARD_IN_BACKGROUND")
            requestedPermissionsFlags = intArrayOf(PackageInfo.REQUESTED_PERMISSION_GRANTED)
        })
        val context = ShellContext.create()
        assertEquals(shell, context.opPackageName)
        assertEquals(shell, context.attributionSource.packageName)
        assertEquals(Process.SHELL_UID, context.attributionSource.uid)
        assertNull(context.attributionTag)
        assertNotNull(context.newClipboardManager())
        assertFalse(ClipboardUserService().start(callback)) // shell itself is not the UniSync client
    }

    @Test
    fun onlyChangesAfterRegistrationAndNoClassificationReplay() {
        copy(ClipData.newPlainText(null, "old"))
        assertTrue(monitor.start(callback))
        assertTrue(monitor.start(callback))
        assertTrue(callback.deliveries.isEmpty())
        clipboard.setPrimaryClip(ClipData.newPlainText(null, "same timestamp as registration"))
        assertTrue(callback.deliveries.isEmpty())
        val fresh = ClipData.newHtmlText("untrusted label", SpannableString("new"), "<b>new</b>")
        copy(fresh)
        clipboard.setPrimaryClip(fresh)
        val received = callback.deliveries.single()
        assertEquals(fresh.description.timestamp, callback.timestamp)
        assertNull(received.description.label)
        assertEquals("new", received.getItemAt(0).text)
        assertEquals("<b>new</b>", received.getItemAt(0).htmlText)
        assertNull(callback.descriptor)
        monitor.stop()
        assertNull(callback.recipient)
        copy(ClipData.newPlainText(null, "after stop"))
        assertEquals(1, callback.deliveries.size)
    }

    @Test
    fun delayedNotificationsCannotReplayALockedCopyOrAZeroTimestampBaseline() {
        val original = ClipData.newPlainText(null, "from before opt-in")
        copy(original)
        ReflectionHelpers.callInstanceMethod<Void>(
            clipboard.primaryClipDescription,
            "setTimestamp",
            ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, 0L)
        )
        assertTrue(monitor.start(callback))
        // Robolectric keeps these listeners on its shadow, not the framework object.
        val listener = ReflectionHelpers.getStaticField<Collection<ClipboardManager.OnPrimaryClipChangedListener>>(
            ShadowClipboardManager::class.java, "listeners"
        ).single()
        fun repeatNotification() = listener.onPrimaryClipChanged()
        repeatNotification()
        unlocked = false
        copy(ClipData.newPlainText(null, "while locked"))
        unlocked = true
        repeatNotification()
        assertTrue(callback.deliveries.isEmpty())
        copy(ClipData.newPlainText(null, "new"))
        assertEquals("new", callback.deliveries.single().getItemAt(0).text)
    }

    @Test
    fun completingAnOldPhotoCaptionDoesNotOpenItButANewCopyAtTheSameUriDoes() {
        fun captionedPhoto() = ClipData(null, arrayOf("image/jpeg"), ClipData.Item("photo.jpg", null, photo))
        fun setDescription(status: Int) {
            val description = clipboard.primaryClipDescription
            ReflectionHelpers.callInstanceMethod<Void>(
                description, "setTimestamp", ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, 0L)
            )
            ReflectionHelpers.callInstanceMethod<Void>(
                description, "setClassificationStatus", ReflectionHelpers.ClassParameter.from(Int::class.javaPrimitiveType, status)
            )
        }
        copy(captionedPhoto())
        setDescription(ClipDescription.CLASSIFICATION_NOT_COMPLETE)
        assertTrue(monitor.start(callback))
        val listener = ReflectionHelpers.getStaticField<Collection<ClipboardManager.OnPrimaryClipChangedListener>>(
            ShadowClipboardManager::class.java, "listeners"
        ).single()
        setDescription(ClipDescription.CLASSIFICATION_COMPLETE)
        listener.onPrimaryClipChanged()
        assertEquals(0, opened)
        assertTrue(callback.deliveries.isEmpty())
        clipboard.removePrimaryClipChangedListener(listener)
        copy(captionedPhoto())
        setDescription(ClipDescription.CLASSIFICATION_NOT_COMPLETE)
        clipboard.addPrimaryClipChangedListener(listener)
        listener.onPrimaryClipChanged()
        assertEquals(1, opened)
        assertEquals(1, callback.deliveries.size)
    }

    @Test
    fun zeroTimestampGalleryCanReuseTheUriPresentAtRegistration() {
        copy(imageClip())
        ReflectionHelpers.callInstanceMethod<Void>(
            clipboard.primaryClipDescription,
            "setTimestamp",
            ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, 0L)
        )
        assertTrue(monitor.start(callback))
        assertEquals(0, opened)
        val listener = ReflectionHelpers.getStaticField<Collection<ClipboardManager.OnPrimaryClipChangedListener>>(
            ShadowClipboardManager::class.java, "listeners"
        ).single()
        // The observable URI and timestamp stay the same even when the bytes change.
        repeat(2) { listener.onPrimaryClipChanged() }
        assertEquals(2, opened)
        assertEquals(2, callback.deliveries.size)
        assertEquals(0L, callback.timestamp)
    }

    @Test
    fun oldDeathCannotEndReplacementAndNewDeathRemovesListener() {
        assertTrue(monitor.start(callback))
        val oldRecipient = checkNotNull(callback.recipient)
        val replacement = Callback()
        assertTrue(monitor.start(replacement))
        assertFalse(monitor.isRegistered(callback))
        assertTrue(monitor.isRegistered(replacement))
        assertNull(callback.recipient)
        oldRecipient.binderDied()
        copy(ClipData.newPlainText(null, "replacement"))
        assertEquals(1, replacement.deliveries.size)
        checkNotNull(replacement.recipient).binderDied()
        assertNull(replacement.recipient)
        copy(imageClip())
        assertEquals(0, opened)
        assertTrue(callback.deliveries.isEmpty())
    }

    @Test
    fun failedDeliveryAndDeadClientRegistrationUnsubscribe() {
        callback.dead = true
        assertFalse(monitor.start(callback))
        copy(imageClip())
        assertEquals(0, opened)
        callback.dead = false
        assertTrue(monitor.start(callback))
        callback.dead = true
        copy(imageClip())
        assertNull(callback.recipient)
        copy(imageClip())
        assertEquals(1, opened)
        assertTrue(callback.deliveries.isEmpty())
    }

    @Test
    fun oneFailedTransactionDoesNotDisableFutureCopies() {
        assertTrue(monitor.start(callback))
        callback.tooLarge = true
        copy(ClipData.newPlainText(null, "rejected"))
        callback.tooLarge = false
        copy(ClipData.newPlainText(null, "later"))
        assertEquals("later", callback.deliveries.single().getItemAt(0).text)
    }

    @Test
    fun lockedSensitiveAndOwnClipsAreRejectedBeforeImageOpen() {
        assertTrue(monitor.start(callback))
        unlocked = false
        copy(imageClip())
        unlocked = true
        for (flag in listOf(SENSITIVE_EXTRA, OWN_CLIP_EXTRA)) {
            copy(imageClip().apply {
                description.extras = PersistableBundle().apply { putBoolean(flag, true) }
            })
            copy(imageClip().apply {
                description.extras = PersistableBundle().apply { putString(flag, "true") }
            })
            copy(imageClip().apply {
                addItem(ClipData.Item(Intent().putExtra(flag, true)))
            })
            val nested = imageClip().apply {
                description.extras = PersistableBundle().apply { putBoolean(flag, true) }
            }
            copy(ClipData.newIntent(null, Intent().apply { clipData = nested }))
        }
        assertTrue(callback.deliveries.isEmpty())
        assertEquals(0, opened)
    }

    @Test
    fun explicitGrantRequiredForEachRepresentationAndAfterOpen() {
        val requested = mutableListOf<String>()
        val image = ImageCandidate(photo, advertised = true)
        fun miss(type: String): AssetFileDescriptor? {
            requested += type
            return null
        }
        assertNull(image.openGrantedImage({ false }, openTyped = ::miss))
        assertTrue(requested.isEmpty())
        assertNull(image.copy(advertised = false).openGrantedImage({ true }, openTyped = ::miss))
        assertEquals(listOf("image/*"), requested)
        requested.clear()
        assertNull(image.openGrantedImage({ true }, openTyped = ::miss))
        assertEquals(listOf("image/*", "*/*"), requested)
        requested.clear()
        assertNull(image.openGrantedImage({ requested.isEmpty() }, openTyped = ::miss))
        assertEquals(listOf("image/*"), requested)
        requested.clear()
        val gallery = requireNotNull(selectClip(imageClip())?.image)
        assertNull(gallery.openGrantedImage({ true }, "image/png", ::miss))
        assertEquals(listOf("image/jpeg", "image/png", "image/*", "*/*"), requested)

        val file = File(app.cacheDir, "asset").apply { writeText("fixture") }
        for (revoked in listOf(true, false)) {
            val pfd = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
            val fd = pfd.fileDescriptor
            var grant = true
            val result = image.openGrantedImage({ grant }) {
                grant = !revoked
                // Either a revoked whole file or a still-granted subrange must be closed.
                AssetFileDescriptor(pfd, if (revoked) 0L else 1L, 2L)
            }
            assertNull(result)
            assertFalse(fd.valid())
        }
    }

    @Test
    fun slowProviderCannotOverwriteANewerTextCopy() {
        assertTrue(monitor.start(callback))
        beforeReturn = { copy(ClipData.newPlainText(null, "newer")) }
        copy(imageClip())
        assertEquals(1, opened)
        assertEquals("newer", callback.deliveries.single().getItemAt(0).text)
    }

    @Test
    fun aLockOrStopWhileOpeningAnImageDiscardsIt() {
        assertTrue(monitor.start(callback))
        beforeReturn = { unlocked = false }
        copy(imageClip())
        unlocked = true
        beforeReturn = { monitor.stop() }
        copy(imageClip())
        assertEquals(2, opened)
        assertTrue(callback.deliveries.isEmpty())
    }

    @Test
    fun onlyFirstImageIsSentWithDescriptorAndNoIntentOrCaption() {
        assertTrue(monitor.start(callback))
        val intent = Intent(Intent.ACTION_SEND).apply {
            setDataAndType(photo, "image/jpeg")
        }
        val source = ClipData.newPlainText("label", "filename").apply {
            addItem(ClipData.Item(intent))
            addItem(ClipData.Item(Uri.parse("content://gallery.example/43")))
            description.extras = PersistableBundle().apply { putString("arbitrary", "ignored") }
        }
        copy(source)
        val clip = callback.deliveries.single()
        assertEquals(1, opened)
        assertEquals(1, clip.itemCount)
        assertNull(clip.description.extras)
        assertNull(clip.description.label)
        assertNull(clip.getItemAt(0).intent)
        assertNull(clip.getItemAt(0).text)
        assertEquals(photo, clip.getItemAt(0).uri)
        assertTrue(callback.wasOpen)
        assertFalse(checkNotNull(callback.descriptor).valid())
    }

    @Test
    fun noFallbackToCaptionOrExtraIfGrantFails() {
        assertTrue(monitor.start(callback))
        val noGrant = Uri.parse("content://other.example/id")
        copy(ClipData(null, arrayOf("image/png"), ClipData.Item("caption", null, noGrant)))
        copy(ClipData.newIntent(null, Intent().putExtra(Intent.EXTRA_STREAM, photo)))
        assertEquals(1, opened)
        assertTrue(callback.deliveries.isEmpty())
        beforeReturn = { throw SecurityException() }
        copy(imageClip())
        assertTrue(callback.deliveries.isEmpty())
        copy(ClipData.newPlainText(null, "later"))
        assertEquals(1, callback.deliveries.size)
    }

    @Test
    fun noFilePathsCrossUserAuthoritiesOrOversizeBinderPayloads() {
        for (value in listOf("file:///secret", "content://10@media/file", "content://10%40media/file",
            "content:///no-authority", "content://a/" + "x".repeat(4096), "data:image/png;base64,AA",
            "content://${BuildConfig.APPLICATION_ID}.fileprovider/own")
        ) {
            assertNull(selectClip(ClipData.newRawUri(null, Uri.parse(value))))
        }
        assertNull(selectClip(ClipData.newPlainText(null, "x".repeat(32 * 1024))))
        val trimmed = selectClip(ClipData.newHtmlText(null, "short", "x".repeat(32 * 1024)))
        assertNotNull(trimmed)
        assertNull(trimmed!!.clip.getItemAt(0).htmlText)
        val plain = selectClip(ClipData.newPlainText(null, photo.toString()))!!
        assertNull(plain.image)
        assertEquals(photo.toString(), plain.clip.getItemAt(0).text)
        assertEquals(0L, plain.clip.description.timestamp)
    }

    private fun copy(clip: ClipData) {
        SystemClock.sleep(2)
        clipboard.setPrimaryClip(clip)
    }

    private fun imageClip() = ClipData(null, arrayOf("image/jpeg"), ClipData.Item(photo))

    private class Callback : IClipboardCallback.Stub() {
        val deliveries = mutableListOf<ClipData>()
        var recipient: IBinder.DeathRecipient? = null
        var descriptor: java.io.FileDescriptor? = null
        var wasOpen = false
        var dead = false
        var tooLarge = false

        override fun linkToDeath(recipient: IBinder.DeathRecipient, flags: Int) {
            if (dead) throw DeadObjectException()
            this.recipient = recipient
        }

        override fun unlinkToDeath(recipient: IBinder.DeathRecipient, flags: Int): Boolean {
            if (this.recipient !== recipient) return false
            this.recipient = null
            return true
        }

        var timestamp: Long = 0L
        override fun onClip(clip: ClipData, timestamp: Long, image: ParcelFileDescriptor?) {
            if (dead) throw DeadObjectException()
            if (tooLarge) throw TransactionTooLargeException()
            this.timestamp = timestamp
            descriptor = image?.fileDescriptor
            wasOpen = descriptor?.valid() == true
            deliveries += clip
        }
    }
}
