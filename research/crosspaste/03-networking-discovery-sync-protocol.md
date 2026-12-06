# CrossPaste Desktop: networking, discovery, and sync protocol

Audit of `crosspaste-desktop` at commit `56488e62e5b1b33fbaa9e7e99bfefe54d560a4b1` (release `2.3.2.2845`, subject `:memo: sync 2.3.2.2845 changelog entries and Glama Dockerfile defaults (#5378)`).

Source root:

`/Users/prabeshbhetwal/Desktop/People/Prabesh Bhetwal/Development/AI Projects/UniSync/.rea-cache/repos/crosspaste-desktop`

This report covers the desktop implementation. Android, iOS, HarmonyOS, and the Chrome extension are peers of the same wire contract. Their source is not in this checkout. Where desktop comments or platform constants describe them, that is recorded. Where only a desktop client call remains and the desktop server no longer implements the route, that gap is explicit.

There is no Protobuf, no CBOR, and no custom binary framing outside WebSocket envelopes and encrypted file records. The sync body format is kotlinx.serialization JSON (`encodeDefaults = true`, `ignoreUnknownKeys = true`). Byte arrays on the JSON wire are Base64 via `Base64ByteArraySerializer`. File bytes are raw (or AES-CBC ciphertext when `secure: 1`).

There is no TLS on the sync listener. `app/openssl.yaml` pins OpenSSL 3.6.3 `libcrypto` for pairing v3 SPAKE2 (P-256), not for HTTPS. The server is Ktor CIO, HTTP, bind address chosen by the engine (typically all interfaces), port persisted in config.

## 0. Topology in one pass

CrossPaste is a mesh of paired peers, not a hub.

- Each desktop runs its own HTTP server and advertises itself with JmDNS.
- A copy on device A is pushed as metadata to every currently connected peer that is allowed to receive it and speaks the same sync version.
- File and image bytes are not in that metadata push. The receiver pulls chunks, or (share-extension / push mode only) the sender uploads chunks after a prepare handshake.
- A device that received a remote paste relays it only to peers that are not on the source device's subnet, and never to devices already listed in `X-Relay-Seen`. Same-LAN peers are expected to have been pushed by the originator. A desktop therefore bridges a phone or a VPN peer onto the rest of the LAN, and does not fan out again inside one subnet.
- Liveness is HTTP heartbeat, replaced by a WebSocket when the connection policy says this side should dial. WebSocket ping/pong (Ktor) plus an application heartbeat keep the socket up. HTTP polling continues when the socket is down.
- Trust is a stored ECDH P-256 public key per `appInstanceId` in `SecureDatabase`. The sync protocol version must be equal (`SyncApi.VERSION = 3`) or the peer is `INCOMPATIBLE` and is not synced.
- Catch-up is a bounded pull of the peer's recent SQLite row ids, not a vector clock and not a full history drain.

Clocks: `HostInfo.lastSeen` is stamped locally on receipt and is never trusted from the wire. Paste catch-up uses the sender's database id, not `createTime`, once both sides speak `/pull/pasteBatchById`. `PasteData.createTime` is `@Transient` and is rewritten to local receive time.

## 1. LAN discovery and network topology

### 1.1 Mechanism

DNS-SD over mDNS, implemented with JmDNS (`javax.jmdns`), one JmDNS instance per selected IPv4 interface.

| Item | Value | Source |
|---|---|---|
| Service type | `_crosspasteService._tcp.local.` | `app/src/desktopMain/kotlin/com/crosspaste/net/DesktopPasteBonjourService.kt:77` |
| Instance name | `crosspaste@{appInstanceId}@{hostAddress with '.' replaced by '_'}` | same file, lines 200-207 |
| Port | `EndpointInfo.port` (the live HTTP port) | lines 200-207 |
| Weight, priority | `0, 0` | `ServiceInfo.create` call, line 204 |
| TXT | numeric keys `"0"`, `"1"`, ... each a 128-character slice of Base64(JSON(`SyncInfo`)) | `app/src/commonMain/kotlin/com/crosspaste/utils/TxtRecordUtils.kt:6-28` |
| mDNS UDP | 5353, standard multicast. Documented in `doc/en/FQA.md` | no extra UDP broadcast or custom multicast in this tree |
| Native Bonjour / Avahi / WinRT | not used by the app. FAQ tells users to browse with `dns-sd` or `avahi-browse` | `doc/en/FQA.md` |

E2E helpers repeat the same type string: `e2e/src/desktopMain/kotlin/com/crosspaste/e2e/protocol/DiscoveryDriver.kt:21` and `e2e/.../BonjourAdvertiser.kt:33`.

Decode path: `DesktopServiceListener.serviceResolved` reads `textBytes` with `ByteWrangler.readProperties`, then `TxtRecordUtils.decodeFromTxtRecordDict<SyncInfo>` (`DesktopServiceListener.kt:37-51`). Chunks are sorted by integer key. Empty TXT is ignored.

`serviceRemoved` parses `appInstanceId` from the instance name: exactly three `@`-separated parts, first must be `crosspaste` (`DesktopServiceListener.kt:58-67`).

There is no DNS-SD subtype, no separate TXT keys for version or public key. The whole `SyncInfo` JSON is the TXT payload. Public keys are not in the advertisement. Trust is a later HTTP handshake.

### 1.2 What is advertised: SyncInfo

`core/src/commonMain/kotlin/com/crosspaste/dto/sync/SyncInfo.kt`

```
SyncInfo {
  appInfo: AppInfo
  endpointInfo: EndpointInfo
}
```

`AppInfo` (`core/.../app/AppInfo.kt:8-14`):

| Field | Type | Notes |
|---|---|---|
| `appInstanceId` | String | Stable identity. Must rotate if the paste database is reset (`doc/en/PasteCatchUp.md`) |
| `appVersion` | String | Display / metadata. Not the protocol version |
| `appRevision` | String | |
| `userName` | String | |
| `pairingVersion` | Int? | Absent on old peers. Desktop production value is 3 unless libcrypto fails to load, in which case the advertised value degrades to 2 (`SyncApi.kt:9-17`) |

`EndpointInfo` (`core/.../dto/sync/EndpointInfo.kt:8-15`):

| Field | Type |
|---|---|
| `deviceId` | String |
| `deviceName` | String |
| `platform` | `Platform` |
| `hostInfoList` | `List<HostInfo>` |
| `port` | Int |

`Platform` (`core/.../platform/Platform.kt:6-28`):

| Field | Type | Known `name` values |
|---|---|---|
| `name` | String | `Windows`, `Macos`, `Linux`, `iPhone`, `iPad`, `Android`, `HarmonyOS`, `ChromeExtension`, `Unknown` |
| `arch` | String | On iPhone, may be a model identifier such as `iPhone19,4` |
| `bitMode` | Int | 64 checked by `is64bit()` |
| `version` | String | OS version string |

`name` is a wire value. UI display rewrites `Macos` to `macOS` and must not be sent (`Platform.kt:39-44`).

`HostInfo` (`core/.../db/sync/HostInfo.kt:6-15`):

| Field | Type | Notes |
|---|---|---|
| `networkPrefixLength` | Short | CIDR prefix of that address |
| `hostAddress` | String | IPv4 literal from desktop enumeration |
| `lastSeen` | Long | Default 0 on the wire. Receivers overwrite it with local epoch millis. Cross-device clocks are ignored (`HostInfo.kt:20-26`) |

Merge rule `HostInfo.mergeRecent` (`HostInfo.kt:28-46`):

- Incoming addresses are de-duplicated and stamped `lastSeen = now`.
- Existing addresses not in the incoming set are kept.
- Sort newest first, de-dupe by address, cap at `MAX_RECENT_HOST_INFO = 8`.
- Eviction is LRU by capacity, not by a timeout. A stable address is not aged out by the clock. Ghosts fall off when newer addresses arrive.

`SyncInfo.merge` (`SyncInfo.kt:19-40`) lets the incoming advertisement win on metadata and merges host lists through `mergeRecent`.

### 1.3 Port assignment

Default configured port is **13129**.

`app/src/desktopMain/kotlin/com/crosspaste/config/DesktopAppConfig.kt:22` (`override val port: Int = 13129`).

Startup (`DesktopPasteServer.kt:24-50`):

1. Read the persisted port.
2. `startServer(configuredPort)` on Ktor CIO, `wait = false`.
3. If the failure is "port in use", stop the partial server and `startServer(0)` (ephemeral).
4. Read `resolvedConnectors().first().port`.
5. If it differs from the configured port, persist the new value.

The port is not fixed in the mDNS record until the server has bound. `SyncInfoFactory.createSyncInfoIfReady` returns null while the port is 0, and heartbeats fall back to a plain GET until a port exists (`SyncResolver.kt:624-633`).

Manual add UI defaults the port field to `"13129"` (`AddDeviceDialog.kt:64`).

### 1.4 Which interfaces are bound

`DesktopNetworkInterfaceService` (`app/src/desktopMain/.../DesktopNetworkInterfaceService.kt`) is the live set JmDNS binds.

Triggers, combined then `distinctUntilChanged`:

- Config: `enableDiscovery` and `useNetworkInterfaces` (JSON array of interface names).
- OS network-change flow, debounced **500 ms** (`NETWORK_CHANGE_DEBOUNCE`, line 151).

Resolution (`resolveNetworkInterfaceInfos`, lines 114-138):

| Condition | Result |
|---|---|
| `enableDiscovery == false` | Empty list. No mDNS. |
| Discovery on, saved interface list empty | Auto-pick preferred interface and **persist** that name. |
| Saved names match live interfaces | Bind exactly those. |
| Saved names all offline, something else is up | Bind the preferred interface **in memory only**. Preference is kept so it heals when it returns. |
| Discovery off | Never resurrected by the offline fallback. |

`AbstractNetworkInterfaceService.getAllNetworkInterfaceInfo` (`AbstractNetworkInterfaceService.kt:128-201`):

