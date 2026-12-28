package org.unisync.android.ui

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.CustomOtpRule
import org.unisync.android.nativebridge.DetectedEntity
import org.unisync.android.nativebridge.DetectedEntityKind
import org.unisync.android.nativebridge.OtpCaptureRequest
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.SmartLens
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.nativebridge.codeUseMessage
import org.unisync.android.nativebridge.codeWasBurned
import org.unisync.android.nativebridge.parseOtpConfig
import org.unisync.android.nativebridge.parseSmartLensCounts
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.ClipKind
import org.unisync.android.ui.state.effectiveSmartLens
import org.unisync.android.ui.state.formatOtpCode
import org.unisync.android.ui.state.formatOtpCountdown
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.maskOtpCode
import org.unisync.android.ui.state.otpRemainingSeconds
import org.unisync.android.ui.state.parseColorClip

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SmartViewsAndBridgeTest {

    @Test
    fun aCodeIsOnlyCalledBurnedWhenTheEngineDeletedIt() {
        fun response(ok: Boolean, burned: Boolean) =
            JSONObject().put("ok", ok).put("data", JSONObject().put("consumed", true).put("burned", burned))
        assertTrue(codeWasBurned(response(ok = true, burned = true)))
        assertFalse(codeWasBurned(response(ok = true, burned = false)))
        assertFalse(codeWasBurned(response(ok = false, burned = true)))
        assertFalse(codeWasBurned(JSONObject().put("ok", true)))
        assertFalse(codeWasBurned(null))

        assertEquals("Code copied but couldn’t be deleted", codeUseMessage("copied", burnRequested = true, burned = false))
        // The engine's own setting can burn a code this app only marked as used.
        assertEquals("Code copied and deleted", codeUseMessage("copied", burnRequested = false, burned = true))
        assertEquals("Code inserted", codeUseMessage("inserted", burnRequested = false, burned = false))
    }

    @Test
    fun aCopiedCodeKeepsItsTextWhenTheCodeLabelEnds() {
        val item = UniSyncBridge.parsePasteItem(
            JSONObject()
                .put("id", "item-copied-code")
                .put("origin_device_id", "dev-1")
                .put("origin_device_name", "Desk")
                .put("created_ms", 1_700_000_000_000L)
                .put("updated_ms", 1_700_000_000_000L)
                .put("primary_type", "PlainText")
                .put("preview_text", "482910")
                .put("expires_at_ms", JSONObject.NULL)
                .put(
                    "otp_info",
                    JSONObject().put("code", "482910").put("normalized_code", "482910")
                        .put("channel", "clipboard").put("badge_expires_at_ms", 1_700_000_300_000L)
                )
        )
        assertTrue(item.isOtp)
        assertEquals(1_700_000_300_000L, item.codeExpiresAtMs)
        assertFalse(item.isExpired(1_700_000_400_000L))
        assertFalse(item.codeExpired(1_700_000_299_999L))
        assertTrue(item.codeExpired(1_700_000_300_000L))
        assertFalse(item.codeCanBeBurned)
        assertTrue(item.copy(expiresAtMs = 1_700_000_300_000L).codeCanBeBurned)
    }

    @Test
    fun bridgeParsesOtpInfoSmartLensExpiryAndDetectedEntities() {
        val raw = JSONObject().apply {
            put("id", "item-otp-1")
            put("origin_device_id", "dev-1")
            put("origin_device_name", "Galaxy S24")
            put("created_ms", 1_700_000_000_000L)
            put("updated_ms", 1_700_000_000_000L)
            put("primary_type", "PlainText")
            put("preview_text", "G-482910")
            put("source_app_name", "Messages")
            put("is_code_snippet", false)
            put("is_pinned", false)
            put("tags", JSONArray(listOf("otp")))
            put("total_size_bytes", 8L)
            put("blob_cached", true)
            put("expires_at_ms", 1_700_000_300_000L)
            put("smart_lens", "codes")
            put(
                "otp_info",
                JSONObject().apply {
                    put("code", "G-482910")
                    put("normalized_code", "482910")
                    put("service_name", "Google")
                    put("domain_hint", "google.com")
                    put("channel", "sms")
                    put("sender_label", "Google")
                    put("confidence", 98)
                    put("consumed_at_ms", JSONObject.NULL)
                }
            )
            put(
                "detected_entities",
                JSONArray().put(
                    JSONObject().apply {
                        put("kind", "otp")
                        put("value", "482910")
                        put("label", "Google code")
                        put("action_url", "https://google.com")
                        put("metadata", "{\"confidence\":98}")
                    }
                )
            )
        }

        val item = UniSyncBridge.parsePasteItem(raw)
        assertTrue(item.isOtp)
        assertEquals(ClipKind.OTP, item.kind())
        assertEquals(SmartLens.CODES, item.smartLens)
        assertEquals(1_700_000_300_000L, item.expiresAtMs)
        assertFalse(item.isExpired(1_700_000_100_000L))
        assertTrue(item.isExpired(1_700_000_300_000L))

        val otp = requireNotNull(item.otpInfo)
        assertEquals("G-482910", otp.code)
        assertEquals("482910", otp.normalizedCode)
        assertEquals("Google", otp.serviceName)
        assertEquals("google.com", otp.domainHint)
        assertEquals(OtpChannel.SMS, otp.channel)
        assertEquals(98, otp.confidence)
        assertNull(otp.consumedAtMs)

        assertEquals(1, item.detectedEntities.size)
        assertEquals(DetectedEntityKind.OTP, item.detectedEntities[0].kind)
        assertEquals("https://google.com", item.detectedEntities[0].actionUrl)
    }

    @Test
    fun otpConfigAndCaptureRequestJsonRoundTripMatchesRustSchema() {
        val cfg = OtpConfig(
            enabled = true,
            autoCopyIncoming = false,
            autoClearClipboardOnExpiry = true,
            burnAfterPaste = true,
            maskByDefault = true,
            defaultTtlSecs = 180L,
            dedupWindowSecs = 60L,
            suppressedSenders = listOf("PromoAlerts"),
            suppressedApps = listOf("com.spam.app"),
            allowlistSenders = listOf("GitHub"),
            customRules = listOf(
                CustomOtpRule(
                    id = "rule-1",
                    name = "Acme SSO",
                    pattern = "ACME-(\\d{6})",
                    serviceHint = "Acme",
                    enabled = true
                )
            )
        )
        val parsed = parseOtpConfig(cfg.toJson())
        assertEquals(cfg, parsed)

        val reqJson = OtpCaptureRequest(
            rawText = "Your code is 123456",
            title = "GitHub",
            sender = "GitHub",
            appId = "com.google.android.gm",
            appName = "Gmail",
            channel = OtpChannel.EMAIL,
            receivedAtMs = 1_700_000_000_000L
        ).toJson()
        assertEquals("Your code is 123456", reqJson.getString("raw_text"))
        assertEquals("email", reqJson.getString("channel"))
        assertEquals("com.google.android.gm", reqJson.getString("app_id"))

        val counts = parseSmartLensCounts(
            JSONObject()
                .put("codes", 2)
                .put("notes", 14)
                .put("web_contacts", 5)
                .put("dev_design", 9)
                .put("media", 3)
                .put("files", 1)
        )
        assertEquals(2, counts[SmartLens.CODES])
        assertEquals(14, counts[SmartLens.NOTES])
        assertEquals(5, counts[SmartLens.WEB_CONTACTS])
        assertEquals(9, counts[SmartLens.DEV_DESIGN])
        assertEquals(3, counts[SmartLens.MEDIA])
        assertEquals(1, counts[SmartLens.FILES])
    }

    @Test
    fun smartViewFiltersReplaceStaticContentTypesAccurately() {
        val otpItem = sampleItem(
            id = "1",
            primaryType = "PlainText",
            previewText = "482910",
            otpInfo = OtpInfo("482910", "482910", "GitHub", channel = OtpChannel.SMS, confidence = 95),
            smartLens = SmartLens.CODES
        )
        val plainNote = sampleItem(id = "2", primaryType = "PlainText", previewText = "Meeting notes from standup")
        val richNote = sampleItem(id = "3", primaryType = "Html", previewText = "Formatted doc", clipboardHtml = "<p>Formatted doc</p>")
        val emailContact = sampleItem(
            id = "4",
            primaryType = "PlainText",
            previewText = "Reach out to hello@unisync.org",
            detectedEntities = listOf(
                DetectedEntity(DetectedEntityKind.EMAIL, "hello@unisync.org", "hello@unisync.org", "mailto:hello@unisync.org")
            )
        )
        val urlItem = sampleItem(id = "5", primaryType = "Url", previewText = "https://github.com/prabeshbhetwal/unisync")
        val colorItem = sampleItem(id = "6", primaryType = "Color", previewText = "#6366F1")
        val jwtItem = sampleItem(
            id = "7",
            primaryType = "PlainText",
            previewText = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJ1c2VyIn0.sig",
            detectedEntities = listOf(DetectedEntity(DetectedEntityKind.JWT, "eyJ...", "JWT · HS256"))
        )
        val imageItem = sampleItem(id = "8", primaryType = "Image", previewText = "", fileName = "shot.png", isPinned = true)
        val fileItem = sampleItem(id = "9", primaryType = "File", previewText = "", fileName = "spec.pdf")

        assertEquals(
            listOf("All", "Codes", "Text", "Links", "Images", "Files", "Code", "Colors"),
            ClipFilter.contentFilters.map { it.label }
        )
        assertTrue(ClipFilter.TEXT.matches(plainNote))
        assertTrue(ClipFilter.TEXT.matches(richNote))
        assertFalse(ClipFilter.TEXT.matches(otpItem))
        assertTrue(ClipFilter.LINKS.matches(urlItem))
        assertTrue(ClipFilter.COLORS.matches(colorItem))
        assertTrue(ClipFilter.IMAGES.matches(imageItem))

        assertTrue(ClipFilter.CODES.matches(otpItem))
        assertFalse(ClipFilter.NOTES.matches(otpItem))

        // Notes & Docs merges plain + rich text
        assertTrue(ClipFilter.NOTES.matches(plainNote))
        assertTrue(ClipFilter.NOTES.matches(richNote))
        assertEquals(SmartLens.NOTES, richNote.effectiveSmartLens())

        // Web & Contacts covers URLs + emails/phones/tracking
        assertTrue(ClipFilter.WEB_CONTACTS.matches(urlItem))
        assertTrue(ClipFilter.WEB_CONTACTS.matches(emailContact))
        assertFalse(ClipFilter.NOTES.matches(emailContact))

        // Dev & Design covers colors, code, JWT/JSON/UUID
        assertTrue(ClipFilter.DEV_DESIGN.matches(colorItem))
        assertTrue(ClipFilter.DEV_DESIGN.matches(jwtItem))

        // Media & Files & Pinned
        assertTrue(ClipFilter.MEDIA.matches(imageItem))
        assertTrue(ClipFilter.PINNED.matches(imageItem))
        assertTrue(ClipFilter.FILES.matches(fileItem))
    }

    @Test
    fun otpFormattingMaskingCountdownAndOklchHelpersWork() {
        assertEquals("482 910", formatOtpCode("482910"))
        assertEquals("1234 5678", formatOtpCode("12345678"))
        assertEquals("G-482910", formatOtpCode("G-482910"))

        assertEquals("••• •••", maskOtpCode("482910"))
        assertEquals("•-••••••", maskOtpCode("G-482910"))

        val now = 1_700_000_000_000L
        assertEquals(125L, otpRemainingSeconds(now + 125_000L, now))
        assertEquals("2:05", formatOtpCountdown(now + 125_000L, now))
        assertEquals("0:09", formatOtpCountdown(now + 9_000L, now))
        assertEquals("Expired", formatOtpCountdown(now - 1_000L, now))

        val color = parseColorClip("#6366F1")
        assertNotNull(color)
        assertTrue(color!!.oklch.startsWith("oklch("))
        assertTrue(color.oklch.endsWith(")"))
    }

    private fun sampleItem(
        id: String,
        primaryType: String,
        previewText: String,
        fileName: String? = null,
        clipboardHtml: String? = null,
        isPinned: Boolean = false,
        otpInfo: OtpInfo? = null,
        smartLens: SmartLens? = null,
        detectedEntities: List<DetectedEntity> = emptyList()
    ): PasteItem = PasteItem(
        id = id,
        originDeviceId = "local",
        originDeviceName = "This phone",
        updatedMs = 1_700_000_000_000L,
        primaryType = primaryType,
        previewText = previewText,
        sourceAppName = "App",
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = isPinned,
        tags = emptyList(),
        totalSizeBytes = previewText.length.toLong(),
        fileName = fileName,
        blobCached = true,
        clipboardHtml = clipboardHtml,
        otpInfo = otpInfo,
        smartLens = smartLens,
        detectedEntities = detectedEntities
    )
}
