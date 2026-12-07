# UniSync Android — Encrypted Precision UI

Kotlin · Jetpack Compose · Material 3. Spec: [`DESIGN.md`](../../DESIGN.md) §10, tokens: [`design/tokens.json`](../../design/tokens.json).
Material You dynamic color is intentionally **off** so the 6 accents look identical on every device.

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