- `NetworkInterface.getNetworkInterfaces()`.
- Drop `!isUp`, loopback, and `isVirtual`.
- Keep only `Inet4Address`. IPv6 addresses are enumerated by the JVM and then discarded (`processAddress`, lines 214-222).
- No last-octet heuristic. `.0`, `.1`, and `.255` are valid hosts (hotspot gateways such as `192.168.137.1` and `192.168.2.1` are called out in the comment, lines 224-228).

Ranking for the preferred interface (`sortAddresses`, lines 283-296), in order:

1. Type rank: known LAN name = 0, unknown = 1, likely virtual = 2, cellular = 3.
2. Legacy interface index (`eth0` before `eth1`). systemd names (`enp0s3`) do not match `^[a-zA-Z]+([0-9]+)$` and score index 0.
3. Private range: `192.168/16` = 0, `172.16/12` = 1, `10/8` = 2, other = 3.
4. Larger prefix length (smaller network) first.
5. Higher last octet first.

Known LAN prefixes (`AbstractNetworkInterfaceService.kt:58-70`): `eth`, `en`, `em`, `wlan`, `wlp`, `wlx`. macOS Wi-Fi and Ethernet are both `en*`.

Cellular prefixes, ranked last (`73-83`): `rmnet`, `rev_rmnet`, `ccmni`, `pdp_ip`, `clat`, `wwan`, `wwp`.

Virtual name prefixes (`19-40`): `vmnet`, `vmware`, `vboxnet`, `vbox`, `docker`, `br-`, `veth`, `virbr`, `vethernet`, `tun`, `tap`, `wsl`, `ham`, `pangp`, `utun`, `awdl`, `llw`, `bridge`, `anpi`.

Virtual MAC OUIs (`43-53`): `00:50:56`, `00:0c:29`, `00:05:69` (VMware), `08:00:27` (VirtualBox), `00:15:5d` (Hyper-V), `02:42:` (Docker), `52:54:00` (QEMU/KVM), `00:16:3e` (Xen).

Type rank checks virtual **before** known-LAN, so a tunnel named `en...` still ranks as virtual (`61-64`).

Tailscale, WireGuard, and similar userspace tunnels match `tun`, `tap`, or `utun` and are ranked below physical LAN. They are still usable if the user selects them, or if they are the only up interface (auto-select). There is no Tailscale-specific API.

VPN / cross-subnet reachability is not solved by mDNS (multicast does not cross Tailscale reliably). It is solved later:

- Authenticated heartbeat and `/sync/telnet` can carry the caller's `SyncInfo`.
- `GeneralSyncManager.trustSyncInfo` (`GeneralSyncManager.kt:464-522`) records the observed TCP source IPv4 as a `/32` `HostInfo` when it is routable and not already listed. That address is a candidate for telnet, not an instant `CONNECTED`.
- `NetUtils.normalizeRoutableIpv4` is the filter. Extensions are excluded. Port must be `> 0`.

### 1.5 Subnet filter

`HostInfoFilter` (`app/src/commonMain/.../net/HostInfoFilter.kt`) compares two addresses under the stored prefix.

- Accepts dotted IPv4 and colon IPv6 literals (`looksLikeIpLiteral`, lines 66-70).
- Different address family: no match.
- Prefix is clamped to the address bit length.
- Used to decide "same subnet" for relay suppression and for which local address to advertise back to a peer.

Desktop never puts IPv6 into `HostInfo`, so the IPv6 branch is latent.

### 1.6 Network change, sleep, and wake

There is no dedicated sleep/wake listener. Wake shows up as an interface or path change.

| OS | Implementation | Signal |
|---|---|---|
| macOS | `MacosNetworkStateMonitor.kt` | `NWPathMonitor` via `MacosApi`. Initial path update on start, then interface, IP, and reachability changes. |
| Windows | `WindowsNetworkStateMonitor.kt` | `NotifyIpInterfaceChange` + `NotifyUnicastIpAddressChange`. If registration fails the flow stays silent and discovery is config-driven only. |
| Linux | `LinuxNetworkStateMonitor.kt` | RTNETLINK `NETLINK_ROUTE`, daemon thread `poll` then `recv`. Link and IPv4/IPv6 address changes. `stop` is not joined; the monitor is started once for the process lifetime (comment lines 35-40). |

`DesktopPasteBonjourService` collects `networkInterfaces` into a **conflated** channel (`:109`) so a burst of changes rebuilds only the latest snapshot.

`processNetworkChange` (`:144-151`):

1. Cancel any setup-retry job.
2. Bump generation.
3. Close every JmDNS instance (10 s close budget, `CLOSE_TIMEOUT = 10000`, lines 83 and 511-541).
4. If the new list is non-empty, register and listen again.

Failed interfaces retry **3** times, **2 seconds** apart (`MAX_SETUP_RETRIES = 3`, `SETUP_RETRY_DELAY = 2.seconds`, lines 85-87 and 257-277).

While the machine has no selected interface (sleep, cable out, cold start), `SyncResolver.discoverAndConnect` does not telnet. It stays `DISCONNECTED` (`SyncResolver.kt:299-311`). The next network event re-resolves.

Lifecycle close of Bonjour waits at most **4 s** (`LIFECYCLE_CLOSE_TIMEOUT = 4000`, line 84).

### 1.7 Active scan and manual refresh

| Constant | Value | Use |
|---|---|---|
| `ACTIVE_SCAN_TIMEOUT` | 3000 ms | `JmDNS.list` |
| `INTERFACE_SCAN_INTERVAL` | 5000 ms | Throttle of a full PTR scan for one target |
| `DEVICE_RESOLVE_INTERVAL` | 2000 ms | Throttle of `requestServiceInfo` |
| `MIN_SEARCH_DURATION` | 2000 ms | Manual refresh UI stays in "searching" at least this long |
| Nearby fast-reconnect cooldown | 5000 ms | `GeneralNearbyDeviceManager.kt:174` |

`refreshAll` (`DesktopPasteBonjourService.kt:280-305`) removes and re-adds the service listener, lists the type, then `requestServiceInfo` for each name. It sets `NearbyDeviceManager` searching true/false.

`refreshTarget(appInstanceId, hostInfoList)` ignores `hostInfoList` on this backend. The comment at lines 332-333 says the list exists for backends that can target a remote address. Desktop probes every local JmDNS for a name starting with `crosspaste@{appInstanceId}@`.

Resolved peers go to `NearbyDeviceManager.addDevice`. A device is removed only when no remaining registration still sees that `appInstanceId` (`recordRemoved`, lines 434-452). Self, already-paired devices, and the blacklist are filtered out of the nearby list (`GeneralNearbyDeviceManager.kt:70-75`).

### 1.8 Manual IP

`AddDeviceDialog.kt:152-161`: `GET /sync/syncInfo` on the typed host and port. On success with a non-empty `hostInfoList`, `syncManager.updateSyncInfoAndReconnect`. Empty host list is a failure ("not discoverable"), not a stored row with nothing to dial (`:164-176`). This path does not use mDNS.

`GET /sync/syncInfo` (`SyncRouting.kt:217-225`) builds `SyncInfo` from `networkInterfaceService.advertiseHostInfo(requestHost)`, so the answer is the server's addresses on the client's subnet, not every NIC.

### 1.9 Unauthenticated address push

`GET /sync/telnet` (`SyncRouting.kt:227-247`):

- Body: integer `SyncApi.VERSION` (3).
- Response header `appInstanceId` (`HEADER_APP_INSTANCE_ID`).
- Optional request header `crosspaste-sync-info`: Base64(JSON `SyncInfo`) (`SyncInfoHeaderCodec.kt:25-40`).
- The server adds that `SyncInfo` to the nearby map **only if** `secureStore.existCryptPublicKey(appInstanceId)`. Unknown peers stay on mDNS. This is a routing hint for a paired peer whose IP changed, not a trust grant.

`TelnetHelper` (`TelnetHelper.kt:45-199`) sends that header only for local addresses on the probed host's subnet, and only when the set changed since the last 200 (`lastAdvertised`).

Timeouts: fast probe **500 ms**, full-list race **2000 ms** (`FAST_TIMEOUT`, `SLOW_TIMEOUT`, lines 53-54). `switchHost` races every `HostInfo` and returns the first identity-accepted hit, then cancels the rest.

Identity rule (`TelnetResult.identityAccepted`, lines 41-42): admit if the expected id is null, or the header is absent (old peer), or the header matches. Reject a positive mismatch (ghost on a reused IP). Trust is still the encrypted heartbeat.

Ordering before the probe (`SyncResolver.discoverReachableHost`, lines 534-564): `lastSeen` descending, current `connectHostAddress` wins ties. Fast-probe the freshest address, then race the rest.

## 2. Pairing and trust

Three credentials exist and must not be mixed (`PairingCredential.kt:23-42`).

| Type | What it is | Where it is checked |
|---|---|---|
| `QrBearerToken` | 6-digit random token the display side shows. Not derived from keys. | `POST /sync/trust`, `sameToken` |
| `SasCode` | 6-digit value from both ECDH public keys, after key exchange | Client still calls `POST /sync/trust/v2/*`. **This desktop server no longer mounts those routes.** |
| `V3Pin` | 6-digit PAKE password, session-bound, never sent | SPAKE2 inside `POST /sync/pairing/v3/*` |

Selection (`GeneralSyncManager.kt:557-574`, `selectPairingCredentialType`):

| Local advertised pairing | Remote `pairingVersion` | UI credential |
|---|---|---|
| `>= 3` and remote `>= 3` | V3 pin |
| Remote `>= 2` and remote `< 3` | SAS (legacy v2-only peer) |
| Otherwise, including local `< 3` talking to a v3 peer | QR bearer token |

