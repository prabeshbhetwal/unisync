# UniSync Design System — "Encrypted Precision" v2.0

> **Status:** v2.0 · unified source of truth for every UniSync surface (Desktop · Android · iOS · Extension · Web)
> **Interactive reference prototype:** [`design/concepts/fusion-1-2-5-7/visual-directions/07-unisync-inline-stream.html`](design/concepts/fusion-1-2-5-7/visual-directions/07-unisync-inline-stream.html)
> **Machine-readable tokens:** [`design/tokens.json`](design/tokens.json) (every color, translucent receipt token, size, radius, type style and duration below is defined there; **never hard-code a value that has a token**)
> **Brand mark:** [`assets/icon.svg`](assets/icon.svg) (full color) · [`assets/icon-tray.svg`](assets/icon-tray.svg) (monochrome tray / menu-bar template)
> **License:** GPL-3.0-or-later. All visuals, layouts, interactions, and tokens are 100 % original to UniSync.

| Team | Owns | Implements sections |
|---|---|---|
| **Desktop** | `apps/desktop` (Tauri 2 · React · TS · Tailwind) — macOS, Windows, Linux | 1–8, **9**, 13–15 |
| **Android** | `apps/android` (Kotlin · Jetpack Compose · Material 3) | 1–8, **10**, 13–15 |
| **iOS** | `apps/ios` (SwiftUI · Apple HIG) | 1–8, **11**, 13–15 |
| **Extension + Web** | `apps/extension` (MV3) + `apps/web` (new zero-install companion) | 1–8, **12**, 13–15 |

---

## 1. Design Philosophy

### 1.1 "Encrypted Precision"
UniSync should feel like a precision instrument that happens to be invisible most of the day: **calm, razor-sharp, zero clutter, native to every OS** — and *unmistakably* private. The user must always be able to answer two questions at a glance: **"Where is my clipboard going?"** and **"Is it encrypted?"** (Answer to the second is always *yes* — we just make that legible, never noisy.)

### 1.2 Seven principles

1. **Silent by default, instant on demand.** The app lives in the tray/menu bar; the quick picker opens in < 100 ms, never steals focus (non-activating), and gets out of the way after paste.
2. **Content is the interface.** Cards show the *actual* thing (sharp image thumbnails, live color swatches, syntax-colored code, real domains) rather than generic icons and labels.
3. **One accent, used sparingly.** The user's accent marks *focus, selection and the primary action* — nothing else. Status always uses fixed semantic colors so meaning never changes with personalization.
4. **Hairlines, not boxes.** Hierarchy comes from layered surfaces + 1 px hairline borders + type weight. No heavy shadows in dark mode, no muddy grays, no gradients inside the UI chrome (the brand gradient lives only in the mark and onboarding hero).
5. **Encryption is a fact, stated plainly.** A single persistent status chip — `Local only` or `E2EE · N online` — replaces padlock confetti. We never show an "unencrypted" state because none exists.
6. **Every action is reversible or confirmed.** Deletes/cuts have a 60 s undo; revocation and backup import ask once, clearly.
7. **Keyboard first, pointer friendly, touch native.** Every desktop/extension/web flow is fully keyboard-operable; every mobile target is ≥ 44 pt (iOS) / 48 dp (Android).

### 1.3 Core UniSync Ergonomic Pillars

| Pillar | UniSync design & treatment |
|---|---|
| **Zero-Eye-Travel Inline Stream** | Default desktop & web workspace uses ONE serene focal column (plus optional collapsible Fleet Rail): hovering or focusing a row reveals its primary smart verb right at the cursor; clicking or pressing `Space` smoothly expands a recessed inline accordion dropdown (`grid-template-rows: 0fr → 1fr`, 220 ms `ease-out`) directly underneath that item — eliminating horizontal right-pane gaze fatigue. |
| **3 Seamless Desktop Surfaces** | Single unified chrome switches smoothly across **Workspace** (Zero-Eye-Travel Inline Stream), **Shelf** (Paste-style translucent bottom Edge Shelf with tactile cards & pinboards), and **Beam** (Blip-style circular peer avatars + Dropover fanned file stack + automatic Offline Wake Queue). |
| **12 px Translucent Circular Delivery Receipts** | Backed by real QUIC `replica_ack` (`acked_peer_ids`) and `clipboard_download_policy`: every item displays one quiet `12 × 12 px` circular badge (`24 px` invisible hit target) — hollow ring + `✓` (local only), hairline ring + `✓✓` (online peers acked, sleeping queued), dashed muted amber ring + `↓` (metadata synced, held above size limit), and **translucent tinted Cobalt glass (`18 %` dark / `12 %` light) + soft cobalt `✓✓`** (100 % of Circle acked). Clicking opens the per-device breakdown popover. |
| **Dynamic Content-Aware Actions** | Primary verbs and inline action chips morph dynamically per detected type (never just generic Copy/Download): Files > limit (`Download 14.2 MB`, `Keep Offline`, `All Online`, `Raise Limit`), OTP (`Auto-Fill & Burn`, `Copy Only`, `Dismiss`), Color (`HEX`, `OKLCH`, `RGB`, `CSS Var` + WCAG contrast), Image (`Extract Text (OCR)`, `Paste PNG`, `Copy WebP`, `Beam`), Code (`Paste`, `Plain Text`, `Markdown Fence`, `Plugin`), URL (`Copy Clean URL (strip ?utm=)`, `Open`, `Handoff`), JWT/JSON/Email (`Decode Locally`, `Prettify`, `mailto:`). |
| **Intent-Driven Smart Views (Smart Lenses)** | Organize history by user intent — `Live Stream`, `Codes (OTP)`, `Notes & Docs`, `Web & Contacts`, `Dev & Design`, `Media`, and `Files` — while keeping 100 % lossless multi-representation clipboard fidelity (`Text`, `Url`, `Html`, `Rtf`, `Image`, `File`, `Color`) intact under the hood. |
| **Actionable Smart Cards (Data Detectors)** | Local, zero-network detectors surface immediate actions on cards: one-tap OTP copy/consume, `mailto:` emails, `tel:` phones, parcel tracking links, local JWT payload/expiry inspection, UUID & JSON summaries, and HEX/OKLCH/WCAG color swatches (§7). |
| **Ephemeral Cross-Device OTP Sync** | Dedicated countdown-ring OTP cards for verification codes from SMS, notifications, shortcuts, clipboard, or opt-in local IMAP (`BODY.PEEK`). Never stores or transmits message bodies; deduplicates across sources, auto-expires on TTL, and supports optional burn-after-paste & cross-device consume/dismiss. |
| **Multi-select sequential paste** | Numbered order badges, `Enter` pastes in order at 1 s intervals (§8.3). |
| **Cut / remove with 60 s undo** | Instant removal, undo toast + "Recently removed" countdown chip (§8.4). |
| **Drag-out into other apps** | Drag any card (or multi-selection) straight into Finder/Explorer/editors (§8.5). |
| **Source-app attribution** | App icon + name on every card meta row, per-app exclusion from the card menu. |
| **Lazy file badges** | `Cached` vs `Lazy` pill; lazy files stream on demand only when pasted/opened (§7.7). |
| **Flexible quick picker** | Default non-activating compact popover plus optional full-width Bottom Strip mode (§9.5). |
| **Personalization & themes** | `System / Light / Dark` themes + 6 curated, contrast-verified accents switching live with zero reload (§3.6). |
| **Remote arrival toasts & Capture now** | Instant "From Dev-Laptop · Image" arrival toast with one-tap Paste (§8.6) and `Capture now` ⚡ on every platform (§8.7). |
| **Zero-install Web companion** | `apps/web` syncing encrypted envelopes over the user's own zero-knowledge Tier 4 relay (§12.2). |

Build exclusively from this specification and [`design/tokens.json`](design/tokens.json).

---

## 2. Brand

### 2.1 The mark — "Linked Clipboards"
Two interlocking clipboard cards (two devices in one **Signed Device Circle**) with a keyhole exactly in their shared overlap (the end-to-end key only circle members hold), on a **teal → indigo squircle**.

| Asset | Use |
|---|---|
| [`assets/icon.svg`](assets/icon.svg) | App icon source (512 grid). Generate `apps/*/icons`, `.icns`, `.ico`, Android adaptive icon, iOS AppIcon from it. Verified legible at 16 px. |
| [`assets/icon-tray.svg`](assets/icon-tray.svg) | Monochrome `#000` template. macOS: load as `NSImage` template (auto-tints). Windows/Linux trays: recolor to `text.primary` of the OS theme. Android notification small icon & Quick Tile: same silhouette, white. |

