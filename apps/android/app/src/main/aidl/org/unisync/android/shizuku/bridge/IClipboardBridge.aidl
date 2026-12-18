package org.unisync.android.shizuku.bridge;

import org.unisync.android.shizuku.bridge.IClipboardCallback;

interface IClipboardBridge {
    boolean start(IClipboardCallback callback) = 0;
    oneway void stop(IClipboardCallback callback) = 1;
    // Shizuku reserves IBinder.FIRST_CALL_TRANSACTION + 16777114 for teardown.
    void destroy() = 16777114;
}
