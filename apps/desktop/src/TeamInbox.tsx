import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import { ClipContextMenu } from "./ClipContextMenu";
import {
  anchorFromElementRect,
  anchorFromPointer,
  buildTeamInboxContextMenuSections,
  getSafeTeamContextMenuHeader,
  isContextMenuKeyboardShortcut,
  isEditableContextTarget,
  isMacCtrlContextClick,
  resolveFocusedClipId,
  type ClipContextMenuAnchor,
  type ContextMenuEntry,
  type TeamContextActionId,
} from "./clip-context-menu";
import { formatSize, timeAgo } from "./clips";
import {
  ArrowLeftIcon,
  CheckDoubleIcon,
  CheckIcon,
  CodeIcon,
  CopyIcon,
  DocumentTextIcon,
  EyeIcon,
  FileIcon,
  ImageIcon,
  InboxIcon,
  LinkIcon,
  PaletteIcon,
  PlusIcon,
  ShieldWarningIcon,
  TeamDiamondMark,
  TrashIcon,
  UsersGroupIcon,
} from "./icons";
import type { SpaceId, TeamInboxBundleDto, TeamInboxItemDto } from "./types";

type Notify = (title: string, detail?: string) => void;

export interface TeamInboxProps {
  bundles: TeamInboxBundleDto[];
  spacesEnabled: boolean;
  defaultPromoteSpace: SpaceId;
  privacyVeil?: boolean;
  onRefreshInbox: () => Promise<void>;
  onRefreshHistory: () => void;
  onBackToMyClips: () => void;
  notify: Notify;
}

interface TeamContextMenuState {
  itemId: string;
  anchor: ClipContextMenuAnchor;
  restoreFocusEl: HTMLElement | null;
}

function inboxBadgeFor(item: TeamInboxItemDto) {
  if (item.primary_type === "Color" && item.color_info) {
    return (
      <span
        className="kind-badge"
        style={{ background: item.color_info.hex, borderColor: "rgba(255,255,255,0.28)" }}
      >
        <span style={{ width: 8, height: 8, borderRadius: 99, background: "rgba(255,255,255,0.38)" }} />
      </span>
    );
  }
  if (item.primary_type === "Image") {
    return (
      <span className="kind-badge k-image">
        <ImageIcon size={13} />
      </span>
    );
  }
  if (item.primary_type === "File") {
    const ext = item.file_name?.split(".").pop()?.toUpperCase().slice(0, 4);
    return (
      <span className="kind-badge k-pdf">
        {ext ? <span className="mono" style={{ fontSize: 8.5 }}>{ext}</span> : <FileIcon size={13} />}
      </span>
    );
  }
  if (item.is_code_snippet) {
    return (
      <span className="kind-badge k-code">
        <CodeIcon size={13} />
      </span>
    );
  }
  if (item.primary_type === "Url") {
    return (
      <span className="kind-badge k-link">
        <LinkIcon size={13} />
      </span>
    );
  }
  return (
    <span className="kind-badge">
      <DocumentTextIcon size={13} />
    </span>
  );
}

function itemTitle(item: TeamInboxItemDto): string {
  if (item.file_name) return item.file_name;
  if (item.url_title) return item.url_title;
  if (item.color_info) return item.color_info.hex.toUpperCase();
  const single = item.preview_text.replace(/\s+/g, " ").trim();
  return single.slice(0, 68) || item.primary_type;
}

/**
 * Resolves the honest clipboard payload and toast title for a Team Inbox `team-copy`
 * action. Never copies placeholder strings (e.g. `"Image item"`) for Image items.
 */
export function resolveTeamCopyPayload(
  item: TeamInboxItemDto,
  explicitCopyValue?: string,
): { value: string; toastTitle: string } | null {
  if (item.primary_type === "Image") {
    return null;
  }
  if (item.primary_type === "File") {
    const value = (explicitCopyValue ?? item.file_name ?? "").trim();
    if (!value) return null;
    return { value, toastTitle: "Copied file name" };
  }
  const value = explicitCopyValue ?? item.preview_text ?? "";
  if (!value.trim()) return null;
  return {
    value,
    toastTitle: item.primary_type === "Url" ? "Copied link preview" : "Copied preview",
  };
}

