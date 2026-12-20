# Personal computer controls and multi-team sharing

Use the existing Android JNI or iOS C workspace entry point with a case-sensitive operation string and a JSON object. Success returns `{"ok":true,"data":...}`. Invalid arguments or unavailable local operations return `{"ok":false,"error":"..."}`. Check the status inside successful responses. The tables below describe `data`.

Device, user and Team IDs are 32 hex characters. Item, request, batch, dispatch, ticket and Undo IDs are hyphenated UUID strings. Times ending in `_ms` are Unix milliseconds. The JSON shapes use TypeScript notation, where `?` means a field can be omitted.

## Personal computer controls

| Operation | Arguments | Data |
| --- | --- | --- |
| `remote.listHosts` | `{}` | `{hosts: Host[]}` |
| `remote.fetchHost` | `{device_id: string}` | `Response` |
| `remote.requestChange` | `Change` | `Response` |
| `remote.listGrants` | `{}` | `{grants: Grant[]}` |
| `remote.setGrant` | `{controller_device_id: string, granted_scopes: Scope[], label: string}` | `Grant` |
| `remote.revokeGrant` | `{controller_device_id: string}` | `{revoked: boolean}` |

```ts
type Platform = "macos" | "windows" | "linux"
type Mode = "off" | "text_only" | "size_limit"
type Scope = "startup" | "hotkeys" | "work_safe" | "sync_policy" | "diagnostics_read"
type LocalOnly = "os_accessibility" | "mcp_server_auth" | "script_plugin_approval"
  | "quick_save_folder" | "backup_passphrase" | "os_permissions"
type Grant = {
  controller_device_id: string, granted_scopes: Scope[], granted_at_ms: number, label: string
}
type Host = {
  device_id: string, host_name: string, platform: Platform, online: boolean,
  last_seen_ms: number | null, authorized: boolean, snapshot: Snapshot | null
}
type Snapshot = {
  host_device_id: string, host_name: string, platform: Platform,
  display_session: "native" | "x11" | "wayland" | "unknown",
  online: boolean, last_seen_ms: number, authorized: boolean, granted_scopes: Scope[],
  startup_enabled: boolean | null, hotkey_preset: string | null,
  available_hotkey_presets: string[], work_safe: boolean | null, auto_sync: boolean | null,
  incoming_mode: Mode | null, limit_bytes: number | null,
  local_only_statuses: {capability: LocalOnly, enabled: boolean | null}[]
}
type Change = {device_id: string} & (
  | {action: "set_startup" | "set_work_safe" | "set_auto_sync", value: boolean}
  | {action: "set_hotkey_preset", value: string}
  | {action: "set_incoming_policy", value: {mode: Mode, limit_bytes: number}}
)
type Response = {
  request_id: string, host_device_id: string, snapshot: Snapshot | null, message: string,
  status: "confirmed" | "declined" | "unauthorized" | "team_peer_forbidden"
    | "local_approval_required" | "unsupported_on_platform" | "host_offline" | "invalid_request"
}
```

Only the computer can grant access. Replace all scopes at once with a nonempty, unique list and a label of at most 128 UTF-8 bytes without control characters. Revoking a Circle device also clears its grant. Re-admission requires a new grant, including after a Circle history change. A phone with any grant can fetch the subset it may inspect. Only `diagnostics_read` exposes display session and local-only indicators. Treat missing values as unavailable.

Never render a setter for any local-only field. If a phone sends the rejection-only action `{"action":"set_local_only","value":"os_permissions"}` plus the device ID, a connected host returns `local_approval_required` to a granted phone and `unauthorized` to an ungranted personal phone. Team membership alone always gives `team_peer_forbidden`.

Host listing refreshes connected computers from the phone. Offline authorization and state are last known. Only `confirmed` with a fresh snapshot confirms a change. A ten-second exchange timeout returns `host_offline` and an optional cached snapshot marked offline. Refresh before retrying an ambiguous change. No remote commands are queued. An online peer without negotiated support returns `unsupported_on_platform`. Use exactly the listed argument keys. The host can advertise up to 64 distinct hotkey presets of 1–128 UTF-8 bytes each, without control characters.

Choose a hotkey from the advertised list. Incoming rules apply only to the target computer. Use zero bytes with `off` or `text_only`, and 1 through 9007199254740991 inclusive with `size_limit`. The upper endpoint means unlimited.

Desktop registers `UniSyncEngine::set_remote_host_delegate(Some(adapter))`. Implement `RemoteHostControlDelegate::settings` and `apply(RemoteHostChange)` on a bounded blocking worker without calling back into the engine. Persist startup, preset and automatic clipboard sync changes and report actual resulting state. Missing adapters produce unavailable OS controls. Core handles Work Safe, incoming rules and authorization. The adapter must never expose credentials, paths or raw content.

