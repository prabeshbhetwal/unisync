export type PasteType = "Text" | "Url" | "Html" | "File" | "Image" | "Rtf" | "Color";

export type ClipboardDownloadMode = "off" | "text_only" | "size_limit";

export interface ClipboardDownloadPolicy {
  mode: ClipboardDownloadMode;
  limit_bytes: number;
}

export interface ClipboardDownloadPolicyState {
  local: ClipboardDownloadPolicy;
  shared: ClipboardDownloadPolicy | null;
  effective: ClipboardDownloadPolicy;
  uses_shared: boolean;
}

export type TransportTier = "Lan" | "MeshVpn" | "P2pIroh" | "OfflineRelay";

export type TransferDirection = "outgoing" | "incoming";

export type TransferStatus =
  | "offered"
  | "transferring"
  | "completed"
  | "declined"
  | "cancelled"
  | "failed";

export type Theme = "system" | "dark" | "light";
export type Accent = "indigo" | "teal" | "sky" | "violet" | "emerald" | "amber";
export type Density = "comfortable" | "compact";
export interface Appearance { theme: Theme; accent: Accent; density: Density }
export type ClipKind = "Text" | "Code" | "Url" | "Image" | "File" | "Color" | "Rich";
export type SmartLens = "codes" | "notes" | "web_contacts" | "dev_design" | "media" | "files";
export type OtpChannel = "sms" | "email" | "notification" | "clipboard" | "imap" | "shortcut";
export type DetectedEntityKind =
  | "otp"
  | "email"
  | "phone"
  | "tracking_number"
  | "jwt"
  | "uuid"
  | "json"
  | "color"
  | "url";

// =============================================================================
// Aether v5.1 — UniSync Spaces (CD-16 – CD-19)
// =============================================================================

export type SpaceId = "personal" | "work";
export type SpaceScope = "personal" | "work" | "both";
export type DeviceSpaceRole = "personal" | "work" | "dual";
export type SpaceRoutingMatchKind =
  | "app_id"
  | "domain"
  | "browser_profile"
  | "wifi_ssid"
  | "os_focus"
  | "schedule";

export interface SpaceRoutingRuleDto {
  rule_id: string;
  match_kind: SpaceRoutingMatchKind;
  pattern: string;
  target_space: SpaceId;
  priority: number;
  enabled: boolean;
}

export interface SpacesStateDto {
  enabled: boolean;
  active_scope: SpaceScope;
  work_safe: boolean;
  device_roles: Record<string, DeviceSpaceRole>;
  routing_rules: SpaceRoutingRuleDto[];
  auto_detect_app_space: boolean;
  require_biometric_personal_unlock: boolean;
  /** Goes up with every change. See `isOlderSpacesState`. */
  revision?: number;
}

/** Answers and events travel separately, so an older state can arrive last. Showing it could say
 *  Work Safe is on after it was turned off. */
export function isOlderSpacesState(next: SpacesStateDto | undefined, shown: SpacesStateDto | null): boolean {
  return (next?.revision ?? 0) < (shown?.revision ?? 0);
}

// =============================================================================
// Aether v5.1 — Quick Shelf Device Tabs (Pillar 2 · CD-10, CD-13)
// =============================================================================

export interface DeviceTabDto {
  device_id: string;
  display_name: string;
  raw_device_name: string;
  local_alias: string | null;
  platform: string;
  is_self: boolean;
  online: boolean;
  is_revoked: boolean;
  is_pinned_tab: boolean;
  pin_order: number | null;
  color_slot: number;
  space_role: DeviceSpaceRole;
  total_clips: number;
  clips_24h: number;
  has_active_otp: boolean;
  last_clip_ms: number | null;
  last_seen_ms: number | null;
  latency_ms: number | null;
  score: number;
}

export interface ShelfTabStateDto {
  devices: DeviceTabDto[];
  archived_devices: DeviceTabDto[];
  zero_clip_devices: DeviceTabDto[];
  active_team_circles_count: number;
  unread_team_inbox_count: number;
  pinned_count: number;
  total_personal_clips: number;
  spaces_enabled: boolean;
  active_space: SpaceScope;
  work_safe: boolean;
}

export interface DeviceHitCountDto {
  device_id: string;
  device_name: string;
  hit_count: number;
}

