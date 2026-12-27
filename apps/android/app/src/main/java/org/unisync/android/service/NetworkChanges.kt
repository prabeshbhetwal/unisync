package org.unisync.android.service

/**
 * Android reports capabilities again for every signal and bandwidth change. Only a different
 * network, transport or validation result is worth waking the phone for.
 */
internal class NetworkChanges {
    private val known = HashMap<Any, Pair<Set<Int>, Boolean>>()

    @Synchronized
    fun matters(network: Any, transports: Set<Int>, validated: Boolean): Boolean {
        val now = transports to validated
        return known.put(network, now) != now
    }

    @Synchronized
    fun lost(network: Any) {
        known.remove(network)
    }
}
