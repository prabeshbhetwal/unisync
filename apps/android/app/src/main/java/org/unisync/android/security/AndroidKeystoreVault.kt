package org.unisync.android.security

import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.nio.charset.StandardCharsets
import java.security.GeneralSecurityException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Abstraction for acquiring or removing the AES-256 master wrapping key.
 * Defaults to [AndroidKeyStoreProvider] (hardware StrongBox with TEE fallback); tests inject
 * an in-memory AES-256 key so AES-GCM framing, tamper rejection, and preference encryption
 * execute deterministically under Robolectric.
 */
interface VaultKeyProvider {
    fun getOrCreateKey(alias: String): SecretKey
    fun hasKey(alias: String): Boolean
    fun deleteKey(alias: String)
}

/**
 * Production key provider backed by AndroidKeyStore hardware security (StrongBox preferred on
 * API 28+, gracefully falling back to Trusted Execution Environment / TEE).
 */
internal object AndroidKeyStoreProvider : VaultKeyProvider {
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"

    private fun keyStore(): KeyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }

    override fun hasKey(alias: String): Boolean = runCatching {
        keyStore().containsAlias(alias)
    }.getOrDefault(false)

    override fun deleteKey(alias: String) {
        val ks = keyStore()
        if (ks.containsAlias(alias)) {
            ks.deleteEntry(alias)
        }
    }

    override fun getOrCreateKey(alias: String): SecretKey {
        val ks = keyStore()
        val existing = (ks.getEntry(alias, null) as? KeyStore.SecretKeyEntry)?.secretKey
        if (existing != null) return existing
        return generateKey(alias)
    }

    private fun generateKey(alias: String): SecretKey {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val strongBoxKey = runCatching { createKeyWithSpec(alias, strongBox = true) }.getOrNull()
            if (strongBoxKey != null) return strongBoxKey
        }
        return createKeyWithSpec(alias, strongBox = false)
    }

    private fun createKeyWithSpec(alias: String, strongBox: Boolean): SecretKey {
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val builder = KeyGenParameterSpec.Builder(
            alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
        if (strongBox && Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            builder.setIsStrongBoxBacked(true)
        }
        generator.init(builder.build())
        return generator.generateKey()
    }
}

/**
 * Hardware-backed AES-256-GCM secret vault for UniSync Android.
 *
 * Wire format: `[version: 1 byte (0x01)][iv: 12 bytes][ciphertext + 16-byte GCM authentication tag]`.
 * Exposes `@JvmStatic` byte-array APIs ready for Wave 2 Rust JNI key-wrapping integration and
 * Base64 string helpers for wrapping sensitive Android preferences (e.g. offline relay token).
 */
object AndroidKeystoreVault {
    const val DEFAULT_ALIAS = "org.unisync.android.master_vault_v1"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val FORMAT_VERSION: Byte = 0x01
    private const val IV_LENGTH_BYTES = 12
    private const val TAG_LENGTH_BITS = 128
    private const val MIN_BLOB_LENGTH = 1 + IV_LENGTH_BYTES + (TAG_LENGTH_BITS / 8)

    private val lock = Any()

    @Volatile
    private var keyProvider: VaultKeyProvider = AndroidKeyStoreProvider

    internal fun setKeyProviderForTesting(provider: VaultKeyProvider) {
        synchronized(lock) {
            keyProvider = provider
        }
    }

    internal fun resetKeyProviderForTesting() {
        synchronized(lock) {
            keyProvider = AndroidKeyStoreProvider
        }
    }

    /** Returns true if a vault key exists for [alias]. */
    @JvmStatic
    @JvmOverloads
    fun hasKey(alias: String = DEFAULT_ALIAS): Boolean = synchronized(lock) {
        keyProvider.hasKey(alias)
    }