export interface DeviceTabPrefUpdate {
  device_id: string;
  local_alias?: string | null;
  color_slot?: number | null;
  is_pinned_tab?: boolean;
  pin_order?: number | null;
}

// =============================================================================
// Aether v5.1 — Sequential Paste Stack (Pillar 3 · CD-04, CD-07)
// =============================================================================

export type PasteStackMode = "fifo" | "lifo";

/** How a queue paste ended. Sent only when there is something to tell the person. */
export interface PasteStackResultDto {
  outcome?: "empty" | "pasted" | "copied_only" | "missing" | "failed";
  message?: string | null;
}

export interface PasteStackItemDto {
  item_id: string;
  preview_text: string;
  primary_type: PasteType;
  origin_device_name: string;
  is_otp: boolean;
  expires_at_ms?: number | null;
  enqueued_at_ms: number;
}

export interface PasteStackStateDto {
  armed: boolean;
  mode: PasteStackMode;
  items: PasteStackItemDto[];
  can_undo_last_pop: boolean;
  last_popped_item?: PasteStackItemDto | null;
  last_popped_at_ms?: number | null;
  auto_pop_experimental: boolean;
}

// =============================================================================
// Aether v5.1 — LAN Team Circle & 10/6/2 Selective Dispatch (Pillar 4 · CD-11–19)
// =============================================================================

export type TeamRole = "host" | "co_host" | "member";
export type TeamTtlMode = "ephemeral_4h" | "today" | "persistent";
export type TeamJoinPolicy = "code_and_nearby" | "code_or_qr_only" | "locked";
export type TeamAutoAcceptPolicy = "ask_every_time" | "auto_accept_circle";

export interface TeamMemberDeviceDto {
  device_id: string;
  device_name: string;
  platform: string;
  online: boolean;
  latency_ms: number | null;
  color_slot: number;
  is_self?: boolean;
}

export interface TeamMemberUserDto {
  user_id: string;
  display_name: string;
  initials: string;
  fingerprint_short: string;
  avatar_seed: string;
  role: TeamRole;
  color_slot: number;
  is_self?: boolean;
  auto_accept_sender?: boolean;
  devices: TeamMemberDeviceDto[];
}

export interface TeamNearbyJoinRequestDto {
  request_id: string;
  peer_device_id: string;
  team_circle_id: string;
  user_id: string;
  display_name: string;
  device_name: string;
  platform: string;
  verification_code: string;
  motif_seed: string;
  requested_at_ms: number;
}

export interface TeamCircleDto {
  team_circle_id: string;
  name: string;
  monogram: string;
  local_role: TeamRole;
  ttl_mode: TeamTtlMode;
  expires_at_ms: number | null;
  join_policy: TeamJoinPolicy;
  lan_only: boolean;
  allow_mesh_vpn: boolean;
  allow_self_device_addition: boolean;
  stealth_mdns: boolean;
  auto_accept_policy: TeamAutoAcceptPolicy;
  room_code: string | null;
  qr_uri: string | null;
  epoch: number;
  status: "active" | "expired" | "dissolved";
  members: TeamMemberUserDto[];
  pending_join_requests: TeamNearbyJoinRequestDto[];
  online_member_count: number;
  online_device_count: number;
  created_at_ms: number;
}

export type TeamShieldRuleId =
  | "OtpCode"
  | "JwtOrBearer"
  | "SecretCredential"
  | "PasswordHeuristic"
  | "SensitiveFileOrOcr"
  | "PersonalSpaceGuard"
  | "PendingOcrAdvisory";

export interface ShieldFindingDto {
  item_id: string;
  rule_id: TeamShieldRuleId;
  layer: 1 | 2 | 3 | 4 | 5 | 6;
  severity: "block" | "advisory";
  label: string;
  reason: string;
  masked_preview: string;
  overridable: boolean;
}

export type BlobAvailability = "LocalCached" | "RemoteOnline" | "RemoteOffline";

export interface TeamDispatchStudioItemDto {
  item: PasteItemDto;
  blob_availability: BlobAvailability;
  origin_device_online: boolean;
  shield_findings: ShieldFindingDto[];
  is_shielded: boolean;
  is_pending_ocr: boolean;
  override_approved: boolean;
  space_id: SpaceId;
}

