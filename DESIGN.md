# UniSync Design System

One set of rules for every UniSync app: desktop, Android, iOS, browser extension and web.

- **Values** live in [`design/tokens.json`](design/tokens.json) (Aether 5.1). If a value has a token, use the token. If this file and the tokens disagree, the tokens win.
- **Logo:** [`assets/icon.svg`](assets/icon.svg) in color, [`assets/icon-tray.svg`](assets/icon-tray.svg) for one-color uses.
- **After changing a token**, regenerate every platform and commit the results:

  ```bash
  node apps/web/scripts/sync-design.mjs        # web and extension
  node apps/android/tools/generate-palette.mjs
  node apps/ios/tools/generate-palette.mjs
  ```

  Desktop reads the tokens at build time. Its short names in `apps/desktop/src/styles.css` are checked against the tokens by `bun test`.

Sections 1 to 6 and 13 to 15 are the shared rules. Sections 7 to 12 describe how each app behaves. Where those older sections name a color, size or screen differently, the shared rules win.

---

## 1. Design Philosophy

UniSync should feel like a precise tool that stays out of the way: calm, sharp and private.

1. **Quiet until needed.** The quick picker opens at once, does not steal focus, and leaves after a paste.
2. **The content is the interface.** Show the real image, color, code or link before any label about it.
3. **One primary action per view.** It uses the person's accent. Everything else is neutral.
4. **Color means something.** Green, amber, red and the space colors are for status only. They never decorate.
5. **Every destructive action can be undone or is confirmed.** On Android, separate Delete from Copy and Share. Use a red label and trash icon, with a solid red button for confirmation.
6. **Say what is true.** Never promise capture, sync or delivery that the platform cannot do.
7. **Works for everyone.** Keyboard, touch, screen readers and large text are part of done.

---

## 2. Brand

The logo is the **linked squares**: two overlapping clipboards with a keyhole where they meet. It is the only UniSync logo, in the app icon, inside the apps, in the extension and on the web. Do not draw another mark or recolor this one.

- Clear space: a quarter of its width on every side. Smallest size: 16 px in color, 12 px in one color.
- The brand gradient appears only inside the logo and on the first setup screen.
- The name is always written UniSync.

---

## 3. Color System

### 3.1 Theme model

`theme` is System (default), Dark or Light, with those three names everywhere. `accent` is one of six. The stored keys stay as they are; people see the plain names.

| Key | `indigo` (default) | `teal` | `sky` | `violet` | `emerald` | `amber` |
|---|---|---|---|---|---|---|
| Name | Blue | Teal | Sky | Violet | Green | Amber |

### 3.2 Surfaces

Use surfaces to show depth: canvas, then base, then raised, then floating. Search fields, code and empty wells use `recess`. A dialog or menu is always opaque enough that nothing behind it can be read. No glow or colored haze behind content.

Android and iOS use the neutral Paper and Graphite surfaces defined in their generators. All other colors are shared.

### 3.3 Text and borders

| Token | Use |
|---|---|
| `text.primary` | Content and titles |
| `text.secondary` | Descriptions and inactive navigation |
| `text.tertiary` | Times, placeholders and captions |
| `text.disabled` | Disabled controls only |
| `border.subtle` | Dividers |
| `border.default` | Cards and fields |
| `border.strong` | The outline of floating surfaces and hovered controls |
| `border.control` | Empty checkboxes, radios and switches, at least 3:1 |
| `highlight` | The light inner edge of a surface, as an inset shadow. Never a border |

**Contrast:** text is at least 4.5:1 on every surface and tint it sits on. Control edges and meaningful icons are at least 3:1. `bun test` in `apps/desktop` checks the tokens.

### 3.4 Status and spaces

Success is green, warning is amber, danger is red, information is cyan. Personal is a green circle, Work a blue square, Team a cyan diamond. Always pair the color with a shape, icon or word. The accent never changes these.

### 3.5 Accent

The accent colors the primary button, the current selection, switches that are on, links, progress and the focus ring. There is one selected style: `accent.subtle` fill with `accent.border`. Never hard-code green for focus or selection.

### 3.6 Focus

Keyboard focus is a 2 px `accent.ring` with a 2 px gap in `focusRingOffset`. A field shows one ring, on the field, not a second one inside it.

---

## 4. Typography

Inter for text and Geist Mono for code on desktop, web and extension. San Francisco on iOS and the system font on Android.