    /** Deletes the vault key for [alias] (e.g. during full wipe / key rotation). */
    @JvmStatic
    @JvmOverloads
    fun deleteKey(alias: String = DEFAULT_ALIAS) {
        synchronized(lock) {
            keyProvider.deleteKey(alias)
        }
    }

    /**
     * JNI-friendly hardware protection entrypoint called by Rust `nativeRegisterKeystoreVault`.
     * Seals [plaintext] under the AndroidKeyStore AES-256-GCM master wrapping key.
     */
    @JvmStatic
    fun protect(plaintext: ByteArray): ByteArray = encrypt(plaintext, DEFAULT_ALIAS)

    /**
     * JNI-friendly hardware unprotection entrypoint called by Rust `nativeRegisterKeystoreVault`.
     * Authenticates and decrypts [blob] sealed by [protect].
     */
    @JvmStatic
    fun unprotect(blob: ByteArray): ByteArray = decrypt(blob, DEFAULT_ALIAS)

    /**
     * Encrypts [plaintext] using AES-256-GCM with a freshly generated 12-byte IV.
     * Format: `0x01 || IV(12) || ciphertext || tag(16)`.
     */
    @JvmStatic
    @JvmOverloads
    fun encrypt(plaintext: ByteArray, alias: String = DEFAULT_ALIAS): ByteArray = synchronized(lock) {
        val key = keyProvider.getOrCreateKey(alias)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key)
        val iv = cipher.iv
        if (iv == null || iv.size != IV_LENGTH_BYTES) {
            throw GeneralSecurityException("Unexpected AES-GCM IV length: ${iv?.size ?: 0}")
        }
        val ciphertext = cipher.doFinal(plaintext)
        val out = ByteArray(1 + IV_LENGTH_BYTES + ciphertext.size)
        out[0] = FORMAT_VERSION
        System.arraycopy(iv, 0, out, 1, IV_LENGTH_BYTES)
        System.arraycopy(ciphertext, 0, out, 1 + IV_LENGTH_BYTES, ciphertext.size)
        out
    }

    /**
     * Decrypts and authenticates a blob produced by [encrypt].
     * Throws [GeneralSecurityException] on malformed input, unsupported version, or tag mismatch.
     */
    @JvmStatic
    @JvmOverloads
    fun decrypt(blob: ByteArray, alias: String = DEFAULT_ALIAS): ByteArray = synchronized(lock) {
        if (blob.size < MIN_BLOB_LENGTH) {
            throw GeneralSecurityException("Encrypted payload too short (${blob.size} bytes)")
        }
        if (blob[0] != FORMAT_VERSION) {
            throw GeneralSecurityException("Unsupported vault format version: ${blob[0]}")
        }
        val iv = blob.copyOfRange(1, 1 + IV_LENGTH_BYTES)
        val ciphertext = blob.copyOfRange(1 + IV_LENGTH_BYTES, blob.size)
        val key = keyProvider.getOrCreateKey(alias)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_LENGTH_BITS, iv))
        cipher.doFinal(ciphertext)
    }

    /** Encrypts a UTF-8 string into an unpadded Base64 string safe for SharedPreferences storage. */
    @JvmStatic
    @JvmOverloads
    fun encryptString(value: String, alias: String = DEFAULT_ALIAS): String {
        val encrypted = encrypt(value.toByteArray(StandardCharsets.UTF_8), alias)
        return Base64.encodeToString(encrypted, Base64.NO_WRAP)
    }

    /** Decrypts a Base64 string produced by [encryptString]. */
    @JvmStatic
    @JvmOverloads
    fun decryptString(encoded: String, alias: String = DEFAULT_ALIAS): String {
        val blob = try {
            Base64.decode(encoded, Base64.NO_WRAP)
        } catch (e: IllegalArgumentException) {
            throw GeneralSecurityException("Invalid Base64 vault payload", e)
        }
        val plain = decrypt(blob, alias)
        return String(plain, StandardCharsets.UTF_8)
    }
}
