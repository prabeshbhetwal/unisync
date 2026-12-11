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
export interface HistorySummary {
  counts: Record<ClipKind, number>;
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
