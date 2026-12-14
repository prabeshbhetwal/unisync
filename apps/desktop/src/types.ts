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

export interface OtpInfoDto {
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
  counts: Record<ClipKind, number>;
  smart_lens_counts?: Record<SmartLens, number>;
  active_otps?: number;
  tags: [string, number][];
  pinned: number;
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
  id: string;
  origin_device_id: string;
  origin_device_name: string;
  created_ms: number;
  updated_ms: number;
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
  thumbnail_data_url: string | null;
  image_width: number | null;
  image_height: number | null;
  mime_type: string | null;
  blob_cached_locally: boolean;
  kept_offline: boolean;
  acked_peer_ids?: string[];
  otp_info?: OtpInfoDto | null;
  expires_at_ms?: number | null;
  smart_lens?: SmartLens;
  detected_entities?: DetectedEntityDto[];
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
  verification_code: string;
  expires_at_ms?: number;
  incoming: boolean;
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
  autostart: boolean;
  url_previews_enabled: boolean;
  incoming_sync_toasts: boolean;
  auto_accept_files: boolean;
  download_dir: string;
  media_ttl_days: number;
  max_storage_mb: number;
  sparkle_backend: string;
  sparkle_feed_url: string;
  auto_check_updates: boolean;
  mcp_running: boolean;
  mcp_addr: string | null;
  mcp_token: string | null;
  relay_url: string | null;
  relay_token_configured?: boolean;
  hotkey_registered?: boolean;
  wayland_exclusion_limited?: boolean;
  excluded_apps: string[];
  all_tags: string[];
  peers: PeerDto[];
  nearby_pairing: NearbyPairingPrompt | null;
  capture_now_available: boolean;
  native_clipboard: boolean;
  remote_arrivals: boolean;
  clipboard_download_policy: ClipboardDownloadPolicyState;
}