export interface TeamDispatchRouteDto {
  recipient_user_id: string;
  recipient_device_ids: string[];
  item_ids: string[];
  note?: string | null;
  overridden_secret_item_ids?: string[];
}

export interface TeamDispatchPlanDto {
  review_versions?: Record<string, string>;
  team_circle_id: string;
  ttl_secs: number;
  routes: TeamDispatchRouteDto[];
}

export type TeamDispatchState =
  | "QueuedOffline"
  | "Offering"
  | "AwaitingConsent"
  | "Streaming"
  | "AcceptedVerified"
  | "Declined"
  | "Failed"
  | "Cancelled";

export interface TeamDispatchDeviceReceiptDto {
  dispatch_id: string;
  recipient_user_id: string;
  recipient_user_name: string;
  recipient_initials: string;
  recipient_device_id: string;
  recipient_device_name: string;
  recipient_platform: string;
  item_count: number;
  accepted_item_count: number;
  total_bytes: number;
  transferred_bytes: number;
  state: TeamDispatchState;
  blake3_receipt: string | null;
  error: string | null;
  updated_at_ms: number;
}

export interface TeamDispatchBatchReceiptDto {
  batch_id: string;
  team_circle_id: string;
  team_circle_name: string;
  created_at_ms: number;
  ttl_secs: number;
  device_receipts: TeamDispatchDeviceReceiptDto[];
}

export interface TeamInboxItemDto {
  team_item_id: string;
  dispatch_id: string;
  team_circle_id: string;
  team_circle_name: string;
  team_circle_monogram: string;
  sender_user_id: string;
  sender_display_name: string;
  sender_device_name: string;
  received_at_ms: number;
  expires_at_ms: number | null;
  primary_type: PasteType;
  preview_text: string;
  html_content?: string | null;
  is_code_snippet: boolean;
  code_language?: string | null;
  color_info?: ColorInfoDto | null;
  file_name?: string | null;
  file_entries?: FileEntryDto[];
  thumbnail_data_url?: string | null;
  image_width?: number | null;
  image_height?: number | null;
  mime_type?: string | null;
  total_size_bytes: number;
  ocr_text?: string | null;
  url_title?: string | null;
  marked_sensitive: boolean;
  blake3_receipt?: string | null;
  promoted_paste_id: string | null;
  saved_file_dir?: string | null;
  is_dismissed: boolean;
  note?: string | null;
}

export interface TeamInboxBundleDto {
  dispatch_id: string;
  team_circle_id: string;
  team_circle_name: string;
  team_circle_monogram: string;
  sender_user_id: string;
  sender_display_name: string;
  sender_initials: string;
  sender_device_name: string;
  received_at_ms: number;
  expires_at_ms: number | null;
  note: string | null;
  items: TeamInboxItemDto[];
  has_sensitive_items: boolean;
  unread: boolean;
}

export interface TeamArrivalOfferItemDto {
  item_id: string;
  primary_type: PasteType;
  preview_text: string;
  file_name?: string | null;
  total_size_bytes: number;
  thumbnail_data_url?: string | null;
  marked_sensitive: boolean;
}

export interface TeamArrivalOfferDto {
  dispatch_id: string;
  team_circle_id: string;
  team_circle_name: string;
  team_circle_monogram: string;
  sender_user_id: string;
  sender_display_name: string;
  sender_initials: string;
  sender_device_name: string;
  note: string | null;
  offered_at_ms: number;
  expires_at_ms: number | null;
  total_bytes: number;
  items: TeamArrivalOfferItemDto[];
  has_sensitive_items: boolean;
}

// =============================================================================
// Aether v5.1 — Overlays, Ambient HUD & Hotkeys (CD-01 – CD-12)
// =============================================================================

export type OverlayMode = "stack" | "shelf";

export interface OverlayOpenPayload {
  mode: OverlayMode;
  target_app_name?: string | null;
  target_app_id?: string | null;
  target_is_elevated?: boolean;
  can_auto_paste?: boolean;
  /** macOS only: the permission to paste is missing, whatever the target app is. */
  needs_paste_permission?: boolean;
  initial_query?: string;
  initial_device_id?: string | null;
  initial_space?: SpaceScope;
  peek_side?: "right" | "left";
  /** Filled in by the app itself. */
  spaces?: SpacesStateDto;
  privacy_veil?: boolean;
}