- **Gradient:** `brand.gradient` = `#14B8A6` → `#1C8FB8` → `#4F46E5` at 135°. Used **only** in the mark, the onboarding hero glyph and the web landing header. Never as a button or card fill.
- **Clear space:** ≥ 25 % of the mark's width on all sides. **Minimum size:** 16 px (full color), 12 px (tray template).
- **Android adaptive icon:** foreground = emblem (white strokes + keyhole) inside the 66 dp safe zone; background = gradient layer; monochrome layer = tray template.
- **Wordmark:** "UniSync" set in the platform sans at `semibold`, tracking −0.01 em, `text.primary`. No custom logotype.

---

## 3. Color System

All values: [`design/tokens.json`](design/tokens.json) → `color.dark`, `color.light`, `accent.palettes`. Every text/foreground token below is **verified ≥ 4.5 : 1** against every surface it may sit on (primary ≥ 7 : 1), and every `onSolid` against its `solid` and `solidHover`.

### 3.1 Theme model
- `theme ∈ { system (default), light, dark }`, `accent ∈ { indigo (default), teal, sky, violet, emerald, amber }`.
- Persisted per device (and synced as a preference later). Switching is instant and animated with a 180 ms cross-fade (respect reduced motion).
- Android: **dynamic color (Material You) is off** — parity of accents across devices matters more. iOS: honor `colorScheme`; the accent drives `.tint`.

### 3.2 Surfaces — obsidian monochrome & alabaster paper

| Token (`color.<mode>.surface.*`) | Dark — obsidian monochrome | Light — alabaster paper | Used for |
|---|---|---|---|
| `sunken` | `#090B0E` | `#ECEFF4` | Inset wells: search field, code blocks bg, PIN boxes |
| `canvas` | `#0B0D12` | `#F5F7FA` | Window / screen background, center stream background |
| `base` | `#0F1115` | `#FAFBFD` | Fleet/nav rail, chrome bars, sheets |
| `recess` | `#13161D` | `#F3F5F9` | Expanded inline accordion dropdown drawer inside focused row |
| `raised` | `#151820` | `#FFFFFF` | Cards, shelf tiles, settings groups (**e1**) |
| `overlay` | `#1C2029` | `#EEF1F6` | Hovered rows, segmented-control track, hairline glass buttons (**e2**) |
| `floating` | `#222733` | `#FFFFFF` | Popovers, receipt breakdown, menus, toasts, dialogs, Edge Shelf (**e3/e4**) |

Native OS material overlays adapt automatically: **Windows 11** uses translucent Mica Alt + `3 px` vertical Fluent selection indicator; **Linux** uses crisp flat Libadwaita matte with zero blur; **macOS 26 / iOS** uses translucent Liquid Glass materials (`blur(42px) saturate(185%)` / `.regularMaterial`) with `.continuous` radii.

### 3.2b Translucent Circular Delivery Receipts (`color.<mode>.receipt.*`)

Never use loud opaque neon dots or heavy drop shadows on list rows. Every clip row displays a single whisper-subtle **`12 × 12 px` circular receipt mark** (`24 × 24 px` invisible hit area) right beside its tabular timestamp:

| State | Visual geometry | Dark (`bg` / `ring` / `ink`) | Light (`bg` / `ring` / `ink`) | Meaning (`replica_ack` + download policy) |
|---|---|---|---|---|
| `local` | Hollow circle + single `✓` | transparent / `#9EA7B733` / `#9EA7B78F` | transparent / `#0F172A26` / `#47556994` | Saved locally on this device only |
| `online` | Hairline ring + double `✓✓` | transparent / `#9EA7B75C` / `#C4CCDAC7` | transparent / `#0F172A47` / `#334155C7` | Delivered to all online peers; sleeping devices queued |
| `limit` | Dashed muted amber ring + `↓` | `#E59A2414` / `#E59A2466` / `#F0B34CD6` | `#B453090F` / `#B4530957` / `#B45309CC` | Metadata synced; payload exceeds auto-sync limit (inline Download / Keep Offline / Raise Limit) |
| `all` | **Translucent tinted Cobalt glass + `✓✓`** | `#3B82F62E` / `#60A5FA5C` / `#93C5FDF0` | `#2563EB1F` / `#2563EB4D` / `#1D4ED8E0` | **100 % of Circle devices confirmed receipt** (`replica_ack` count = Circle size) |

Clicking any circular receipt badge opens the progressive-disclosure per-device receipt popover listing every Circle peer's status (`Cached · 1.1 ms`, `Sleeping · Queued`, `Lazy (> limit)`, or `Origin`).

### 3.3 Text & borders

| Token | Dark | Light | Rule |
|---|---|---|---|
| `text.primary` | `#F4F6FA` | `#11141A` | Content, titles |
| `text.secondary` | `#A4ADBD` | `#525B6A` | Meta, descriptions, inactive nav |
| `text.tertiary` | `#959FB2` | `#576170` | Timestamps, placeholders, captions (verified ≥ 4.96 : 1 AA) |
| `text.disabled` | `#4E5666` | `#A5ADB9` | Disabled only (exempt from contrast) |
| `text.inverse` | `#0B0D12` | `#FFFFFF` | Text on inverted chips |
| `border.subtle` | `#1E222B` | `#E6E9F0` | Row/card hairlines, dividers |
| `border.default` | `#2A303C` | `#D6DCE6` | Inputs, hairline glass controls, popovers |
| `border.strong` | `#3A4252` | `#BCC5D3` | Hover on inputs, dialogs, drag targets |

**Hairline rule:** borders are exactly 1 px (desktop/web: `1px`, Android: `1.dp`, iOS: `1 / displayScale` = 0.5 pt on Retina for separators, 1 pt for card strokes).

### 3.4 Semantic status (fixed — never follow the accent)

| Token `status.*` | Dark `fg` / `solid` / `onSolid` | Light `fg` / `solid` / `onSolid` | Meaning |
|---|---|---|---|
| `success` | `#3DD69C` / `#1FAF76` / `#03231A` | `#0D7A4F` / `#0E8656` / `#FFFFFF` | Connected, cached, completed |
| `warning` | `#F7C25A` / `#E9A23B` / `#2B1A02` | `#9A5300` / `#A65E00` / `#FFFFFF` | Capture paused, needs permission, relay pending |
| `danger` | `#FF8585` / `#CF3B41` / `#FFFFFF` | `#C42B31` / `#D13A3F` / `#FFFFFF` | Destructive actions, revoked, failures |
| `info` | `#6BC0FA` / `#2F9BE8` / `#03192A` | `#0A66A8` / `#0B72BC` / `#FFFFFF` | Syncing, lazy transfer, tips |

Status is **never color-only**: always glyph + label (e.g. `● LAN`, `⤓ Lazy`).

### 3.5 E2EE status chip, transport tiers, content types

**E2EE chip** (`color.<mode>.e2ee.*`, each has `fg`, `bg`, `border`):

| State | Label (exact copy) | Style | Glyph |
|---|---|---|---|
| No paired peers | `Local only` | `localOnly` | `lock` |
| Paired, ≥ 1 peer connected | `E2EE · 2 online` | `online` | `shield-check` |
| Actively transferring (min display 1.2 s) | `E2EE · syncing` | `syncing` | `refresh` (rotating; static under reduced motion) |
| Paired, 0 online, no relay | `E2EE · 0 online` | `localOnly` | `shield` |
| Paired, 0 online, relay configured | `E2EE · via relay` | `syncing` | `cloud-lock` |
| Capture paused (separate adjacent pill) | `Paused` | `attention` | `pause` |

Tooltip / accessibility label always expands: *"End-to-end encrypted. 2 of 3 devices online: Dev-Laptop (LAN), Pixel 9 (P2P)."*

**Transport tier badges** (`color.<mode>.transport.*`, rendered as `micro` text + 6 px dot on `surface.overlay`):

| `TransportTier` | Label | Dark | Light |
|---|---|---|---|
| `Lan` | `LAN` | `#3DD69C` | `#0D7A4F` |
| `MeshVpn` | `Tailscale` / `WireGuard` / `ZeroTier` | `#6BC0FA` | `#0A66A8` |
| `P2pIroh` | `P2P` | `#B49CFF` | `#6A3FD0` |
| `OfflineRelay` | `Relay` | `#F7C25A` | `#9A5300` |
| `null` | `Offline` | `#9099AA` | `#5D626E` |

**Content-type glyph tints** (`color.<mode>.contentType.*`, icons only, ≥ 3 : 1): text `#A8B0BF`/`#4B505B`, code `#5CD3E8`/`#0A6F80`, url `#6BC0FA`/`#0A66A8`, html & rtf `#A9ACFF`/`#4743C9`, image `#F28DCB`/`#B12F82`, file `#F2B33D`/`#9A5300`, color `#F79AB0`/`#B4335A`.

**Code syntax** (`color.<mode>.code.*`): bg `#0D1016`/`#F7F6F2`, fg, comment, keyword, string, number, function, punctuation — use these 8 roles only (map highlighter scopes onto them).