`SyncApi.supportsSASPairing`: remote non-null and `>= 2` (`SyncApi.kt:22-23`). `supportsPairingV3`: remote `>= 3` (`:25-26`).

`SyncApi.VERSION` (sync) and `SyncApi.PAIRING_VERSION` (pairing) are both 3 and are different negotiations. A pairing-version mismatch does not by itself mark the peer `INCOMPATIBLE`. A sync-version mismatch does.

### 2.1 Long-term keys

`SecureKeyPair` (`core/.../secure/SecureKeyPair.kt`):

- Sign: ECDSA P-256.
- Crypt: ECDH P-256.
- Generators: `CryptographyUtils.kt:26-29`.

The local key pair lives in the platform secure store (`MacosSecureStoreFactory`, `WindowsSecureStoreFactory`, `LinuxSecureStoreFactory`). Peer crypt public keys live in SQLite:

`shared/src/commonMain/sqldelight/com/crosspaste/db/SecureDatabase.sq`

```
CryptPublicKey (
  appInstanceId TEXT PRIMARY KEY,
  serialized BLOB
)
```

`existCryptPublicKey` is the "we have paired" bit. Heartbeat decrypt failure deletes the key and returns the peer to unverified (`SyncResolver.kt:370-373`, `489-492`).

Device rows live in `SyncRuntimeInfoDatabase.sq` (`SyncRuntimeInfoEntity`). Trust is not a column on that row. Removing a device deletes the row and is supposed to drop the crypt key via `SyncDeviceManager.removeDevice`. Receipt state is cleared with the peer (`PastePullCursorManager.removeDevice`, lines 110-115).

`SyncRuntimeInfo` fields (`shared/.../db/sync/SyncRuntimeInfo.kt:12-28`): identity, version, user, device id and name, platform, host list JSON, port, optional `noteName`, connected prefix and address, `connectState`, `allowSend` (default true), `allowReceive` (default true), `createTime`, `modifyTime`.

Connect states (`SyncState.kt:6-11`):

| Constant | Int | Meaning |
|---|---|---|
| `CONNECTED` | 0 | Heartbeat or WebSocket ok, keys match, versions equal |
| `CONNECTING` | 1 | Host found, authentication in progress |
| `DISCONNECTED` | 2 | No reachable host or heartbeat failed |
| `UNMATCHED` | 3 | Decrypt failed. Transitional: key is deleted, then token or unverified |
| `UNVERIFIED` | 4 | Reachable, same version, no stored crypt key |
| `INCOMPATIBLE` | 5 | `SyncApi.VERSION` not equal |

Rename is `noteName` only (`updateNoteName`). It does not change `deviceName` or the wire identity.

`allowSend` / `allowReceive` are per-peer local policy, not a wire capability exchange.

### 2.2 QR payload (bearer token), desktop and mobile

Generator: `QRCodeGenerator.kt:22-97`.

1. `SyncInfo` JSON from current-use interfaces (not the ranked-only preferred list: `getCurrentUseNetworkInterfaces`).
2. UTF-8 bytes of that JSON.
3. Token is a 6-character decimal string (`AppTokenService.randomToken`, line 185: each char `'0'+Random.nextInt(10)`), parsed as `Int`.
4. `offset = token % jsonSize`.
5. Rotate the JSON bytes left/right by `offset` (`rotate`, lines 80-88).
6. Append the token as 4 big-endian bytes.
7. Base64-encode the concatenation. That string is the QR. There is no URI scheme, no `crosspaste://`, no public keys inside the QR.

The scanner (`decodeSyncInfo`, lines 53-78) splits the last 4 bytes as the token, unrotates, JSON-decodes `SyncInfo`. The token is then posted to the display device.

Token lifetime (`AppTokenService.kt:59-76`): while the pairing view is open, progress runs 100 steps of **300 ms** (30 seconds) then `refreshToken()`. `sameToken` is true only while refresh is active and the integer matches (`:89-94`). A new verifier joins the current token. The last verifier leaving stops refresh.

Display side route: `GET /sync/showPairingCode` (`SyncRouting.kt:200-215`).

- Rejected when `enableRemoteShowPairingCode` is false: `REMOTE_SHOW_PAIRING_CODE_DISABLED`.
- Rejected when the v3 acceptance window is locked: `REMOTE_SHOW_PAIRING_CODE_LOCKED`.
- Otherwise `appTokenApi.showPairingCode()` and 200.

`GET /sync/showToken` is **not mounted**. `SyncClientApi.showToken` still calls it for old peers (`SyncClientApi.kt:265-270`). `SyncIntegrationTest` names the removal ("Remote showToken and v2 trust routes are removed"). `SyncDeviceManager.showToken` treats 404 as "stay UNVERIFIED" (`SyncDeviceManager.kt:131-133`).

Trust request: `POST /sync/trust` (`SyncRouting.kt:253-341`).

Headers:

| Header | Required | Role |
|---|---|---|
| `appInstanceId` | yes | Caller identity. Missing: `NOT_FOUND_APP_INSTANCE_ID` |
| `crosspaste-host` | optional | Used as the host hint when persisting trust |
| `crosspaste-sync-info` | optional | Base64 `SyncInfo` for peers mDNS cannot see (extension). Dropped if its `appInstanceId` does not match the authenticated one (`DefaultServerModule.trustSyncInfo`, lines 168-184) |

Body `TrustRequest` (`dto/secure/TrustRequest.kt`):

```
TrustRequest {
  pairingRequest: PairingRequest
  signature: Base64   // ECDSA over the pairing request canonical string
}
PairingRequest {
  signPublicKey: Base64
  cryptPublicKey: Base64
  token: Int          // the 6-digit QR token
  timestamp: Long     // initiator epoch millis
}
```

Signature preimage (`CryptographyUtils`, pairing request): the implementation verifies with `verifyPairingRequest`. The response preimage is the concatenation of Base64(sign key), Base64(crypt key), and decimal timestamp (`CryptographyUtils.kt:95-100`). Request signing is the matching `signPairingRequest`.

Server checks, under `pairingVersionCoordinator.withPeerLock(appInstanceId)`:

