package org.unisync.android

import org.unisync.android.security.VaultKeyProvider
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

internal class InMemoryAesKeyProvider : VaultKeyProvider {
    private val keys = HashMap<String, SecretKey>()
    override fun getOrCreateKey(alias: String): SecretKey = keys.getOrPut(alias) {
        KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
    }

    override fun hasKey(alias: String): Boolean = keys.containsKey(alias)
    override fun deleteKey(alias: String) {
        keys.remove(alias)
    }
}