### 3.6 Six user-selectable accents

Each palette (`accent.palettes.<name>.<mode>`) provides: `solid`, `solidHover`, `solidPressed`, `onSolid`, `fg` (accent text/icons on surfaces), `subtle` / `subtleHover` (pre-composited tint on `raised`), `subtleOnCanvas`, `border` (pre-composited), `ring` (focus ring, translucent), `glow` (dark-only luminous halo).

| Accent | Dark `solid` · `onSolid` · `fg` · `subtle` · `border` | Light `solid` · `onSolid` · `fg` · `subtle` · `border` |
|---|---|---|
| **Cobalt** (`indigo` key, default) | `#245EE2` · `#FFFFFF` · `#8BB8FF` · `#172238` · `#26467F` | `#1B56D6` · `#FFFFFF` · `#1B56D6` · `#EBF2FF` · `#A8C5F8` |
| **teal** | `#2CC5B4` · `#04211D` · `#5EE3D2` · `#193237` · `#1F6260` | `#0E7C72` · `#FFFFFF` · `#0C7067` · `#E9F3F2` · `#A3CDC9` |
| **sky** | `#3BB4F5` · `#03192A` · `#82D2FC` · `#1B3040` · `#265B7B` | `#0A6DAA` · `#FFFFFF` · `#0863A0` · `#E9F2F7` · `#A2C8DF` |
| **violet** | `#7F55EE` · `#FFFFFF` · `#C2A8FF` · `#25223F` · `#423378` | `#7438E6` · `#FFFFFF` · `#6A2FD8` · `#F2EDFD` · `#CAB3F6` |
| **emerald** | `#22C384` · `#03231A` · `#63E3AE` · `#183231` · `#1B614C` | `#0B7A55` · `#FFFFFF` · `#0A704F` · `#E9F3F0` · `#A2CCBE` |
| **amber** | `#F2B33D` · `#2B1A02` · `#F8CC6B` · `#352F27` · `#725A2E` | `#B45A06` · `#FFFFFF` · `#9A4B04` · `#F8F0E9` · `#E3C0A0` |

> Hover/pressed values are **tokens, not math**: dark teal/sky/emerald/amber lighten on hover, dark indigo/violet deepen on hover so white `onSolid` keeps ≥ 4.5 : 1. Always read `solidHover` / `solidPressed`.

**What the accent may color:** primary buttons, focused/selected card ring + `subtle` fill, active nav item indicator, toggles (on), sliders, checkboxes, text selection, focus rings, links, progress bars, multi-select order badges, the active filter chip.
**What it must never color:** status chips, transport badges, content-type glyphs, destructive actions, body text, large surfaces/backgrounds.
**Accent picker UI:** 6 circular 28 px swatches (`solid` of current mode) with 2 px `ring` + check glyph on the selected one; label beneath in `caption`. Live-previews the whole app instantly.

### 3.7 Focus
Focus ring = 2 px `accent.ring` outside a 2 px `focusRingOffset` gap (`#0B0D12` dark, `#FFFFFF` light). Visible only for keyboard focus (`:focus-visible`). Selected-by-keyboard feed items additionally get `accent.border` + `accent.subtle`.

---

## 4. Typography

Families (`typography.family`): **Sans** — SF Pro (macOS/iOS), Segoe UI Variable (Windows), bundled Inter (Linux / Web / Extension, OFL-1.1), Roboto Flex/system (Android). **Mono** — SF Mono, Cascadia Mono, bundled JetBrains Mono (OFL-1.1). Enable tabular numbers (`tnum`) for timestamps, sizes, PINs, countdowns.

| Style | Size / line (px·dp·pt) | Weight | Tracking | Use | Android M3 | iOS Dynamic Type |
|---|---|---|---|---|---|---|
| `micro` | 10 / 14 | 600, UPPERCASE | +0.04 em | Pills, kbd hints, tier badges | labelSmall | `.caption2` |
| `caption` | 11 / 16 | 500 | +0.01 | Timestamps, source app, metadata | labelSmall | `.caption` |
| `footnote` | 12 / 16 | 400 | 0 | Helper text, secondary rows | bodySmall | `.footnote` |
| `body` | 13 / 20 | 400 | −0.003 | Desktop & extension body, card preview | bodyMedium (14) | `.subheadline` |
| `bodyLarge` | 15 / 22 | 400 | −0.006 | Mobile body, inspector text | bodyLarge (16) | `.body` |
| `label` | 13 / 18 | 500 | −0.003 | Buttons, nav, inputs | labelLarge (14) | `.subheadline` medium |
| `titleSmall` | 15 / 20 | 600 | −0.01 | Pane headers, card titles | titleSmall | `.headline` |
| `title` | 18 / 24 | 600 | −0.014 | Section & sheet titles | titleMedium | `.title3` semibold |
| `titleLarge` | 22 / 28 | 600 | −0.018 | Mobile screen titles, dialogs | titleLarge | `.title2` semibold |
| `display` | 28 / 34 | 700 | −0.022 | Onboarding headline | headlineSmall | `.largeTitle` bold |
| `pin` | 34 / 40 mono | 600 | +0.18 | 6-digit pairing PIN | custom | custom, `.monospacedDigit()` |
| `code` | 12.5 / 19 mono | 400 | 0 | Code cards & detail | custom | `.system(.footnote, design: .monospaced)` |

Rules: desktop base size is 13 px (native density), mobile base is the platform's body (Android 14–16 sp, iOS Dynamic Type — **support all sizes up to AX3**; cards grow in height, never truncate meta to nothing). Max 3 weights on any screen. No italics in chrome.

---

## 5. Spacing, Size, Radius, Elevation, Motion, Icons

**Spacing** (`spacing`, 4-pt grid): `0, 2, 4, 6, 8, 12, 16, 20, 24, 32, 40, 48, 64`. Defaults: card padding 12 · card gap 8 (desktop) / 12 (mobile) · pane padding 16 · section gap 24 · screen padding 16 (mobile).

**Sizes** (`size`): icons 12/14/16/20/24 (desktop chrome uses 16, mobile 24) · controls 28 / 32 / 40 / 48 (mobile) · min hit target 28 desktop & extension, 44 iOS, 48 Android · card thumbnail 56 · strip thumbnail 120 · color swatch 28 (card) / 96 (detail).

**Radius** (`radius`): `xs 4 · sm 6 · md 8 · lg 12 · xl 16 · 2xl 20 · 3xl 28 · full`. Usage: pill → full, kbd → xs, input/button/thumbnail → md, card/popover → lg, dialog → xl, mobile sheets → 3xl top corners. iOS always `.continuous`. Android M3 shapes: extraSmall 4, small 8, medium 12, large 16, extraLarge 28.

**Elevation** (`elevation.levels`):

| Level | Surface | Border | Dark expression | Light expression | Used by |
|---|---|---|---|---|---|
| e0 | canvas | subtle | flat | flat | Feed background |
| e1 | raised | subtle | 1 px top highlight + tiny shadow | 1–2 px soft warm shadow | Cards, settings groups |
| e2 | overlay | default | highlight + 4/12 shadow | 2/6 + 8/20 shadows | Hovered card, chips |
| e3 | floating | default | highlight + 12/32 shadow + 1 px dark rim | 6/16 + 18/40 shadows | Popover, menus, toasts |
| e4 | floating | strong | highlight + 24/64 shadow | 12/28 + 32/72 shadows | Dialogs, quick strip, picker panel |

Exact CSS shadow strings are in tokens. Compose: tonal elevation 0/1/3/6/8 dp. iOS: e3/e4 use `.regularMaterial` + 0.5 pt separator stroke; e1/e2 solid.

**Motion** (`motion` — 120 fps compositor-only: animate ONLY `transform`, `opacity`, `stroke-dashoffset`, and CSS Grid `grid-template-rows` for inline accordion): `fast 120 ms` (hover, press), `normal 180 ms` (selection glide, theme fade), `accordion 220 ms` (inline dropdown expand/collapse), `slow 240 ms` (drawer/shelf), `receiptPop 280 ms` (circular receipt promotion to 100 % Circle), `deliberate 320 ms` (onboarding). Easing: `out cubic-bezier(0.22, 1, 0.36, 1)`, `spring cubic-bezier(0.2, 0.9, 0.25, 1)`, `drawer cubic-bezier(0.32, 0.72, 0, 1)`, `standard cubic-bezier(0.2,0,0,1)`; iOS spring (0.32, 0.86), Android spring (0.85, 500). Zero `transition: all`; theme swaps wrap in a 2-RAF `.theme-switching` guard. Toast lifetime 3.2 s; undo window 60 s; sequential paste interval 1 s. **Reduced motion:** opacity-only 120 ms fades; no rotating sync glyph or spring bounce.

