export type PasteType = "Text" | "Url" | "Html" | "File" | "Image" | "Rtf" | "Color";

export type TransportTier = "Lan" | "MeshVpn" | "P2pIroh" | "OfflineRelay";

export type PickerLayout = "compact_popover" | "bottom_strip";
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
  total_size_bytes: number;
  file_name: string | null;
  file_entries: FileEntryDto[];
  thumbnail_data_url: string | null;
  image_width: number | null;
  image_height: number | null;
  mime_type: string | null;
  blob_cached_locally: boolean;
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
}

export interface DiscoveredPeerDto {
  device_id: string;
  device_name: string;
  platform: string;
  addr: string;
  iroh_node_id: string | null;
}

export interface PairingOfferDto {
  mode: "Pin6" | "QrSecret";
  pin6: string | null;
  qr_uri: string | null;
  expires_at_ms: number;
  listen_addr: string;
}

export interface StatusDto extends Appearance {
  device_id: string;
  device_name: string;
  platform: string;
  circle_id: string;
  circle_epoch: number;
  quic_addr: string;
  iroh_node_id: string | null;
  capture_enabled: boolean;
  setup_completed: boolean;
  picker_layout: PickerLayout;
  hotkey: string;
  local_only_delete: boolean;
  autostart: boolean;
  relay_url: string | null;
  excluded_apps: string[];
  peers: PeerDto[];
  capture_now_available: boolean;
  native_clipboard: boolean;
  remote_arrivals: boolean;
}
