# UniSync Android — Encrypted Precision UI

Kotlin · Jetpack Compose · Material 3. Spec: [`DESIGN.md`](../../DESIGN.md) §10, tokens: [`design/tokens.json`](../../design/tokens.json).
Material You dynamic color is intentionally **off** so the 6 accents look identical on every device.

## Teams and personal devices

Open **Teams → Teams & members** to create a team or join one. **Team Inbox** keeps incoming items separate from clipboard history. Use **Send to Team** for a shared batch or **Split & Route** to choose a different destination for each clip. For files going to your own paired devices, open **Transfers** and select the recipients.

When you share new content from another Android app directly to a Team, UniSync saves a copy on this phone for review. Only the selected Team recipients receive that send. A clip already synced to your personal devices keeps its existing sharing history.

You’ll also find **Spaces**, **Quick Shelf** and **Copied Stack** on the Teams tab. Long-press the launcher icon to open Team Inbox, Quick Shelf or Copied Stack directly.

Open an image in **Clipboard** and choose **Extract text**. Recognition runs locally using [Tesseract4Android](https://github.com/adaptech-cz/Tesseract4Android/tree/4.9.0) and its bundled [English model](https://github.com/tesseract-ocr/tessdata_fast/blob/87416418657359cb625c412a48b6e1d6d41c29bd/eng.traineddata). The result becomes searchable and follows the image’s existing sync settings. The app does not send images to an OCR service.

## Sync a Gallery image

In Gallery, select the image and choose **Share → UniSync**. If you already copied it,
tap **Sync Clipboard** in Quick Settings or **Capture** in the UniSync notification
while the copy is still available. Use Share if Gallery does not grant access to the copy.

[Android 10 and later](https://developer.android.com/about/versions/10/privacy/changes#clipboard-data)
limit ordinary clipboard reads to the focused app or selected keyboard. For automatic
capture with the UniSync keyboard, select **UniSync Clipboard Keyboard** and keep the
phone unlocked with **Automatic clipboard sync** and **Background sync** on. Switching
back to a typing keyboard ends this access. The optional Shizuku feature below lets
you keep a typing keyboard. Download limits apply after capture.

Gallery can offer several versions of a photo. UniSync can use a JPEG offered for a HEIC
photo. If only an unsupported format is available, UniSync keeps it as a file.

## Add new screenshots automatically

1. Turn on **Background sync** and **Automatic clipboard sync**.
2. In **Settings → Clipboard & sync rules**, turn on **Add new screenshots to Clips**.
   Android requires full photo access to detect future screenshots. If you prefer to
   grant access to one screenshot at a time, use **Share → UniSync** in Gallery.
3. Choose **Copy screenshots on this phone**, **Share screenshots with paired devices**,
   both, or neither. Leaving both off saves new screenshots in Clips on this phone only.

All three options start off. Capture watches the primary storage **Screenshots** folder
while the phone is unlocked. It checks for newly saved files whose names begin with
**Screenshot**, including JPEG, PNG and WebP files up to 64 MiB. For images larger than
16 MiB it saves the full file with a smaller preview for the phone. It skips existing
photos and pauses when background sync or automatic clipboard sync is off. Switching
off capture resets both choices. If the photo library omits the capture time,
UniSync checks the timestamp in a standard Android or Samsung screenshot filename.
Images with no usable capture time are skipped. On Android 11 and later, UniSync
can use the photo library’s insertion order to recover a new image whose capture
time was rounded to the start of the unlock second. A delayed lock-screen save
can look identical, so these images go to local Clips only. UniSync never copies
or shares them automatically. Turning capture on starts a fresh window.
The receiving device’s download rules still apply.
After unlock, the switch says **Watching for new screenshots** when the photo library
is available. If capture is paused, check **Background sync**, **Automatic clipboard
sync** and full photo access. Screenshots taken while paused stay out of Clips.

For a scrolling screenshot, finish expanding the page and leave the phone unlocked
while Android saves it. UniSync checks that two reads match and watches for
replacements for up to three minutes after capture. If the phone saves the first frame
before you finish scrolling, both versions may appear. Tap the image or its magnifier
to zoom in and check the full page.

## Delete a clip

Open **⋮** on a clip, scroll to **Delete clip** and check which devices are affected.
Swipe and selection use the same confirmation. **Don’t ask again for single clips**
applies only to ordinary unpinned clips. To restore the prompt, turn on **Settings →
Clipboard & sync rules → Ask before deleting a clip**. Changing **Delete only on this
device** also restores the prompt.

Use **Undo** within 60 seconds in Clips or up to two minutes in Quick Shelf.
Delete temporarily shared clips in their original Space. Undo applies only to the
removal you made. It preserves any newer deletion from a paired device.
Deleting a verification code permanently is a separate action and has no Undo.

## Send original images to a paired device

Open a clip and tap **Share**, or select several images and tap **Share**. Choose
the receiving device in your Circle. On that device, open **Transfers** and accept
the offer. Keep both apps connected until the transfer finishes. If a clip only
has a preview on this phone, use **Download now** to get the original first.

**Sync to device** sends a history entry and follows the receiving device’s download
rules. **Share** sends the original files to the selected devices, including images
that were saved only on this phone.

## Background capture with Samsung Keyboard or another keyboard

Shizuku capture is off by default. It requires the primary user profile on Android 12
or later and Shizuku 13 or newer in ADB mode. Shizuku grants UniSync broad shell
privileges. Enable this only if you trust both apps. Other apps may copy private
information without marking it sensitive.

1. Install and start [Shizuku](https://shizuku.rikka.app/guide/setup/) using wireless
   debugging or USB debugging. Use the ADB option even on a rooted phone.
2. Enable **Automatic clipboard sync** in UniSync settings. In **Settings → Capture methods**, start
   **Background sync**, enable **Shizuku capture** and approve the access request.
   If permission was denied, allow UniSync under **Authorized applications** in Shizuku.
3. Wait for **Active**, then copy new text or a photo in Gallery while unlocked.
   Check the paired Mac's history and paste with **⌘V**. No keyboard switch is needed.
4. Restart Shizuku after rebooting the phone. UniSync reconnects when Shizuku is
   available again. To stop, disable **Shizuku capture** in Capture. To revoke shell
   access as well, remove UniSync from Shizuku's authorized apps.

The helper listens for new copies only. It skips locked, sensitive and UniSync-originated
clips. It accepts one text item (up to 24,576 UTF-16 code units) or one readable JPEG,
PNG, BMP or TIFF up to 16 MiB. The provider must grant access to the copied content.
For other formats, restricted images, multiple files or longer text, use **Share → UniSync**.
Automatic pasting into the Android clipboard still follows the normal Android access rules.

### Device verification

With Samsung Keyboard selected, verify a new text copy and a Gallery JPEG on the paired
desktop without opening UniSync on the phone. Check that another copy during a download
wins, that a marked-sensitive test clip is skipped, and that disabling either sync switch
prevents new imports. Stop Shizuku and check the notification and manual tile. Restart it
and verify that only a fresh copy syncs. Repeat after a reboot and with permission revoked.

## Run the screenshot and sharing checks on an emulator

Build the Android JNI library for the emulator ABI and place it in the usual
`app/src/main/jniLibs` directory. Use a single disposable Android 11 or newer
emulator. The instrumentation build uses the separate package
`org.unisync.android.isolated`. Leave its photo permissions off. The test
publishes and removes its own MediaStore rows. It checks the first screenshot
in a simulated unlock second before observer registration and reports how long
the verified image takes to reach Clips. It creates a JPEG with trailing
metadata, publishes an unfinished PNG, finishes that PNG and then extends it to
6,000 pixels in the same row. It checks the original bytes in Clips, decodes the
bottom row using the image viewer and verifies the copy date through pin, unpin,
delete and Undo.

From `apps/android`, run `./gradlew :app:connectedIsolatedAndroidTest` for the
local capture check. To include three explicit sends to just one of two peers,
first start the loopback receiver from the repository root in a second terminal.

```sh
UNISYNC_ANDROID_TEST_PORT=35627 cargo test --locked -p unisync-core --test clipboard_download receive_emulator_scroll_capture -- --ignored --exact
```

While the receiver is waiting, run the Android test with the same port.

```sh
./gradlew :app:connectedIsolatedAndroidTest -Pandroid.testInstrumentationRunnerArguments.receiverPort=35627
```

The emulator reaches the host through its special loopback alias. The receiver
uses temporary Mac and Windows profiles. The phone connects directly to each
profile and checks that both are online before each send. It sends the scrolling
image twice, then selects it together with the restored image. The receiver
verifies the file extensions and compares all four saved files with the original
SHA-256 hashes, including after the last write. The unselected peer has automatic
acceptance enabled and must have no offers, files or new history entries.

This exercises the Android MediaStore and transfer paths. Samsung's scrolling
toolbar and a real phone-to-Mac network still require hardware checks.

## Project layout

```
ui/theme/       UniSyncTheme (M3 ColorScheme + UniSyncExtendedColors), UniSyncPrefs, type, shapes, spacing
                UniSyncPalette.kt is GENERATED from tokens.json:  node apps/android/tools/generate-palette.mjs
ui/components/  UniSyncMark (Linked Clipboards), chips/pills/badges, ClipCards (7 types), ClipDetailSheet,
                PIN + QR widgets, filter chips, settings parts, capture-layer card, UniSyncIcons
ui/screens/     Onboarding, Clipboard, Circle (+ PairingCards), Capture, Settings
ui/state/       clip classification/formatting, ClipActions, PendingDeletes (60 s undo), capture-layer status, E2EE chip model
ime/            UniSyncImeService (View-based, themed from UniSyncPrefs) + ImeViews
```

## Static audit (no JDK / Android SDK needed)

```
node apps/android/tools/static-audit.mjs
```

Checks XML well-formedness, resource + manifest references, token hex parity with `design/tokens.json`,
Kotlin delimiter balance (incl. string templates and nested comments), package/path match, imports,
duplicate top-level declarations, `UniSyncBridge` call signatures and unimported symbol usage.
