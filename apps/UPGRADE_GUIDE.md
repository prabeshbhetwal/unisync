# Upgrade tips

Each app keeps one current instruction per feature. Add a row with a stable ID,
the release that introduced the behaviour (`changedIn`, in `major.minor.patch`
form), a title and a short instruction. When a feature changes, replace its
instruction and update `changedIn`. Leave it unchanged for copy edits and bug
fixes. Remove retired features. Keep only actions available on that surface.

| App | Catalogue | First-run gate | Installed version |
| --- | --- | --- | --- |
| Desktop main window | [desktopTips](desktop/src/UpgradeGuide.tsx) | `setup_completed` | `status.app_version` |
| Android main activity | [androidTips](android/app/src/main/java/org/unisync/android/ui/UpgradeGuide.kt) | profile ready and `onboardingDone` | `BuildConfig.VERSION_NAME` |
| iOS main app | [UpgradeGuide.catalog](ios/UniSyncShared/UpgradeGuide.swift) | `onboarding.complete` | `CFBundleShortVersionString` |

First run establishes the installed release as the baseline without showing tips.
Treat completed profiles without a marker as 0.8.0, before any guide entries. On
foreground presentation each app records the highest release covered locally.
A single dismissible guide includes all entries newer than that previous
release through the installed version, even across skipped versions. A rollback
doesn't lower the marker. Update checks and release notes are independent.

For 0.9.0 desktop teaches five changes. Only the attachment limit applies to
mobile. The web companion retains its welcome screen. The extension has no
first-run tour. Neither browser surface has a matching change in this release.
Auxiliary windows, keyboards and share extensions never present the guide.
