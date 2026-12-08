# Move from the v0.2.0 Android APK

The v0.2.0 GitHub APK used a temporary Android debug certificate. Android requires the same signing certificate to install an update over an existing app. UniSync now exports an encrypted copy of the old profile so you can take it to the new signed APK without losing your clipboard history or Device Circle identity.

## Before installing the new APK

1. Keep v0.2.0 installed and connect your phone to a computer you trust using USB or Wireless Debugging. Use the serial shown by `adb devices`.
2. Run `unisync android-migration export --device SERIAL unisync-android.age` using the new UniSync CLI. Choose a strong passphrase you can retain until the restore is complete. The command stops the old app to make a consistent copy, then authenticates the encrypted archive.
3. Run `unisync android-migration verify unisync-android.age` and enter the same passphrase. Copy the archive to a location on the phone such as Downloads and keep a separate copy on your computer. Keep the passphrase separately. Anyone with both can access the clipboard data and device keys.
4. After verification and after you have downloaded the new signed APK, remove the old UniSync app using Android Settings. Removing the old app clears its local app storage. Keep the encrypted archive so you can retry the restore.

## Restore

Install the signed APK in the same Android user profile. Open UniSync, select **Choose migration backup**, and enter the passphrase to restore. After UniSync opens, check your history and verify that the phone appears as the same device in your Circle. Android may ask you to grant permissions or select your keyboard again.

The archive includes the UniSync engine profile, including its identity, database, and local blobs. Files saved in shared Downloads stay there. Android system permissions and app preferences are set up again on reinstall.

## Release signing

Tagged builds require a persistent Android signing keystore. Keep an offline copy and set these repository Actions secrets before the first signed release:

- `ANDROID_RELEASE_KEYSTORE_BASE64`
- `ANDROID_RELEASE_STORE_PASSWORD`
- `ANDROID_RELEASE_KEY_ALIAS`
- `ANDROID_RELEASE_KEY_PASSWORD`

Use the same key for subsequent releases. The publishing workflow checks the Android signature and rejects the default debug certificate before publishing any platform.