export interface WorkOverlayOpen {
  id: number;
  payload: OverlayOpenPayload;
}

export interface AmbientHudStateDto {
  active_otps: PasteItemDto[];
  paste_stack: PasteStackStateDto;
  pending_team_offers: TeamArrivalOfferDto[];
  privacy_veil: boolean;
  work_safe: boolean;
  mask_otp_by_default: boolean;
}

export type ShelfPopoverMode =
  | { kind: "devices"; active_device_id?: string | null; space_scope?: SpaceScope }
  | { kind: "quick-look"; item_id: string; item?: PasteItemDto | null };

export type HotkeyPresetId = "standard" | "plain_text_purist" | "stack_only";

export interface HotkeyPrefsDto {
  preset: HotkeyPresetId;
  copied_stack: string;
  quick_shelf: string;
  paste_next: string;
  main_window: string | null;
  bare_digits_fast_paste: boolean;
  experimental_auto_pop: boolean;
}

// Locked Prop Contract shared between App.tsx and TeamDispatchStudio.tsx
export interface TeamDispatchStudioProps {
  open: boolean;
  onClose: () => void;
  stagedItemIds: string[];
  /** The person already chosen when the sender opens, if any. */
  initialRecipientId?: string | null;
  items: PasteItemDto[];
  circles: TeamCircleDto[];
  activeCircleId: string | null;
  workSafe: boolean;
  onMinimizeToBar?: (summary: string | null) => void;
  onBatchCreated?: (receipt: TeamDispatchBatchReceiptDto) => void;
}

// =============================================================================
// Existing UniSync DTOs (100% Backwards-Compatible + v5.1 Optional Fields)
// =============================================================================

export interface OtpInfoDto {
  badge_expires_at_ms?: number | null;
  code: string;
  normalized_code: string;
  service_name?: string | null;
  domain_hint?: string | null;
  channel: OtpChannel;
  sender_label?: string | null;
  confidence: number;
  consumed_at_ms?: number | null;
}

export interface DetectedEntityDto {
  kind: DetectedEntityKind;
  value: string;
  label: string;
  action_url?: string | null;
  metadata?: string | null;
}

export interface CustomOtpRuleDto {
  id: string;
  name: string;
  pattern: string;
  service_hint?: string | null;
  enabled: boolean;
}

export interface OtpConfigDto {
  enabled: boolean;
  auto_copy_incoming: boolean;
  auto_clear_clipboard_on_expiry: boolean;
  burn_after_paste: boolean;
  mask_by_default: boolean;
  default_ttl_secs: number;
  dedup_window_secs: number;
  suppressed_senders: string[];
  suppressed_apps: string[];
  allowlist_senders: string[];
  custom_rules: CustomOtpRuleDto[];
}

export interface OtpCaptureInputDto {
  raw_text: string;
  title?: string | null;
  sender?: string | null;
  app_id?: string | null;
  app_name?: string | null;
  channel?: OtpChannel;
  received_at_ms?: number;
}

export interface ImapOtpConfigInputDto {
  enabled: boolean;
  host: string;
  port: number;
  username: string;
  password?: string | null;
  clear_password?: boolean;
  mailbox: string;
  poll_interval_secs: number;
  use_idle: boolean;
  use_tls: boolean;
}

export interface ImapOtpSummaryDto {
  enabled: boolean;
  host: string;
  port: number;
  username: string;
  has_password: boolean;
  mailbox: string;
  poll_interval_secs: number;
  use_idle: boolean;
  use_tls: boolean;
  running: boolean;
  last_error: string | null;
}

export interface ImapTestResultDto {
  ok: boolean;
  mailbox: string;
  unseen_count: number;
  supports_idle: boolean;
  server_greeting: string;
}

export interface OtpCaptureStatusDto {
  platform: string;
  notification_access: "allowed" | "denied" | "unspecified" | "unavailable";
  notification_watcher_running: boolean;
  notification_detail: string;
  imap_running: boolean;
  imap_summary: ImapOtpSummaryDto;
  owner_ipc_running: boolean;
  native_host_registered: boolean;
  native_host_browsers: string[];
  native_host_binary: string | null;
  native_host_extension_ids: string[];
}