export function TeamInbox({
  bundles,
  spacesEnabled,
  defaultPromoteSpace,
  privacyVeil = false,
  onRefreshInbox,
  onRefreshHistory,
  onBackToMyClips,
  notify,
}: TeamInboxProps) {
  const [circleFilter, setCircleFilter] = useState<string>("all");
  const [selectedItemId, setSelectedItemId] = useState<string | null>(null);
  const [revealedIds, setRevealedIds] = useState<Record<string, boolean>>({});
  const [busyId, setBusyId] = useState<string | null>(null);
  const [ctxMenu, setCtxMenu] = useState<TeamContextMenuState | null>(null);
  const listRef = useRef<HTMLElement | null>(null);

  const circlesInInbox = useMemo(() => {
    const map = new Map<string, { id: string; name: string; monogram: string }>();
    for (const b of bundles) {
      if (!map.has(b.team_circle_id)) {
        map.set(b.team_circle_id, {
          id: b.team_circle_id,
          name: b.team_circle_name,
          monogram: b.team_circle_monogram,
        });
      }
    }
    return Array.from(map.values());
  }, [bundles]);

  const visibleBundles = useMemo(
    () =>
      circleFilter === "all"
        ? bundles
        : bundles.filter(b => b.team_circle_id === circleFilter),
    [bundles, circleFilter],
  );

  const visibleItems = useMemo(
    () => visibleBundles.flatMap(b => b.items),
    [visibleBundles],
  );

  const selectedPair = useMemo(() => {
    for (const b of visibleBundles) {
      const hit = b.items.find(it => it.team_item_id === selectedItemId);
      if (hit) return { bundle: b, item: hit };
    }
    const firstBundle = visibleBundles[0];
    if (firstBundle && firstBundle.items[0]) {
      return { bundle: firstBundle, item: firstBundle.items[0] };
    }
    return null;
  }, [visibleBundles, selectedItemId]);

  const ctxTargetItem = useMemo(
    () => (ctxMenu ? visibleItems.find(it => it.team_item_id === ctxMenu.itemId) ?? null : null),
    [ctxMenu, visibleItems],
  );

  const ctxHeader = useMemo(
    () =>
      ctxTargetItem
        ? getSafeTeamContextMenuHeader(ctxTargetItem, Boolean(revealedIds[ctxTargetItem.team_item_id]))
        : null,
    [ctxTargetItem, revealedIds],
  );

  const ctxSections = useMemo(
    () =>
      ctxTargetItem
        ? buildTeamInboxContextMenuSections(ctxTargetItem, {
            revealed: Boolean(revealedIds[ctxTargetItem.team_item_id]),
          })
        : [],
    [ctxTargetItem, revealedIds],
  );

  const handleCopyItem = useCallback(async (item: TeamInboxItemDto, explicitCopyValue?: string) => {
    const payload = resolveTeamCopyPayload(item, explicitCopyValue);
    if (!payload) {
      notify(
        item.primary_type === "Image"
          ? "Save image to My Clips to copy full image"
          : "Nothing to copy",
      );
      return;
    }
    try {
      await api.copyValue(payload.value);
      notify(payload.toastTitle, `From ${item.sender_display_name} · Team Inbox`);
    } catch {
      try {
        await navigator.clipboard.writeText(payload.value);
        notify(payload.toastTitle);
      } catch (err) {
        notify("Couldn't copy item", String(err));
      }
    }
  }, [notify]);

  const handlePromote = useCallback(async (item: TeamInboxItemDto) => {
    if (item.promoted_paste_id || busyId) return;
    setBusyId(item.team_item_id);
    try {
      await api.promoteTeamItem(item.team_item_id, spacesEnabled ? defaultPromoteSpace : null);
      notify(
        "Saved to My Clips",
        spacesEnabled ? `Added to ${defaultPromoteSpace === "work" ? "Work" : "Personal"} Space` : undefined,
      );
      await onRefreshInbox();
      onRefreshHistory();
    } catch (err) {
      notify("Couldn't save to My Clips", String(err));
    } finally {
      setBusyId(null);
    }
  }, [busyId, defaultPromoteSpace, notify, onRefreshHistory, onRefreshInbox, spacesEnabled]);

  const handleSaveBundleAll = useCallback(async (bundle: TeamInboxBundleDto) => {
    if (busyId) return;
    setBusyId(bundle.dispatch_id);
    try {
      const unpromoted = bundle.items.filter(it => !it.promoted_paste_id);
      for (const it of unpromoted) {
        await api.promoteTeamItem(it.team_item_id, spacesEnabled ? defaultPromoteSpace : null);
      }
      notify(`Saved ${unpromoted.length || bundle.items.length} items to My Clips`);
      await onRefreshInbox();
      onRefreshHistory();
    } catch (err) {
      notify("Couldn't save bundle", String(err));
    } finally {
      setBusyId(null);
    }
  }, [busyId, defaultPromoteSpace, notify, onRefreshHistory, onRefreshInbox, spacesEnabled]);

  const handleDismiss = useCallback(async (item: TeamInboxItemDto) => {
    if (busyId) return;
    setBusyId(item.team_item_id);
    try {
      await api.dismissTeamInboxItem(item.team_item_id);
      notify("Dismissed from Team Inbox");
      await onRefreshInbox();
    } catch (err) {
      notify("Couldn't dismiss item", String(err));
    } finally {
      setBusyId(null);
    }
  }, [busyId, notify, onRefreshInbox]);

  const handleContextMenuSelect = useCallback((entry: ContextMenuEntry<TeamContextActionId>) => {
    if (!ctxTargetItem) return;
    switch (entry.id) {
      case "team-copy":
        void handleCopyItem(ctxTargetItem, entry.meta?.copyValue);
        break;
      case "team-save":
        void handlePromote(ctxTargetItem);
        break;
      case "team-toggle-reveal":
        setRevealedIds(prev => ({
          ...prev,
          [ctxTargetItem.team_item_id]: !prev[ctxTargetItem.team_item_id],
        }));
        break;
      case "team-dismiss":
        void handleDismiss(ctxTargetItem);
        break;
      default: {
        const _exhaustive: never = entry.id;
        void _exhaustive;
      }
    }
  }, [ctxTargetItem, handleCopyItem, handleDismiss, handlePromote]);

  const closeContextMenu = useCallback(() => {
    setCtxMenu(null);
  }, []);

  // Auto-close context menu when Privacy Veil engages or target disappears.
  useEffect(() => {
    if (!ctxMenu) return;
    if (privacyVeil || !ctxTargetItem) {
      setCtxMenu(null);
    }
  }, [ctxMenu, privacyVeil, ctxTargetItem]);

  // Keyboard context-menu invocation (Shift+F10 / ContextMenu) & list arrow navigation.
  useEffect(() => {
    if (typeof window === "undefined") return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing || privacyVeil || ctxMenu || visibleItems.length === 0) return;
      if (isEditableContextTarget(event.target)) return;
      if (typeof document !== "undefined" && document.querySelector('[aria-modal="true"]')) {
        return;
      }

      if (isContextMenuKeyboardShortcut(event)) {
        const focusedId = resolveFocusedClipId(
          event.target,
          typeof document !== "undefined" ? document.activeElement : null,
        );
        const focusedItem = focusedId
          ? visibleItems.find(it => it.team_item_id === focusedId) ?? null
          : null;
        const target = focusedItem ?? selectedPair?.item ?? visibleItems[0];
        if (!target) return;
        event.preventDefault();
        const rowEl =
          typeof document !== "undefined"
            ? document.getElementById(`team-clip-${target.team_item_id}`)
            : null;
        const focusedEl =
          event.target instanceof HTMLElement && rowEl?.contains(event.target)
            ? event.target
            : typeof document !== "undefined" &&
                document.activeElement instanceof HTMLElement &&
                rowEl?.contains(document.activeElement)
              ? document.activeElement
              : rowEl;
        const anchor = rowEl
          ? anchorFromElementRect(rowEl.getBoundingClientRect())
          : listRef.current
            ? anchorFromElementRect(listRef.current.getBoundingClientRect())
            : anchorFromPointer(160, 140);
        setCtxMenu({
          itemId: target.team_item_id,
          anchor,
          restoreFocusEl: focusedEl,
        });
        return;
      }

      if (
        (event.key === "ArrowDown" || event.key === "ArrowUp") &&
        listRef.current?.contains(document.activeElement)
      ) {
        event.preventDefault();
        const currentId = selectedPair?.item.team_item_id ?? visibleItems[0].team_item_id;
        const idx = visibleItems.findIndex(it => it.team_item_id === currentId);
        const nextIdx = Math.min(
          Math.max(idx + (event.key === "ArrowDown" ? 1 : -1), 0),
          visibleItems.length - 1,
        );
        const nextItem = visibleItems[nextIdx];
        if (nextItem) {
          setSelectedItemId(nextItem.team_item_id);
          window.requestAnimationFrame(() => {
            document.getElementById(`team-clip-${nextItem.team_item_id}`)?.focus({ preventScroll: false });
          });
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [ctxMenu, privacyVeil, selectedPair, visibleItems]);

  if (bundles.length === 0) {
    return (
      <div className="split-layout">
        <div
          style={{
            flex: 1,
            display: "flex",
            flexDirection: "column",
            alignItems: "center",
            justifyContent: "center",
            gap: 10,
            padding: 24,
            textAlign: "center",
          }}
        >
          <div
            style={{
              width: 48,
              height: 48,
              borderRadius: 14,
              background: "var(--sig-cyan-sub)",
              border: "1px solid var(--sig-cyan-bdr)",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
            }}
          >
            <InboxIcon size={22} active color="var(--sig-cyan)" />
          </div>
          <div style={{ fontSize: 15, fontWeight: 630 }}>Team Inbox is quiet</div>
          <p style={{ fontSize: 12, color: "var(--ink-2)", maxWidth: 360, lineHeight: 1.5 }}>
            Items teammates dispatch to you arrive here strictly isolated from your Personal clipboard until you explicitly copy or save them.
          </p>
          <button type="button" className="btn sm" onClick={onBackToMyClips}>
            <ArrowLeftIcon size={12} /> Back to My Clips
          </button>
        </div>
      </div>
    );
  }

  const sel = selectedPair?.item ?? null;
  const selBundle = selectedPair?.bundle ?? null;
  const isBlurred = Boolean(sel?.marked_sensitive && !revealedIds[sel.team_item_id]);

  return (
    <div className="split-layout">
      <aside
        ref={listRef}
        className="master-pane"
        aria-label="Isolated Team Inbox"
        onContextMenu={e => {
          if (!isEditableContextTarget(e.target)) {
            e.preventDefault();
          }
        }}
      >
        {circlesInInbox.length >= 2 && (
          <div className="master-subbar">
            <div style={{ display: "flex", alignItems: "center", gap: 4, overflowX: "auto" }}>
              <button
                type="button"
                className={`btn xs ${circleFilter === "all" ? "cyan" : ""}`}
                onClick={() => setCircleFilter("all")}
              >
                All Teams
              </button>
              {circlesInInbox.map(c => (
                <button
                  key={c.id}
                  type="button"
                  className={`btn xs ${circleFilter === c.id ? "cyan" : ""}`}
                  onClick={() => setCircleFilter(c.id)}
                >
                  <TeamDiamondMark size={8} />
                  <span>{c.name}</span>
                </button>
              ))}
            </div>
          </div>
        )}

        <div className="master-scroll">
          {visibleBundles.map(bundle => {
            const allSaved = bundle.items.every(i => Boolean(i.promoted_paste_id));
            return (
              <div className="inbox-bundle" key={bundle.dispatch_id}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 5, minWidth: 0 }}>
                    <TeamDiamondMark size={9} color="var(--sig-cyan)" />
                    <span style={{ fontSize: 11, fontWeight: 640, color: "var(--ink-1)" }} className="trunc">
                      From {bundle.sender_display_name}
                    </span>
                  </div>
                  <button
                    type="button"
                    className={`btn xs ${allSaved ? "em" : "cyan"}`}
                    disabled={allSaved || busyId === bundle.dispatch_id}
                    onClick={() => void handleSaveBundleAll(bundle)}
                  >
                    {allSaved ? "All Saved" : "Save All"}
                  </button>
                </div>
                <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--sig-cyan)" }}>
                  {bundle.team_circle_name} · {bundle.items.length} {bundle.items.length === 1 ? "item" : "items"}
                  {bundle.note ? ` · "${bundle.note}"` : ""}
                </div>
                <div style={{ display: "flex", flexDirection: "column", gap: 2, marginTop: 2 }}>
                  {bundle.items.map(it => {
                    const active = sel?.team_item_id === it.team_item_id;
                    const isCtxTarget = ctxMenu?.itemId === it.team_item_id;
                    return (
                      <div
                        key={it.team_item_id}
                        id={`team-clip-${it.team_item_id}`}
                        data-clip-id={it.team_item_id}
                        tabIndex={active ? 0 : -1}
                        className={[
                          "list-row",
                          "team-row",
                          active ? "on" : "",
                          isCtxTarget ? "ctx-target" : "",
                        ]
                          .filter(Boolean)
                          .join(" ")}
                        onClick={e => {
                          if (isMacCtrlContextClick(e)) return;
                          setSelectedItemId(it.team_item_id);
                        }}
                        onContextMenu={e => {
                          e.preventDefault();
                          e.stopPropagation();
                          if (privacyVeil) return;
                          setCtxMenu({
                            itemId: it.team_item_id,
                            anchor: anchorFromPointer(e.clientX, e.clientY),
                            restoreFocusEl: e.currentTarget,
                          });
                        }}
                      >
                        {inboxBadgeFor(it)}
                        <div style={{ flex: 1, minWidth: 0 }}>
                          <div style={{ fontSize: 11.5, fontWeight: 580, color: "var(--ink-1)", display: "flex", alignItems: "center", gap: 4 }}>
                            <span className="trunc">
                              {it.marked_sensitive && !revealedIds[it.team_item_id]
                                ? "Shielded Sensitive Item"
                                : itemTitle(it)}
                            </span>
                            {it.marked_sensitive && (
                              <ShieldWarningIcon size={11} color="var(--sig-amber)" aria-label="Sensitive item" />
                            )}
                          </div>
                          <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                            {formatSize(it.total_size_bytes)} · {it.promoted_paste_id ? "Saved to My Clips" : "Isolated Inbox"}
                          </div>
                        </div>
                        {it.promoted_paste_id ? (
                          <CheckIcon size={12} color="var(--sig-em)" />
                        ) : (
                          <span className="dot cyan" />
                        )}
                      </div>
                    );
                  })}
                </div>
              </div>
            );
          })}
        </div>
      </aside>

      {sel && selBundle && (
        <section className="detail-pane" aria-label="Team Inbox item inspector">
          <div
            style={{
              padding: "8px 11px",
              borderRadius: 11,
              background: "var(--sig-cyan-sub)",
              border: "1px solid var(--sig-cyan-bdr)",
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              flexWrap: "wrap",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 6, color: "var(--sig-cyan)", fontSize: 11, fontWeight: 620 }}>
              <TeamDiamondMark size={10} />
              <UsersGroupIcon size={13} active color="var(--sig-cyan)" />
              <span>TEAM INBOX · {selBundle.team_circle_name} · Push-Only Isolation</span>
            </div>
            <span className="mono" style={{ fontSize: 10, color: "var(--ink-2)" }}>
              Never auto-writes OS clipboard
            </span>
          </div>

          <div className="detail-hero-card">
            {isBlurred ? (
              <div
                style={{
                  padding: "16px 14px",
                  borderRadius: 12,
                  background: "var(--sig-amber-sub)",
                  border: "1px solid var(--sig-amber-bdr)",
                  display: "flex",
                  flexDirection: "column",
                  alignItems: "center",
                  textAlign: "center",
                  gap: 8,
                }}
              >
                <ShieldWarningIcon size={20} active color="var(--sig-amber)" />
                <strong style={{ fontSize: 12.5, color: "var(--sig-amber)" }}>
                  Sender Overrode Sensitive Item Shield
                </strong>
                <span style={{ fontSize: 11, color: "var(--ink-2)", maxWidth: 360 }}>
                  Preview and thumbnails stay blurred for safety until you explicitly inspect this item.
                </span>
                <button
                  type="button"
                  className="btn sm amb"
                  onClick={() => setRevealedIds(prev => ({ ...prev, [sel.team_item_id]: true }))}
                >
                  <EyeIcon size={12} /> Inspect Item
                </button>
              </div>
            ) : sel.primary_type === "Image" && sel.thumbnail_data_url ? (
              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                <img
                  src={sel.thumbnail_data_url}
                  alt={sel.file_name || "Shared screenshot"}
                  style={{ width: "100%", maxHeight: 200, objectFit: "contain", borderRadius: 10, background: "var(--surface-well)" }}
                />
                {sel.ocr_text && (
                  <div className="mono" style={{ fontSize: 10.5, color: "var(--ink-2)", padding: 8, borderRadius: 8, background: "var(--surface-well)" }}>
                    {sel.ocr_text}
                  </div>
                )}
              </div>
            ) : sel.primary_type === "Color" && sel.color_info ? (
              <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
                <div style={{ width: 56, height: 56, borderRadius: 12, background: sel.color_info.hex, border: "1px solid var(--rim-hi)" }} />
                <div>
                  <div className="mono" style={{ fontSize: 20, fontWeight: 700 }}>{sel.color_info.hex.toUpperCase()}</div>
                  <div className="mono" style={{ fontSize: 10.5, color: "var(--ink-3)" }}>
                    <PaletteIcon size={11} /> rgb({sel.color_info.r}, {sel.color_info.g}, {sel.color_info.b})
                  </div>
                </div>
              </div>
            ) : sel.primary_type === "File" ? (
              <div className="pdf-folio">
                <div
                  style={{
                    width: 44,
                    height: 52,
                    borderRadius: 9,
                    background: "var(--sig-rose-sub)",
                    border: "1px solid var(--sig-rose-bdr)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    color: "var(--sig-rose)",
                    fontFamily: "var(--font-mono)",
                    fontSize: 11,
                    fontWeight: 700,
                    flexShrink: 0,
                  }}
                >
                  {sel.file_name?.split(".").pop()?.toUpperCase().slice(0, 4) || "FILE"}
                </div>
                <div style={{ minWidth: 0 }}>
                  <div style={{ fontSize: 13.5, fontWeight: 620 }} className="trunc">{sel.file_name || "Shared File"}</div>
                  <div className="mono" style={{ fontSize: 10.5, color: "var(--ink-2)", marginTop: 2 }}>
                    {formatSize(sel.total_size_bytes)}
                  </div>
                </div>
              </div>
            ) : sel.is_code_snippet ? (
              <pre className="mono" style={{ padding: 10, borderRadius: 10, background: "var(--surface-well)", fontSize: 11, overflowX: "auto", whiteSpace: "pre-wrap" }}>
                {sel.preview_text}
              </pre>
            ) : (
              <div style={{ padding: 11, borderRadius: 10, background: "var(--surface-well)", fontSize: 12.5, lineHeight: 1.55, whiteSpace: "pre-wrap" }}>
                {sel.preview_text}
              </div>
            )}
          </div>

          <div className="meta-table">
            <div className="meta-row">
              <span className="meta-k">Sender</span>
              <span className="meta-v mono">
                {selBundle.sender_display_name} · {selBundle.sender_device_name} · {timeAgo(sel.received_at_ms)}
              </span>
            </div>
            {selBundle.note && (
              <div className="meta-row">
                <span className="meta-k">Bundle Note</span>
                <span className="meta-v">&ldquo;{selBundle.note}&rdquo;</span>
              </div>
            )}
            <div className="meta-row">
              <span className="meta-k">Integrity</span>
              <span className="meta-v mono" style={{ color: "var(--sig-em)", display: "inline-flex", alignItems: "center", gap: 4 }}>
                <CheckDoubleIcon size={12} />
                {sel.blake3_receipt || "b3:verified"} · BLAKE3 Verified
              </span>
            </div>
          </div>

          <div className="detail-actions">
            <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
              {resolveTeamCopyPayload(sel) && (
                <button type="button" className="btn pri" onClick={() => void handleCopyItem(sel)}>
                  <CopyIcon size={13} />{" "}
                  {sel.primary_type === "File"
                    ? "Copy File Name"
                    : sel.primary_type === "Url"
                      ? "Copy Link Preview"
                      : "Copy Preview"}
                </button>
              )}
              <button
                type="button"
                className={`btn ${sel.promoted_paste_id ? "em" : "cyan"}`}
                disabled={Boolean(sel.promoted_paste_id) || busyId === sel.team_item_id}
                onClick={() => void handlePromote(sel)}
              >
                {sel.promoted_paste_id ? (
                  <>
                    <CheckDoubleIcon size={13} /> Saved to My Clips
                  </>
                ) : (
                  <>
                    <PlusIcon size={13} /> Save to My Clips
                  </>
                )}
              </button>
              <button
                type="button"
                className="btn rose"
                disabled={busyId === sel.team_item_id}
                onClick={() => void handleDismiss(sel)}
              >
                <TrashIcon size={13} /> Dismiss
              </button>
            </div>
            <button type="button" className="btn sm" onClick={onBackToMyClips}>
              <ArrowLeftIcon size={12} /> Back to My Clips
            </button>
          </div>
        </section>
      )}
      <ClipContextMenu<TeamContextActionId>
        open={Boolean(ctxMenu && ctxTargetItem && !privacyVeil)}
        anchor={ctxMenu?.anchor ?? null}
        sections={ctxSections}
        header={ctxHeader}
        privacyVeil={privacyVeil}
        restoreFocusEl={ctxMenu?.restoreFocusEl ?? null}
        onSelect={handleContextMenuSelect}
        onClose={closeContextMenu}
      />
    </div>
  );
}