| Style | Size / line | Weight | Use |
|---|---|---|---|
| `micro`, `caption`, `footnote` | 12 / 16 | 500, 600 for badges | Times, badges, help text |
| `body` | 13 / 19 | 400 | Body and lists on desktop, web and extension |
| `label` | 13 / 18 | 500 | Buttons, tabs, fields |
| `bodyLarge` | 14 / 21 | 400 | Reading text |
| `titleSmall` | 15 / 20 | 600 | Card and pane titles |
| `title` | 18 / 24 | 600 | Section titles |
| `titleLarge` | 22 / 28 | 600 | Dialogs and screens |
| `display` | 28 / 34 | 600 | Setup headline |
| `code` | 12 / 18 | 400 | Code, keys and fingerprints |

- Nothing is smaller than 12 px, 12 sp, or iOS `.caption`.
- Three weights: 400, 500 and 600.
- Sentence case. No all-capitals labels and no added letter spacing.
- Monospace only for code, one-time codes, keys and color values. Numbers that change use tabular figures.
- iOS and Android follow the system text size. At the largest sizes text wraps and controls grow; nothing is cut off.

---

## 5. Spacing, Size, Radius, Elevation, Motion, Icons

- **Spacing** follows the token steps. More space between groups than inside them.
- **Corners:** 8 for controls and rows, 12 for cards, 16 for dialogs and floating panels, full for pills. Keycaps use 5. The desktop window shell keeps its own radius.
- **Targets:** at least 24 px with a pointer, 44 pt on iOS and touch web, 48 dp on Android.
- **Elevation:** a border and one soft shadow. No colored glow.
- **Motion:** opacity and transform only, 110 to 300 ms. Overlays opened from the keyboard appear at once. With reduced motion, fade or do nothing.
- **Icons:** Solar on desktop, web and extension; SF Symbols on iOS; Material Rounded on Android. One line weight, filled only when selected. No emoji or typed symbols as icons.

---

## 6. Shared Components

- **Buttons:** primary, secondary, quiet and danger. One primary per view. Danger is solid only in a confirmation.
- **Filters:** All, Codes, Text, Links, Images, Files, Code, Colors, in that order. Pinned is a separate toggle. When there is no room, the last ones move under More, and More shows the chosen one.
- **Clip row:** what it is, then where it came from and when. Hover actions never cover or squeeze the title.
- **Empty state:** one icon, one sentence and the button that fixes it.
- **Dialogs:** focus moves in, stays in, and returns when closed. Escape closes the top one.
- **Messages:** appear above dialogs and viewers, and are announced.
- **Phones:** a floating bar with a name under every icon. Clips, Codes, Transfers and Settings, plus More.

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
On Android, keep Delete at the bottom of clip details. Swiping, TalkBack and selection use the same confirmation. Name the affected devices and the number of clips. Allow skipping the prompt for one unpinned, ordinary clip only. Reset that choice when the deletion scope changes. Pinned clips, multiple clips and manual code deletion always require confirmation. Android removes the clip immediately and offers Undo for 60 seconds in Clips or up to 120 seconds in Quick Shelf.

Desktop removal flow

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

## 13. Voice and Copy

Plain, short and calm. Say what happens, not how it is built. Sentence case. Contractions are fine.

| Say | For | Not |
|---|---|---|
| Devices | Your own linked devices | Circle, peers, fleet, nodes |
| Team | People you share with | Circle |
| Personal, Work | Spaces | Contexts, zones |
| Quick Shelf | The picker along the screen edge | Edge shelf, strip |
| Copied Stack | The panel of recent copies | Popover |
| Paste queue | Pasting several items in order | Stack, FIFO, LIFO |
| Transfers | Sending files between devices | Beam |
| Delete | Removing a clip | Remove, purge, burn |
| Extract text | Reading text in an image | OCR |
| Share once | A one-time send | Ephemeral |
| Open at login | Starting with the computer | Launch on startup, autostart |

- Do not show protocol, storage or cipher names. "End-to-end encrypted" is enough.
- An error says what went wrong and what to do next, without raw system text.
- Name the platform's own things correctly, such as Windows clipboard history only on Windows.
- Setup order: sync my own devices, then create or join a team, then use on this device only.

---

## 14. Accessibility

A change is done when it passes all of these.

1. Text 4.5:1, control edges and icons 3:1, in light and dark.
2. Everything works with a keyboard, in a sensible order, with visible focus.
3. Every control has a name, a role and a state. Hidden screens are hidden from screen readers.
4. Masked codes are never read aloud or put in a label.
5. The largest system text size works without lost text or controls.
6. Reduced motion, reduced transparency and increased contrast are respected.
7. Status never depends on color alone.

---

## 15. Before You Merge

1. Check light and dark, the smallest window or phone, the largest text, a long title, an empty list and an error.
2. Use tokens. New colors, sizes or corners go into the tokens first.
3. Use the words in section 13.
4. Regenerate the platform files if a token changed, and run the tests.