export interface NativeHostRegistrationDto {
  host_name: string;
  registered: boolean;
  launcher_path: string;
  unisync_binary: string | null;
  registered_browsers: string[];
  manifest_paths: string[];
  chrome_extension_ids: string[];
  warning: string | null;
}

export interface OtpArrivalEventDto {
  item: PasteItemDto;
  origin_device_name: string;
  auto_copied: boolean;
  mask_by_default: boolean;
}

export interface OtpExpiredEventDto {
  item_id: string;
  is_otp: boolean;
}

export interface HistorySummary {
  active_otps: number;
}

export interface HistoryPageDto {
  items: PasteItemDto[];
  next_cursor: string | null;
  has_more: boolean;
  total_count: number | null;
}
export interface Arrival {
  item_id: string;
  origin_device_name: string;
  primary_type: PasteType;
  preview: string;
}

export interface ColorInfoDto {
  r: number;
  g: number;
  b: number;
  a: number;
  hex: string;
}

export interface FileEntryDto {
  relative_path: string;
  size_bytes: number;
  is_dir: boolean;
}

export interface PasteItemDto {
  review_version?: string;
  id: string;
  origin_device_id: string;
  origin_device_name: string;
  created_ms: number;
  updated_ms: number;
  updated_logical?: number;
  copied_ms?: number;
  copied_logical?: number;
  primary_type: PasteType;
  preview_text: string;
  html_content: string | null;
  rich_source: string | null;
  source_app_id: string | null;
  source_app_name: string | null;
  is_code_snippet: boolean;
  code_language: string | null;
  color_info: ColorInfoDto | null;
  is_pinned: boolean;
  tags: string[];
  ocr_text: string | null;
  url_title: string | null;
  total_size_bytes: number;
  file_name: string | null;
  file_entries: FileEntryDto[];
  manifest_spilled?: boolean;
  thumbnail_data_url: string | null;
  image_width: number | null;
  image_height: number | null;
  mime_type: string | null;
  blob_cached_locally: boolean;
  kept_offline: boolean;
  acked_peer_ids?: string[];
  gated_peer_ids?: string[];
  otp_info?: OtpInfoDto | null;
  expires_at_ms?: number | null;
  smart_lens?: SmartLens;
  detected_entities?: DetectedEntityDto[];
  space_id?: SpaceId;
  is_bridged?: boolean;
  bridged_expires_at_ms?: number | null;
  ocr_status?: "ready" | "pending" | "none";
}

export function lastCopiedMs(item: Pick<PasteItemDto, "copied_ms" | "created_ms">): number {
  return item.copied_ms ?? item.created_ms;
}

export function compareCopyRecency(a: PasteItemDto, b: PasteItemDto): number {
  return lastCopiedMs(b) - lastCopiedMs(a) ||
    (b.copied_logical ?? 0) - (a.copied_logical ?? 0) ||
    (b.id > a.id ? 1 : b.id < a.id ? -1 : 0);
}

export interface PeerDto {
  device_id: string;
  device_name: string;
  platform: string;
  is_self: boolean;
  connected: boolean;
  transport_tier: TransportTier | null;
  iroh_node_id: string | null;
  endpoints: string[];
  seen_on_lan: boolean;
  last_seen_ms: number | null;
  last_connected_ms: number | null;
  last_error: string | null;
  next_retry_ms: number | null;
  direct_lookup_ready: boolean;
  direct_close_reason: string | null;
  iroh_lookup_ready: boolean;
  iroh_close_reason: string | null;
  space_role?: DeviceSpaceRole;
  color_slot?: number;
  latency_ms?: number | null;
}

export interface DiscoveredPeerDto {
  device_id: string;
  device_name: string;
  platform: string;
  addr: string;
  iroh_node_id: string | null;
  supports_nearby_pairing: boolean;
}

export interface NearbyPairingPrompt {
  request_id: string;
  device_name: string;
  platform: string;
  /** Six digits to compare on both screens. Empty when a PIN or QR code was used. */
  verification_code: string;
  expires_at_ms?: number;
  /** The other device asked to pair with this one. */
  incoming: boolean;
  /** This device approved and the other one has not answered yet. */
  approved?: boolean;
}

export interface PairingJoinDetails {
  device_name: string | null;
  expired: boolean;
  leaves_circle: boolean;
  other_circle_members: number;
  /** The Circle these details describe. Joining fails if it changed since. */
  circle: string;
}

