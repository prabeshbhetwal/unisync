import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  Appearance,
  Arrival,
  ClipKind,
  DiscoveredPeerDto,
  HistorySummary,
  PairingOfferDto,
  PasteItemDto,
  PasteType,
  PickerLayout,
  StatusDto,
} from "./types";

export const api = {
  getStatus: () => invoke<StatusDto>("get_status"),

  searchItems: (params: {
    query?: string;
    tag?: string;
    pasteType?: PasteType | null;
    kind?: ClipKind | null;
    pinnedOnly?: boolean;
    limit?: number;
    offset?: number;
  }) =>
    invoke<PasteItemDto[]>("search_items", {
      query: params.query || null,
      tag: params.tag || null,
      pasteType: params.pasteType || null,
      kind: params.kind || null,
      pinnedOnly: params.pinnedOnly ?? false,
      limit: params.limit ?? 80,
      offset: params.offset ?? 0,
    }),
  historySummary: () => invoke<HistorySummary>("history_summary"),
  getAppearance: () => invoke<Appearance>("get_appearance"),
  setAppearance: (value: Appearance) => invoke<void>("set_appearance", { ...value }),
  captureNow: () => invoke<boolean>("capture_now"),
  getItem: (itemId: string) => invoke<PasteItemDto>("get_item", { itemId }),
  getImage: (itemId: string, cachedOnly = false) => invoke<string>("get_image", { itemId, cachedOnly }),
  fetchItem: (itemId: string) => invoke<boolean>("fetch_item", { itemId }),
  openLink: (itemId: string) => invoke<void>("open_link", { itemId }),
  copyValue: (value: string) => invoke<void>("copy_value", { value }),
  setRemoteArrivals: (enabled: boolean) => invoke<void>("set_remote_arrivals", { enabled }),
  openStandard: (page = "history") => invoke<void>("open_standard", { page }),
  showStrip: () => invoke<void>("show_strip"),

  pasteItem: (itemId: string, plainTextOnly = false, autoPaste = true) =>
    invoke<void>("paste_item", {
      itemId,
      plainTextOnly,
      autoPaste,
    }),

  pasteSequential: (itemIds: string[], plainTextOnly = false) =>
    invoke<void>("paste_sequential", {
      itemIds,
      plainTextOnly,
    }),

  deleteItem: (itemId: string, localOnly?: boolean) =>
    invoke<boolean>("delete_item", {
      itemId,
      localOnly: localOnly ?? null,
    }),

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

  runOcr: (itemId: string) => invoke<string>("run_ocr", { itemId }),

  startPairingAcceptor: (mode: "Pin6" | "QrSecret") =>
    invoke<PairingOfferDto>("start_pairing_acceptor", { mode }),

  pairWithPin: (addr: string, pin: string) =>
    invoke<string>("pair_with_pin", { addr, pin }),

  pairWithQrUri: (uri: string) => invoke<string>("pair_with_qr_uri", { uri }),

  getDiscoveredPeers: () => invoke<DiscoveredPeerDto[]>("get_discovered_peers"),

  revokeDevice: (deviceId: string, reason: string) =>
    invoke<void>("revoke_device", { deviceId, reason }),

  completeSetup: (deviceName: string, enableCapture: boolean, autostart: boolean) =>
    invoke<void>("complete_setup", { deviceName, enableCapture, autostart }),

  setCaptureEnabled: (enabled: boolean) =>
    invoke<void>("set_capture_enabled", { enabled }),

  setPickerLayout: (layout: PickerLayout) =>
    invoke<void>("set_picker_layout", { layout }),

  setLocalOnlyDelete: (localOnly: boolean) =>
    invoke<void>("set_local_only_delete", { localOnly }),

  setExcludedApps: (apps: string[]) =>
    invoke<void>("set_excluded_apps", { apps }),

  setAutostart: (enabled: boolean) =>
    invoke<void>("set_autostart", { enabled }),

  configureRelay: (url: string | null, token: string | null) =>
    invoke<void>("configure_relay", { url, token }),

  exportBackup: (path: string, passphrase: string) =>
    invoke<void>("export_backup", { path, passphrase }),

  importBackup: (path: string, passphrase: string) =>
    invoke<number>("import_backup", { path, passphrase }),

  hidePicker: () => invoke<void>("hide_picker"),

  onEngineChanged: (handler: () => void): Promise<UnlistenFn> =>
    listen("unisync://changed", () => handler()),

  onPickerShown: (handler: (surface: "standard" | "popover" | "strip" | "circle" | "settings") => void): Promise<UnlistenFn> =>
    listen<"standard" | "popover" | "strip" | "circle" | "settings">("unisync://picker-shown", ({ payload }) => handler(payload)),
  onArrival: (handler: (arrival: Arrival) => void): Promise<UnlistenFn> =>
    listen<Arrival>("unisync://item-arrived", ({ payload }) => handler(payload)),
};
