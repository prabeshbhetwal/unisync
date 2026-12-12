import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  Appearance,
  Arrival,
  ClipboardDownloadPolicy,
  ClipboardDownloadPolicyState,
  ClipKind,
  DiscoveredPeerDto,
  FileTransferDto,
  HistorySummary,
  ImapOtpConfigInputDto,
  ImapOtpSummaryDto,
  ImapTestResultDto,
  NativeHostRegistrationDto,
  OtpArrivalEventDto,
  OtpCaptureInputDto,
  OtpCaptureStatusDto,
  OtpConfigDto,
  OtpExpiredEventDto,
  PairingOfferDto,
  PasteItemDto,
  PasteType,
  PluginDto,
  SmartLens,
  StatusDto,
  UpdateCheckDto,
  UpdateProgressDto,
} from "./types";

export const api = {
  getStatus: () => invoke<StatusDto>("get_status"),
  getAppearance: () => invoke<Appearance>("get_appearance"),

  searchItems: (params: {
    query?: string;
    tag?: string | null;
    pasteType?: PasteType | null;
    kind?: ClipKind | null;
    smartLens?: SmartLens | null;
    pinnedOnly?: boolean;
    limit?: number;
    offset?: number;
  }) =>
    invoke<PasteItemDto[]>("search_items", {
      query: params.query || null,
      tag: params.tag || null,
      pasteType: params.pasteType || null,
      kind: params.kind || null,
      smartLens: params.smartLens || null,
      pinnedOnly: params.pinnedOnly ?? false,
      limit: params.limit ?? 80,
      offset: params.offset ?? 0,
    }),
  listItems: (params: {
    query?: string;
    tag?: string | null;
    pasteType?: PasteType | null;
    kind?: ClipKind | null;
    smartLens?: SmartLens | null;
    pinnedOnly?: boolean;
    limit?: number;
    offset?: number;
  }) =>
    invoke<PasteItemDto[]>("list_items", {
      query: params.query || null,
      tag: params.tag || null,
      pasteType: params.pasteType || null,
      kind: params.kind || null,
      smartLens: params.smartLens || null,
      pinnedOnly: params.pinnedOnly ?? false,
      limit: params.limit ?? 80,
      offset: params.offset ?? 0,
    }),
  historySummary: () => invoke<HistorySummary>("history_summary"),
  setAppearance: (value: Appearance) => invoke<void>("set_appearance", { ...value }),
  setClipboardDownloadPolicy: (
    policy: ClipboardDownloadPolicy,
    applyToCircle: boolean,
  ) =>
    invoke<ClipboardDownloadPolicyState>("set_clipboard_download_policy", {
      policy,
      applyToCircle,
    }),
  keepClipboardItemOffline: (itemId: string) =>
    invoke<PasteItemDto>("keep_clipboard_item_offline", { itemId }),
  captureNow: () => invoke<boolean>("capture_now"),
  getItem: (itemId: string) => invoke<PasteItemDto>("get_item", { itemId }),
  getImage: (itemId: string, cachedOnly = false) => invoke<string>("get_image", { itemId, cachedOnly }),
  fileItemAction: (itemId: string, action: "open" | "download") =>
    invoke<string | null>("file_item_action", { itemId, action }),
  openLink: (itemId: string) => invoke<void>("open_link", { itemId }),
  openActionUrl: (url: string) => invoke<void>("open_action_url", { url }),

  // Ephemeral OTP Bridge & Floating Pill
  listActiveOtps: () => invoke<PasteItemDto[]>("list_active_otps"),
  captureOtp: (input: OtpCaptureInputDto) => invoke<PasteItemDto | null>("capture_otp", { input }),
  copyOtpItem: (itemId: string) => invoke<string>("copy_otp_item", { itemId }),
  consumeOtp: (itemId: string, burn = false) =>
    invoke<boolean>("consume_otp", { itemId, burn }),
  dismissOtp: (itemId: string, suppressSender = false) =>
    invoke<boolean>("dismiss_otp", { itemId, suppressSender }),
  pasteOtpItem: (itemId: string) => invoke<void>("paste_otp_item", { itemId }),
  getOtpConfig: () => invoke<OtpConfigDto>("get_otp_config"),
  setOtpConfig: (config: OtpConfigDto) => invoke<OtpConfigDto>("set_otp_config", { config }),
  testImapOtp: (config: ImapOtpConfigInputDto) =>
    invoke<ImapTestResultDto>("test_imap_otp", { config }),
  configureImapOtp: (config: ImapOtpConfigInputDto) =>
    invoke<ImapOtpSummaryDto>("configure_imap_otp", { config }),
  getOtpCaptureStatus: () => invoke<OtpCaptureStatusDto>("get_otp_capture_status"),
  requestNotificationAccess: () => invoke<OtpCaptureStatusDto>("request_notification_access"),
  registerBrowserNativeHost: (chromeExtensionIds?: string[] | null) =>
    invoke<NativeHostRegistrationDto>("register_browser_native_host", {
      chromeExtensionIds: chromeExtensionIds ?? null,
    }),
  hideOtpPill: () => invoke<void>("hide_otp_pill"),
  copyValue: (value: string, promoteItemId?: string | null) =>
    invoke<PasteItemDto | null>("copy_value", {
      value,
      promoteItemId: promoteItemId ?? null,
    }),
  setRemoteArrivals: (enabled: boolean) => invoke<void>("set_remote_arrivals", { enabled }),

  pasteItem: (itemId: string, plainTextOnly = false, autoPaste = true, promote = true) =>
    invoke<PasteItemDto | null>("paste_item", {
      itemId,
      plainTextOnly,
      autoPaste,
      promote,
    }),

  pasteSequential: (itemIds: string[], plainTextOnly = false) =>
    invoke<void>("paste_sequential", {
      itemIds,
      plainTextOnly,
    }),

  captureDroppedFiles: (paths: string[]) =>
    invoke<number>("capture_dropped_files", { paths }),

  deleteItem: (itemId: string, localOnly?: boolean) =>
    invoke<boolean>("delete_item", {
      itemId,
      localOnly: localOnly ?? null,
    }),

  restoreItem: (itemId: string) =>
    invoke<boolean>("restore_item", { itemId }),

  setPinned: (itemId: string, pinned: boolean) =>
    invoke<boolean>("set_pinned", { itemId, pinned }),

  setTags: (itemId: string, tags: string[]) =>
    invoke<boolean>("set_tags", { itemId, tags }),

  editText: (itemId: string, newText: string, newHtml?: string | null) =>
    invoke<boolean>("edit_text", {
      itemId,
      newText,
      newHtml: newHtml ?? null,
    }),

  runOcr: (itemId: string, thorough = false) => invoke<string>("run_ocr", { itemId, thorough }),

  // Pairing & Circle
  startPairingAcceptor: (mode: "Pin6" | "QrSecret") =>
    invoke<PairingOfferDto>("start_pairing_acceptor", { mode }),

  cancelPairingAcceptor: (mode?: "Pin6" | "QrSecret" | null) =>
    invoke<void>("cancel_pairing_acceptor", { mode: mode ?? null }),

  resetPairingLockout: () => invoke<void>("reset_pairing_lockout"),

  pairWithPin: (addr: string, pin: string) =>
    invoke<string>("pair_with_pin", { addr, pin }),

  pairWithQrUri: (uri: string) => invoke<string>("pair_with_qr_uri", { uri }),

  getDiscoveredPeers: (refresh?: boolean) =>
    invoke<DiscoveredPeerDto[]>("get_discovered_peers", refresh ? { refresh: true } : undefined),

  requestNearbyPairing: (deviceId: string) => invoke<string>("request_nearby_pairing", { deviceId }),

  respondToNearbyPairing: (requestId: string, approve: boolean) =>
    invoke<void>("respond_to_nearby_pairing", { requestId, approve }),

  revokeDevice: (deviceId: string, reason: string) =>
    invoke<void>("revoke_device", { deviceId, reason }),

  // Setup & Preferences
  completeSetup: (deviceName: string, enableCapture: boolean, autostart: boolean) =>
    invoke<void>("complete_setup", { deviceName, enableCapture, autostart }),

  setDeviceName: (deviceName: string) =>
    invoke<void>("set_device_name", { deviceName }),

  setAutomaticClipboardSync: (enabled: boolean) =>
    invoke<void>("set_automatic_clipboard_sync", { enabled }),
  setCaptureEnabled: (enabled: boolean) =>
    invoke<void>("set_capture_enabled", { enabled }),

  setHotkey: (hotkey: string) => invoke<void>("set_hotkey", { hotkey }),

  setLocalOnlyDelete: (localOnly: boolean) =>
    invoke<void>("set_local_only_delete", { localOnly }),

  setUrlPreviewsEnabled: (enabled: boolean) =>
    invoke<void>("set_url_previews_enabled", { enabled }),

  setRetentionPolicy: (mediaTtlDays: number, maxStorageMb: number) =>
    invoke<void>("set_retention_policy", { mediaTtlDays, maxStorageMb }),

  setExcludedApps: (apps: string[]) =>
    invoke<void>("set_excluded_apps", { apps }),

  setAutostart: (enabled: boolean) =>
    invoke<void>("set_autostart", { enabled }),

  configureRelay: (url: string | null, token: string | null, clearToken = false) =>
    invoke<void>("configure_relay", { url, token, clearToken }),

  exportBackup: (path: string, passphrase: string) =>
    invoke<void>("export_backup", { path, passphrase }),

  importBackup: (path: string, passphrase: string) =>
    invoke<number>("import_backup", { path, passphrase }),

  // Direct Any-Size File Transfer (LocalSend / SendAnywhere style)
  listTransfers: () => invoke<FileTransferDto[]>("list_transfers"),

  sendFiles: (peerIds: string[], paths: string[], note?: string | null) =>
    invoke<{ peer_device_id: string; error: string | null }[]>("send_files", {
      peerIds,
      paths,
      note: note ?? null,
    }),

  acceptTransfer: (transferId: string, saveDir?: string | null) =>
    invoke<void>("accept_transfer", {
      transferId,
      saveDir: saveDir ?? null,
    }),

  declineTransfer: (transferId: string, reason?: string | null) =>
    invoke<void>("decline_transfer", {
      transferId,
      reason: reason ?? null,
    }),

  cancelTransfer: (transferId: string, reason?: string | null) =>
    invoke<void>("cancel_transfer", {
      transferId,
      reason: reason ?? null,
    }),

  clearFinishedTransfers: () => invoke<void>("clear_finished_transfers"),

  setTransferPrefs: (autoAcceptFiles: boolean, downloadDir: string) =>
    invoke<void>("set_transfer_prefs", { autoAcceptFiles, downloadDir }),

  revealPath: (path: string) => invoke<void>("reveal_path", { path }),

  openPath: (path: string) => invoke<void>("open_path", { path }),

  // Sparkle Self-Update
  checkForUpdates: (feedUrlOverride?: string | null, interactiveNative?: boolean) =>
    invoke<UpdateCheckDto>("check_for_updates", {
      feedUrlOverride: feedUrlOverride ?? null,
      interactiveNative: interactiveNative ?? false,
    }),

  downloadAndInstallUpdate: (feedUrlOverride?: string | null) =>
    invoke<string>("download_and_install_update", {
      feedUrlOverride: feedUrlOverride ?? null,
    }),

  setUpdatePrefs: (autoCheckUpdates: boolean, feedUrl: string) =>
    invoke<void>("set_update_prefs", { autoCheckUpdates, feedUrl }),

  // External Plugins
  listPlugins: () => invoke<PluginDto[]>("list_plugins"),

  approvePlugin: (pluginId: string, version: string) =>
    invoke<void>("approve_plugin", { pluginId, version }),

  revokePlugin: (pluginId: string) =>
    invoke<void>("revoke_plugin", { pluginId }),

  runPluginOnItem: (pluginId: string, itemId: string) =>
    invoke<string>("run_plugin_on_item", { pluginId, itemId }),

  // Authenticated MCP Server
  setMcpEnabled: (enabled: boolean) =>
    invoke<StatusDto>("set_mcp_enabled", { enabled }),

  // Events
  onEngineChanged: (handler: () => void): Promise<UnlistenFn> =>
    listen("unisync://changed", () => handler()),

  onPresenceLag: (handler: () => void): Promise<UnlistenFn> =>
    listen("unisync://presence-lag", () => handler()),

  onPickerShown: (handler: (surface: "standard" | "send" | "circle" | "settings") => void): Promise<UnlistenFn> =>
    listen<"standard" | "send" | "circle" | "settings">("unisync://picker-shown", ({ payload }) => handler(payload)),

  onArrival: (handler: (arrival: Arrival) => void): Promise<UnlistenFn> =>
    listen<Arrival>("unisync://item-arrived", ({ payload }) => handler(payload)),

  onTransferUpdated: (handler: (t: FileTransferDto) => void): Promise<UnlistenFn> =>
    listen<FileTransferDto>("unisync://transfer", (e) => handler(e.payload)),

  onUpdateProgress: (handler: (p: UpdateProgressDto) => void): Promise<UnlistenFn> =>
    listen<UpdateProgressDto>("unisync://update-progress", (e) => handler(e.payload)),

  onShowUpdateTab: (handler: () => void): Promise<UnlistenFn> =>
    listen("unisync://open-updates", () => handler()),

  onOtpArrival: (handler: (event: OtpArrivalEventDto) => void): Promise<UnlistenFn> =>
    listen<OtpArrivalEventDto>("otp-arrival", ({ payload }) => handler(payload)),

  onOtpExpired: (handler: (event: OtpExpiredEventDto) => void): Promise<UnlistenFn> =>
    listen<OtpExpiredEventDto>("otp-expired", ({ payload }) => handler(payload)),

  onOtpConfigChanged: (handler: (config: OtpConfigDto) => void): Promise<UnlistenFn> =>
    listen<OtpConfigDto>("otp-config-changed", ({ payload }) => handler(payload)),
};