**Icons:** Desktop/Extension/Web → `lucide-react` (1.75 px stroke at 16 px); Android → Material Symbols *Rounded* (weight 400, grade 0, optical size 24); iOS → SF Symbols (`.regular`, hierarchical rendering only for status). Canonical mapping:

| Concept | Lucide | Material Symbols | SF Symbols |
|---|---|---|---|
| Clipboard (history) | `clipboard-list` | `content_paste` | `doc.on.clipboard` |
| Circle (devices) | `circle-dot` / `users-round` | `devices` | `laptopcomputer.and.iphone` |
| Capture now ⚡ | `zap` | `bolt` | `bolt.fill` |
| Settings | `settings` | `settings` | `gearshape` |
| E2EE online | `shield-check` | `verified_user` | `checkmark.shield` |
| Local only | `lock` | `lock` | `lock` |
| Text / Code / Url | `type` / `code-2` / `globe` | `notes` / `code` / `language` | `text.alignleft` / `chevron.left.forwardslash.chevron.right` / `globe` |
| Html·Rtf / Image | `sparkles` / `image` | `format_paint` / `image` | `textformat` / `photo` |
| File / Folder / Color | `file` / `folder` / `palette` | `draft` / `folder` / `palette` | `doc` / `folder` / `paintpalette` |
| Lazy / Cached | `cloud-download` / `hard-drive` | `cloud_download` / `offline_pin` | `icloud.and.arrow.down` / `internaldrive` |
| OCR | `scan-text` | `document_scanner` | `text.viewfinder` |
| Pin / Tag / Delete | `pin` / `tag` / `trash-2` | `keep` / `sell` / `delete` | `pin` / `tag` / `trash` |
| QR / PIN | `qr-code` / `key-round` | `qr_code_2` / `pin` | `qrcode` / `number` |

---

## 6. Shared Components

| Component | Anatomy & spec |
|---|---|
| **E2EE status chip** | Height 24 (desktop) / 32 (mobile), radius full, padding 0 8, label in `caption` 500 (sentence case, tabular digits), 14 px glyph, colors from `e2ee.<state>`. Always visible: desktop nav rail footer + popover header; Android top app bar trailing; iOS navigation bar trailing; extension header; web top bar. Click/tap → Circle screen. |
| **Transport badge** | 6 px dot + `micro` label, height 18, radius full, bg `surface.overlay`, fg `transport.<tier>`. |
| **Pill** | Height 18–20, radius full, padding 0 6, `micro`; variants: neutral (`overlay` / `text.secondary`), accent (`accent.subtle` / `accent.fg`), status (`e2ee.*` style triplets). Kinds: `Cached`, `Lazy`, `Rich`, `HTML`, `RTF`, `PNG`, language name, tag names. |
| **Buttons** | Heights 28 / 32 / 40 (desktop) · 48 (mobile); radius md (mobile: full for primary FAB-like actions on Android per M3, md elsewhere). **Primary** `accent.solid`/`onSolid`; **Secondary** `surface.overlay` + `border.default` / `text.primary`; **Ghost** transparent → `overlay` on hover; **Danger** `status.danger.solid` / `onSolid` (only inside confirm dialogs; elsewhere danger is ghost with `danger.fg`). Max one primary per view. |
| **Search field** | Height 32 (desktop) / 48 (mobile), `surface.sunken`, `border.default` → `accent.border` on focus, leading `search` 16 px, trailing kbd hint `⌘F` / `Ctrl F` or `/`. Placeholder: "Search clipboard…". Debounce 120 ms, FTS backed. |
| **Smart Lens filter chips** | Single-select intent row: `Live Stream · Codes (OTP) · Notes & Docs · Web & Contacts · Dev & Design · Media · Files` + independent `Pinned` toggle chip (keeping underlying 7-type lossless representations intact). Active chip `accent.subtle` / `accent.fg` / `accent.border`. Horizontal scroll on narrow widths. |
| **Toggle** | Desktop 32×18, mobile native (`Switch` M3 / SwiftUI `Toggle`). On = `accent.solid`. |
| **Kbd hint** | `micro` in `surface.overlay`, radius xs, 1 px `border.default`, min-width 18. Shown on hover/selection only (zero clutter). |
| **Toast** | Floating e3, radius lg, max-width 420, padding 10 12, leading glyph, title `label`, optional body `footnote`, trailing action button (ghost, accent fg) + close. Stack ≤ 3, newest bottom. Desktop: bottom-center of feed; mobile: above bottom nav (Android Snackbar), iOS custom top-banner capsule. |
| **Device row** | 32 px platform avatar (rounded md, `overlay` bg, platform glyph), name `label`, sub `caption` "macOS · last seen 2m", trailing transport badge, overflow menu (Rename, Revoke…). Self row tagged `This device`. |
| **PIN display** | 6 boxes 44×56 (mobile 48×60), `surface.sunken`, radius md, `pin` style, gap 8 with a wider 16 gap after digit 3; expiry ring countdown + "Expires in 1:52" `caption` tabular. |
| **QR card** | White `#FFFFFF` plate always (even in dark mode) with 16 px quiet zone, radius lg, QR modules `#0B0D12`; 200 px desktop / 240 pt mobile; brand mark 36 px centered (error correction `H`). |
| **Empty state** | Centered, 48 px mono line glyph in `text.tertiary`, `titleSmall` headline, `footnote` body, one action. Copy example: "Copy anything — it'll appear here, encrypted." |
| **Skeleton** | `surface.overlay` blocks with 1.2 s shimmer (opacity 0.6→1); none under reduced motion. |

---

## 7. Clip Cards — the 7 Content Types

### 7.1 Shared anatomy (list card)

```
┌─────────────────────────────────────────────────────────────┐
│ [▣ app icon 14] Safari · Dev-Laptop            2m   📌  ⋯   │  meta row (caption, text.tertiary)
│                                                             │
│  Content body — type-specific (§7.2–7.8)                    │  body (body / code / media)
│                                                             │
│ [Rich] [design] [work]                          ⌘1          │  footer: pills + slot hint (hover/selected)
└─────────────────────────────────────────────────────────────┘
```

- Container: `surface.raised`, 1 px `border.subtle`, radius lg, padding 12, gap 8 between cards. Min height 64; max preview height 132 (desktop list).
- **Meta row:** source app icon 14 px (fallback: content-type glyph tinted `contentType.*`) · app name · `·` · origin device name (omit when origin is this device; show `↓` glyph when remote) · right-aligned relative time (tabular) · pin glyph if pinned · overflow `⋯` (hover/selected only).
- **States:**

| State | Visual |
|---|---|
| Default | as above |
| Hover | `surface.overlay`, kbd slot hint fades in, quick actions appear (Paste, Pin, ⋯) |
| Selected (keyboard cursor) | `accent.subtle` fill + 1 px `accent.border` + 2 px left inner bar `accent.solid` |
| Multi-selected | 20 px circular order badge (`accent.solid` / `onSolid`, tabular `micro` number) replacing the app icon; fill `accent.subtleHover` |
| Pinned | `pin` glyph in meta row (`text.secondary`); pinned group headed "Pinned" when sorted first |
| Remote just arrived | 2 s soft `accent.glow` pulse on left edge (dark) / `accent.subtle` flash (light); none under reduced motion |
| Transferring (lazy pull) | 2 px progress bar along card bottom in `status.info.solid`, `Lazy` pill → `↓ 42 %` |
| Pending removal (undo window) | card removed from list immediately (see §8.4) |
| Excluded/sensitive (never stored) | n/a — sensitive content never becomes a card |

- **Accessibility label:** "{Type} from {app} on {device}, {relative time}. {summary}. {Pinned}." e.g. "Image from Safari on Dev-Laptop, 2 minutes ago. 2880 by 1800 PNG."

### 7.2 `Text`
- Body: `body`, `text.primary`, up to **3 lines** (desktop) / 4 (mobile), whitespace collapsed, line-clamp with fade.
- Inspector: full text (`bodyLarge`, selectable), footer stats `1,204 chars · 212 words · 18 lines` (tabular `caption`).
- Actions: **Paste** (`↵`), Copy, Edit (inline editor; save = `edit_text`), Pin, Tag, Remove.

### 7.3 `Code` (auto-classified Text, `is_code_snippet = true`)
- Body: inset block `code.bg`, radius md, padding 8 10, `code` mono, **4 lines**, syntax colored with `code.*` roles; no line numbers in card.
- Language pill top-right of block: lowercase name (`typescript`, `rust`, `bash`), neutral pill, fallback `code`.
- Inspector: full code with line numbers (`text.tertiary`), soft wrap toggle, `n lines · language`. Actions: Paste, Paste as plain (`⇧↵`), Copy, Edit (monospace editor), Pin, Tag.