export interface PairingOfferDto {
  mode: "Pin6" | "QrSecret";
  pin6: string | null;
  qr_uri: string | null;
  expires_at_ms: number;
  listen_addr: string;
}

export interface TransferFileEntryDto {
  file_index: number;
  relative_path: string;
  size_bytes: number;
  is_dir: boolean;
}

export interface FileTransferDto {
  transfer_id: string;
  direction: TransferDirection;
  peer_device_id: string;
  peer_device_name: string;
  entries: TransferFileEntryDto[];
  total_files: number;
  completed_files: number;
  total_bytes: number;
  transferred_bytes: number;
  bytes_per_sec: number;
  eta_secs: number | null;
  current_file: string | null;
  status: TransferStatus;
  note: string | null;
  save_dir: string | null;
  saved_paths: string[];
  error: string | null;
  created_at_ms: number;
  updated_at_ms: number;
}

export type ClipSendResult =
  | { status: "transfer_started" | "history_delivered" | "history_pending" }
  | { status: "failed"; error: string };

export interface UpdateCheckDto {
  current_version: string;
  latest_version: string;
  update_available: boolean;
  feed_url: string;
  backend: string;
  native_sparkle_active: boolean;
  signature_verification_ready: boolean;
  release_notes: string | null;
  pub_date: string | null;
  download_url: string | null;
  download_size_bytes: number | null;
  ed_signature: string | null;
}

export interface UpdateProgressDto {
  downloaded_bytes: number;
  total_bytes: number;
  stage: string;
}

export interface PluginDto {
  id: string;
  name: string;
  version: string;
  description: string;
  supported_types: string[];
  approved: boolean;
  needs_reapproval: boolean;
}

export interface StatusDto extends Appearance {
  device_id: string;
  device_name: string;
  platform: string;
  app_version: string;
  circle_id: string;
  circle_epoch: number;
  quic_addr: string;
  iroh_node_id: string | null;
  capture_enabled: boolean;
  automatic_clipboard_sync: boolean;
  setup_completed: boolean;
  hotkey: string;
  local_only_delete: boolean;
  autostart: boolean | null;
  url_previews_enabled: boolean;
  incoming_sync_toasts: boolean;
  auto_accept_files: boolean;
  download_dir: string;
  media_ttl_days: number;
  max_storage_mb: number;
  sparkle_backend: string;
  native_sparkle_active?: boolean;
  sparkle_feed_url: string;
  auto_check_updates: boolean;
  mcp_running: boolean;
  mcp_addr: string | null;
  mcp_token: string | null;
  relay_url: string | null;
  relay_token_configured?: boolean;
  hotkey_registered?: boolean;
  /** True only on Linux with Wayland, and only while at least one app is ignored. */
  wayland_exclusion_limited?: boolean;
  /** Saves copies whose app Wayland does not name. Missing when the program has no such setting. */
  wayland_capture_unknown_source?: boolean;
  excluded_apps: string[];
  all_tags: string[];
  peers: PeerDto[];
  nearby_pairing: NearbyPairingPrompt | null;
  capture_now_available: boolean;
  native_clipboard: boolean;
  paste_permission_granted?: boolean;
  remote_arrivals: boolean;
  clipboard_download_policy: ClipboardDownloadPolicyState;
}

// =============================================================================
// PRO-86 — Opt-In Remote Computer Controls (Trusted Phone Controls)
// =============================================================================

export type RemoteControlScope =
  | "startup"
  | "hotkeys"
  | "work_safe"
  | "sync_policy"
  | "diagnostics_read";

export interface RemoteControlGrantDto {
  controller_device_id: string;
  granted_scopes: RemoteControlScope[];
  granted_at_ms: number;
  label: string;
}

export interface EligibleRemoteControllerDto {
  device_id: string;
  device_name: string;
  platform: string;
  connected: boolean;
  last_seen_ms: number | null;
  grant: RemoteControlGrantDto | null;
}

export interface RemoteControlGrantsStateDto {
  grants: RemoteControlGrantDto[];
  eligible_peers: EligibleRemoteControllerDto[];
}

export interface RevokeRemoteControlGrantDto {
  revoked: boolean;
}

export interface RemoteSettingsChangedEventDto {
  controller_name?: string;
  change: string;
}
