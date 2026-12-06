# Syncra Deep Dive 2: Web App, Firebase Protocol, Marketing Claims, and Public Ecosystem

**Targets:** `https://app.syncraapp.com` (Angular web app), `https://syncraapp.com` (marketing, guides, legal), Firebase project `starlight-d1ce7`, public iOS/Android listings, public desktop release bucket.  
**Capture date of the web artifacts:** 6 December 2026 (response `date` on `index.headers.txt`: `Sun, 06 Dec 2026 10:15:11 GMT`).  
**App shell `last-modified`:** `Tue, 24 Nov 2026 06:17:01 GMT`.  
**Analysis mode:** Read-only. No Firebase Auth, Firestore, Storage, or Cloud Function calls were sent. No write, no sign-in, no rules probe.  
**Desktop cross-check:** [01-macos-desktop-binary-asar-rea.md](file:///Users/prabeshbhetwal/Desktop/People/Prabesh%20Bhetwal/Development/AI%20Projects/UniSync/research/syncra/01-macos-desktop-binary-asar-rea.md) and the unpacked renderer at `.rea-cache/extracted/syncra-mac/asar-extracted/dist/desktop/browser/` (`main-G3LROKQC.js`, desktop `1.0.67`).

---

## 0. How to read this report

Every statement below is tagged with one of these classes.

| Class | Meaning |
|---|---|
| **(a) REA** | Recorded by REA `6.4.0` in an `ev_*` evidence file. |
| **(b) Static** | Direct reading of the captured files, HTTP headers, DNS, or public pages. Line numbers are prettified JS unless noted. |
| **(c) Inference** | A conclusion that follows from (a) or (b) but is not itself a stored field or a server response. |
| **(d) Unresolved** | Cannot be decided from the captured client, the public pages, or the desktop binary report. |

The live values of `config/plan_limits` and `config/features`, Firestore Security Rules, Storage Rules, and Cloud Function source were **not** read. Where the client has both a hardcoded fallback and a remote override, both are reported. The production document may differ from either.

---

## 1. Executive findings

1. **(b) The live web app is the same Angular program as the macOS `1.0.67` renderer, with three mechanical differences.** A string-literal diff of every `.js` file in the web capture against `dist/desktop/browser/*.js` finds exactly one string that exists only on the web (`1.0.38`) and exactly one that exists only in the desktop renderer (`1.0.0-dev`). `styles-YSTXTRDW.css`, `favicon.ico`, and eight chunks are byte-identical. `index.html` differs in `<base href>` and in content-hashed chunk names. Behaviour then diverges only where the shared code branches on `window.electron`, which the web origin does not provide.
2. **(b) There is no client-side or end-to-end encryption in this web build.** Searches of all 22 JavaScript files find zero `crypto.subtle`, zero cipher/KDF/safeStorage calls, and exactly two occurrences of the string `secure_encryption`, both inside the Premium fallback `features` array in `chunk-3OAUMB2W.pretty.js:376` and `:382`. Clipboard text is written as a plaintext UTF-8 `content` field. Images and files are uploaded as raw bytes.
3. **(b) `secure_encryption` is not a control.** No branch reads that feature id. Premium gating uses `entitlements/{uid}.tier` and numeric limits, not the features array.
4. **(b) Billing code in this client is display and redemption only.** There is no Stripe, RevenueCat, StoreKit, or Play Billing SDK string. Upgrade buttons are disabled and labelled "Upgrade on Mobile". Promo and referral redemption call Cloud Functions. The prices painted in the UI (`$2.99` / `$19.99`, "Save 44%") do not match the unused fallback price objects (`4.99` / `49.99`, "save 17%").
5. **(b) Marketing and Play say "up to 3 devices" and "10 clipboard items" on Free.** Every client default for `maxDevices` is `2`. History is `10` in the offline fallback object `f.free`, and `5` in the initial `PremiumService` signal and in the parser default used when a remote free tier omits the field. Which number production Firestore actually serves is **(d) unresolved**.
6. **(b) The public Windows Smart App Control guide is accurate about the web app.** It states that a browser cannot read the OS clipboard in the background, and that the user must paste into the page. That matches `SyncManager.start()` (`main-O2UHIRR5.pretty.js:212-218`), which subscribes to clipboard events only when `electronIpc.isElectron()` is true, and `lightningPaste()` (`chunk-OE4254L6.pretty.js:4360-4361`), which returns immediately unless Electron is present.
7. **(b) Several legal and store claims are not true of this client.** Terms describe the product as iOS, Android, and macOS only, and account creation with an Apple ID. This client ships Windows, Linux, and web paths and has no Apple sign-in method. The privacy policy names Firebase Crashlytics, AdMob, and FCM tokens. This bundle contains none of those SDKs, and device registration writes `fcmToken: null`. The Play listing body says data is "encrypted in transit"; the Play data-safety summary on the same page says "Data isn't encrypted".
8. **(b) Universal links and App Links name one app id.** Apple Team ID `L92XY9AC2H` with bundle `com.syncraapp.syncra`. Android package `com.syncraapp.syncra` with three SHA-256 certificate fingerprints. iOS App Store and Google Play both show version `1.6.2` updated 24 November 2026. The public GCS bucket `starlight-d1ce7-desktop-releases` lists desktop `1.0.66` and `1.0.67` for macOS, Windows, and Linux, and the arm64 DMG size matches the desktop report (`141,586,567` bytes).

---

## 2. Evidence index

### 2.1 Per-file `analyze_javascript_application` (authoritative for JS)

Source: `research/evidence/syncra-web-rea-per-file-manifest.json` (generated 2026-12-06, REA 6.4.0). SHA-256 values are of the raw captured bytes in `research/evidence/syncra-web-artifacts-sha256.txt`.

`chunk-6FZUOI3M` is the only file whose coverage is **partial** (worker heap limit `4,320,133,120` bytes and timeout `420,000` ms). Its application tail (`Kv`, `AuthService`, `AnalyticsService`) was read directly from source and does not depend on that partial finding set. All other JS files are `coverage_status: complete`, `parse_failures: 0`, `integrity_contradictions: 0`.

| File | Bytes | SHA-256 | Evidence ID | AST nodes | Findings | Role |
|---|---:|---|---|---:|---:|---|
| `aasa.json` | 153 | `d40d3e446f8de72e1f65b25cf9471de292a32e04e20b99005fda5e69976bfa32` | n/a (not JS) |  |  | Apple App Site Association |
| `assetlinks.json` | 459 | `cbc31c1e326ef4de774ac22befa252c30f426dd66739bad1b92d68495bf90c60` | n/a |  |  | Android Digital Asset Links |
| `index.html` | 932 | `05a4ba75d7be762efc2a542ab58ba388f4fa2a925a28847c5399de277595da34` | n/a |  |  | Angular shell, title "Syncra Desktop" |
| `index.headers.txt` | 1,619 | `943c131d120071773fdceac4d5d3130f67cc7a38a309d2cd533ff9f40eade702` | n/a |  |  | Captured HTTP response headers |
| `favicon.ico` | 2,148 | `6298d94c8236db961762c38266733511033bce1ca3d94c44771ce959e5bd462d` | n/a |  |  | Icon. Byte-identical to the desktop renderer |
| `styles-YSTXTRDW.css` | 65,580 | `93a08ee70e4fc848df96eafed0d1e10af5020b9a12c2e646ba3fcd5bf03d053a` | n/a |  |  | Compiled CSS. Byte-identical to the desktop renderer |
| `chunk-2STHWW2S.js` | 513 | `139f038f37e5b920a775dc51f08a05236583627a935f4cdf09b7f418d0ff1044` | `ev_df0df6497076d97a90306bfb9479f0f256aa5cffe84d85ad7d9e6922d3dccca2` | 170 | 4 | `ToastService`. Byte-identical to desktop |
| `chunk-K4BKTVVT.js` | 588 | `7f593f382f4ea97596f80be124e5e8fbec021f7cbc10750851f09fe414608fd3` | `ev_1f525b43bf54628ea752400d37b407b3fa618d713d9cc4c7e8e482660a8d018b` | 86 | 1 | Clipboard content classifier (`url` / `code` / `richText` / `text`). Byte-identical |
| `chunk-RDQBICWN.js` | 962 | `93661b7143f980079466e2e5cecb7b0d9598e0a3bc376df83e6314dae1229c0a` | `ev_2b572620147205546cdd997dcae7b7a834ab65b32d73938d350996be0ef69cc8` | 268 | 6 | `AccentService` (`localStorage` key `accent`). Byte-identical |
| `chunk-GZ2IRDR2.js` | 1,240 | `f5dda2e22b50e7a865492a03fa9be1a0410ffee7d49594a7cdcbc79a22cd4158` | `ev_b7133d43db9798c195aa8cea5ef391bd12eb8d4d85f4fa631aaedbabd2b8a09e` | 262 | 13 | `ConnectivityService`: `navigator.onLine` plus `enableIndexedDbPersistence` |
| `chunk-MJZDOCD5.js` | 1,681 | `9101e518ac38fe04a04f3cbd4e594854c6a3bbf51184726823d7e284e1f08037` | `ev_920e00436a1a5d651c52d8c8ad2645177703d3a92184d905556c5881f237b516` | 302 | 13 | `SplashComponent` (`/splash`) |
| `chunk-YKVV7AAT.js` | 2,047 | `7925552552667d4b6efa29a10ab0b4b8ce4fc99873043fd57d7aafd29031a199` | `ev_6ca1b3032f6637aee4ea044d97951697dfac9e1f28631b759197e541faac1aae` | 418 | 5 | `ElectronIpcService` (`window.electron`). Byte-identical |
| `chunk-GGBXIWYM.js` | 2,893 | `0699ec3a7db3d23b95dab2009f4b86d698f63a47c150c73528e55abcbd29ccc6` | `ev_fee929c3d2a09ef90bbaf990d7c2bae2c8d58ee651f2534064fdb2631821f2b6` | 644 | 20 | `VerifyEmailComponent` (`/verify-email`) |
| `chunk-J7DXXZU7.js` | 3,013 | `e8f17184206f1e52b2aa05991567123a63628d1e044a9e4a11483d8a58358a7d` | `ev_8039f597f95051eb8d82162c6c2f400cb40839adc19adf712dde3bd3fefbe8d1` | 741 | 20 | `DeviceService` (register, heartbeat, count) |
| `chunk-YUUZOUPF.js` | 5,886 | `72a883dd51f6a87d1b2518d7e97711d5f638117e9cbeabea09464e5e9f053a7b` | `ev_d68d7ee693b68ab0cdf942644f28497605f553bf05cdeb8721f7a27173c7a65a` | 1,281 | 35 | `OnboardingComponent` (`/onboarding`). Byte-identical |
| `chunk-KEZIEU6P.js` | 9,537 | `dcb04651f1817820532e175c4d447efe81f333d6fdeb94468452666b7e64df60` | `ev_8785cd3c0ed1e394e6ba8a395f9246b4eb36d7499706dda7996d5b2244e96343` | 1,191 | 30 | `ng-icon` icon set. Byte-identical |
| `chunk-ZWPEJOR5.js` | 10,353 | `d0f3e12bfe53c7cd613405ffeb55ab175bb9636d834fe6d059bc313565e2a967` | `ev_7b176492c2e885e0a9e9862cdf051b20ed3588d65057fb29ae91478276bca18c` | 2,550 | 33 | `LoginComponent` (`/login`) |
| `chunk-WG4VJP4B.js` | 11,919 | `878210a44f5da59878fa0410290b35b91a2b610669cb457e0e5d772e602476e9` | `ev_6100951296306c31d817522c3f28bde6f426d452e348c8621a7b0215df451f6b` | 2,646 | 33 | `PremiumComponent` (`/premium`) |
| `main-O2UHIRR5.js` | 16,270 | `4d1eec24998486ae3ff373b413921e3f861bf23bb24dd632d1e2059dbee7ba56` | `ev_de120c08661d7ff02d8252c24720d147ae0d62c3bfa92f57934a59e2d637426f` | 3,357 | 92 | Bootstrap, routes, auth guard, title bar, update toast, `SyncManager`, recent-items bridge, `AppComponent` |
| `chunk-PHSP5NT7.js` | 17,278 | `2666d924c684bc675eabf2a1a2a14601dc08921d1f0d6f9f087a774c7955df20` | `ev_a4e3d9dc4361af0337d303bd6c754296d4dbda16b161a65b3ca450182c093acf` | 3,630 | 68 | `DevicesComponent` (`/devices`) |
| `chunk-OK3UHIC5.js` | 21,766 | `fd723dcf6c421b3c086f83d127dddd0fc659d56415ae3d4a9734ab54b5047a12` | `ev_6901dec03aff876b1b6e7d5b3fffe072f8c248b9b42364fd799da0d29b33c5dd` | 5,728 | 34 | Angular forms. Byte-identical |
| `chunk-3OAUMB2W.js` | 20,039 | `762b9649b5349e016fe1c9172ef5e44e931a0fa01acd5af64344a25852f47a90` | `ev_110859044a93e245896c2c3f83e6500d6abb883bc96b86b472f161628aaf0b84` | 4,803 | 46 | Cloud Functions client (`us-central1`) + `ConfigService` + `PremiumService` |
| `chunk-EDOIEV7S.js` | 32,367 | `6b40e39569fc45fc29b58a06577808262cdb193a70152429ad38ef2e2c1630ea` | `ev_f5fb3fd3875f11ab44256d954f37c81ff0bfc6b9e0f082b497ffbcae81e4af4d` | 8,833 | 71 | Firebase Storage SDK + `ClipboardItem` + `FirestoreService` + auto-sync setting + desktop command router |
| `chunk-NNYZN5PD.js` | 37,281 | `614d3fc9eb3ff1b056356a7a2009a28ee39d10e09384319b17eb1a6f474a32f6` | `ev_b23156a34a2e693f2963c70d3fb2fdcd5a99fe6fb96a6e5d6a448280f4882a91` | 8,140 | 75 | `SettingsComponent`, about dialog, `ReferralService` |
| `chunk-4XYD5NCP.js` | 34,800 | `d23c6300e1da43f83b8492b7e13c81791f977b3ab85d12188524c21663505fce` | `ev_0a9c0bf46e34ae316a696a2ece131ef0151487b28ff72f63222ce1afc1fce63c` | 7,858 | 86 | `MainLayoutComponent`, notification model/service, `PopupService`, toast host |
| `chunk-L3SR63NS.js` | 244,149 | `b781461fe6a475b0c19228f526ca549ae49ebe919aca7d46cbe5449916182a7b` | `ev_d7b1564e93c0dfb5e9d78b66a8b3c421a40c673cbd07fff600f0db74fa01b6fa` | 78,938 | 136 | Angular `21.2.16` (`chunk-L3SR63NS.pretty.js:1453`). Byte-identical |
| `chunk-6FZUOI3M.js` | 460,381 | `7683728e6a627a4596e1d8379902de9e25085d3189c584e7905b1570a60f827b` | `ev_5dda19c81fb72f80eb3afd9ec2df7238a171e86b5f8be63ae1e08cc66bba3d36` | 137,834 | 7 | Firebase JS SDK (Firestore package string `11.10.0`) + AngularFire + environment `Kv` + `AuthService` + `AnalyticsService`. **Partial REA coverage** |
| `chunk-OE4254L6.js` | 1,497,695 | `7c65668fb601b1271a30e234e02700715f288b878ddf80a280db2a2f5cc61e8f` | `ev_b84956d5b364bec3e8e9771c1464b2f5cf430dd648d376bfda19b0ec90504611` | 52,330 | 106 | `browser-image-compression@2.0.2`, HEIC conversion, `ImageStorageService`, `FileStorageService`, `ClipboardListComponent` |

Inventory manifest ids for each JS file are in `syncra-web-rea-per-file-manifest.json` (`agm_*`). They are omitted from the table to keep the evidence ids readable.

### 2.2 Bundle-level REA

| Operation | Evidence ID | What it covers | Limit |
|---|---|---|---|
| `analyze_javascript_application` on the `raw/` directory | `ev_83327dc9ee6deb133c2ea61d2e46a124958cd5d58b4dbca26bd17cce505a77bb` | Directory subject SHA-256 `302cdbb9e9eaa537518e14d1a3b8aac1e65251c5a72208536a0531f11e649904`, inventory `agm_d1ccb5935fbbd9c39437b6890e1bc273db663c1eeb97bef8894ea93dc7ff7d8d` | Graph file is 52 MB. Per-file rows above are the citation source for findings counts. |
| `analyze_web_bundle` | `ev_190b41767c380dea0520ffa2a80d24aa74189546e93e2f6ff4f1fe693274c455` | CDP observation of `https://app.syncraapp.com/onboarding`, 14 scripts observed and analyzed, 2,000 ms | Script bytes match the raw SHA-256 list (for example `chunk-L3SR63NS.js` `b781461f...`, 244,149 bytes; `main-O2UHIRR5.js` `4d1eec24...`, 16,270 bytes). |
| `inspect_web_page` | `ev_89857bed2389876b454770aafa2907dd2c746d3650bd4cf50732c8c1c355c800` | Same tab, 2,500 ms, Chrome/158 headless, title "Syncra Desktop", origin `https://app.syncraapp.com` | `completeness.status = policy_filtered`. Network request list length 0 (attach started after load). Storage values redacted. See section 6.4. |

### 2.3 iTunes lookup already on disk

`research/evidence/syncra-appstore-itunes.json`: `resultCount` 1, bundle `com.syncraapp.syncra`, `trackId` `6774753844`, `version` `1.6.2`, `artistName` / `sellerName` `Nomad Devs LLC`, `artistId` `6774753846`.

---

## 3. Hosting, headers, association files

### 3.1 `index.html` **(b)**

`index.html` (SHA-256 `05a4ba75...`) is an Angular shell:

- `<html lang="en" data-theme="dark">`
- `<title>Syncra Desktop</title>`
- `<base href="/">`
- `<app-root></app-root>`
- Modulepreload, in order: `chunk-RDQBICWN.js`, `chunk-GZ2IRDR2.js`, `chunk-K4BKTVVT.js`, `chunk-EDOIEV7S.js`, `chunk-2STHWW2S.js`, `chunk-J7DXXZU7.js`, `chunk-YKVV7AAT.js`, `chunk-3OAUMB2W.js`, `chunk-6FZUOI3M.js`, `chunk-L3SR63NS.js`
- Entry: `<script src="main-O2UHIRR5.js" type="module">`

Lazy route chunks (not preloaded): `chunk-MJZDOCD5.js` (splash), `chunk-YUUZOUPF.js` (onboarding), `chunk-GGBXIWYM.js` (verify email), `chunk-ZWPEJOR5.js` (login), `chunk-4XYD5NCP.js` (layout), `chunk-OE4254L6.js` (clipboard), `chunk-PHSP5NT7.js` (devices), `chunk-NNYZN5PD.js` (settings), `chunk-WG4VJP4B.js` (premium). `chunk-KEZIEU6P.js` and `chunk-OK3UHIC5.js` load with onboarding and forms.

### 3.2 Response headers **(b)**, file `index.headers.txt`

Captured `HTTP/2 200` for the app shell:

| Header | Value |
|---|---|
| `cache-control` | `max-age=3600` |
| `content-type` | `text/html; charset=utf-8` |
| `etag` | `"7f1d26c704c5911fa79fd0770e9f58b988c868386f54c339de3dc9b0cfee9ee5"` |
| `last-modified` | `Tue, 24 Nov 2026 06:17:01 GMT` |
| `referrer-policy` | `no-referrer` |
| `strict-transport-security` | `max-age=31536000; includeSubDomains` |
| `x-content-type-options` | `nosniff` |
| `x-frame-options` | `DENY` |
| `content-security-policy` | see below |
| `x-served-by` | `cache-wsi-ysbk1060066-WSI` |
| `x-cache` | `HIT` |
| `vary` | `x-fh-requested-host, accept-encoding` |
| `alt-svc` | `h3=":443";ma=86400` plus `h3-29` and `h3-27` |

CSP (single header, wrapped here for reading):

- `default-src 'self'`
- `script-src 'self' https://apis.google.com https://www.googletagmanager.com`
- `style-src 'self' 'unsafe-inline' https://fonts.googleapis.com`
- `img-src 'self' data: blob: https://firebasestorage.googleapis.com https://storage.googleapis.com https://www.google-analytics.com https://*.google-analytics.com`
- `connect-src 'self' https://*.googleapis.com https://*.firebaseio.com wss://*.firebaseio.com https://*.cloudfunctions.net https://identitytoolkit.googleapis.com https://securetoken.googleapis.com https://www.google-analytics.com https://*.google-analytics.com https://*.analytics.google.com https://www.googletagmanager.com`
- `font-src 'self' data: https://fonts.gstatic.com`
- `worker-src 'self' blob:`
- `frame-src 'self' https://starlight-d1ce7.firebaseapp.com https://*.firebaseapp.com https://accounts.google.com https://apis.google.com`
- `object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'`

**(c)** `x-fh-requested-host` plus the Fastly-style `x-served-by: cache-*` and `x-cache` headers are Firebase Hosting's CDN. `frame-src` names the Firebase project `starlight-d1ce7` so the Google sign-in popup can load. `connect-src` allows the Realtime Database (`*.firebaseio.com` and `wss://`). The application JavaScript contains zero occurrences of `firebaseio`. **(c)** RTDB is permitted by CSP and unused by this client.

A repeat `HEAD` of `https://app.syncraapp.com/` on 6 December 2026 returned the same etag, the same `last-modified`, and `content-length: 932`.

### 3.3 Apple App Site Association **(b)**

`aasa.json` (also served at `https://syncraapp.com/apple-app-site-association` with `content-length: 153`, `cache-control: private, no-store`, `x-robots-tag: noindex`):

```json
{"applinks":{"apps":[],"details":[{"appID":"L92XY9AC2H.com.syncraapp.syncra","paths":["NOT /__/auth/action/","NOT /__/auth/handler/","NOT /_/*","/*"]}]}}
```

- Team ID `L92XY9AC2H` matches the macOS Developer ID Team ID in the desktop report.
- Bundle ID `com.syncraapp.syncra` matches the App Store lookup and `Info.plist`.
- Paths: universal links for `/*`, excluding Firebase Auth action/handler URLs and `/_/*`.
- Legacy `apps` array is empty.

### 3.4 Android asset links **(b)**

`assetlinks.json` (also `HEAD` of `https://app.syncraapp.com/.well-known/assetlinks.json`, `content-length: 459`):

| Field | Value |
|---|---|
| `relation` | `delegate_permission/common.handle_all_urls` |
| `namespace` | `android_app` |
| `package_name` | `com.syncraapp.syncra` |
| Fingerprint 1 | `3E:BB:0F:C4:8C:56:68:EE:D0:0F:20:4F:25:33:82:05:F1:E0:2B:D7:15:C6:D6:CA:BA:05:B1:66:4E:A1:79:CE` |
| Fingerprint 2 | `48:9A:C0:6C:68:64:5A:30:AB:ED:AC:65:3E:FD:8A:8D:98:D0:E5:11:ED:AB:7B:4F:9E:8E:3F:85:35:61:30:FE` |
| Fingerprint 3 | `01:03:05:37:1C:D9:F7:7D:62:60:47:8B:55:78:30:83:78:D7:52:D2:D2:13:F6:C7:33:18:48:10:15:FB:66:4D` |

**(d)** The file does not label which fingerprint is the Play app-signing key, the upload key, or a rotated key.

---

## 4. Angular application reconstruction

### 4.1 Stack **(b)**

| Piece | Evidence |
|---|---|
| Angular | `21.2.16` at `chunk-L3SR63NS.pretty.js:1453` (`uy=new bi("21.2.16")`) and again at `:4732` as `ng-version` |
| Firebase JS | Package string adjacent to `@firebase/firestore` is `11.10.0` in `chunk-6FZUOI3M.js`. Component strings in the same chunk: `@firebase/app` `0.13.2`, `@firebase/functions` `0.12.9` (`chunk-3OAUMB2W.pretty.js:320`), `@firebase/analytics` `0.10.17`, `@firebase/installations` `0.6.18` |
| Image compression | `browser-image-compression` `2.0.2` at `chunk-OE4254L6.pretty.js:3098`, with a jsDelivr worker URL for that version at `:3077` |
| HEIC | Call at `chunk-OE4254L6.pretty.js:3133-3140` (`toType: "image/jpeg"`, `quality: 0.92`). The string `heic2any` occurs in the chunk. The desktop report pins that dependency at `0.0.4`; this web file does not print that version next to the call. |
| State | Angular signals (`u(...)` / `E0(...)`) and RxJS. No NgRx, no Akita, no Elf string. |
| Root providers | `main-O2UHIRR5.pretty.js:58-60`: router, `initializeApp(Kv.firebase)`, Auth, Firestore, Storage, Functions, Analytics, screen tracking |

### 4.2 Routes and guard **(b)** `main-O2UHIRR5.pretty.js:31-57`

| Path | Chunk | Component | Guard |
|---|---|---|---|
| `""` |  | redirect `/splash` |  |
| `splash` | `chunk-MJZDOCD5.js` | `SplashComponent` | none |
| `onboarding` | `chunk-YUUZOUPF.js` | `OnboardingComponent` | none |
| `verify-email` | `chunk-GGBXIWYM.js` | `VerifyEmailComponent` | none |
| `login` | `chunk-ZWPEJOR5.js` | `LoginComponent` | none |
| `""` (shell) | `chunk-4XYD5NCP.js` | `MainLayoutComponent` | `Ce` |
| `home` | `chunk-OE4254L6.js` | `ClipboardListComponent` | inherited |
| `devices` | `chunk-PHSP5NT7.js` | `DevicesComponent` | inherited |
| `settings` | `chunk-NNYZN5PD.js` | `SettingsComponent` | inherited |
| `premium` | `chunk-WG4VJP4B.js` | `PremiumComponent` | inherited |
| `**` |  | redirect `/splash` |  |

Guard `Ce` (`main-O2UHIRR5.pretty.js:31-34`): waits `authStateReady`. If authenticated and `needsEmailVerification()`, redirects to `/verify-email`. If authenticated, allows. Otherwise redirects to `/login`.

`needsEmailVerification()` (`chunk-6FZUOI3M.pretty.js:6287`, AuthService tail): true only when some `providerData` entry has `providerId === "password"` and `emailVerified` is false. Google users are not sent to `/verify-email`.

Splash (`chunk-MJZDOCD5.pretty.js:11-14`): waits for auth readiness and 1,000 ms, then `/home` if authenticated, else `/login` if `localStorage.onboarding_completed === "true"`, else `/onboarding`.

Onboarding (`chunk-YUUZOUPF.pretty.js:54-62`): two pages, copy "Works on mobile, desktop, and web", then sets `onboarding_completed` and navigates to `/login`.

### 4.3 Boot sequence **(b)** `main-O2UHIRR5.pretty.js:305-348`

`AppComponent.ngOnInit`:

1. Applies `localStorage.theme` (`system` default) to `documentElement` class `dark`.
2. `AccentService.init()`.
3. If `window.electron`, reads `get-app-version` into a field that the root template does not display.
4. Subscribes to `user$` (distinct until `uid` changes).
5. On a user: `registerDevice()`, `startPeriodicUpdates()`, and, only if Electron, `syncManager.start()`, `desktopCommands.start()`, `recentItemsBridge.start()`.
6. On sign-out: stops those four.
7. On `focus` and on `visibilitychange` back to visible: if Electron and signed in, `syncManager.checkClipboard()` which invokes IPC `sync-clipboard`.

After bootstrap (`:358-364`): if Angular `isDevMode()` is false, `console.log`, `console.debug`, and `console.info` are replaced with empty functions. `console.warn` and `console.error` stay.

`ConfigService.DEBUG` and `PremiumService.DEBUG` use a different test: hostname is `localhost` or starts with `127.` (`chunk-3OAUMB2W.pretty.js:470-472` and `:568-570`). On `app.syncraapp.com` those flags are false. **(c)** In the packaged desktop app the origin is `http://localhost:<port>`, so those same flags are true. The code is identical; the host decides.

### 4.4 Services (where the logic lives)

| Service | Pretty file | Lines |
|---|---|---|
| `ElectronIpcService` | `chunk-YKVV7AAT.pretty.js` | 4-86 |
| `DeviceService` | `chunk-J7DXXZU7.pretty.js` | 10-99 |
| `ConnectivityService` | `chunk-GZ2IRDR2.pretty.js` | 5-40 |
| Content classifier | `chunk-K4BKTVVT.pretty.js` | 1-18 |
| `ToastService` | `chunk-2STHWW2S.pretty.js` | 4-26 |
| `AccentService` | `chunk-RDQBICWN.pretty.js` | 3-46 |
| `ClipboardItem` + `FirestoreService` + auto-sync + desktop commands | `chunk-EDOIEV7S.pretty.js` | 13-42, 812-1048 |
| `ConfigService` + `PremiumService` | `chunk-3OAUMB2W.pretty.js` | 368-623 |
| `AuthService` + `AnalyticsService` + `Kv` | `chunk-6FZUOI3M.pretty.js` | 6265 (config), 6287 (auth and analytics tail) |
| `ImageStorageService` + `FileStorageService` + `ClipboardListComponent` | `chunk-OE4254L6.pretty.js` | 3100-3236, 3852-4462 |
| Notification model/service + `PopupService` + layout | `chunk-4XYD5NCP.pretty.js` | 96-303, 592-649 |
| `ReferralService` + settings | `chunk-NNYZN5PD.pretty.js` | 151-220, 468-704 |
| `SyncManager` + recent-items bridge | `main-O2UHIRR5.pretty.js` | 173-300 |

---

## 5. Firebase project, schema, functions, listeners

### 5.1 Client config **(b)**

On `chunk-6FZUOI3M.pretty.js:6265` (the environment object is on that long line, immediately before `@firebase/installations` `0.6.18`):

```js
var Kv = {
  production: false,
  appVersion: "1.0.38",
  firebase: {
    apiKey: "AIzaSyCrYdH09Qa3c0XyYvRrk2PWJTSJOw7Nyco",
    authDomain: "starlight-d1ce7.firebaseapp.com",
    projectId: "starlight-d1ce7",
    storageBucket: "starlight-d1ce7.firebasestorage.app",
    messagingSenderId: "399064197775",
    appId: "1:399064197775:web:57c82b1a494be262b1defa",
    measurementId: "G-YN4W0N9VM9"
  }
};
```

The desktop renderer has the same object with `appVersion: "1.0.0-dev"`. `production: false` in both. This web API key is the normal client config shipped in the bundle. It is not a server secret. It was not used to call Google.

**(c)** `appVersion: "1.0.38"` is what Analytics and web device documents report. It is not the desktop binary version `1.0.67`, and it is not the iOS/Android version `1.6.2`. The web shell was last modified `24 Nov 2026 06:17:01 GMT`. The public macOS updater manifest was released `2026-11-24T07:00:04.836Z`, about 43 minutes later, at `1.0.67`. The renderer source matches `1.0.67` apart from this constant (section 8).

### 5.2 Auth providers **(b)**

`AuthService` (class `Dw`, exported as `ba`) on `chunk-6FZUOI3M.pretty.js:6287`:

| Method | Behaviour |
|---|---|
| `user$` | Firebase auth state. On uid change, `ensureUserDocument`. |
| `ensureUserDocument` | `users/{uid}`: if the doc exists, merge `{email, lastActive: serverTimestamp()}`. If not, set `{email, createdAt: serverTimestamp(), lastActive: serverTimestamp()}`. |
| `signInWithGoogle` | `new Dl` provider, then the sign-in call. New users log `sign_up` method `google`; returning users log `login` method `google`. |
| `signInWithEmail` / `signUpWithEmail` | Email and password. Sign-up then sends the verification email (`Wl(user)`). |
| `resetPassword` | Password reset email. |
| `signOut` | Signs out and navigates to `/login`. |
| `resendVerificationEmail` / `reloadAndCheckEmailVerified` | Used by `/verify-email`. |

Login UI (`chunk-ZWPEJOR5.pretty.js:160-216`): modes `signin`, `signup`, `reset`. Google button. Email validation is "contains `@`". Password minimum 6 characters, matching the Auth error string `auth/weak-password`. After success, waits 500 ms and navigates to `/home`. `auth/unauthorized-domain` on Google sign-in is swallowed (no error toast). Links to `https://syncraapp.com/terms` and `https://syncraapp.com/privacy-policy`.

**(b)** There is no `AppleAuthProvider`, no `OAuthProvider`, and no Apple sign-in method. The string `apple.com` occurs once inside the Firebase SDK chunk, not as an app sign-in call.

**(c)** `new Dl` plus the following sign-in call is the minified form of `signInWithPopup(auth, new GoogleAuthProvider())`. The desktop report recovered those names from the same source text. The web/desktop string diff (section 8) shows the auth implementation did not change.

Error strings returned to the UI (`getAuthErrorMessage`): `auth/invalid-email`, `auth/user-disabled`, `auth/user-not-found`, `auth/wrong-password`, `auth/email-already-in-use`, `auth/weak-password`, `auth/too-many-requests`, `auth/network-request-failed`, plus a generic default.

### 5.3 Firestore paths and document shapes **(b)**

Realtime listeners are AngularFire `collectionData` / `docData` (they subscribe through the SDK `onSnapshot`; that identifier occurs once, inside `chunk-6FZUOI3M.js`). One-shot reads use `getDoc`, `getDocs`, or aggregate count.

#### `users/{uid}`

Written by `ensureUserDocument` only:

| Field | Type | When |
|---|---|---|
| `email` | string or null | create and every later sign-in |
| `createdAt` | server timestamp | create only |
| `lastActive` | server timestamp | create and later sign-in |

Not written by this client: display name, photo URL, password, plan, clipboard body.

#### `users/{uid}/clipboard_items/{itemId}`

Model `ClipboardItem.toFirestore` at `chunk-EDOIEV7S.pretty.js:31-35`. `id` is `crypto.randomUUID()` unless supplied.

| Field | Always | Notes |
|---|---|---|
| `id` | yes | UUID string |
| `content` | yes | Plaintext text, or the image/file UUID for media |
| `timestamp` | yes | `Date.toISOString()` on write. `fromFirestore` also accepts a Firestore Timestamp |
| `deviceName` | yes | From `localStorage.device_name` or `"Desktop - " + OS name` |
| `type` | yes | `'text' \| 'richText' \| 'url' \| 'code' \| 'image' \| 'file'` (`:13`) |
| `isPinned` | yes | boolean |
| `imageUrl`, `thumbnailUrl` | image items | Download URLs, plaintext |
| `fileUrl`, `fileName`, `fileSize`, `fileMimeType`, `fileExtension` | file items | Download URL plaintext |

Listener (`:818-824`): `query(collection, orderBy('timestamp', 'desc'))` passed to `collectionData` with `idField: 'id'`. **No `limit()`.** The client subscribes to the entire subcollection.

Count (`:834-839`): aggregate count (`.data().count`) on the same subcollection. Used only by the client quota check.

Deletes: single `deleteDoc`, or batches of 500 (`:936-943`). Storage objects for `imageUrl`, `fileUrl`, and `thumbnailUrl` are deleted first when the URL path matches `/o/(.+)?`.

`canAddClipboardItem` (`:825-832`): returns true immediately if `premiumService.isPremium()`. Otherwise `count < getMaxClipboardHistory()`. `addClipboardItem` calls that check again and throws `"Clipboard history limit reached"`.

#### `users/{uid}/devices/{deviceId}`

`DeviceService.registerDevice` (`chunk-J7DXXZU7.pretty.js:39-50`), `merge: true`:

| Field | Value in this client |
|---|---|
| `id` | `localStorage.device_id`, created with `crypto.randomUUID()` if missing |
| `name` | `localStorage.device_name` or `Desktop - {macOS\|Windows\|Linux\|Unknown}` |
| `platform` | `"desktop"` if `window.electron`, otherwise `"web"` |
| `appVersion` | IPC `get-app-version` when Electron, otherwise `Kv.appVersion` (`"1.0.38"` on the web) |
| `osVersion` | Coarse name from `navigator.platform` / user agent: `macOS`, `Windows`, `Linux`, or `Unknown`. Not a version number. |
| `lastActive` | server timestamp |
| `fcmToken` | **hardcoded `null`** |

`updateLastActive` (`:54-66`) merges `{lastActive}` only.

Heartbeat (`:10`, `:88-91`): `setInterval` every `300 * 1000` ms. A write happens only when `Date.now() - lastActiveWrittenAt >= 3600 * 1000` ms. `registerDevice` counts as a write.

`getDeviceCount` (`:67-73`) uses an aggregate count. `registerDevice` does **not** call it and does **not** refuse when `maxDevices` is reached.

Devices UI (`chunk-PHSP5NT7.pretty.js:206-285`) loads with `getDocs` (not a listener), sorts the current device first, renames with `updateDoc({name})` and mirrors the name to `localStorage` when it is the current device, and removes with `deleteDoc`. Inactive styling when `now - lastActive > 720 * 60 * 60 * 1000` ms (30 days) and the row is not the current device (`:170`, `:248-249`). Warning banner when not premium and `deviceCount >= maxDevices - 1`. The upgrade prompt is UI only.

**(c)** A browser on macOS is stored as `platform: "web"`, `osVersion: "macOS"`, default name `"Desktop - macOS"`. The word "Desktop" is used even when `platform` is `"web"`, because `getDefaultDeviceName` does not look at the platform field (`:32-33`).

#### `users/{uid}/notifications/{id}`

`chunk-4XYD5NCP.pretty.js:96-153`.

| Field | Notes |
|---|---|
| `title`, `body` | strings, default `""` |
| `type` | default `'admin_message'`. `'popup'` plus `action` and `campaignId` makes `isPopup` true |
| `read` | boolean, default false. `markRead` sets `true`. `markAllRead` batch-updates every unread doc |
| `createdAt`, `endAt` | Timestamp or `toDate()` |
| `campaignId`, `action`, `actionLabel` | optional. `action` kept only when `action.type` is a string |

Listener for the list: `orderBy('createdAt','desc'), limit(50)`.  
Unread count: `where('read','==', false)` with **no limit**, then `array.length` on the client.

#### `entitlements/{uid}`

`PremiumService.getPremiumStatus$` (`chunk-3OAUMB2W.pretty.js:571-576`): `docData` on `entitlements/{uid}`. Parser `fromEntitlement` (`:434-442`):

| Field read | Effect |
|---|---|
| `tier` | `'free'` if missing. Anything else is treated as premium until expiry |
| `expiresAt` | Timestamp or ISO string. If in the past, status is forced back to free |
| `lastVerifiedAt` | Timestamp or ISO string, stored locally as `purchaseDate` / `startDate` |

`autoRenew` is forced to `false` in this parser. A second parser, `fromFirestore` (`:443-458`), expects a nested `subscription.{tier,startDate,expiresAt,autoRenew}`. Nothing in this bundle calls `fromFirestore`. **(c)** That nested shape is dead code in this client. The live listener uses the flat `entitlements/{uid}` document.

#### `config/plan_limits`

`ConfigService.refreshConfig` (`chunk-3OAUMB2W.pretty.js:488-532`): one `getDoc`. Memory cache `3600 * 1000` ms. On missing doc, fetch error, or a missing tier, merges the hardcoded object `f` (`:368-385`). Remote free-tier numeric defaults, used only when the document exists but a field is absent (`:503-508`):

| Field | Remote-parse default | Hardcoded `f.free` if the doc is missing or the fetch throws | `PremiumService` signal before the first config emit (`:565-567`) |
|---|---|---|---|
| `maxClipboardHistory` | `5` | `10` | `5` |
| `maxDevices` | `2` | `2` | `2` |
| `maxImageSize` | `0` | `10,485,760` (10 MB) | `0` |
| `maxFileSize` | `0` | `26,214,400` (25 MB) | `0` |
| `imageUploadsEnabled` | `false` | `true` | `false` |
| `fileUploadsEnabled` | `false` | `true` | `false` |

Premium tiers, both monthly and yearly, in `f` and as remote-parse defaults (`:373-384`, `:510-523`):

| Field | Value |
|---|---|
| `maxClipboardHistory` | `1000` |
| `maxDevices` | `10` |
| `maxImageSize` | `10,485,760` (10 MB) |
| `maxFileSize` | `52,428,800` (50 MB) |
| `imageUploadsEnabled` / `fileUploadsEnabled` | `true` |
| Monthly price object | `{usd: 4.99, currency: "USD"}` |
| Yearly price object | `{usd: 49.99, currency: "USD"}`, description "Best value - save 17%" |
| Monthly features | `unlimited_history`, `cross_device_notifications`, `image_clipboard`, `secure_encryption` |
| Yearly features | those four plus `priority_support` |

When the remote doc supplies `features`, the client uses that array (`n.features \|\| []`) and does not fall back to `secure_encryption`. Nothing in the app reads feature ids to allow or deny an action. Limits are read by name (`getMaxClipboardHistory`, `canUploadImages`, `getMaxImageSize`, `getMaxFileSize`, `getMaxDevices`).

#### `config/features`

`ReferralService.isEnabled` (`chunk-NNYZN5PD.pretty.js:179-184`): `getDoc("config/features")`. Enabled unless `referralsEnabled === false`. On read error, **returns true**.

### 5.4 Cloud Storage **(b)** `chunk-OE4254L6.pretty.js:3105-3198`

Bucket `starlight-d1ce7.firebasestorage.app`.

| Object | Path | Content-Type | Transform |
|---|---|---|---|
| Image | `users/{uid}/images/{uuid}.jpg` | `image/jpeg` | HEIC/HEIF converted at quality `0.92`. Then `maxSizeMB: 1`, `maxWidthOrHeight: 1920`, `fileType: "image/jpeg"`. Compression failure uploads the pre-compress bytes. |
| Thumbnail | `users/{uid}/thumbnails/{uuid}_thumb.jpg` | `image/jpeg` | `OffscreenCanvas`, max width 600 px, JPEG quality `0.85`. Failure skips the thumbnail and reuses the full image URL. |
| File | `users/{uid}/files/{uuid}.{ext}` | not set in the upload metadata | Raw `File`. Extension from the filename, or `bin`. `fileMimeType` falls back to `application/octet-stream`. |

`getDownloadURL` results are stored in Firestore. Client size checks happen before upload:

- Image: reject unless `type` starts with `image/`, and reject if `size > getMaxImageSize()`.
- File: reject if `size > getMaxFileSize()`. No MIME allow-list.

Download of a file the user already has is `fetch(url)` then a blob (`:3202-3207` and the list's `downloadItem` at `:4314-4340`). Electron tries IPC `download-file` first.

PDF open (`:4306-4312`): Electron IPC `open-pdf`, otherwise `window.open(fileUrl)`. There is no PDF.js in this bundle (`pdfjs` occurs zero times).

### 5.5 Cloud Functions **(b)**

Region default `us-central1` (`chunk-3OAUMB2W.pretty.js:108`). URL template (`:133-135`):

`https://us-central1-starlight-d1ce7.cloudfunctions.net/{name}`

Callable body (`:170-186`): HTTP POST, `Content-Type: application/json`, body `{data: <payload>}`, timeout `70000` ms. Headers when present: `Authorization: Bearer <id token>`, `Firebase-Instance-ID-Token`, `X-Firebase-AppCheck`. Response uses `json.data`, or `json.result` if `data` is absent.

| Name | Caller | Request the client sends | What the client does with the result |
|---|---|---|---|
| `redeemPromoCode` | `chunk-3OAUMB2W.pretty.js:603-616` | `{code: string}` | Success returns `null` to the UI (response data ignored). Errors mapped from `functions/not-found`, `failed-precondition`, `resource-exhausted`, `unauthenticated`. |
| `getOrCreateReferralCode` | `chunk-NNYZN5PD.pretty.js:186-191` | `{}` | Caches `result.data`. The settings template reads `code`, `rewardDays`, `lifetimeUsed`, `lifetimeCap` (`:376`). |
| `redeemReferralCode` | `:195-211` | `{code}` after trim, uppercase, and removal of spaces and `-` | Success `null`. Same error code map plus `functions/invalid-argument`. |
| `getPopup` | `chunk-4XYD5NCP.pretty.js:221-223` | `{platform: "desktop"\|"web", appVersion: string\|null, supportedActions: string[]}` | Reads `data.campaign`. Fields used: `id`, `type`, `showNumber`, `test`, `imageUrl`, `action.type`, `action.url`. |
| `recordPopupEvent` | `:243-245` and `:272-275` | `{campaignId, event, platform, showNumber?, test?}` | Events sent: `shown`, `action`, `not_now`, `inbox_action`. |

`supportedActions` (`:214-216`): `open_premium`, `open_devices`, `open_settings`, `open_referral`, `open_link`, `got_it`. Electron also sends `update_app`.

`open_link` (`:192-200`, `:259-261`) allows `https:` only, and only hostnames `syncraapp.com`, `apps.apple.com`, `play.google.com`, or a subdomain of those. Electron uses IPC `open-external`. The web uses `window.open(..., "noopener")`.

Popup scheduling (`chunk-4XYD5NCP.pretty.js:608-626`): on first visible load, and again when the document becomes visible after being hidden or blurred for at least `1800 * 1000` ms (30 minutes). The call is delayed another 2,000 ms. `appVersion()` (`:280-288`) uses the Electron version when present, otherwise `Kv.appVersion`, and returns `null` unless the string matches `^\d+(\.\d+){0,3}$`. `"1.0.38"` matches. `"1.0.0-dev"` would not, but the desktop path asks Electron first (`1.0.67` matches).

Referral share URL (`chunk-NNYZN5PD.pretty.js:212-213`): `https://syncraapp.com/r/{code}`.

### 5.6 Analytics and telemetry **(b)**

`AnalyticsService` (`Bc`) on `chunk-6FZUOI3M.pretty.js:6287`:

- `platform`: `"desktop"` if `window.electron`, else `"web"`.
- Every event adds `platform` and `app_version: Kv.appVersion` (`"1.0.38"` on the web, `"1.0.0-dev"` in the desktop renderer).
- `sign_up` `{method}` and `login` `{method}` with `google` or `email`.
- `premium_view` when the premium page opens and the user is not premium (`chunk-WG4VJP4B.pretty.js:82-84`).
- `popup_shown`, `popup_action`, `popup_not_now` with `{campaign_id, type, show_number}`, skipped when `campaign.test` is true.
- AngularFire screen tracking is in the root providers and logs `screen_view` through the SDK (the `screen_view` constant is in the same chunk).

Measurement ID `G-YN4W0N9VM9`. gtag is loaded from `https://www.googletagmanager.com/gtag/js`, which the CSP allows.

**(b)** Zero occurrences of `crashlytics`, `admob`, or `AdMob` in the web JavaScript. **(d)** Whether the iOS or Android binaries include Crashlytics or AdMob is not decided by this bundle. The privacy policy names both, and the Play listing badge says "Contains ads".

---

## 6. Clipboard, devices, cryptography, local storage

### 6.1 What the web origin can read and write **(b)**

`ElectronIpcService` (`chunk-YKVV7AAT.pretty.js:4-8`) is `window.electron`. On `https://app.syncraapp.com` that object is absent, so `isElectron()` is false.

| Action | Web (`window.electron` absent) | Electron (same function, branch taken) |
|---|---|---|
| Background capture | Not started. `SyncManager.start` returns without a subscription (`main-O2UHIRR5.pretty.js:216`) | IPC event `clipboard-changed` |
| Manual "Paste" button | `lightningPaste` returns immediately (`chunk-OE4254L6.pretty.js:4361`) | `read-clipboard-text`, else `read-clipboard-image {full:true}`, else toast |
| Keyboard paste inside the page | `paste` listener reads `clipboardData` files or `text/plain` (`:4027-4036`). This is the browser-supplied paste, not `navigator.clipboard.read` | Same listener, and the main process also polls |
| Welcome-screen preview | Skipped (`:4007`) | IPC read of text, else a thumbnail |
| Copy text out | `navigator.clipboard.writeText` (`:4131`) | IPC `write-clipboard` |
| Copy image out | `fetch(imageUrl)` then `navigator.clipboard.write` with `ClipboardItem` (`:4125-4129`) | IPC `copy-image` |
| OS notification of a remote item | `checkForRemoteNotifications` returns (`:4097`) | Only if premium and `localStorage.notifications_enabled !== "false"` |
| Window chrome, updater toast | `*ngIf` on `isElectron` hides them (`main-O2UHIRR5.pretty.js:354`) | Title bar and `update-downloaded` toast |

There is no call to `navigator.clipboard.read` or `readText` in the bundle. The four `navigator.clipboard` hits are `write` and `writeText` (clipboard list and the referral copy buttons).

**(c)** A signed-in web tab still receives other devices' items through the Firestore listener, and it can send text, images, and files that the user pastes, drops, or picks. It cannot observe the OS clipboard while the tab is in the background. The vendor's own Smart App Control guide says the same thing (section 9).

### 6.2 Electron IPC surface compiled into the web bundle **(b)**

Present and inert on the web. Channel names from `chunk-YKVV7AAT.pretty.js` and call sites:

`get-app-version`, `write-clipboard`, `set-auto-launch`, `get-auto-launch-status`, `show-quick-popup`, `copy-last-item`, `navigate-to-settings`, `show-about`, `show-window`, `hide-window`, `minimize-window`, `maximize-window`, `close-window`, `is-maximized`, `get-platform`, `show-context-menu`, `show-notification`, `clipboard-changed`, `update-downloaded`, `install-update`, `sync-clipboard`, `update-recent-items`, `read-clipboard-text`, `read-clipboard-image`, `copy-image`, `open-external`, `open-pdf`, `download-file`, `update-sync-state`, `set-auto-sync`, `check-for-updates`, `get-quick-picker-shortcut`, `set-quick-picker-shortcut`, `reset-quick-picker-shortcut`, `suspend-quick-picker-shortcut`.

`SyncManager` (`main-O2UHIRR5.pretty.js:173-262`), Electron path only:

- Ignores events when auto-sync is off or `content === lastSyncedContent`.
- If `navigator.onLine` is false, pushes `{content, type, timestamp}` onto an in-memory queue.
- If the history quota fails, toasts `Not synced — history full` (the string in `main-O2UHIRR5.pretty.js:245`) and does not write.
- Otherwise classifies with `chunk-K4BKTVVT.js` and writes plaintext.
- On reconnect, flushes at most 100 queued items, re-checking the quota each time. The queue is not written to `localStorage` or IndexedDB.
- Recent-items bridge (`:274-287`) drops `type === "file"`, blanks `content` for images, and sends at most 100 items (pinned first) over `update-recent-items`.

Classifier (`chunk-K4BKTVVT.pretty.js:10-17`): a single token that parses as `http:` or `https:` is `url`. Otherwise a set of source-code regexes yields `code`. An HTML-tag regex yields `richText`. Everything else is `text`. Image and file types are assigned by the upload path, not by this function.

Auto-sync default (`chunk-EDOIEV7S.pretty.js:972-986`): `localStorage.clipboard_auto_sync !== "false"`, so a missing key means on. Electron mirrors it with `update-sync-state`.

### 6.3 Cryptography **(b), and the proof**

Searched every JavaScript file in the web capture and, separately, every JavaScript file in the desktop renderer:

| Search | Web count | Desktop renderer count |
|---|---:|---:|
| `crypto.subtle` | 0 | 0 |
| `safeStorage` | 0 | 0 |
| `secure_encryption` | 2 | 2 |
| `stripe` / `RevenueCat` | 0 / 0 | 0 / 0 |

The two `secure_encryption` hits are the feature-array literals at `chunk-3OAUMB2W.pretty.js:376` and `:382`. No other file mentions the string. No `if` consults it.

Plaintext write path:

1. `SyncManager.addItemToFirestore` (`main-O2UHIRR5.pretty.js:207-211`) puts `content: e` into `ClipboardItem` with no transform.
2. `toFirestore` (`chunk-EDOIEV7S.pretty.js:32-33`) assigns `content: this.content` into the Firestore map.
3. `uploadBytes` for images (`chunk-OE4254L6.pretty.js:3118-3120`) and files (`:3193-3194`) sends the `Blob`/`File`. No encrypt step before or after compression.
4. `crypto.randomUUID` is used for item ids (`chunk-EDOIEV7S.pretty.js:30`), device ids (`chunk-J7DXXZU7.pretty.js:28`), image ids, and file ids. That is identification, not encryption.
5. Download URLs, including their tokens, are stored in the Firestore document fields `imageUrl`, `thumbnailUrl`, and `fileUrl`.

**(c)** Confidentiality of clipboard bodies in this client is TLS to Google, plus whatever Google applies to Firestore and Cloud Storage at rest, plus security rules that this capture cannot see. It is not end-to-end encryption, and the Premium label `secure_encryption` does not turn any on.

The marketing site never uses the phrases "end-to-end", "E2EE", or "secure_encryption". It does say "TLS/SSL" and, on `/features`, "Encrypted at rest by default". Those sentences are about transport and server-side storage, not a client cipher. Section 9 records where the store listing disagrees with itself.

### 6.4 Local browser storage **(a) plus (b)**

**Observed on `https://app.syncraapp.com/onboarding` before sign-in** (`ev_89857bed...`, 2,500 ms, values redacted):

| Store | Observed |
|---|---|
| `local_storage_keys` | empty |
| `session_storage_keys` | empty |
| IndexedDB names | `firebase-heartbeat-database`, `firebase-installations-database`, `firebaseLocalStorageDb` |
| Cache names | empty |
| Cookies | two fingerprints, names not retained (`values_redacted: true`, `fingerprints_complete: false`) |
| Quota | `usage_bytes` 8,653 of `quota_bytes` 296,612,003,020 |
| Network during the window | 0 requests (observation attaches after navigation; prior traffic is not kept) |

**(d)** A Firestore persistence database name was not in that list. `ConnectivityService` does call `enableIndexedDbPersistence` on construction (`chunk-GZ2IRDR2.pretty.js:17-22`) and is constructed with the root app, so a later signed-in session can create one. `handleOffline` (`:29-31`) is an empty function. `handleOnline` calls Firestore `enableNetwork`. Multiple-tab failure is logged as `failed-precondition` and ignored.

**Keys this client writes to `localStorage` (b),** none of which had been written yet on the fresh onboarding view:

| Key | Writer | Values |
|---|---|---|
| `device_id` | `chunk-J7DXXZU7.pretty.js:27-28` | UUID |
| `device_name` | `:30`, `:38`; also devices page `:268` | free text |
| `theme` | `main-O2UHIRR5.pretty.js:332`; settings `:570` | `system` (default), `dark`, `light` |
| `accent` | `chunk-RDQBICWN.pretty.js:16-31` | `mono` (default), `indigo`, `ocean`, `forest`, `sunset`, `rose` |
| `notifications_enabled` | settings `:574` | `"true"` / `"false"`. Missing means enabled |
| `clipboard_auto_sync` | `chunk-EDOIEV7S.pretty.js:972-983` | missing or any value other than `"false"` means on |
| `clipboard-view-mode` | `chunk-OE4254L6.pretty.js:4449-4456` | `list` or `grid` |
| `sidebar_collapsed` | layout `:609` and clipboard list `:3911` | `"true"` / `"false"` |
| `onboarding_completed` | `chunk-YUUZOUPF.pretty.js:62` | `"true"` |

`firebaseLocalStorageDb` is the Firebase Auth persistence database (SDK in `chunk-6FZUOI3M.js`). **(c)** After a Google or email sign-in, that database holds the Auth user record (uid, email, provider data, and whatever profile fields Google returned). The app's own `users/{uid}` document still only stores `email`, `createdAt`, and `lastActive`.

No application `document.cookie` write was found outside the Angular runtime helper in `chunk-L3SR63NS.pretty.js:7297`. **(d)** The two cookie names on `/onboarding` were not retained by the page inspection.

In-memory only: `SyncManager.offlineQueue`, `SyncManager.lastSyncedContent`, toast lists, the referral info cache, and the plan-limit cache (1 hour).

---

## 7. Plans, quotas, popups, referrals, promo codes

### 7.1 What the UI actually shows **(b)**

`PremiumComponent` (`chunk-WG4VJP4B.pretty.js:62-108`) hardcodes:

- Monthly: `$2.99` `/month`, button text "Upgrade on Mobile", attribute `disabled`.
- Yearly: `$19.99` `/year`, "Save 44%", same disabled button.
- Copy: "For now, upgrades are only available on the iOS or Android app. Open Syncra on your phone and upgrade from there. Your Premium status will sync to this device automatically."
- "Already purchased? Sync status" calls `refreshPremiumStatus`, which only re-reads `config/plan_limits`. The entitlement listener is already live. Success toast "Premium confirmed" or "No subscription found. Purchase in the iOS or Android app to upgrade".

The comparison table uses `getLimitsForTier("free")` and `getLimitsForTier("premium_monthly")`, so the numbers follow remote config once it loads, not the `$2.99` strings. Image and file rows show a red cross when `imageUploadsEnabled` / `fileUploadsEnabled` is false.

`premium_monthly` and `premium_yearly` are the only non-free tier strings. Terms product ids `com.syncraapp.syncra.premium_monthly` and `com.syncraapp.syncra.premium_yearly` occur **zero** times in the JavaScript.

### 7.2 Where a limit is enforced **(b)**

| Limit | Client check | Server check visible in this client |
|---|---|---|
| Clipboard count | Yes, before `setDoc`, skipped entirely when `isPremium()` is true | None. Rules are **(d)** |
| Image bytes and MIME prefix | Yes, before `uploadBytes` | None visible |
| File bytes | Yes, before `uploadBytes` | None visible |
| Device count | Banner and upgrade dialog only. `registerDevice` always writes | None visible |
| Notifications | UI gate for OS toasts (Electron and premium). The Firestore listener is not gated | None visible |
| Promo / referral / popup | The client only displays the function error | The callable is the check. Its implementation is **(d)** |

**(c)** A modified client that skipped `canAddClipboardItem` would still be constrained only by security rules and App Check, neither of which is configured in this bundle (no App Check init in the root providers). That is a statement about what this client trusts, not a test of the rules.

### 7.3 Price and quota contradictions inside the client **(b)**

| Surface | Free history | Free devices | Free media | Premium price |
|---|---|---|---|---|
| `f.free` fallback (`chunk-3OAUMB2W.pretty.js:369-372`) | 10 | 2 | images 10 MB, files 25 MB, both enabled | n/a |
| Remote-parse default if the free field is missing (`:507`) | 5 | 2 | 0 bytes, disabled | n/a |
| Initial signal before config loads (`:565-567`) | 5 | 2 | disabled | n/a |
| `f.premium_*` price (`:377`, `:383`) |  |  | images 10 MB, files 50 MB | `$4.99` / `$49.99`, "save 17%" |
| `PremiumComponent` strings (`chunk-WG4VJP4B.pretty.js:63`, `:85`, `:89`) | from `getLimitsForTier` | from `getLimitsForTier` | from limits | `$2.99` / `$19.99`, "Save 44%" |
| Feature id `unlimited_history` |  |  |  | cap is 1,000, not unlimited |

**(d)** The live `config/plan_limits` document was not read. After a successful fetch, its numbers replace both fallbacks for an hour.

### 7.4 Referrals and promos **(b)**

Settings shows "Got a promo code?" and, when `referralsEnabled` is not false, a referral card. Copy uses `navigator.clipboard.writeText` for the code and for `https://syncraapp.com/r/{code}`. Redeeming a referral toasts "Code applied. Enjoy your Premium!" and refreshes referral info. The client does not itself write `entitlements/{uid}`. **(c)** Premium after a code depends on the function updating that document, which the existing listener would then show.

---

## 8. Web build versus packaged desktop renderer

Compared `/.rea-cache/extracted/syncra-web/raw/*.js` with `/.rea-cache/extracted/syncra-mac/asar-extracted/dist/desktop/browser/*.js` on 6 December 2026.

### 8.1 Byte-identical files **(b)**

`chunk-2STHWW2S.js`, `chunk-K4BKTVVT.js`, `chunk-KEZIEU6P.js`, `chunk-L3SR63NS.js`, `chunk-OK3UHIC5.js`, `chunk-RDQBICWN.js`, `chunk-YKVV7AAT.js`, `chunk-YUUZOUPF.js`, `favicon.ico`, `styles-YSTXTRDW.css` (SHA-256 `93a08ee70e4fc848df96eafed0d1e10af5020b9a12c2e646ba3fcd5bf03d053a`).

### 8.2 The only JavaScript string difference **(b)**

Every double-quoted and single-quoted literal of length 3 through 180 was extracted from both trees. After dropping `./chunk-*.js` and `./main-*.js` import specifiers:

- Only in the web tree: `1.0.38`
- Only in the desktop tree: `1.0.0-dev`

Chunk filenames differ because the bundles were emitted separately, so imports point at different hashes (`chunk-EDOIEV7S.js` on the web versus `chunk-BDACAMEJ.js` on the desktop, and so on). The program text those chunks contain is the same apart from the version constant.

### 8.3 `index.html` **(b)**

| | Web `main-O2UHIRR5` | Desktop `main-G3LROKQC` |
|---|---|---|
| `<base>` | `href="/"` | `href="./"` |
| Preload that differs | `chunk-GZ2IRDR2.js`, `chunk-EDOIEV7S.js`, `chunk-J7DXXZU7.js`, `chunk-3OAUMB2W.js`, `chunk-6FZUOI3M.js` | `chunk-ILSKEEXL.js`, `chunk-BDACAMEJ.js`, `chunk-HTSVHNOM.js`, `chunk-NQY3GGPC.js`, `chunk-M3G4IJ42.js` |
| Shared preloads | `chunk-RDQBICWN.js`, `chunk-K4BKTVVT.js`, `chunk-2STHWW2S.js`, `chunk-YKVV7AAT.js`, `chunk-L3SR63NS.js` | same names, and those files hash-match |
| Title, theme, CSS | `Syncra Desktop`, `data-theme="dark"`, `styles-YSTXTRDW.css` | same |

### 8.4 Behavioural differences that are the host, not a second program **(b) and (c)**

| Topic | `https://app.syncraapp.com` | Packaged desktop |
|---|---|---|
| `window.electron` | absent | preload sets it |
| Background text sync | no | main-process 500 ms poll, documented in the desktop report. The renderer half of that path is in this same `SyncManager` |
| `Kv.appVersion` sent to GA4 | `1.0.38` | `1.0.0-dev` |
| `devices/{id}.appVersion` | `1.0.38` | IPC result, `1.0.67` in the shipped Mac app |
| `ConfigService.DEBUG` / `PremiumService.DEBUG` | false (public hostname) | true (`localhost`) |
| Angular `console.log` silencing | on, because the Angular build is production mode | on, for the same reason. This is independent of `Kv.production`, which is `false` in both |
| Title bar padding | hidden | Clipboard list uses 48 px macOS / 40 px Windows and Linux (`chunk-OE4254L6.pretty.js:3914`). The layout shell uses 28 / 32 (`chunk-4XYD5NCP.pretty.js:605`). Both numbers are in both builds |
| Updater UI | compiled, never shown | `update-downloaded` toast calls `install-update` |
| Cookies / keychain | browser defaults. Electron `CookieEncryption` fuse is a desktop-binary fact from the desktop report, not a web fact | |

There is no web-only feature and no desktop-renderer-only feature in the JavaScript text. Desktop-only behaviour lives in the Electron main process (`main.js`, clipboard monitor, tray, auto-updater), which is not part of `app.syncraapp.com`.

---

## 9. Marketing, guides, and legal versus the code

Pages fetched with GET on 6 December 2026. Marketing shell `last-modified: Thu, 03 Dec 2026 02:41:39 GMT`, `etag` `"8f69fe2fa8b26ed24cef3d19242c979b04e54d04034623ce3bf211e5bfea6bb2"`, `content-length: 52225` on `/`, HSTS `max-age=31556926` (no `includeSubDomains` on that response). The marketing response did not include a Content-Security-Policy, `X-Frame-Options`, or `Referrer-Policy`.

Footer on these pages: `© 2026 Syncra`. Contact email on the privacy policy, the terms, and the Smart App Control guide: `support@nomaddevs.net`.

### 9.1 Claims versus shipped client

"Code" means the web bundle and the identical desktop renderer, plus the macOS main process where the desktop report already established the fact. Mobile behaviour is "unresolved" unless a public listing is the source.

| Claim | Where it is said | What the code does | Verdict |
|---|---|---|---|
| Real-time sync over any network, no shared Wi-Fi | `/`, `/features`, `/clipboard-sync` | Firestore listener, no LAN or Bluetooth API | Confirmed for signed-in clients that are running |
| Computer picks up copies automatically | `/`, `/clipboard-sync`, iPhone-Windows guide | Electron main process polls `clipboard.readText()` every 500 ms (desktop report). Web `SyncManager` does not subscribe | Confirmed for desktop. False for the web app. The SAC guide states the web exception correctly |
| Phone: share sheet, or open the app, or "Auto-sync Clipboard" in Settings | `/`, Linux guide, iPhone-Windows guide | Not in this client. App Store description says the iOS app "works silently in the background" | **(d)** for the mobile binary. The two public texts disagree with each other |
| Web app, no install, Google or email sign-in | `/features`, `/download`, SAC guide | Routes and `AuthService` match | Confirmed |
| History: 10 free, up to 1,000 premium | `/`, `/features`, `/pricing`, privacy retention, Play listing, App Store premium line | Client defaults are 10 or 5 for free (section 7.3) and 1,000 for premium. Feature id says `unlimited_history` | Premium cap confirmed as 1,000, not unlimited. Free 10 matches only the offline fallback object |
| Free plan: up to 3 devices | `/pricing` (twice), Play listing, Pushbullet comparison ("up to 3 devices") | Every client default is `maxDevices: 2`. Remote config could override | Contradicts the client defaults. **(d)** if production `config/plan_limits` stores 3 |
| Free images and files up to 10 MB | `/pricing`, Pushbullet comparison | Fallback `f.free`: images 10 MB and files 25 MB, both enabled. Parser default and the initial signal: disabled, 0 bytes. Premium image cap is also 10 MB; premium files are 50 MB | Partial, and internally inconsistent. "Larger limits" is true for files in the fallback (25 MB to 50 MB) and false for images (10 MB on both) |
| App Store: image clipboard is a Premium benefit | iTunes `description` | Same client can upload images whenever `imageUploadsEnabled` and `maxImageSize` allow, including the free fallback | Contradicts the free fallback. Matches the parser default that disables free images. **(d)** which one production uses |
| Search, pin, filter by type | `/features`, `/pricing` | Clipboard list tabs All / Pinned / Text / Images / Files, query over `content`, `fileName`, `deviceName` (`chunk-OE4254L6.pretty.js:3949-3973`) | Confirmed |
| Code snippets as a category | `/` "Smart Organization" | Classifier can label `code`, but the UI text tab lumps text, rich text, code, and URLs. There is no Code tab | Partial |
| Cross-device notifications are Premium | `/features`, `/pricing`, terms | OS toast gate is premium and Electron only. In-app notification docs are not premium-gated. Web has no OS toast | Confirmed for desktop OS toasts. The web app has no such notification |
| Ad-free on Premium; free tier has ads | `/pricing`, terms, clipboard FAQ "removes ads" | Zero ad SDK in this bundle. Play badge "Contains ads". Privacy names AdMob | Confirmed that web and desktop show no ads. **(d)** for mobile, with the Play badge and the privacy policy pointing at ads there |
| TLS/SSL in transit | `/`, `/features`, `/clipboard-sync`, Play description "Secure. All data encrypted in transit" | All Firebase and Storage URLs are `https:`. CSP has no `http:` exception except none. No client cipher | Confirmed as TLS. Not E2EE |
| "Encrypted at rest by default" | `/features` only. The privacy policy does not use that phrase. No page says end-to-end | No client encryption. Google-managed storage encryption is **(c)** outside this capture | The sentence is not a description of client E2EE. Server-side encryption was not verified |
| Play data safety: "Data isn't encrypted" | Play listing summary, same page as the sentence above | Matches "no client encryption". Conflicts with "encrypted in transit" on that same listing | Contradiction inside the Play page |
| `secure_encryption` as a Premium feature | Not on the website. Only in the client fallback array | No implementation | The label is untrue of the client |
| Passwords stored encrypted, never plaintext | Privacy policy | This client never writes a password into Firestore. Firebase Auth is the password store. The local password field exists only in the login component's fields | Consistent with using Firebase Auth. The hash algorithm is **(d)** (server) |
| Display name, Google profile name, and profile photo are collected | Privacy policy | `users/{uid}` stores email only. Auth user objects in the SDK include `displayName` and `photoURL` fields; this app does not copy them into Firestore | Partial. They can sit in Auth persistence. They are not part of the app's user document |
| Device model and OS version | Privacy policy | `osVersion` is `macOS` / `Windows` / `Linux` / `Unknown`, not a version and not a model. `platform` is `web` or `desktop` | Contradicts "model" and "version" for this client. Mobile may send more. **(d)** |
| FCM tokens collected | Privacy policy | `fcmToken: null` on every register. No Messaging provider in the root injector | False for web and desktop. **(d)** for mobile |
| Clipboard operation analytics (copy, paste, pin, delete), session length, crash reports, Crashlytics | Privacy policy | Events actually emitted: `sign_up`, `login`, `premium_view`, `screen_view`, `popup_shown`, `popup_action`, `popup_not_now`. No Crashlytics string | Contradicts this client. **(d)** for mobile |
| IP address, browser, time zone collected | Privacy policy | Not read by application code. Google endpoints can see connection metadata | **(c)** possible at Google, not a field this client writes |
| Delete a clipboard item and it leaves every device | Privacy policy | `deleteDoc` plus Storage deletes, and other clients are on a listener | Confirmed for clients that are subscribed. Offline delivery depends on persistence. **(d)** for a client that is uninstalled |
| Account deletion within 30 days by emailing support | Privacy policy | No in-app delete-account call | The email path is a policy statement. No client control was found |
| Payments only through Apple or Google, no card data at Syncra | `/pricing`, terms, privacy | No Stripe and no card field. Entitlements arrive as a Firestore doc | Confirmed for this client |
| Prices `$2.99` / month and `$19.99` / year, save 44% | `/pricing`, terms, App Store description, premium UI | UI matches. Fallback config objects say `$4.99` and `$49.99`, "save 17%", and are not shown | Confirmed as the price users see. The fallback objects disagree and are unused by the UI |
| Product ids `com.syncraapp.syncra.premium_monthly` and `premium_yearly` | Terms | Zero hits in the JavaScript | **(d)** for the store configuration. Not referenced by web or desktop |
| Cancel in iOS Settings or Google Play | `/pricing`, terms | No desktop or web billing portal | Consistent with "upgrade on mobile" |
| Apple ID as a way to create an account | Terms section 3 | No Apple provider in `AuthService` | False for web and desktop. **(d)** for iOS |
| Service is "iOS and Android ... as well as macOS desktop" | Terms section 2 | Download page, Play listing, and this client also cover Windows, Linux, and the browser. Windows and Linux appear in the terms page only in the site footer | Terms are narrower than the shipping product |
| "Do not sync passwords or financial information" | Terms clipboard section | No client-side secret detection in the web classifier. The macOS main process does skip five pasteboard concealment types (desktop report) before emitting text | Partial. macOS desktop has a concealment check. Web paste of a password is stored as plaintext `content` |
| Windows installer is not code-signed; Smart App Control blocks it; Mac build is signed and notarized | SAC guide | Mac signature and notarization are in the desktop report. The Windows exe was not signature-checked in this pass | Mac half confirmed by the desktop report. Windows half is the vendor's own statement. **(d)** as a binary finding |
| Web app is the recommended way around Smart App Control, and it will not auto-capture | SAC guide, option 1 | Matches section 6.1 | Confirmed |
| Linux: click Paste or press Ctrl+V inside the window; older builds showed a lightning button | Linux guide | The button label is "Paste" (`chunk-OE4254L6.pretty.js:3272`) and the method is still `lightningPaste`. Background poll still exists in the shared Electron main process | The button rename is confirmed. The guide does not mention Linux background capture. Whether the Linux build's main process polls was not re-read from the AppImage here. **(d)** if Linux `main.js` differs |
| Windows: "Syncra picks it up automatically" | iPhone-Windows guide | Matches the shared Electron monitor described in the desktop report | Confirmed if the Windows build ships that `main.js`. The Windows exe was not unpacked here. **(c)** from the shared version `1.0.67` on all three updater channels |
| System requirements: 100 MB disk, 64-bit recommended, macOS 12+, Windows 10+ | `/download` | Mac `LSMinimumSystemVersion` 12.0 is in the desktop report. Disk and Windows minimum were not measured | macOS 12 confirmed via the desktop report. The rest is **(d)** |
| iOS minimum 15.0, app 1.6.2, 47,051,776 bytes, free, 4+, Productivity | iTunes lookup | Public lookup, not a binary | Listing fact, not a code fact |
| Play: 1.6.2, updated 24 Nov 2026, Contains ads, in-app purchases, Everyone, 1K+ downloads, free. Free plan 10 items and 3 devices. Premium 1,000 items, 10 devices, push notifications, "Priority sync" | Play HTML | "Priority sync" occurs nowhere in the client. Device count 3 contradicts client default 2 | Listing fact. "Priority sync" is not implemented in this client |
| Pushbullet comparison: Syncra images and files free up to 10 MB; no SMS; no phone-notification mirroring | `/vs/pushbullet` | This client has no SMS and no notification-mirroring API. Media limits as in the quota row above | The "not a Pushbullet clone" scope is confirmed. The 10 MB / 3 device numbers have the same quota problem |
| Universal Clipboard comparison: Syncra works across Windows, Android, Linux, and web, without proximity, and keeps history | `/vs/apple-universal-clipboard` | The client is cloud Firestore, not a proximity stack | Confirmed as an architecture claim |

### 9.2 Guide pages, short record **(b)**

All six requested guides returned HTTP 200 on 6 December 2026.

| Path | What it tells the user that matters for the code |
|---|---|
| `/guides/windows-smart-app-control-blocked-syncra` | Installer unsigned. Recommended workaround is `app.syncraapp.com`, with an explicit note that the browser will not auto-read the clipboard. SmartScreen "Run anyway" is distinguished from Smart App Control. Support `support@nomaddevs.net` |
| `/guides/copy-paste-between-mac-and-windows` | Desktop capture is described as automatic on the computer. Also describes Deskflow, Synergy, Remote Desktop, and email. Those other tools are not part of Syncra |
| `/guides/copy-paste-between-iphone-and-windows` | PC side automatic. iPhone side is share sheet or an in-app confirm, with a setting named "Auto-sync Clipboard" |
| `/guides/copy-paste-between-android-and-mac` | Same pattern: computer automatic, phone via share sheet or in-app confirm |
| `/guides/copy-paste-between-phone-and-linux` | Tells the Linux user to click Paste or press Ctrl+V inside Syncra. Names AppImage and `.deb`. Also describes KDE Connect, LocalSend, and Telegram |

The phrase "Auto-sync Clipboard" in the phone steps was not found as a user-visible string in this web client. The web setting is the Electron-oriented `clipboard_auto_sync` key, shown in desktop settings. **(d)** whether iOS and Android expose a control with that exact name.

---

## 10. Mobile listings, DNS, and the release bucket

### 10.1 iOS **(b)** from `syncra-appstore-itunes.json`

| Field | Value |
|---|---|
| Name | Syncra - Cloud Clipboard |
| Bundle | `com.syncraapp.syncra` |
| Version | `1.6.2` |
| Current version date | `2026-11-24T18:35:37Z` |
| Original release | `2026-06-09T07:00:00Z` |
| Release notes | "Bug fixes and reliability improvements." |
| Price | `0` USD, formatted Free |
| Size | `47051776` bytes |
| Minimum OS | `15.0` |
| Genre | Productivity (`6007`) |
| Rating | 5, `userRatingCount` 4 |
| Content rating | `4+` |
| Seller / artist | Nomad Devs LLC, `artistId` `6774753846`, `trackId` `6774753844` |
| Seller URL | `https://syncraapp.com` |
| Store URL | `https://apps.apple.com/us/app/syncra-cloud-clipboard/id6774753844` |
| Languages | `EN` |
| Description prices | `$2.99/month` or `$19.99/year` (Save 44%). Premium: "unlimited clipboard history", 10 devices, image clipboard, ad-free |
| Legal links in the description | `https://syncraapp.com/terms`, `https://syncraapp.com/privacy-policy` |

AASA `appID` `L92XY9AC2H.com.syncraapp.syncra` ties this listing to the same Team ID as the signed Mac app.

### 10.2 Google Play **(b)**

GET `https://play.google.com/store/apps/details?id=com.syncraapp.syncra&hl=en&gl=US` on 6 December 2026.

| Field | Visible or embedded text |
|---|---|
| Title | Syncra - Cloud Clipboard |
| Package | `com.syncraapp.syncra` |
| Developer link | `/store/apps/developer?id=Nomad+Devs+LLC` |
| Badges | Contains ads. In-app purchases. Everyone. 1K+ downloads. Price `0` USD |
| Version | `1.6.2` in the embedded data (`"141":[[["1.6.2"]]...]`) |
| Updated | "Updated on Nov 24, 2026" |
| What's new | "Bug fixes and performance improvements." |
| Short description | "Sync your clipboard across all your devices instantly" |
| Long description | Text, links, and images. Free: up to 10 items, up to 3 devices, "Basic sync". Premium: up to 1,000 items, up to 10 devices, push notifications, "Priority sync". Platforms named: iOS, Android, macOS, Windows, Linux. "Secure. All data encrypted in transit" |
| Data safety summary | "This app may collect these data types Personal info, Messages and 3 others". "Data isn't encrypted". "You can request that data be deleted" |
| Adjacent embedded field | `"7.0"` sits next to `1.6.2` in the same data array. The rendered sentences extracted here do not include a "Requires Android 7.0" line, so that label is **(d)** |

Asset links declare the same package with the three fingerprints in section 3.4. The Play page was not asked to reveal which fingerprint signed the APK.

### 10.3 DNS and two Firebase Hosting sites **(b)**

Lookups on 6 December 2026:

| Name | Result |
|---|---|
| `NS syncraapp.com` | `cheryl.ns.cloudflare.com`, `razvan.ns.cloudflare.com` |
| `A syncraapp.com` | `199.36.158.100` (no CNAME on the apex) |
| `AAAA syncraapp.com` | no answer |
| `CNAME app.syncraapp.com` | `syncra-app.web.app` then `A 199.36.158.100` |
| `A` / `CNAME www.syncraapp.com` | no answer |
| `TXT syncraapp.com` | `v=spf1 include:_spf.firebasemail.com ~all` |
| | `google-site-verification=Tu5U2fpKRJHVum3O4Gon8Ejw5_9TTov7wDg2WWLeWcQ` |
| | `firebase=starlight-d1ce7` |
| | `hosting-site=syncra-marketing` |

**(c)** Cloudflare is the DNS host. `199.36.158.100` is Firebase Hosting's address, not a Cloudflare proxy address, and both HTTP responses carry Firebase Hosting's `x-fh-requested-host` and Fastly `x-served-by`. The apex TXT `hosting-site=syncra-marketing` and the app CNAME `syncra-app.web.app` are two Hosting sites in project `starlight-d1ce7`:

- `syncra-marketing`: `https://syncraapp.com` (marketing, guides, legal). Last-modified 3 December 2026.
- `syncra-app`: `https://app.syncraapp.com` (this Angular app). Last-modified 24 November 2026.

`www` had no record in this lookup. **(d)** whether a redirect exists on another name.

SPF includes `_spf.firebasemail.com`. **(d)** which mailbox is actually used beyond the published `support@nomaddevs.net`.

### 10.4 Desktop release bucket **(b)**

`HEAD` and GET of `https://storage.googleapis.com/starlight-d1ce7-desktop-releases/` returned `200` and an XML listing with no `Authorization` header sent. `latest-mac.yml` headers: `content-type: application/yaml`, `x-goog-storage-class: REGIONAL`, `last-modified: Tue, 24 Nov 2026 07:01:41 GMT`, `content-length: 800`.

Updater manifests, all `version: 1.0.67`:

| Channel | Release date in the YAML | Primary file | Size (bytes) |
|---|---|---|---:|
| `desktop/latest-mac.yml` | `2026-11-24T07:00:04.836Z` | `Syncra-1.0.67-arm64.dmg` among four Mac artifacts | arm64 DMG `141586567` |
| `desktop/latest.yml` | `2026-11-24T06:57:50.767Z` | `Syncra Setup 1.0.67.exe` | `113169848` |
| `desktop/latest-linux.yml` | `2026-11-24T06:54:31.104Z` | `Syncra-1.0.67.AppImage` | `146842980` |
| Linux deb in that YAML | same release | `syncra_1.0.67_amd64.deb` | `108138716` |

The arm64 DMG size matches the file hashed in the desktop report. The listing also contains `1.0.66` for the same platforms (exe, setup, dmg, zip, AppImage, deb) and friendly copies under `desktop/latest/` (`Syncra-macOS-arm64.dmg`, `Syncra-macOS-Intel.dmg`, `Syncra-Windows.exe`, `Syncra-Linux.AppImage`, `Syncra-Linux.deb`). 34 keys total. The bucket lists without authentication. Object bytes other than the three YAML manifests were not downloaded in this pass.

`app-update.yml` inside the Mac app, quoted in the desktop report, points at `https://storage.googleapis.com/starlight-d1ce7-desktop-releases/desktop`. That URL is the prefix of these public objects.

### 10.5 Nomad Devs LLC **(b), limited to what these sources say**

| Fact | Source |
|---|---|
| Legal name on the terms | "Nomad Devs LLC" |
| Privacy contact block | "Company: Syncra App" and `support@nomaddevs.net`. No street address in that block |
| Jurisdiction line | "United States, with compliance for GDPR (EU) and CCPA (California)". Document version 1.0. Privacy effective and last updated 26 November 2025 |
| Terms dates | Effective 6 June 2026. Last updated 18 October 2026 |
| Apple seller | Nomad Devs LLC, artist `6774753846` |
| Apple Team ID | `L92XY9AC2H` (AASA and the Mac signature in the desktop report) |
| Mac copyright string | `Copyright © 2026 Nomad Devs LLC` (desktop report `Info.plist`) |
| Play developer name | Nomad Devs LLC |
| Firebase project id | `starlight-d1ce7` |
| Internal npm/GitHub name | `starlight`, `github.com/prabhaskumra/starlight`, from `package.json` in the desktop report. Not re-fetched from GitHub here |

**(d)** State of formation, registered address, and whether `nomaddevs.net` is the company site were not established. No terms or privacy section in the captured text gives a mailing address.

---

## 11. Inferences (kept separate)

1. Web `1.0.38` and desktop renderer `1.0.0-dev` are build-time environment constants that were not aligned with the shipped desktop version `1.0.67` or the mobile version `1.6.2`. The rest of the renderer was rebuilt from the same sources on 24 November 2026.
2. Because `registerDevice` does not check `maxDevices`, the "3 devices" marketing number and the "2 devices" client default can both be wrong at the same time: the UI may warn at 2 while a fourth device still writes, and the server may or may not reject the write.
3. `isPremium()` bypasses the history count entirely. A premium document with `maxClipboardHistory: 1000` does not, by itself, stop item 1001. The count check is skipped. The 1,000 figure is a display and a free-tier comparison unless some other client enforces it. This client does not enforce it for premium users.
4. `fcmToken: null` on desktop and web means cross-device OS notifications on those platforms are local Electron notifications fed by the Firestore listener, not FCM. The privacy policy's FCM paragraph describes a mobile capability or an outdated design.
5. The Play data-safety line "Data isn't encrypted" is the public form that matches the missing client cipher. It does not match the same page's "encrypted in transit" sentence, which does match the `https:` client.
6. Two Hosting sites on one Firebase project explain why the marketing site and the app share a project id and an IP but have different `last-modified` dates, different HSTS max-age values, and different security headers.

---

## 12. Unresolved

1. Firestore Security Rules, Storage Rules, and the deployed source of `redeemPromoCode`, `getOrCreateReferralCode`, `redeemReferralCode`, `getPopup`, and `recordPopupEvent`. Not requested, and not fetched.
2. The live documents `config/plan_limits` and `config/features`. Free history (5 vs 10), free devices (2 vs the advertised 3), and whether free image upload is on, are decided there.
3. iOS and Android binaries: background clipboard, the "Auto-sync Clipboard" setting, Apple sign-in, AdMob, Crashlytics, FCM, StoreKit / Play Billing, and any encryption that is not in the web client.
4. Which of the three Android certificate fingerprints is the Play app-signing key.
5. Cookie names on `app.syncraapp.com` (fingerprints only). Whether Firestore IndexedDB persistence succeeded after the 2.5 s onboarding observation.
6. Windows exe Authenticode status. The SAC guide says unsigned. The exe was not inspected.
7. Linux `main.js` inside the AppImage. The guide's manual Paste step may understate a shared Electron poll, or the Linux main process may differ.
8. `www.syncraapp.com` (no record in this lookup) and any mailing address for Nomad Devs LLC.
9. REA coverage of `chunk-6FZUOI3M.js` is partial. The application tail of that file was read from source. SDK-internal findings for that file are not complete.
10. `analyze_web_bundle` (`ev_190b4176...`) saw 14 scripts on `/onboarding`, not the lazy route chunks. Those lazy chunks are still in the raw capture and in the per-file table because `index.html` and the route table reference them and they were saved on disk. This report did not re-download them.

---

## 13. Source paths

| What | Path |
|---|---|
| Raw web capture (28 files) | `/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/extracted/syncra-web/raw/` |
| Prettified JS | `.../syncra-web/pretty/` |
| Per-file REA JSON | `.../syncra-web/evidence/rea-single-*.json` |
| SHA-256 list | `.../UniSync/research/evidence/syncra-web-artifacts-sha256.txt` |
| Evidence id manifest | `.../UniSync/research/evidence/syncra-web-rea-per-file-manifest.json` |
| iTunes lookup | `.../UniSync/research/evidence/syncra-appstore-itunes.json` |
| Desktop renderer used for the diff | `.../.rea-cache/extracted/syncra-mac/asar-extracted/dist/desktop/browser/` |
| Desktop report | `.../UniSync/research/syncra/01-macos-desktop-binary-asar-rea.md` |