### 7.4 `Url`
- Body line 1: **domain badge** — favicon 16 (only if opt-in previews are on, otherwise `globe` in `contentType.url`) + registrable domain in `label` (`github.com`).
- Body line 2: full URL in `footnote` `text.secondary`, single line, **middle truncation** (`github.com/prabeshbhetwal/…/DESIGN.md`).
- Optional line 3 (previews on): page title `body`.
- Trailing **Open** icon button (`external-link`, 28 px, ghost) — opens in default browser; never auto-opens.
- Privacy copy in inspector when previews off: "Link previews are off — UniSync never contacts sites unless you enable previews."

### 7.5 `Html` / `Rtf`
- Body: sanitized rich excerpt rendered as plain text with preserved emphasis (bold/italic/links underlined) — **never** load remote images, fonts, scripts or styles. 3 lines.
- Pills: `Rich` (accent variant) + `HTML` or `RTF` (neutral). If multiple representations exist show `+ Plain` ghost pill.
- Inspector: segmented `Rendered | Source | Plain`. Actions: **Paste (keeps formatting)** `↵`, **Paste as plain** `⇧↵`.

### 7.6 `Image`
- Body: thumbnail **sharp** — rendered from `thumbnail_data_url` at device pixel ratio (request ≥ 2× resolution; `image-rendering: auto`, never upscale beyond source), `object-fit: cover`, radius md, 1 px inner `border.subtle` ring. List card: 56×56 left, metadata right; grid/strip/mobile: full-width 16:10 up to 160 high.
- Metadata: `2880 × 1800 · 1.2 MB · PNG` (`caption`, tabular). OCR state line: `OCR text available` (`scan-text` glyph) when `ocr_text` present.
- **OCR button:** ghost 28 px `scan-text` "Extract text" → spinner → result inline in inspector with Copy text; OCR text is searchable.
- Inspector: image on checkerboard (`overlay`/`raised` 8 px squares) for transparency, zoom-to-fit, actual-size toggle; actions Paste, Copy, Extract text, Save as…, Drag-out handle.

### 7.7 `File` / `Folder`
- Body: kind glyph (file / folder / archive / pdf) tinted `contentType.file` · primary name `label` (middle truncation) · `+ 4 more` when manifest > 1.
- Meta line: `5 items · 48.2 MB` (folders: `Folder · 128 files · 2.4 GB`) tabular.
- **Availability pill (always shown):**
  - `Cached` — `hard-drive` glyph, `e2ee.online` style: bytes are on this device (`blob_cached_locally = true`).
  - `Lazy` — `cloud-download` glyph, `e2ee.syncing` style: "Fetched from {device} when you paste or open" (tooltip). While pulling: `↓ 42 %` + card progress bar. Fails → `danger` pill `Unavailable` + "Origin device offline" helper.
- Inspector: manifest tree (relative paths, sizes, folder disclosure), origin device + transport badge, actions Paste, Reveal in Finder/Explorer (cached only), Save to…, Drag-out.
- Metered networks: lazy items above the threshold show `Lazy · metered` and require an explicit tap.

### 7.8 `Color`
- Body: **live swatch** 28 px radius md with 1 px `border.default` ring and checkerboard under alpha < 1 · HEX in mono `label` (`#4F46E5`) · secondary `oklch(...)` / `rgb(79 70 229)` `caption`.
- Inspector: 96 px swatch, rows `HEX`, `RGB`, `OKLCH`, `HSL`, `Alpha` — each row has a copy chip; WCAG contrast readout vs white/black (`AA ✓` / `AAA ✓`).
- Actions: Paste (original format), Copy as HEX / RGB / OKLCH / HSL.

### 7.9 Actionable Smart Cards & Ephemeral `Codes (OTP)`
- **`Codes (OTP)` card:** Large monospaced tabular verification code (`pin` / `titleLarge` mono, optionally masked when `mask_by_default` is enabled with click-to-reveal), service & domain badge (`GitHub · github.com`), source channel pill (`SMS`, `Email`, `Notification`, `IMAP`, `Shortcut`, `Clipboard`), live expiry countdown ring (`expires_at_ms`), and one-tap **Copy & Consume** / **Dismiss** actions. Consumed codes show a muted `Used` pill; burn-after-paste deletes across the Circle immediately after paste.
- **Data Detector action chips:** Inline subtle action pills rendered from `detected_entities` on any matching card (`mailto:` for emails, `tel:` for phone numbers, carrier lookup for UPS/FedEx/USPS/DHL tracking numbers, local JWT payload/expiry inspector badge, JSON key/item count pill, and UUID copy pill).

---

## 8. Interaction Model (all platforms)

### 8.1 Keyboard map (desktop app, popover, strip, extension, web)

| Key | Action |
|---|---|
| `⌘⇧V` / `Ctrl⇧V` (global, customizable) | Toggle quick picker (popover or strip) |
| `↑ ↓` (strip: `← →`) | Move selection |
| `↵` | Paste selection into the previously focused app (auto-paste); with a multi-selection: sequential paste |
| `⇧↵` | Paste as plain text |
| `⌘1…9` / `Ctrl1…9` | Instant slot paste |
| `Space` | Toggle inspector / Quick Look preview |
| `⌘F` / `Ctrl F` / `/` | Focus search |
| `⌘-click` / `Ctrl-click`, `⇧↑↓` | Add to multi-selection (order = click order) |
| `⌘P` / `Ctrl P` | Pin / unpin |
| `⌘X` / `Ctrl X` | Cut (copy + remove with undo) |
| `⌫` / `Del` | Remove with undo |
| `⌘Z` / `Ctrl Z` | Undo last removal (within 60 s) |
| `⌘E` / `Ctrl E` | Edit text/code/html |
| `⌘,` | Settings |
| `Esc` | Clear search → clear selection → close picker |

### 8.2 Copy → everywhere
Copy on any device ⇒ card appears at the top of every circle member's feed with the remote-arrival treatment, and the OS clipboard is updated automatically (files as lazy offers). No modal, no confirmation.

### 8.3 Multi-select sequential paste
Selecting ≥ 2 items shows a sticky **selection bar** (e3, bottom of feed/picker): `3 selected · Paste in order ↵ · Plain ⇧↵ · Clear Esc`. Order badges show sequence; dragging badges reorders. During paste the bar shows `Pasting 2 of 3…` with a 1 s cadence progress; `Esc` cancels remaining.

### 8.4 Cut / remove with 60 s undo
1. Item disappears immediately (180 ms collapse).
2. Toast: `Removed 3 items` · **Undo** (`⌘Z`) — visible 8 s.
3. After the toast hides, a compact **"Recently removed · 0:52"** chip stays in the feed header (countdown ring, tabular) until 60 s elapse; clicking restores.
4. At 60 s the deletion commits (`delete_item`; synced tombstone unless *Local-only deletes* is on). Pinned items prompt once: "Remove pinned item?".

### 8.5 Drag-out
Press-and-drag any card (desktop/web; iPadOS) → native drag session carrying all representations (files as promises). Ghost = card at 0.85 opacity, scale 0.96, e4, with a count badge for multi-selection. Lazy files show `Fetching…` in the ghost until the drop target requests data. Picker stays open during drag on the strip; popover hides after a successful drop.

### 8.6 Remote arrival toasts & notifications
- In-app toast (window visible): `↓ From Dev-Laptop` / `Image · 2880 × 1800` / **Paste**. Coalesce bursts: `4 items from Pixel 9`.
- OS notification (window hidden) setting: `Off · Files & images only (default) · Everything`. Text content preview truncated to 80 chars and hidden entirely when the OS is locked / "Hide previews" on.

### 8.7 Lightning Paste — `Capture now` ⚡
One action that reads the current OS clipboard into history immediately (useful when capture is paused, on iOS, in the web companion, and on Android without accessibility). Placement: desktop feed header (shown as primary when capture is paused) + tray menu; Android Quick Tile + Capture Hub hero button + persistent notification action; iOS toolbar `PasteButton` (no paste-permission banner); extension header; web "Paste here" zone (`⌘V`).

### 8.8 Circle & pairing (shared flow)
`Add device` → choose **Show QR** (default on mobile scanners) or **Show 6-digit PIN** → other device scans / enters → both show "Verifying…" → success screen `Pixel 9 joined your Circle` with transport badge → (optional) other members show `Approve Pixel 9 added by Dev-Laptop?` toast with **Approve / Deny**. Revocation: device row → `Revoke…` → danger dialog "Pixel 9 will be removed and the circle key rotated. It can no longer read new items." → `Revoke device`.

---

## 9. Desktop — macOS · Windows · Linux (`apps/desktop`)

### 9.1 App window — Zero-Eye-Travel 2-Column Inline Stream + 3 Seamless Surfaces