1. Rate limit by **remote IP only** (spoofed `appInstanceId` must not burn another device's budget). Limiter: 10 per key, 100 global, 60 s window (`PairingRateLimiter.kt:70-73`).
2. If a v3 session is active for this peer, refuse with `PAIRING_VERSION_UNSUPPORTED` (no downgrade to QR, comment at `SyncRouting.kt:51-53`).
3. Verify ECDSA. Fail: `SIGN_INVALID`.
4. `sameToken(token)`. Fail: `TOKEN_INVALID`.
5. Decode crypt public key (shape check) and `saveCryptPublicKey`.
6. Respond `TrustResponse { pairingResponse, signature }`.
7. `releaseVerifier`, then `trustSyncInfo`.

`PairingResponse`: both public keys plus `timestamp` (`dto/secure/PairingResponse.kt`).

The initiator (`SyncClientApi.trust`, lines 90-148) verifies the response signature and saves the peer crypt key. `SyncResolver.trustByBearerToken` (lines 729-758) then heartbeats (which also advertises our address) and sets `CONNECTED`.

This is the path a phone uses while the desktop pairing code / QR is on screen. Desktop-to-desktop uses it when either side is not v3.

### 2.3 Pairing v2 SAS (client remains, server removed)

Still in `SyncClientApi.kt` and `SyncResolver.trustBySasCode` (lines 764-840), for a remote whose `pairingVersion` is 2.

1. `POST /sync/trust/v2/exchange` with `KeyExchangeRequest { signPublicKey, cryptPublicKey, timestamp, signature }`. `timestamp` is a local generation counter (`PendingExchangeLedger`), not wall clock.
2. Both sides can compute SAS: SHA-256 of the two crypt public keys concatenated in lexicographic order. Take the first 4 bytes as a big-endian int, clear the sign bit, mod 1_000_000 (`CryptographyUtils.computeSAS`, lines 103-119). User compares the 6-digit values.
3. `POST /sync/trust/v2/confirm` with `TrustConfirmRequest { timestamp, signature }` and header `crosspaste-host`.
4. `POST /sync/trust/v2/cancel` with header `crosspaste-exchange-timestamp` so a stale cancel cannot drop a newer exchange.

**None of `/sync/trust/v2/exchange`, `/confirm`, `/cancel` are registered in `SyncRouting.kt`.** A current desktop cannot act as SAS acceptor. A current desktop can still be the SAS initiator against an older peer that still serves those routes. If that call 404s, trust fails and the peer stays `UNVERIFIED`.

Mismatch is treated as a possible MITM and does not save the key (`SyncResolver.kt:805-810`).

### 2.4 Pairing v3 (SPAKE2), desktop and any v3 peer

Frozen constants: `core/.../pairing/v3/PairingV3.kt`. The file says every value is shared with mobile and golden vectors. Do not treat them as tunable except the policy durations marked default.

| Constant | Value |
|---|---|
| `PROTOCOL_VERSION` | 3 |
| Ciphersuite | `SPAKE2-P256-SHA256-HKDF-SHA256-HMAC-SHA256` |
| Domains | `CrossPaste-Pairing-v3-Intent`, `-Offer`, `-PIN`, `-Transcript` |
| HKDF labels | `crosspaste-v3-confirm-initiator`, `confirm-acceptor`, `handshake-aead`, `commit-receipt` |
| MAC contexts | `INITIATOR-CONFIRM`, `ACCEPTOR-CONFIRM`, `INITIATOR-IDENTITY`, `ACCEPTOR-IDENTITY`, `INITIATOR-COMMIT`, `ACCEPTOR-COMMIT-ACK` |
| `SESSION_ID_SIZE`, `REQUEST_ID_SIZE`, `NONCE_SIZE` | 16 bytes |
| `PIN_SECRET_SIZE` | 32 |
| `PIN_LENGTH` | 6 |
| `DERIVED_KEY_SIZE` | 32 |
| `PAKE_SHARE_SIZE` | 65 (uncompressed SEC1, prefix `0x04`) |
| Default PIN lifetime | 30 s |
| Generation grace | 15 s |
| Session TTL | 10 min |
| Receipt TTL | 10 min |
| Intent tombstone TTL | 30 min |
| Max active incoming sessions | 4 |
| Max intent tombstones | 64 |
| Proof attempts per PIN generation | **1** (hard rule) |
| Cumulative acceptor proof failures | **10**, then the window locks until a local Add Device gesture |

PIN derivation (`PairingPinGenerator.kt`): `HMAC-SHA256(R, pinContext \|\| u32 counter)` with rejection sampling so the result is uniform on `000000..999999`, leading zeros kept. `R` is 32 fresh random bytes per generation. The PIN is not on the wire.

PAKE: RFC 9382 SPAKE2 over P-256 (`Spake2P256.kt`), using bundled OpenSSL when the desktop backend loads (`app/openssl.yaml`, OpenSSL 3.6.3). If libcrypto cannot load, advertised pairing version drops to 2 (`SyncApi.kt:9-15`) and this desktop will not offer v3.

Session states (`PairingSessionState.kt:3-36`):

```
INTENT_RECEIVED -> PIN_AVAILABLE -> PAKE_NEGOTIATING -> PEER_CONFIRMED -> COMMITTING -> TRUSTED
```

From `PAKE_NEGOTIATING` a failed proof returns to `PIN_AVAILABLE` (new generation) or aborts. Abort states from every non-terminal state: `REJECTED`, `CANCELLED`, `EXPIRED`, `FAILED`. `TRUSTED` is only reachable from `COMMITTING`. Terminal states have no successors.

Routes (`PairingV3Routing.kt`). All require header `appInstanceId`. Bodies are JSON. Remote address is `origin.remoteAddress`, not `remoteHost`, because reverse DNS stalled about 3.5 s on LANs without PTR and blew the 3 s client timeout (comment lines 53-55, issue #4874).

| Method | Path | Request | Success body |
|---|---|---|---|
| POST | `/sync/pairing/v3/intent` | `PairingIntentV3` | `PairingOfferV3` |
| POST | `/sync/pairing/v3/proof` | `PairingProofV3` | `PairingProofResponseV3` |
| POST | `/sync/pairing/v3/commit` | `PairingCommitV3` | `PairingCommitAckV3` |
| POST | `/sync/pairing/v3/cancel` | `PairingCancelV3` | empty 200 |

`PairingIntentV3` (`dto/pairing/v3/PairingIntentV3.kt:13-28`): `protocolVersion`, `requestId` (16), `initiatorAppInstanceId`, `targetAppInstanceId`, `initiatorDisplayName`, `initiatorSignPublicKey`, `initiatorCryptPublicKey`, `initiatorNonce` (16), `supportedCiphersuites`, `signature`. The signature covers the canonical encoding of the preceding fields. It proves possession of the sign key. It does not make the key trusted.

`PairingOfferV3` (lines 13-33): `protocolVersion`, `selectedCiphersuite`, `sessionId` (16), `requestHash`, `tokenGeneration`, `pinExpiresAt` (epoch millis), both app instance ids, acceptor sign and crypt keys, `acceptorNonce`, `acceptorPakeShare` (65), `signature`. PIN and PIN secret are absent.

`PairingProofV3`: `sessionId`, `tokenGeneration`, `initiatorPakeShare`, `transcriptHash`, `initiatorKeyConfirmation`, `initiatorIdentitySignature`. PIN is only the PAKE password.

`PairingProofResponseV3`: `sessionId`, `transcriptHash`, `acceptorKeyConfirmation`, `acceptorIdentitySignature`.

`PairingCommitV3`: `sessionId`, `transcriptHash`, `commitMac`. A byte-identical retry is idempotent. A different commit for the same session is rejected. The acceptor persists the initiator crypt key only after a valid commit.

`PairingCommitAckV3`: `sessionId`, `transcriptHash`, `receiptMac`. The initiator persists the acceptor crypt key only after this receipt verifies.

`PairingCancelV3`: `sessionId` only. Pre-PAKE cancel is advisory and unauthenticated (comment in the DTO: a MAC-bound cancel would need a new frozen label). Cancelling a terminal session is idempotent.

Errors (`PairingErrorV3.kt`): `PAIRING_DISABLED`, `PAIRING_VERSION_UNSUPPORTED`, `PAIRING_CIPHERSUITE_UNSUPPORTED`, `PAIRING_CAPACITY_EXCEEDED`, `PAIRING_RATE_LIMITED`, `PAIRING_SESSION_NOT_FOUND`, `PAIRING_SESSION_EXPIRED`, `PAIRING_SESSION_CONSUMED`, `PAIRING_PIN_EXPIRED`, `PAIRING_PROOF_INVALID`, `PAIRING_TRANSCRIPT_MISMATCH`, `PAIRING_IDENTITY_INVALID`, `PAIRING_INVALID_STATE`, `PAIRING_REJECTED`, `PAIRING_CANCELLED`. Responses must not say whether a PIN was close or which sub-proof failed.

Key schedule (`PairingKeySchedule.kt`): HKDF-SHA256, salt = transcript hash, IKM = PAKE shared secret. Four independent 32-byte keys. Confirmations and commit/receipt MACs are HMAC-SHA256 over `transcriptHash \|\| context`. Comparison is constant-time.

Transcript codec (`PairingTranscriptCodec.kt`) writes a canonical field list (domain string, then numbered fields). Intent and offer are domain-separated before hashing.

Service entry points (`PairingProtocolV3Service.kt`): `handleIntent` (120), `handleProof` (312), `handleCommit` (454), `handleCancel` (602), `startPairing` (646), `submitPin` (758), `retryCommit` (932), `refreshOffer` (1050), `cancelSession` (1139). Maintenance loop expires sessions and rotates PINs (1344-1381). Shape limits (1700-1705): key 256 bytes, signature 256, display name 128, app instance id 64, at most 8 ciphersuite strings of length 64. Session id collision retries: 3 (1692).

After commit, `trustSyncInfo` runs (`PairingV3Routing.kt:100-115`) so the peer row exists before the first heartbeat. Commit may attach `crosspaste-sync-info` for a browser extension that does not do mDNS (`PairingV3ClientApi` advertises with a 1 s budget, `COMMIT_ADVERTISE_TIMEOUT`).

Desktop-to-desktop: both sides v3, the unverified side is the initiator (`startPairing` / `submitPin`), the side showing Add Device is the acceptor (`handleIntent` creates the PIN). Desktop-to-phone is the same HTTP dialogue if the phone advertises `pairingVersion >= 3`. A phone that only implements QR uses section 2.2 against `/sync/trust` while the desktop token is on screen. HarmonyOS is only a `Platform.name` (`HarmonyOS`). This repo does not contain a Harmony-specific handshake.

### 2.5 Unpair, block, re-pair after IP change

- Remove: authenticated `POST /sync/control/notifyRemove` (below), then local row delete and crypt-key delete.
- Exit of the remote app: `POST /sync/control/notifyExit` marks the peer exited. It does not forget the key.
- Block: local blacklist in config, filtered in `GeneralNearbyDeviceManager`. CLI `POST /cli/devices/{id}/block` is the local control plane, not a LAN message.
- IP or port change: mDNS TXT updates, telnet header push, and heartbeat `SyncInfo` merge addresses (cap 8). `verifyConnection` on heartbeat failure re-discovers in the same pass (`SyncResolver.kt:499-507`) so a move is `CONNECTED -> CONNECTING -> CONNECTED` without a user-visible drop when some advertised address still answers.
- Re-pair after key loss: decrypt failure deletes the crypt key and the peer returns to `UNVERIFIED`. A new v3 session or QR trust writes a new key. Established trust does not store the pairing version (`SyncResolverTest` comment: persisted trust is capability-agnostic).

### 2.6 Resolver state machine

`SyncResolver.processEvent` holds a per-device mutex (`SyncResolver.kt:92-97`).

`resolve` (220-256):

| Platform | Behaviour |
|---|---|
| Extension (`ChromeExtension`) | No telnet. `CONNECTED` if `wsSessionManager.probe` succeeds, else `DISCONNECTED`. Unexpected states are left as-is. |
| `DISCONNECTED` or `INCOMPATIBLE` | `discoverAndConnect` |
| `CONNECTING` or `UNMATCHED` | `authenticate` on the stored host, else rediscover |
| `UNVERIFIED` | If a crypt key appeared (v3 commit), authenticate. Else try QR token cache. Else telnet: stay unverified, or incompatible, or disconnected. |
| `CONNECTED` | If WebSocket is up and (no heartbeat-ack capability, or probe succeeds), skip HTTP. Else HTTP heartbeat. Failure re-discovers. |

`authenticate` (354-393): if a crypt key exists, encrypted heartbeat. `CONNECTED` upgrades WebSocket. `UNMATCHED` deletes the key and tries the token cache. No key: token cache, else `UNVERIFIED` if telnet version matches.

WebSocket dial policy (`WsConnectionPolicy.kt:15-40`):

| Weight | Who |
|---|---|
| 2 | Extension. Always dials desktop and mobile. |
| 1 | Non-desktop (phone, tablet, Harmony). Dials desktop. |
| 0 | Desktop. |

Same weight: the lexicographically smaller `appInstanceId` dials. Desktop does not dial a phone. The phone dials `/ws/sync`.

## 3. Transport

### 3.1 Server

| Piece | Choice | Source |
|---|---|---|
| Engine | Ktor CIO | `DesktopServerFactory.kt:8` |
| Engine config | empty lambda | line 10 |
| Bind | engine default (all interfaces), port as in section 1.3 | `DesktopPasteServer.kt` |
| JSON | `ContentNegotiation` + `getJsonUtils().JSON` | `DefaultServerModule.kt:80-82` |
| Compression | gzip priority 1.0; deflate priority 10.0, `minimumSize(1024)` | `DesktopServerModule.kt:81-89` |
| Client `Accept-Encoding` | `identity` | `PasteClient.kt:30-32` so the desktop client does not ask for compressed responses |
| WebSockets | `pingPeriodMillis = 30_000`, `timeoutMillis = 15_000`, `maxFrameSize = 1 MiB` | `DefaultServerModule.kt:100-104` |
| Encrypt plugins | server decrypt on receive, server encrypt on send, when header `secure` is present | lines 105-106 |
| Status pages | oversized ciphertext -> 413 `INVALID_PARAMETER`; other -> `UNKNOWN_ERROR` | lines 83-98 |

`PasteClient` (`PasteClient.kt:28-49`): one CIO `HttpClient`, default request timeout **3000 ms**. Per-call overrides exist (paste send 10 s, file chunk 50 s, icon 50 s, push chunk 50 s, push complete 10 s, icon push 30 s).

No explicit connection pool, HTTP/2, or keep-alive tuning beyond CIO defaults. No Jetty, Netty, or OkHttp engine on the server. The client is also CIO.

HTTP is cleartext. Confidentiality of JSON and of chunks that opted in is AES-256-CBC on the raw ECDH shared secret, IV prepended by the cryptography provider (`SecureMessageCipher.kt:11-18`). The shared secret bytes are used directly as the AES key (`:38-46`). There is no HKDF on the data path, no AEAD, no per-message sequence number on HTTP. WebSocket envelopes add a separate HMAC authentication code (section 3.4). `enableEncryptSync` defaults to **false** (`DesktopAppConfig.kt:23`). When the receiver has it true, unencrypted pulls are rejected with `DECRYPT_FAIL` (`PullRouting.kt:46-57`). The pull client remembers that peer and retries encrypted (`PullClientApi.kt:25-46`).

Encryption request limit (`EncryptedHttpBody.kt:22-30`):

| Path | Plaintext cap | Cipher overhead |
|---|---|---|
| `/sync/paste` | 128 MiB (`WS_MAX_PAYLOAD_SIZE`) | +32 bytes (2 AES blocks) |
| `/sync/file/push` | 16 MiB (`MAX_CHUNK_SIZE`) | +32 |
| `/sync/icon/push/...` | 4 MiB | +32 |
| everything else | 1 MiB | +32 |

Binary encrypted responses are length-prefixed records: 4-byte int size, then ciphertext, each plaintext record capped at `MAX_CHUNK_SIZE` (`decryptChunkedResponse`, lines 81-108). JSON responses are one shot, plaintext cap 128 MiB.

Header `secure` must be present (the client sends `secure: 1`). The server encrypts the response when that header is set. GET with `secure` and no body is legal (`ClientEncryptPlugin.kt:45-48`). An unsupported body type under `secure` throws `ENCRYPT_FAIL` rather than sending plaintext (`:50-58`).

### 3.2 Common headers

| Header | Constant | Where |
|---|---|---|
| `appInstanceId` | `HEADER_APP_INSTANCE_ID` | Every `PasteClient` request. Identifies the caller. Also the telnet **response** header. |
| `targetAppInstanceId` | `HEADER_TARGET_APP_INSTANCE_ID` | Must equal the server's id on paste, pull, push, heartbeat, control. Mismatch: `NOT_MATCH_APP_INSTANCE_ID`. |
| `secure` | literal `"1"` | Request encryption and encrypted response. |
| `crosspaste-host` | literal | QR trust: caller's idea of the server host. |
| `crosspaste-sync-info` | `SyncInfoHeaderCodec.HEADER` | Base64 JSON `SyncInfo`. |
| `crosspaste-exchange-timestamp` | `HEADER_EXCHANGE_TIMESTAMP` | v2 cancel only (client). |
| `X-Sync-Mode` | `PushHeaders.SYNC_MODE` | Value `push` selects file-push prepare on `POST /sync/paste`. Absent: metadata ingest (pull model). |
| `X-Paste-Id` | `PushHeaders.PASTE_ID` | Push chunk and complete. |
| `X-Chunk-Index` | `PushHeaders.CHUNK_INDEX` | Push chunk. |
| `X-Session-Token` | `PushHeaders.SESSION_TOKEN` | Push chunk and complete. Max token length 512 (`FileTransferResourceLimits`). |
| `X-Relay-Seen` | `RelaySeen.HEADER` | Comma-separated `appInstanceId`s, max 256 ids (`RelaySeen.kt:13-28`). |

Error body (`ClientApiResult.kt:106-108`):

```
FailResponse { errorCode: Int, message: String }
```

Status mapping (`ResponseUtils.kt:57-62`): external error -> 400, internal -> 500, user error -> 422. 422 on paste send is treated by the sender as success ("user does not allow receive") so it is not retried (`PasteClientApi.kt:48-51`). Payload too large is forced to 413.

### 3.3 HTTP route reference (LAN sync)

All paths are on the sync port. Serialization is JSON unless noted.

| Method | Path | Auth | Request | Response | Notes |
|---|---|---|---|---|---|
| GET | `/sync/heartbeat` | caller id + target id + stored crypt key | none | text body: sync version int | `SyncRouting.kt:89-95` |
| POST | `/sync/heartbeat/syncInfo` | same, plus `secure: 1` or the body is ignored and version is still returned | `SyncInfo` JSON, decrypted | version int | Identity in the body is overwritten with the authenticated `appInstanceId` (`:109-115`). Decrypt fail -> `DECRYPT_FAIL` and the peer re-pairs. |
| GET | `/sync/notifyExit` | header present | none | empty 200 | **Ignored.** Logged as unauthenticated legacy. `SyncRouting.kt:136-141` |
| GET | `/sync/notifyRemove` | header present | none | empty 200 | **Ignored.** `:143-148` |
| GET | `/sync/control/challenge` | heartbeat checks | none | `ControlChallenge` | 16-byte id, 32-byte nonce, Base64. TTL 30 s, max 128 (`ControlChallengeStore.kt:76-80`) |
| POST | `/sync/control/notifyExit` | `secure: 1`, heartbeat checks, challenge consume | `AuthenticatedControlRequest` | empty 200 | `operation` must be `notify_exit`. Target must be us. |
| POST | `/sync/control/notifyRemove` | same | same, `operation = notify_remove` | empty 200 | |
| GET | `/sync/showPairingCode` | none (opens local UI) | none | empty 200 or policy error | Gated by config and v3 window. |
| GET | `/sync/syncInfo` | none | none | `SyncInfo` | Manual add and credential refresh. |
| GET | `/sync/telnet` | none | optional `crosspaste-sync-info` | version int + `appInstanceId` header | Section 1.9. |
| POST | `/sync/trust` | rate limit, token, signature | `TrustRequest` | `TrustResponse` | Section 2.2. |
| POST | `/sync/pairing/v3/intent` | peer lock | `PairingIntentV3` | `PairingOfferV3` | |
| POST | `/sync/pairing/v3/proof` | | `PairingProofV3` | `PairingProofResponseV3` | |
| POST | `/sync/pairing/v3/commit` | | `PairingCommitV3` | `PairingCommitAckV3` | Then `trustSyncInfo`. |
| POST | `/sync/pairing/v3/cancel` | | `PairingCancelV3` | empty 200 | |
| POST | `/sync/paste` | paired handler, `allowReceive`, app receive enabled, target id | `PasteData` JSON | empty 200, or `PushPrepareResponse` if `X-Sync-Mode: push` | `PasteRouting.kt:38-48` |
| POST | `/sync/file/push` | paired handler exists. `allowReceive` is **not** re-checked | raw body (or ciphertext) | empty 200, or `FailResponse` | Headers: paste id, chunk index, session token. |
| POST | `/sync/paste/push/complete` | token | empty body | `PushCompleteResponse { missingChunks: Int[] }` | |
| POST | `/sync/icon/push/{source}` | paired handler | raw icon bytes | empty 200 | Atomic write, max 4 MiB. |
| POST | `/pull/file` | `allowSend`, target id, `secure` if encrypt required | `PullFileRequest { id, chunkIndex }` | `application/octet-stream` chunk | `PullRouting.kt:60-100` |
| GET | `/pull/icon/{source}` | none beyond path sanity | | icon bytes | Not encrypted by the route itself. |
| GET | `/pull/pasteBatch` | `allowSend`, target id, encrypt policy | query `createTime` optional, `limit` default 10, clamp 1..50 | JSON array of `PasteData` | Time cursor. Omitting `createTime` is the recent window. |
| GET | `/pull/pasteBatchById` | same | `afterId` required, `>= 0`; `limit` 1..50 default 10 | same array | Sender's row ids, ascending above `afterId`. Bad `afterId`: 400 plain text `Invalid afterId`. |
| GET | `/pull/paste` | same | | one `PasteData` or `SYNC_PASTE_NOT_FOUND_DATA` | Newest single row. |
| WS | `/ws/sync` | query params, paired key, auth handshake | frames below | frames | |

`AuthenticatedControlRequest` (`dto/sync/ControlRequest.kt:25-33`): `challengeId`, `challengeNonce`, `targetAppInstanceId`, `operation` (`notify_exit` \| `notify_remove`).

Client fallback: if `GET /sync/control/challenge` returns not-found API, `SyncClientApi.notifyControl` calls the legacy GET (`SyncClientApi.kt:336-346`). Current desktop answers the challenge, so two current desktops use the POST.

Batch JSON is trimmed from the tail so the plaintext stays within 128 MiB. At least one item is kept (`PullRouting.kt:264-286`). That endpoint is "recent N", not a cursor drain (`:259-262`).

### 3.4 WebSocket

URL (`WsClientConnector.kt:81-84`):

```
ws://{host}:{port}/ws/sync?appInstanceId={us}&targetAppInstanceId={them}&authVersion=1
```

No `wss://`.

Handshake (`WsRouting.kt:122-189`, client mirror `WsClientConnector.kt:89-119`), timeout **5 s** each way (`WS_AUTHENTICATION_TIMEOUT`):

1. Server sends envelope `auth_challenge`. Payload JSON `WsAuthChallenge { sessionId, nonce (32 bytes), pairingVersion, capabilities }`.
2. Client sends `auth_proof`. Payload `WsAuthProof { authenticationCode, pairingVersion, capabilities }`. MAC input is canonical writer domain `crosspaste-ws-handshake-v1`, role `client-proof`, both instance ids, session id, nonce (`WsAuthentication.kt:110-127`). `pairingVersion` and `capabilities` are **outside** the MAC on purpose: tampering can only downgrade optional behaviour.
3. Server checks the MAC with the paired `SecureMessageProcessor`, then sends `auth_ack` with role `server-proof`.
4. Server records remote pairing version and capabilities.

Capabilities (`WsCapability`, lines 43-48): `paste_push_ack`, `heartbeat_ack`.

If `authVersion` is missing: non-loopback is closed `VIOLATED_POLICY` "Authenticated WebSocket required" (`WsRouting.kt:72-82`). Loopback may stay unauthenticated, with a warning (`:84`). Missing query ids, target mismatch, unknown peer, or session manager paused: close before register.

Frame layout (`WsMessage.kt:52-78`):

1. One text frame: JSON `WsEnvelopeHeader`.
2. If `hasPayload`, the next `payloadChunkCount` frames are binary. Concatenation is the payload.

`WsEnvelopeHeader` fields: `type`, `encrypted` (default false), `hasPayload` (default false), `requestId`, `authSessionId`, `authSequence`, `authenticationCode` (Base64), `payloadChunkCount` (default 1), `relaySeen` (list of strings, omitted when empty).

Limits:

| Name | Value |
|---|---|
| `WS_MAX_FRAME_SIZE` | 1 MiB. Ktor closes 1009 if a frame is larger. |
| `WS_PAYLOAD_CHUNK_SIZE` | 1 MiB |
| `WS_MAX_PAYLOAD_SIZE` | 128 MiB |
| `WS_MAX_PAYLOAD_CHUNK_COUNT` | 128 |
| Pending inbound bytes | 128 MiB |
| Pending inbound messages | 256 |

`payloadChunkCount > 1` is sent only to a peer that advertised pairing version `>= 3`. Older peers always get one binary frame. The count is outside the per-message MAC. A bad count desynchronises reassembly and the payload MAC fails. It cannot change accepted bytes (`WsMessage.kt:57-62`).

Envelope MAC domain `crosspaste-ws-envelope-v1` (`WsAuthentication.kt:129-145`): session id, sequence, source, target, type, encrypted flag, request id, payload. Sequences start at 0 and must be exact. Exhaustion at `Long.MAX_VALUE` throws. `relaySeen` is outside this MAC (fan-out only).

Ktor ping period 30 s, timeout 15 s (`DefaultServerModule.kt:101-102`). Application probe (`WsSession.ping`) sends a WebSocket ping with payload bytes `cp` and waits **3 s** (`WsSession.kt:115-136`). If the peer advertised `heartbeat_ack`, the probe is an envelope `heartbeat` and expects `heartbeat_ack` instead (`WsSessionManager.probe`, lines 130-158). A timeout while other inbound traffic moved keeps the session.

Message types (`WsMessage.kt:120-135`) and handler (`WsMessageHandler.kt:54-99`):

| `type` | Direction | Payload |
|---|---|---|
| `auth_challenge` | server -> client, before session MAC | `WsAuthChallenge` JSON |
| `auth_proof` | client -> server | `WsAuthProof` JSON |
| `auth_ack` | server -> client | `WsAuthProof` JSON |
| `heartbeat` | either, after auth | empty, with `requestId` |
| `heartbeat_ack` | reply | empty |
| `paste_push` | sender -> receiver | `PasteData` JSON, optionally AES-CBC (`encrypted: true`) |
| `paste_push_ack` | receiver -> sender | only if peer advertised the capability |
| `sync_info` | defined, not dispatched in the `when` at line 54 | |
| `notify_exit` | peer shutting down | handler marks exit |
| `notify_remove` | peer removed us | handler removes |
| `file_pull_request` | extension or fallback | `WsPullFileRequest` JSON |
| `file_pull_response` | reply | file bytes, correlated by `requestId` |
| `paste_rejected_oversize` | desktop -> extension | `OversizePasteNotice` JSON, not encrypted in `notifyExtensionOversize` |
| `error` | handler | logged |

`WsPullFileRequest` (`dto/pull/WsPullFileRequest.kt`) is a sealed class, discriminator `mode`:

- `chunk`: `{ "mode": "chunk", "id": Long, "chunkIndex": Int }` for desktop.
- `whole`: `{ "mode": "whole", "id": Long, "hash": String, "fileName": String, "relativePath": String? }` for the Chrome extension. Chrome files are treated as at most 1 MiB so one frame holds them (`FilePullService.kt:157-159`).

### 3.5 PasteData on the wire

Serializer `PasteDataSerializer.kt:17-29`. `@Transient` fields are **not** on the wire: `createTime`, `pasteSearchContent`, `pasteState`, `remote`. The receiver sets `createTime` to local now, `pasteState` to `LOADING`, `remote` true (`deserialize`, lines 59-71).

Wire fields:

| Field | Type | Notes |
|---|---|---|
| `id` | Long | Sender's SQLite row id. Catch-up cursor. `-1` if unset. |
| `appInstanceId` | String | Overwritten with the authenticated caller on ingest (`PasteRouting.bindAuthenticatedRemoteIdentity`) |
| `favorite` | Boolean | Carried if set at send time. A later local pin is not a separate message. |
| `pasteAppearItem` | polymorphic `PasteItem` or null | |
| `pasteCollection` | `PasteCollection` | Extra flavors from one copy (plain text plus HTML, and so on). |
| `pasteType` | Int | See table below. |
| `source` | String? | Foreground app id, used to pull an icon. |
| `size` | Long | |
| `hash` | String | Content hash for dedup. |

`PasteType` integers are **not** the preview priorities. `core/.../paste/PasteType.kt:10-35`:

| Name | Wire `type` | Preview `priority` |
|---|---|---|
| invalid | -1 | -1 |
| text | 0 | 0 |
| link (`URL`) | 1 | 1 |
| html | 2 | 4 |
| file | 3 | 6 |
| image | 4 | 2 |
| rtf | 5 | 3 |
| color | 6 | 5 |

`doc/en/Concepts.md` prints the priority column as if it were the type id. The source of truth is `PasteType.kt`. The doc's link to `db/paste/PasteType.kt` does not exist.

`PasteItem` subtypes (JSON polymorphic, `JsonUtils.kt:40-48`): `ColorPasteItem`, `FilesPasteItem`, `HtmlPasteItem`, `ImagesPasteItem`, `RtfPasteItem`, `TextPasteItem`, `UrlPasteItem`.

`FileInfoTree` (`core/.../presist/FileInfoTree.kt`):

- `@SerialName("file")` `SingleFileInfoTree { size, hash }`
- `@SerialName("dir")` `DirFileInfoTree { tree: map name -> FileInfoTree, size, hash }`

`FilesPasteItem` carries `relativePathList`, `fileInfoTreeMap`, `count`, `size`. Names in the path list must match map keys exactly (`FileTransferResourceLimits.kt:111-124`).

`SyncPasteData` / `SyncPasteCollection` / `SyncPasteLabel` (`core/.../dto/paste/`) are a richer DTO (string id, labels). Production sync does not send them. Only serialization tests construct `SyncPasteData`. Tags and collections as user-edited objects do not travel on the LAN protocol.

Per-type switches (`PasteSyncPolicy.kt:10-19`): `enableSyncText`, `enableSyncUrl`, `enableSyncHtml`, `enableSyncRtf`, `enableSyncImage`, `enableSyncFile`, `enableSyncColor`. Unknown types pass. The same filter is applied on pull (`PullRouting.filterSyncAllowed`).

File size gate: `maxSyncFileSize` is in **MB**, default **512** (`DesktopAppConfig.kt:44`). `DesktopAppControl` compares `bytesSize(maxSyncFileSize)` with the paste's largest `PasteFiles.size`.

### 3.6 Local CLI (not the LAN protocol)

`CliRouting.kt` is a loopback/Unix-socket API for the `crosspaste` CLI (`apiVersion` separate from `SyncApi.VERSION`). It can read history, copy, list devices, block a device, and drive pairing. It is not spoken between devices. Routes: `GET /cli/status`, `GET /cli/paste/latest`, `GET /cli/paste/{id}`, `GET /cli/paste/{id}/image`, `POST /cli/paste/{id}/copy`, `GET /cli/history`, `GET /cli/watch`, `GET /cli/devices`, `POST /cli/devices/{id}/block`, `GET /cli/tags`, `POST /cli/tags`, `GET /cli/config`, `POST /cli/copy`, `GET /cli/pair/nearby`, `GET /cli/pair/token`, `POST /cli/pair/initiate`, `POST /cli/pair/submit`, `POST /cli/pair/cancel`.

## 4. Sync engine, catch-up, ordering, conflicts

### 4.1 Live path: copy on A to clipboard on B

1. Local clipboard listener builds a `PasteData` (all flavors it can see: text and HTML, image and file name, and so on). Plugins may drop invalid or oversized non-file content before insert.
2. The row is stored. A `SYNC_PASTE_TASK` is queued with `SyncExtraInfo { appInstanceId: self, seenAppInstanceIds, optional targetAppInstanceIds }` (`db/task/SyncExtraInfo.kt`).
3. `SyncPasteTaskExecutor.doExecuteTask` (`task/SyncPasteTaskExecutor.kt:64-83`) loads the row, drops it if the type switch is off, then fans out.
4. Eligible targets (`getEligibleSyncHandlers`, lines 123-164): `allowSend`, `connectState == CONNECTED`, `currentVersionRelation == EQUAL_TO`. A disconnected stale row is not pushed (a reinstall that reused an address would duplicate, comment #4894). The peer catches up by pull.
5. Seen set = previous seen + originator + ourselves + every candidate this round (lines 102-106). A receiver must not relay back to them.
6. If the target is an extension and the paste is file/image: skip when any file exceeds **1 MiB** or the total exceeds **32 MiB**, and send `paste_rejected_oversize` (`EXTENSION_MAX_FILE_SIZE`, `EXTENSION_MAX_TOTAL_FILE_SIZE`, lines 196-200 and 338-377). Notice JSON: `reason` `FILE_TOO_LARGE` or `TOTAL_TOO_LARGE`, `fileName`, `actualSize`, `sizeLimitBytes`.
7. Extension targets: WebSocket `paste_push` only.
8. Other targets with a connect address: `POST /sync/paste` (metadata), timeout **10 s**, optional `secure: 1` and `X-Relay-Seen` (`PasteClientApi.kt:22-46`). This is the steady clipboard path. It does **not** upload file bytes.
9. No address: WebSocket `paste_push`, or `CANT_GET_SYNC_ADDRESS`.
10. WebSocket payload cap: 1 MiB single frame for native pairing `< 3`, 128 MiB chunked for pairing `>= 3`. Extensions use the larger single-message cap (`trySendViaWebSocket`, lines 294-309).
11. Retries: up to 3 execution histories, and only for retriable failures (`processResults`, lines 401-402). Non-retriable: receive disabled by app, send disabled by app, decrypt fail, peer rejected, target id mismatch (lines 410-415).

Receiver `POST /sync/paste` without `X-Sync-Mode: push` (`PasteRouting.handlePullSync`, lines 217-242):

- `allowReceive` and global receive must be on, else 4xx and the sender may treat 422 as done.
- `tryWriteRemotePasteboard(pasteData, seen)`.
- 200 only after the paste is durable or deliberately discarded. Cursor accounting does not advance on a real ingest failure.

`PasteReleaseService.releaseRemotePasteData` (`PasteReleaseService.kt:586-615`), per-peer mutex:

1. History pulls that are already received are skipped. An in-flight file receive for the same remote id is not scheduled again.
2. Reserve `(peer, remote id)` in `PastePendingReceiveEntity` before side effects.
3. Oversized non-file content is discarded and the remote id is settled so it is not pulled forever.
4. File metadata that fails `validateFileTransferMetadata` is discarded and settled.
5. Invalid content (empty text) is discarded and settled (`discardInvalidRemotePasteContent`, lines 567-577).
6. Non-file: insert `LOADED`, settle the remote id, `markDeleteSameHash` (older rows of the same type and hash), queue render, and if this is **not** a history pull, queue a relay task. Then write the OS clipboard (`tryWritePasteboard` -> `enqueueRemotePaste` with `localOnly = true`, so the write does not look like a new local copy and is not pushed again). `AbstractPasteboardService.kt:107-131`.
7. File or image: insert `LOADING`, queue `PULL_FILE` with the remote id, seen set, and whether to write the clipboard when bytes land. Clipboard write waits until `releaseRemotePasteDataWithFile` (`:700-721`). Relay is also deferred until then, and skipped when `historyPull` is true.

So: live text/html/link/color/rtf hits the OS clipboard. Live files hit the clipboard only after the chunk pull finishes. History does not relay.

### 4.2 Eager metadata, lazy bytes

Normal clipboard sync is metadata first. `POST /sync/paste` carries the file tree and hashes, not the bytes. `FilePullService` then `POST /pull/file` per 1 MiB chunk.

`SharePushOrchestrator.pushToConnectedPeers` (`SharePushOrchestrator.kt:21-37`) is the other model, for a short-lived sender (comment: iOS share extension). It reads `CONNECTED` rows from the database and, for file types, runs `FilePushService` (prepare, upload, complete). Text uses `sendPaste`. It does not go through `SyncPasteTaskExecutor`. Desktop clipboard capture uses the task executor, so desktop-to-desktop file sync is pull, not push, unless some caller invokes the orchestrator.

Push prepare is the branch `X-Sync-Mode: push` (`PasteRouting.handlePushPrepare`, lines 150-214). The receiver reserves a slot (max **16** active, TTL **90 s**, sweep in `PushSessionManager.kt:185-186`), creates the `LOADING` row and a `FilesIndex` at `FilePullService.CHUNK_SIZE` (1 MiB), and returns:

```
PushPrepareResponse {
  pasteId, chunkCount, chunkSize, sessionToken, needIcon
}
```

`needIcon` is true when `source` is set and the icon is not cached. The sender may `POST /sync/icon/push/{source}`. Failure does not fail the paste. A pull-icon task remains the fallback (`FilePushService` class comment, lines 39-41).

Permission is checked only on prepare. In-flight chunks are authorised by the session token (`PushRouting.kt:31-38`).

Complete returns missing chunk indexes. The sender retries those, at most `MAX_COMPLETE_ROUNDS = 2` (`FilePushService.kt:72`). A second failure falls back to pull-mode metadata send (class comment, lines 43-44).

### 4.3 Catch-up

Document: `doc/en/PasteCatchUp.md`, and it matches the code.

Trigger: `PastePullTrigger` (`PastePullTrigger.kt`) watches runtime infos and `enableAutoPastePull`. A peer that becomes `CONNECTED` with `allowReceive` gets one pull. Triggers during a pull collapse (conflated channel). Disabling the setting stops workers. Re-enabling treats every connected peer as newly connected.

`PastePullService.pullDevice` (`PastePullService.kt:49-63`): one batch, limit default **50** (`MAX_PULL_BATCH_LIMIT`). Older overflow is not drained.

Query (`pullBatch`, lines 73-109):

- Need `CONNECTED`, `allowReceive`, version `EQUAL_TO`.
- `afterId = getQueryAfterId`. If there is no cursor, return empty. **No baseline means no automatic backfill.**
- Cache key `appVersion:host:port`. If this peer was marked legacy for that key, call `GET /pull/pasteBatch?limit=N` **without** `createTime`.
- Else `GET /pull/pasteBatchById?afterId=&limit=`.
- Only an explicit not-found API switches to the legacy route and caches it. Timeouts, permission errors, and decrypt failures do not (`:91-97`).
- An upgrade or address/port change changes the cache key, so the new route is probed again.
- Results are filtered to ids not already received (`selectUnreceived`), then `createTime` is rewritten to `now - (lastIndex - index)` so order is preserved on a local clock (`:109`).

Cursor tables, migration `shared/.../db/migrations/7.sqm`:

- `PasteRemoteCursorEntity (appInstanceId PRIMARY KEY, remotePasteId)` high-water mark. Do not copy the old `PastePullCursorEntity.maxCreateTime` into it. Different clock domain. The old table is still deleted on unpair (`PastePullCursorManager.removeDevice`).
- `PastePendingReceiveEntity (appInstanceId, remotePasteId, localPasteId)` primary key the pair of ids. The query cursor is `min(high-water, oldestPending - 1)` so a failed file stays below the cursor even if a newer item completed (`PastePullCursorManager.getQueryAfterId`, lines 27-31).

`PasteCatchUp.md` rules that the code follows:

- Receipt key is `(authenticated peer instance id, remote paste id)`.
- Local row ids and local times are never remote cursors.
- Selected receipts are reserved before ingest.
- User delete or clear-history terminates matching receipts. Failure cleanup keeps them for retry.
- Live and history ingest for one peer share `receiveMutex`.
- Removing a peer clears receipt state.
- A database reset on the peer must rotate `appInstanceId`. Remote ids are not valid across generations.
- History receipts do not create relay tasks, including after file-download retry or restart.
- `enableAutoPullWriteClipboard` (default **false**, `DesktopAppConfig.kt:69`) applies only to this device's history ingest (`PastePullService.writePulled`, lines 65-70). Live receive still writes the clipboard.

### 4.4 Ordering, clocks, conflicts, echo

There is no Lamport clock, vector clock, or CRDT.

- Live order is "whoever's push arrives". Each paste is a new row.
- Catch-up order is the sender's ascending row id, then displayed with synthetic local timestamps so the batch sorts stably.
- Two devices copying at once produce two pastes. If the content hash and type match, `markDeleteSameHash` deletes the older local row of that type and hash (`PasteReleaseService.kt:108` and the call at 646). That is last-writer-by-arrival dedup, not a merge. It does not ask the other device to delete.
- Clock skew does not affect catch-up once `/pull/pasteBatchById` is in use. Legacy `/pull/pasteBatch?createTime=` is the sender's `createTime` and is not used as the desktop cursor anymore. Legacy fallback omits `createTime` and re-fetches the recent JSON window, and does not re-download completed files (`PasteCatchUp.md` lines 22-24).
- Echo across three or more devices: `X-Relay-Seen` plus `SyncExtraInfo.seenAppInstanceIds`. The set only grows. Relay (`SyncPasteTaskExecutor.getEligibleSyncHandlers` else-branch, lines 133-163) forwards a **remote** paste only to connected peers that are **not** on the source's subnet (`!connectHostInfo.filter(targetAddress)`), and not in the seen set, and not the source. Extensions have no subnet and are always eligible. Same-subnet desktops rely on the originator's direct push.
- `localOnly = true` on the clipboard write stops the received item being captured as a new local copy.

What does **not** sync:

- Deletes and history clears stay local, except they stop this device re-pulling those remote ids.
- Favorite / pin after the fact. `favorite` is only whatever was on the `PasteData` at send time.
- Tags and user collections. Not on `PasteData`'s wire serializer.
- Edits of an existing item. A new copy is a new id and a new hash.
- Per-peer `noteName`, `allowSend`, `allowReceive`. Local only.

### 4.5 Poll and retry

`SyncPollingManager.kt:23-29`:

| Constant | Value |
|---|---|
| Steady poll | 60_000 ms |
| Retry base | 500 ms |
| Backoff | `500 + min(500 * 2^min(fail, 10), 60_000)` |
| Wake check | every 1000 ms so a fast reconnect can pre-empt |

`DISCONNECTED` after a resolve pass calls `markPollFailure`. `CONNECTED` is reset by the handler's state-change path. `INCOMPATIBLE` and `UNVERIFIED` keep the 60 s interval (comment `SyncResolver.kt:110-114`). `forceResolve` clears the heartbeat advertisement cache so a refresh re-sends `SyncInfo` (`:513-521`).

Sync task retries: 3 histories (section 4.1). File chunk pull keeps a `pullChunks` bitmap so a retry downloads only failed chunks (`FilePullService.kt:96-103`). Filename conflict rename (`a.txt` -> `a (1).txt`) runs only on the first attempt.

## 5. Large files, images, binaries

### 5.1 Limits

`shared/.../presist/FileTransferResourceLimits.kt:15-22`:

| Limit | Value |
|---|---|
| Chunk size (index builder) | 1 byte .. 16 MiB. Protocol chunk is 1 MiB. |
| Chunk count | 16_384 |
| Tree depth | 64 |
| Tree nodes | 10_000 |
| Single file | 8 GiB |
| Total | 8 GiB |
| Icon | 4 MiB |
| Session token length | 512 |
| User sync quota | `maxSyncFileSize` MB, default 512 MB, separate from the hard ceilings |

The comment at lines 8-14 says these ceilings exist because the receiver eagerly creates file slots. Raising them needs sparse preallocation and lazy scheduling. Rejection is a user-visible discard. The user-facing quota stays `maxSyncFileSize`.

Directories are a `DirFileInfoTree`, not a zip or tar. Each file is a span inside the chunk stream. Chunks are a linear walk of the tree (`FilesIndex` / `FilesChunk`), not one chunk per file.

### 5.2 Pull

`FilePullService.CHUNK_SIZE = 1024 * 1024` (line 84).

`POST /pull/file` body `PullFileRequest { id: Long, chunkIndex: Int }`, timeout **50_000 ms** (`PullClientApi.kt:59-66`). Response is the raw range. Sender checks `allowSend`, looks up `FilesIndex` by paste id, 4xx if the index is missing or the index is out of range (`PullRouting.kt:74-99`).

Progress: `PasteSyncProcessManager` runs chunk tasks. `pullChunks[i] = 1` means done. Retry passes `resolveConflicts = false` so paths stay stable (`FilePullService.kt:100-103`).

Integrity: each tree node has a `hash` string in metadata. This audit did not find a second hash check of the reassembled chunk bytes beyond "we wrote the range the index described". A truncated write fails the chunk and retries. Cancellation is coroutine cancellation. There is no HTTP Range resume header. Resume is "which chunk indexes are still 0".

WebSocket pull is the extension path and a fallback: `file_pull_request` / `file_pull_response`, chunk mode or whole-file mode (section 3.4). Desktop-to-desktop prefers HTTP "because it supports concurrent chunk transfer" (`SyncPasteTaskExecutor.kt:250`).

Icon: `GET /pull/icon/{source}` if the receiver does not have `userData/{peer}/{source}`. Push side: `POST /sync/icon/push/{source}` writes via a temp sibling then atomic move (`PushRouting.writeIconAtomically`, lines 260-277). Oversized or aborted uploads do not leave a truncated icon (a truncated file would suppress the pull repair).

### 5.3 Push

Used by `SharePushOrchestrator` for file types, and implemented on the server for any client that sends `X-Sync-Mode: push`.

1. `POST /sync/paste` with the header and the `PasteData`.
2. Compare local `FilesIndex.getChunkCount()` to `chunkCount`. Mismatch is `PUSH_CHUNK_COUNT_MISMATCH` and is a protocol bug (`FilePushService.kt:120-128`).
3. `POST /sync/file/push` per chunk, 50 s, headers `X-Paste-Id`, `X-Chunk-Index`, `X-Session-Token`. Idempotent: if the index is already received, the body is discarded and 200 is returned (`PushRouting.kt:102-106`).
4. `POST /sync/paste/push/complete`, 10 s. Missing list is retried once (`MAX_COMPLETE_ROUNDS = 2`).
5. Optional icon push, 30 s, failure ignored.

Session: 16 concurrent, 90 s TTL. Expired sessions are swept and the `LOADING` row is discarded. Last-chunk ack waits until `LOADING -> LOADED` (`PushRouting.finishReceivedChunk`, lines 165-168).

Bandwidth: chunk tasks share `PasteSyncProcessManager`'s concurrency limit. There is no token-bucket bitrate cap in these classes.

Compression: deflate/gzip on the server for responses that negotiate it. The desktop HTTP client sends `Accept-Encoding: identity`. Chunk bodies are not gzip'd in `FilePullService`.

### 5.4 Clipboard versus history for files

`releaseRemotePasteDataWithFile` writes the clipboard only when `writePasteboard` is true. Live receive passes true. History list ingest passes `enableAutoPullWriteClipboard`, and only the **last** item in the batch may reach the clipboard (`releaseRemotePasteDataList`, lines 690-697). Earlier items are stored with `writePasteboard = false`.

## 6. Versions and other platforms

### 6.1 Two version numbers

| Number | Value here | Compared how | Mismatch |
|---|---|---|---|
| `SyncApi.VERSION` | 3 | Telnet body and heartbeat body, `compareVersion` | `INCOMPATIBLE`, no paste sync. `LOWER_THAN` / `HIGHER_THAN` / `EQUAL_TO` (`SyncApi.kt:28-50`). |
| `pairingVersion` on `AppInfo` | 3, or 2 if OpenSSL PAKE backend is unavailable | Credential selection and WebSocket chunking | Does not by itself stop sync if keys already exist. New trust uses QR, SAS, or v3 as in section 2. |

`ignoreUnknownKeys = true` is the backward-compatible JSON rule (`JsonUtils.kt:34`). Extra fields on `SyncInfo` survive. `PasteCatchUp.md` says neither `SyncApi.VERSION` nor `PasteData` wire fields changed for the id cursor. The new route is a new path, probed by 404.

WebSocket `authVersion=1` (`WsAuthenticationCodec.VERSION`). Pairing version `>= 3` unlocks multi-frame payloads. Capabilities are a set, currently two strings. There is no general feature bitmap.

### 6.2 Platform behaviour encoded on desktop

| Peer | How desktop treats it |
|---|---|
| Windows, macOS, Linux | Full server. Desktop dials WebSocket only toward an equal-weight peer with a smaller id, or waits if the other desktop should dial. |
| Android, iPhone, iPad, HarmonyOS | `!isDesktop()`, weight 1. They dial us. We do not dial them (`WsConnectionPolicy.kt:36-40`). Pairing is QR or v3 depending on `pairingVersion`. Their catch-up may still be time-based. `PasteCatchUp.md` lines 46-54: released mobile clients keep `/pull/pasteBatch`. Desktop upgrade does not fix a phone's time cursor. Porting the id scheme is a later mobile change. |
| Chrome extension | `isExtension()`, weight 2, always dials. No HTTP server, no host, no port (`SyncResolver.resolveExtension`, lines 264-268). Files over 1 MiB or 32 MiB total are not sent. Whole-file WebSocket pull by hash and file name. `paste_rejected_oversize` is the user-visible notice. Commit may self-register with `crosspaste-sync-info` because extensions are not on mDNS. |

`SharePushOrchestrator` exists so a short-lived iOS share process can push without the desktop task queue. That class is in this repo and is safe to call without `SyncManager` (`SharePushOrchestrator.kt:33-37`). The iOS UI that calls it is not in this repo.

### 6.3 Removed routes a peer might still call

| Call | Current desktop |
|---|---|
| `GET /sync/showToken` | 404. Client treats 404 as stay unverified. |
| `POST /sync/trust/v2/exchange` | 404. SAS initiator against this desktop fails. |
| `POST /sync/trust/v2/confirm` | 404. |
| `POST /sync/trust/v2/cancel` | 404. Client ignores failure. |
| `GET /sync/notifyExit`, `GET /sync/notifyRemove` | 200 and no effect. Real signal is the authenticated POST. |
| WebSocket without `authVersion` from a non-loopback address | close 1008. |

## 7. Open gaps

- Mobile, HarmonyOS, and Chrome extension servers are not in this commit. Pairing v3 claims a frozen shared spec (`PairingV3.kt:10-12`) and references `ai/docs/PAIRING_PROTOCOL_V3.md` and `ai/docs/PAIRING_V3_PHASE0_ADR.md`. Those files are not in the tree (only a comment in `StandardErrorCode.kt` and the ciphersuite KDoc).
- v2 SAS server routes are gone. Interop with a v2-only phone depends on that phone still accepting our client calls, or on QR `/sync/trust`. This desktop will not complete SAS as the acceptor.
- No TLS. A LAN observer sees endpoints, headers, and, when `enableEncryptSync` is false (the default), paste JSON and file bytes. When it is true, HTTP bodies are AES-CBC under the raw ECDH secret, without a transcript or sequence number. WebSocket business frames have an HMAC. HTTP does not.
- IPv6 is not advertised. `HostInfoFilter` can compare v6 literals if some other peer sent them.
- No chunk-level hash verification beyond the metadata hashes and a successful write of the indexed range.
- `sync_info` is a WebSocket type constant with no handler branch.
- `SyncPasteData` is unused on the wire.
- Deletes, pins, tags, and edits do not propagate.
- Catch-up will not backfill history from before the first settled live receipt, and will not drain more than 50 ids per reconnect.
- `doc/en/Concepts.md` type table does not match `PasteType.kt` wire integers.
