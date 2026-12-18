package org.unisync.android.shizuku.bridge;

import android.content.ClipData;
import android.os.ParcelFileDescriptor;

oneway interface IClipboardCallback {
    // The receiver owns its copy of the descriptor and must close it, even on rejection.
    void onClip(in ClipData clip, long timestamp, in @nullable ParcelFileDescriptor image);
}