The v2.0 desktop window eliminates permanent right-sidebar gaze ping-pong by using **ONE calm focal stream** (plus a collapsible left Fleet/Navigation Rail) with three seamless top-chrome surfaces (`Workspace` · `Shelf` · `Beam`):

```
┌──────────────┬───────────────────────────────────────────────────────────────┐
│ ◫ ◎ UniSync  │           [ Workspace | Shelf | Beam ]               —  □  × │
├──────────────┴───────────────────────────────────────────────────────────────┤
│ 🔍 Filter clipboard, code, files…          ⚡ Capture  (◎)(💻)(🖥)(💻)(📱)   │
├──────────────┬───────────────────────────────────────────────────────────────┤
│ FLEET   4/5  │ [ Surface 7 · SAS 719-404 · Verify ]                          │
│ ▌● All     5 │ All · ●Pinned · ●Code · ●Design · Smart Views                 │
│  ● Mac 1.1ms │ ───────────────────────────────────────────────────────────── │
│  ● PC  1.4ms │ Pinned                                                        │
│  ● Lin 1.8ms │  ● #0F62FE · Primary Cobalt  Mac · Figma          now (✓✓) ⌄  │
│  ● iOS 3.4ms │  ⚷ 842 910 · GitHub 2FA     iPhone · SMS          24s (✓✓) ⌄  │
│  ○ S7  sleep │ Today                                                         │
│              │  🖼 hero-dusk-grid.png       Mac · Preview         3m (✓✓) ⌄  │
│              │  <> transport.rs             Linux · Zed           8m (✓✓) ⌄  │
│              │ ▌📄 release-notes-v2.4.pdf   PC · Explorer        19m (↓)  ⌃  │
│              │ │  Metadata synced · Held above 10 MB auto-sync limit         │
│              │ │  [ Download 14.2 MB ] [ Keep Offline ] [ All Online ] [+25] │
│ ┌──────────┐ │ │  4/5 meta · >10 MB                 Direct LAN · 2d94...b71a │
│ │[3] Drop  │ │  🔗 linear.app/changelog    iPhone · Safari       42m (✓)  ⌄  │
│ └──────────┘ │                                                               │
├──────────────┴───────────────────────────────────────────────────────────────┤
│ ● Direct LAN · Limit 10 MB · Click row to expand    Download 14.2 MB ↵  ⌘K   │
└──────────────────────────────────────────────────────────────────────────────┘
  rail 180 (collapsible)          single focal inline stream (full width)
```

- **Zero-Eye-Travel Row Behavior:**
  1. **Collapsed at rest:** Full unobstructed title + muted source (`Device · App`) + right-aligned tabular timestamp + **`12 px` translucent circular receipt mark** + quiet disclosure chevron (`⌄`).
  2. **Hover or keyboard focus (`↑`/`↓`):** Surfaces a single hairline-glass quick-action pill right at the cursor (`Copy HEX`, `Fill & Burn`, `Extract OCR`, `Paste Rust`, `Download`, `Clean URL`) — completing 90 % of daily clipboard actions in 1 click or `Enter` with zero eye shift.
  3. **Inline Accordion Dropdown (Click row or `Space`):** Smoothly expands (`grid-template-rows: 0fr → 1fr`, 220 ms) directly underneath that exact item (hiding the duplicate row quick-action pill while open) to show rich type-specific preview, contextual action chips, and single-line clickable `Metadata & Receipts`.
- **Scalable Fleet Rail (4 → 32+ devices):** Shows live peers (`5 px` status dot + latency) + Drop Stage quick-launch card + `Device Circle` / `Settings` footer (`RailFooter`); auto-surfaces inline fleet search input and `+N` slide-over drawer when peer count > 5.
- **3 Integrated Surfaces in Unified Chrome:**
  - **`Workspace` (default):** Zero-Eye-Travel Inline Stream + Smart Views + inline `SAS` verification banners + multi-select sequential paste + 60 s undo.
  - **`Shelf` (Edge Shelf / Bottom Strip):** Translucent bottom dock with horizontal visual artifact cards, pinboard tabs (`All · Pinned · Code · Design`), `12 px` circular receipt badges, and per-card dynamic split action pills.
  - **`Beam` (Ambient Drop & File Transfers):** 5 tactile circular peer avatars with sweep transfer arcs, Dropover fanned multi-file drop stack, plain-English action sheet (`Send Clipboard`, `Send Files`, `Capture & Beam`, `Handoff Tab`), and automatic Offline Wake Queue for sleeping devices.
- **Optional Deep Inspector / Quick Look:** Heavy workflows (full-screen image zoom, multi-file manifest tree, long-document text editing) still open cleanly in a modal or slide-over sheet (`Esc` to close) without burdening the default stream with a permanent right column.

**Responsive behavior** (`layout.desktop.breakpoints`):