## Multi-team submission

Call `dispatch.sendMultiTeam` with the following object. Obtain each `review_version` from `dispatch.clips` and use `dispatch.screen` for the review UI.

```ts
type Send = {
  team_targets: Target[], item_ids: string[], review_versions: Record<string, string>,
  message?: string | null, undo_delay_secs?: number, ttl_secs?: number,
  online_only?: boolean, target_space?: "work" | "personal",
  shield_policy?: "allow_override" | "strict" | "exclude_blocked"
}
type Target = {
  team_id: string, recipient_user_ids?: string[], recipient_device_ids?: string[],
  all_members?: boolean, overridden_secret_item_ids?: string[]
}
type Submission = {state: "pending" | "cancelled" | "submitting", undo_id: string}
  | {state: "complete", results: TeamResult[]}
type TeamResult = {
  team_id: string | null, submitted: boolean, receipt: Receipt | null, error: string | null
}
type Receipt = {
  batch_id: string, team_circle_id: string, team_circle_name: string,
  created_at_ms: number, ttl_secs: number, active_devices: number, total_devices: number,
  progress_percent: number, excluded_item_ids: string[], device_receipts: DeviceReceipt[]
}
type DeviceReceipt = {
  dispatch_id: string, recipient_user_id: string, recipient_user_name: string,
  recipient_initials: string, recipient_device_id: string, recipient_device_name: string,
  recipient_platform: string, item_count: number, accepted_item_count: number,
  total_bytes: number, transferred_bytes: number, updated_at_ms: number,
  state: "QueuedOffline" | "Offering" | "AwaitingConsent" | "Streaming"
    | "AcceptedVerified" | "Declined" | "Cancelled" | "Failed",
  cancellable: boolean, retryable: boolean, blake3_receipt: string | null, error: string | null
}
```

- Supply 1–32 targets, up to 256 unique clips and a 64-character hex version per item. Each team requires nonempty user IDs, nonempty device IDs, both, or explicit `all_members:true`. When both lists are present, every selected device must belong to a selected user and every selected user must have a selected device. Empty or null selectors fail closed.
- Defaults are `online_only:false`, `target_space:"work"`, `shield_policy:"allow_override"`, `ttl_secs:14400` and `undo_delay_secs:0`. Only the Team message is shared, trimmed to a nonempty string of at most 4096 UTF-8 bytes or omitted. Overrides belong to a single target and cap TTL at 900 seconds. Pending OCR blocks multi-team submission.
- With a delay of 1–30 whole seconds, keep the returned `undo_id`. Call `dispatch.undoMultiTeam` or `dispatch.multiTeamResult` with `{undo_id: string}`. All three operations return `Submission`. Only `cancelled` confirms Undo. Poll until cancelled or complete. Completed and cancelled results remain on the running engine for up to five minutes and can be reclaimed at the 128-window limit. A restart discards pending work. If every target is invalid, the result is immediate.
- Results follow input order. A malformed ID gives `team_id:null`. A rejected team has no receipt. A submitted team has a distinct batch ID and one receipt per selected device. Follow `dispatch.receipts` with `{batch_id: string}` for delivery. Only `AcceptedVerified` confirms verification. Use existing `dispatch.cancel` once submitted.

## Clipboard and Circle

Successful iOS and Android text, image and file captures include `capture_ticket`. The separate `capture_otp` operation does not issue a ticket. Pass a capture ticket as `ticket` within 120 seconds on the same engine. Work Safe and item visibility still apply.

Clipboard Undo restores the clip and its local description within the clip's retention window. Clearing a description has no separate Undo. Team Undo cancels a pending submission and leaves the source clip and its description intact.

| Operation | Arguments | Data |
| --- | --- | --- |
| `share.setMetadata` | `{item_id: string, ticket: string, description: string \| null}` | `{updated: boolean}` |
| `share.metadata` | `{item_id: string}` | `{description: string \| null}` |
| `share.tag` | `{item_id: string, ticket: string, tags: string[]}` | `{updated: boolean}` |
| `share.delivery` | `{item_id: string, ticket: string}` | `{acknowledged_device_ids: string[]}` |

Descriptions are local to this clipboard. A string up to 4096 UTF-8 bytes is trimmed. Blank or null clears it. Read through `share.metadata` in the active Space. Switching destinations must use separate values for the Clipboard description, the existing Circle transfer `note`, and the Team `message`. There is no fallback between them.