| Width | Layout |
|---|---|
| ≥ 720 (standard/expanded) | Collapsible Fleet/Nav Rail (`180 px` or collapsed `56 px` via `⌘\`) + full-width Single-Stream Inline Accordion |
| < 720 (compact) | Rail collapses into a compact top segmented switcher + full-width Inline Stream with single-column touch-friendly accordions |

Window min 380 × 480, default 1040 × 720, centered on first launch; close → hide to tray (first time shows a one-time toast "UniSync keeps syncing from the menu bar/tray").

### 9.2 Quick picker — compact popover (default)
Non-activating panel (NSPanel `.nonactivatingPanel` / `WS_EX_NOACTIVATE`) 400 × ≤ 560, e4, radius lg (macOS: `.popover` material behind `floating` at 92 % opacity), anchored near the cursor (or tray). Contents: search (auto-focused), filter chips (scrollable), list of compact cards (single-line previews, 48–64 px tall, slot hints `⌘1…9`), footer hint bar `↵ Paste · ⇧↵ Plain · Space Preview · Esc Close` in `micro`. Inspector appears as a flyout to the side on `Space`.

### 9.3 Tray / menu-bar menu
Tray template icon (§2). Menu: E2EE status line (disabled item) · `Open UniSync` · `Quick Picker ⌘⇧V` · `Capture now` · `Pause capture` / `Resume capture` · separator · last 5 items (single-line, click = copy) · separator · `Add device…` · `Settings…` · `Quit UniSync`.

### 9.4 Toasts & arrival
Bottom-center over the feed; when the main window is hidden, use OS notifications per §8.6. Undo toast and "Recently removed" chip per §8.4.

### 9.5 Bottom Strip mode (optional, Settings → Quick picker layout)
Full-width non-activating strip on the active display, height 236, `floating` + e4, top radius xl, 24 px side insets. Header row (40): search, filter chips, E2EE chip, close. Body: horizontal scroller of **200 × 176 cards** (gap 12) — media-forward variants (image fills, swatch fills, code block, domain badge large). `← →` navigation, `↵` paste, multi-select with order badges, drag-out supported. Slide-up 240 ms decelerate.

### 9.6 First-Run Setup (3 steps, centered 520 px card on `canvas`, brand gradient hero glyph)
1. **Welcome** — mark 64 px, `display` "Your clipboard, everywhere. Encrypted." + 3 trust bullets (encrypted at rest, sensitive items skipped, unpaired devices can't connect). Primary `Get started`.
2. **This device** — device name input (prefilled), toggles: *Automatic clipboard capture* (on), *Launch at login* (off), theme + accent picker (live preview), global hotkey recorder.
3. **Connect** — two equal cards: `Pair a device` (opens Circle → Add device) / `Start locally only` (chip will read `Local only`). Step dots + Back. Capture stays paused until setup completes. Backend: `complete_setup(deviceName, enableCapture, autostart)`.

### 9.7 Circle hub
- Header: circle name/short id (`mono caption`), epoch `Epoch 4`, E2EE chip.
- **Your devices** list (device rows §6) — self first, then online by tier, then offline (last seen).
- **Add a device** panel: segmented `QR code | 6-digit PIN`; QR card or PIN display with expiry ring; "Waiting for the other device…" live state; listen address in `mono caption` under a disclosure.
- **Join a circle**: `Scan / paste QR link` input, or `Address + PIN` (6 PIN boxes, auto-advance, paste-fills).
- **Nearby on this network**: discovered peers (mDNS) with `Pair` buttons.
- Pending approvals appear at the top as inline banners (`info`).
- Backend: `start_pairing_acceptor(mode)`, `pair_with_pin`, `pair_with_qr_uri`, `get_discovered_peers`, `revoke_device`.

### 9.8 Settings (IA — grouped lists on `raised`, left sub-nav at ≥ 720)
| Group | Items |
|---|---|
| **General** | Device name · Launch at login · Global hotkey · Quick picker layout (`Compact popover` / `Bottom strip`) |
| **Appearance** | Theme (`System / Light / Dark`) · Accent (6 swatches) · Density (`Comfortable` / `Compact`) |
| **Capture & Privacy** | Automatic capture · Excluded apps (chips + add from running apps) · Skip sensitive/password-manager items (locked on, explanatory) · Link previews (off) · Remote notifications |
| **Sync** | Local-only deletes · Metered network threshold · Offline relay URL + token (Tier 4) with "Relay sees ciphertext and routing metadata only" note · Transport diagnostics (read-only) |
| **Storage** | Retention (7 days media) · Storage cap (2 GB) · Clear unpinned… |
| **Backup** | Encrypted export / import (passphrase strength meter) |
| **About** | Version, license GPL-3.0, source link, check for updates |

### 9.9 Desktop backend contract (existing `api.ts`) & proposed additions
Existing commands the UI must use: `get_status`, `search_items`, `paste_item(itemId, plainTextOnly, autoPaste)`, `paste_sequential`, `delete_item`, `set_pinned`, `set_tags`, `edit_text`, `run_ocr`, `start_pairing_acceptor`, `pair_with_pin`, `pair_with_qr_uri`, `get_discovered_peers`, `revoke_device`, `complete_setup`, `set_capture_enabled`, `set_picker_layout`, `set_local_only_delete`, `set_excluded_apps`, `set_autostart`, `configure_relay`, `export_backup`, `import_backup`, `hide_picker`; events `unisync://changed`, `unisync://picker-shown`.

**Gaps — use these exact names if/when added** (until then implement UI-side as noted):
| Need | Proposed command / event | Interim |
|---|---|---|
| Theme + accent persistence | `get_appearance` / `set_appearance({ theme, accent, density })` | `localStorage["unisync.appearance"]` |
| Lightning Paste | `capture_now()` | hide ⚡ when unavailable |
| Deferred delete with undo | `delete_item` after 60 s UI timer → later `schedule_delete(itemId)` / `cancel_delete(itemId)` (DEFERRED_DELETE task) | UI timer |
| Remote arrival detail | event `unisync://item-arrived { item_id, origin_device_name, primary_type }` | diff `search_items` after `unisync://changed` for `origin_device_id ≠ self` |
| Pairing approvals | event `unisync://approval-requested`, `approve_device(deviceId, approve)` | — |

---

## 10. Android — Material 3 Compose (`apps/android`)

### 10.1 Theme mapping (`UniSyncTheme(theme, accent)`)
| M3 role | Token |
|---|---|
| `primary` / `onPrimary` | `accent.solid` / `accent.onSolid` |
| `primaryContainer` / `onPrimaryContainer` | `accent.subtle` / `accent.fg` |
| `secondaryContainer` (nav indicator) | `accent.subtle` |
| `background`, `surface` | `surface.canvas` |
| `surfaceContainerLowest` / `surfaceContainerLow` / `surfaceContainer` / `surfaceContainerHigh` / `surfaceContainerHighest` | `sunken` / `base` / `raised` / `overlay` / `floating` |
| `onSurface` / `onSurfaceVariant` | `text.primary` / `text.secondary` |
| `outline` / `outlineVariant` | `border.default` / `border.subtle` |
| `error` / `onError` | `status.danger.solid` / `onSolid` |
| `scrim` | `scrim` (reorder to `0xAARRGGBB`!) |
Typography → `typography.platformMap.android_m3`; shapes → `radius.platformMap.android_m3_shapes`. Edge-to-edge, predictive back, themed (monochrome) icon supported.

### 10.2 Navigation — `NavigationBar` (80 dp), 4 destinations
`Clipboard` (`content_paste`) · `Circle` (`devices`) · `Capture Hub` (`bolt`) · `Settings` (`settings`). Top app bar (64 dp, `surface.canvas`, scroll → `base`): title + trailing E2EE chip.

### 10.3 Clipboard screen
`SearchBar` (docked) + horizontally scrolling `FilterChip`s, `LazyColumn` of cards (§7, mobile variants: full-width media, 4-line text), sections Pinned/Today/Earlier, swipe-to-start = Pin, swipe-to-end = Remove (with Snackbar **Undo**, 60 s chip). Tap card → copy to clipboard + Snackbar "Copied"; long-press → multi-select mode (contextual top bar `3 selected · Copy in order · Share · Remove`). Card detail → `ModalBottomSheet` (top radius 28) with §7 inspector content. Extended FAB `⚡ Capture now` (collapses on scroll).

### 10.4 Capture Hub — layered capture status cards
Header summary card: **Capture coverage** `Full` / `Good` / `Basic` (status color + glyph) with one-line explanation. Then one `ElevatedCard` per layer:

| Card | Status pill values | Primary action | What it captures |
|---|---|---|---|
| **Foreground Service** (incoming sync) | `Active` / `Stopped` | Start / Stop | Receives clips and adds attachments to history |
| **Quick Settings Tile** | `Added` / `Not added` | Add tile (`requestAddTileService`) | One-tap "Sync clipboard now" from any app |
| **UniSync Keyboard (IME)** | `Enabled` / `Not enabled` / `Enabled · not default` | Open keyboard settings | Full history + capture inside any text field |
| **Accessibility capture** | `On` / `Off` | Open accessibility settings (with prominent disclosure dialog first) | Opens a brief capture window for supported copy events |

Each card: 40 dp leading glyph in `overlay` circle, `titleSmall`, `bodySmall` description, pill top-right (status triplets), action as `FilledTonalButton`; disabled layers never nag — at most one recommendation highlighted with `accent.border`.

### 10.5 UniSync Keyboard (IME)
- **Clip bar** (44 dp, above keys, `surface.base`, top hairline): brand glyph/E2EE dot · 3 most-recent clip chips (single-line, max 140 dp, type glyph + preview; image chips show 28 dp thumbnail) · `search` · `⌄/⌃` expand.
- **Clip panel** (264 dp replaces keys): filter chips row, 2-column grid of compact cards (radius 12), tap = commit (text via `commitText`, images via `commitContent`), long-press = pin/remove/paste-plain, `⚡ Capture` button, `ABC` returns to keys. Keys themselves follow M3 keyboard conventions (`raised` keys on `base`, 6 dp radius, `label` glyphs). Height respects the system's IME insets.

### 10.6 Circle & onboarding
- Onboarding: 3 pages (`HorizontalPager`): Welcome (mark + gradient hero) → Device name & capture choices → Pair (Scan QR / Enter PIN / Skip — `Local only`). Notification permission requested contextually with rationale.
- Pairing: `Scan QR` → CameraX full-screen scanner with rounded 240 dp reticle (accent corners), torch toggle, "Point at the QR code on your other device"; `Enter PIN` → 6 `OutlinedTextField` boxes (number keyboard, auto-advance, paste-fill); `Show QR/PIN` acceptor same as §6.
- Circle list per §6 device rows; revocation via overflow + danger dialog.

---

## 11. iOS — SwiftUI, Apple HIG (`apps/ios`)

### 11.1 Theme
`UniSyncPalette` (generated from tokens) exposes `Color.us.surface(.raised)`, `.text(.secondary)`, `.accent(.solid)` etc. for both color schemes; apply `.tint(accent.solid)` app-wide. Fonts: Dynamic Type styles per `typography.platformMap.ios_dynamic_type`; `.monospacedDigit()` for time/size/PIN. All corners `.continuous`. Materials only for floating layers (§5).

### 11.2 Structure — native `TabView` (4 tabs, parity with Android)
`Clipboard` (`doc.on.clipboard`) · `Circle` (`laptopcomputer.and.iphone`) · `Capture` (`bolt`) · `Settings` (`gearshape`). Each tab in a `NavigationStack` with large titles; E2EE chip as trailing toolbar item.

### 11.3 Clipboard tab
`.searchable` (always visible), filter chips in a horizontal `ScrollView` under the nav bar, `List` (`.plain`, custom row backgrounds `raised` with 12 pt inset grouping) or adaptive `LazyVGrid` (`GridItem(.adaptive(minimum: 320))`) on iPad / regular width. Cards per §7 (mobile variants). Swipe actions: leading Pin, trailing Remove (+ undo banner). Context menu (`.contextMenu` with preview): Copy, Paste as plain, Pin, Tag, Share, Extract text, Remove. Toolbar: SwiftUI **`PasteButton`** labelled "Capture" (⚡ Lightning Paste without the paste-permission alert). Tap card → copy + haptic `.success` + top capsule toast "Copied".

### 11.4 Detail sheet
`.sheet` with `.presentationDetents([.medium, .large])`, `.presentationDragIndicator(.visible)`, `.presentationCornerRadius(28)`; content = §7 inspector; bottom action bar `Copy` (borderedProminent, accent) + `Share` + `⋯`. iPad: inspector as trailing column in `NavigationSplitView`.

### 11.5 Circle & pairing
QR scanner (`DataScannerViewController` / AVFoundation) full-screen with rounded reticle and "Scan the QR code shown on your Mac or PC"; PIN entry 6 boxes with `.keyboardType(.numberPad)` + `.textContentType(.oneTimeCode)`; acceptor screen shows QR card on white plate + PIN alternative; success screen with haptic.

### 11.6 Keyboard Extension — quick-paste grid
Height ~260 pt. Top bar (36 pt): `globe` next-keyboard (required), filter segmented `Recent · Pinned`, search glyph, `Open UniSync`. Body: **2-column grid** of compact cards (radius 12, 72 pt tall; images as thumbnails, colors as swatches, code mono 2 lines); tap = `textDocumentProxy.insertText`; long-press = paste plain/pin. Uses the App Group encrypted store (requires *Allow Full Access*; when off, show an inline explainer card with the settings deep link instead of an empty grid). Follows system light/dark, accent from shared defaults.

### 11.7 Share Sheet ingress & Capture tab
Share Extension: compact sheet "Send to your Circle" — preview of incoming item(s) (type card), target summary `E2EE · 2 online`, primary `Send`; completes with checkmark animation then dismisses. Capture tab mirrors Android's hub with iOS-relevant layers: `Share Sheet` (always on), `Keyboard` (enabled? + Full Access), `Shortcuts` (Copy from UniSync / Send to UniSync actions), `Widgets` (Lock/Home quick capture), plus the big `PasteButton`.

---

## 12. Browser Extension (MV3) & Web Companion

### 12.1 Extension (`apps/extension`)
- Popup 380 × 560, `canvas`; themes via `prefers-color-scheme` unless overridden; same tokens as desktop (CSS variables §15.1).
- Header (48): mark 20 px + "UniSync" `titleSmall` · E2EE chip or **handoff badge** · settings gear.
- **Native Messaging handoff badge:** when the desktop native host responds, show an `info` banner under the header: `Desktop app is syncing — extension paused` with `Open UniSync` ghost button; header chip reads `Desktop active` (`syncing` style, `monitor` glyph). Toolbar action icon gets no badge in this state (zero clutter); when standalone, badge shows nothing unless capture is paused (amber dot).
- Body: search (auto-focus), filter chips, compact cards (§9.2 popover variant), full keyboard map (§8.1, minus global hotkey), footer hint bar.
- Options page: same Settings IA (subset: Appearance, Capture, Storage, About) rendered at max-width 720.

### 12.2 Web companion (`apps/web`, new) — zero-knowledge Tier 4 relay client
Purpose: view and send circle items from any browser (locked-down work PCs) via the user's **self-hosted** relay; the relay sees only ciphertext plus routing metadata (routing tags, sizes, per-tag sequence numbers and timing).

```
┌──────────────────────────────────────────────────────────────────────┐
│ ◆ UniSync   relay.example.dev           E2EE · via relay   ◐  Lock   │ top bar 56
├──────────────────────────────┬───────────────────────────────────────┤
│ 🔍 Search…                   │  Detail (type inspector §7)            │
│ All Text Links Images Files  │                                        │
│ card                         │                                        │
│ card (selected)              │  [ Copy ]  [ Download ]                │
│ card                         │                                        │
├──────────────────────────────┴───────────────────────────────────────┤
│  ⚡ Paste or drop here to send to your Circle  (⌘V)                   │ composer 72
└──────────────────────────────────────────────────────────────────────┘
  🔒 Zero-knowledge: your relay stores encrypted blobs only. Keys never leave this browser.
```

- **Unlock flow:** landing card (brand gradient hero) → "Link this browser" → shows QR + PIN generated in-browser → approve from any circle device → session key held in memory / non-extractable WebCrypto key; `Session: this tab only` (default) vs `Remember on this browser for 7 days`. Explicit `Lock` in top bar; auto-lock after 15 min idle.
- Layout: ≥ 1024 two-pane (list 420 + detail); < 1024 single list with detail as full-screen route; < 640 compact cards, composer becomes a sticky bottom bar.
- Composer: drop zone (`border.strong` dashed 1 px, `accent.border` when dragging over), paste capture via `navigator.clipboard.read()` behind a user gesture, file picker; shows encryption progress `Encrypting… → Sent · E2EE`.
- Footer trust line always visible in `caption` `text.tertiary`. No analytics, no third-party fonts/CDNs (fonts self-hosted).

---

## 13. Voice & Copy

- Sentence case everywhere; no exclamation marks; "you/your", never "user".
- Glossary: **Circle** (the user's signed set of devices) · **Local only** · **E2EE · N online** · **Cached** / **Lazy** · **Capture now** · **Remove** (not "Delete" in feed; "Delete" only for irreversible storage wipes) · **Revoke** (devices) · **Paste as plain text**.
- Errors say what happened + what to do: "Couldn't reach Pixel 9. The file will download when it's back online."
- Never claim "military-grade"; state the fact: "End-to-end encrypted with keys only your devices hold."

---

## 14. Accessibility (acceptance gates)

1. All text tokens meet WCAG 2.2 AA on every surface (verified for this palette); never place `text.tertiary` on `accent.subtle`.
2. Keyboard: every desktop/extension/web flow operable without a pointer; visible `:focus-visible` ring (§3.7); logical tab order rail → feed → inspector.
3. Screen readers: card labels per §7.1; status chip announces changes politely (`aria-live="polite"` / `AccessibilityNotification.Announcement` / `LiveRegionMode.Polite`) at most once per 5 s.
4. Hit targets per §5; mobile Dynamic Type/font scale up to 200 % without clipping actions.
5. Never color-only meaning (glyph + label); color swatches always have text values.
6. Reduced motion & reduced transparency honored (materials → solid `floating`).
7. RTL mirroring for layouts (not for code, URLs, HEX values, or PINs).

---

## 15. Implementation Guide

### 15.1 Web stacks (Desktop React, Extension, Web) — CSS variables
Generate from `tokens.json` at build time (no runtime fetch). Naming: `--us-<group>-<token>`; theme via `data-theme` and accent via `data-accent` on `<html>`.

```css
:root[data-theme="dark"] {
  --us-surface-canvas: #0B0D12; --us-surface-base: #10131A; --us-surface-raised: #161A23;
  --us-surface-overlay: #1D222D; --us-surface-floating: #252B38; --us-surface-sunken: #08090D;
  --us-text-primary: #ECEFF5; --us-text-secondary: #A8B0BF; --us-text-tertiary: #9099AA;
  --us-border-subtle: #1E232D; --us-border-default: #2A303D; --us-border-strong: #3A4252;
}
:root[data-theme="dark"][data-accent="indigo"] {
  --us-accent-solid: #5F63F2; --us-accent-solid-hover: #5458E8; --us-accent-on-solid: #FFFFFF;
  --us-accent-fg: #A3A6FF; --us-accent-subtle: #202440; --us-accent-border: #35397A; --us-accent-ring: #5F63F28C;
}
/* …repeat for light + all 6 accents (generated) */
```

Tailwind: extend `theme.colors` with `surface.{canvas,base,raised,overlay,floating,sunken}`, `fg.{primary,secondary,tertiary}`, `line.{subtle,default,strong}`, `accent.{solid,hover,on,fg,subtle,border,ring}` → `var(--us-…)`. **Remove raw palette classes** (`zinc-*`, `indigo-*`, `emerald-*` …) from components; only semantic classes. `system` theme: listen to `matchMedia('(prefers-color-scheme: dark)')` and set `data-theme`.

### 15.2 Android
Generate `UniSyncTokens.kt` (object with `Color(0xAARRGGBB)` constants, `Dp`/`TextUnit` scales) from `tokens.json`; build `darkColorScheme()`/`lightColorScheme()` per accent via §10.1; expose `LocalUniSyncColors` for non-M3 roles (status, transport, e2ee, contentType, code).

### 15.3 iOS
Generate `UniSyncTokens.swift` (`enum USColor { static func surface(_:, scheme:) }`, accent palettes, spacing/radius `CGFloat`s). Store selected accent/theme in the App Group `UserDefaults` so the Keyboard & Share extensions match the app.

### 15.4 Per-team definition of done
- [ ] No hard-coded colors/sizes where a token exists; theme (System/Light/Dark) and all 6 accents switch live.
- [ ] E2EE chip present and correct in all states of §3.5.
- [ ] All 7 card types (+ code variant) implemented with the states in §7.1 and inspectors.
- [ ] Undo (60 s), multi-select sequential paste (desktop/extension), drag-out (desktop/web), remote arrival toasts, Capture now.
- [ ] Platform layout per its section (desktop 3-pane responsive + popover + strip; Android 4-tab + Capture Hub + IME; iOS TabView + sheet + keyboard + share; extension handoff badge; web relay companion).
- [ ] Accessibility gates §14 pass; screenshots captured in dark + light with at least two accents.
- [ ] Brand assets regenerated from `assets/icon.svg` / `assets/icon-tray.svg`.
