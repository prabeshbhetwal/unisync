import { describe, expect, test } from "bun:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  anchorFromElementRect,
  anchorFromPointer,
  buildClipContextMenuSections,
  buildTeamInboxContextMenuSections,
  computeContextMenuPosition,
  computeScrollTopForItem,
  findNextEnabledMenuIndex,
  getSafeContextMenuHeader,
  getSafeTeamContextMenuHeader,
  isClipSensitiveForContextMenu,
  isContextMenuKeyboardShortcut,
  isEditableContextTarget,
  isMacCtrlContextClick,
  isMacPlatform,
  isMultiSelectModifier,
  resolveContextMenuTarget,
  resolveFocusedClipId,
  type ClipContextCapabilities,
  type EditableTargetLike,
  type FocusedClipTargetLike,
} from "../src/clip-context-menu";
import { redactToastForPrivacyVeil } from "../src/App";
import { ClipContextMenu } from "../src/ClipContextMenu";
import {
  PENDING_UNDO_MS,
  createPendingRemovalController,
  readPendingRemovals,
  reconcileFocusMainItem,
  writePendingRemovals,
  type FocusMainItemFiltersState,
  type PendingRemovalStorage,
} from "../src/history";
import { resolveOverlayPrivacyVeil } from "../src/QuickOverlayHost";
import { resolveTeamCopyPayload } from "../src/TeamInbox";
import type { PasteItemDto, TeamInboxItemDto } from "../src/types";

function makeClip(overrides: Partial<PasteItemDto> = {}): PasteItemDto {
  return {
    id: overrides.id ?? "clip-1",
    origin_device_id: "dev-mac",
    origin_device_name: "MacBook Pro",
    created_ms: 1_750_000_000_000,
    updated_ms: 1_750_000_000_000,
    primary_type: "Text",
    preview_text: "Quarterly release checklist",
    html_content: null,
    rich_source: null,
    source_app_id: "com.apple.Notes",
    source_app_name: "Notes",
    is_code_snippet: false,
    code_language: null,
    color_info: null,
    is_pinned: false,
    tags: [],
    ocr_text: null,
    url_title: null,
    total_size_bytes: 32,
    file_name: null,
    file_entries: [],
    thumbnail_data_url: null,
    image_width: null,
    image_height: null,
    mime_type: "text/plain",
    blob_cached_locally: true,
    kept_offline: false,
    acked_peer_ids: [],
    otp_info: null,
    expires_at_ms: null,
    smart_lens: "notes",
    detected_entities: [],
    space_id: "personal",
    ...overrides,
  };
}

function makeTeamItem(overrides: Partial<TeamInboxItemDto> = {}): TeamInboxItemDto {
  return {
    team_item_id: overrides.team_item_id ?? "team-1",
    dispatch_id: "disp-1",
    team_circle_id: "circle-1",
    team_circle_name: "Core Design",
    team_circle_monogram: "CD",
    sender_user_id: "user-2",
    sender_display_name: "Maya Lin",
    sender_device_name: "Studio Mac",
    received_at_ms: 1_750_000_000_000,
    expires_at_ms: null,
    primary_type: "Text",
    preview_text: "Updated spacing grid tokens",
    html_content: null,
    is_code_snippet: false,
    code_language: null,
    color_info: null,
    file_name: null,
    file_entries: [],
    thumbnail_data_url: null,
    image_width: null,
    image_height: null,
    mime_type: "text/plain",
    total_size_bytes: 64,
    ocr_text: null,
    url_title: null,
    marked_sensitive: false,
    blake3_receipt: "b3:deadbeef",
    promoted_paste_id: null,
    saved_file_dir: null,
    is_dismissed: false,
    note: null,
    ...overrides,
  };
}

function makeFakeJwt(): string {
  const b64 = (obj: object) => Buffer.from(JSON.stringify(obj)).toString("base64url");
  return `${b64({ alg: "HS256", typ: "JWT" })}.${b64({ sub: "user_secret_42", role: "admin", exp: 1_950_000_000 })}.signaturepayload987654321`;
}

function flattenIds<T extends string>(sections: { entries: { id: T }[] }[]): T[] {
  return sections.flatMap(section => section.entries.map(entry => entry.id));
}

describe("Platform, Modifier, Editable-Boundary & Keyboard Invocation Guards", () => {
  test("detects macOS platform and distinguishes macOS Ctrl+click from multi-select modifiers", () => {
    expect(isMacPlatform("MacIntel")).toBe(true);
    expect(isMacPlatform("Darwin")).toBe(true);
    expect(isMacPlatform("Win32")).toBe(false);
    expect(isMacPlatform("Linux x86_64")).toBe(false);

    // macOS Ctrl+Left-Click triggers WKWebView contextmenu, NOT multi-select
    expect(isMacCtrlContextClick({ button: 0, ctrlKey: true, metaKey: false }, true)).toBe(true);
    expect(isMacCtrlContextClick({ button: 0, ctrlKey: false, metaKey: true }, true)).toBe(false);
    expect(isMacCtrlContextClick({ button: 2, ctrlKey: false, metaKey: false }, true)).toBe(false);
    expect(isMacCtrlContextClick({ button: 0, ctrlKey: true, altKey: true }, true)).toBe(false);
    expect(isMacCtrlContextClick({ button: 0, ctrlKey: true, metaKey: false }, false)).toBe(false);

    // Platform multi-select: Cmd on macOS, Ctrl on Windows/Linux
    expect(isMultiSelectModifier({ metaKey: true, ctrlKey: false }, true)).toBe(true);
    expect(isMultiSelectModifier({ metaKey: false, ctrlKey: true }, true)).toBe(false);
    expect(isMultiSelectModifier({ metaKey: true, ctrlKey: true }, true)).toBe(false);
    expect(isMultiSelectModifier({ metaKey: true, altKey: true }, true)).toBe(false);
    expect(isMultiSelectModifier({ metaKey: false, ctrlKey: true }, false)).toBe(true);
    expect(isMultiSelectModifier({ metaKey: true, ctrlKey: false }, false)).toBe(false);
  });

  test("matches ContextMenu and Shift+F10 keyboard shortcuts without modifier collisions", () => {
    expect(isContextMenuKeyboardShortcut({ key: "ContextMenu" })).toBe(true);
    expect(isContextMenuKeyboardShortcut({ key: "ContextMenu", shiftKey: true })).toBe(false);
    expect(isContextMenuKeyboardShortcut({ key: "ContextMenu", ctrlKey: true })).toBe(false);
    expect(isContextMenuKeyboardShortcut({ key: "F10", shiftKey: true })).toBe(true);
    expect(isContextMenuKeyboardShortcut({ key: "F10", shiftKey: false })).toBe(false);
    expect(isContextMenuKeyboardShortcut({ key: "F10", shiftKey: true, metaKey: true })).toBe(false);
    expect(isContextMenuKeyboardShortcut({ key: "F10", shiftKey: true, ctrlKey: true })).toBe(false);
    expect(isContextMenuKeyboardShortcut({ key: "F10", shiftKey: true, altKey: true })).toBe(false);
    expect(isContextMenuKeyboardShortcut({ key: "F10", shiftKey: true, isComposing: true })).toBe(false);
    expect(isContextMenuKeyboardShortcut({ key: "Enter", shiftKey: true })).toBe(false);
  });

  test("isEditableContextTarget preserves native menus on text inputs/editors and ignores checkboxes/buttons/rows", () => {
    const editableInputs = ["text", "search", "url", "email", "password", "number", "tel", ""];
    for (const type of editableInputs) {
      expect(isEditableContextTarget({ tagName: "INPUT", type })).toBe(true);
    }
    expect(isEditableContextTarget({ tagName: "TEXTAREA" })).toBe(true);
    expect(isEditableContextTarget({ tagName: "SELECT" })).toBe(true);
    expect(
      isEditableContextTarget({
        tagName: "DIV",
        getAttribute: name => (name === "contenteditable" ? "true" : null),
      }),
    ).toBe(true);
    expect(
      isEditableContextTarget({
        tagName: "DIV",
        getAttribute: name => (name === "contenteditable" ? "" : null),
      }),
    ).toBe(true);
    expect(
      isEditableContextTarget({
        tagName: "DIV",
        getAttribute: name => (name === "contenteditable" ? "plaintext-only" : null),
      }),
    ).toBe(true);

    // Child text node inside contenteditable ancestor
    const editableParent: EditableTargetLike = {
      tagName: "DIV",
      isContentEditable: true,
      getAttribute: name => (name === "contenteditable" ? "true" : null),
    };
    const childSpan: EditableTargetLike = { tagName: "SPAN", parentElement: editableParent };
    const textNode: EditableTargetLike = { nodeType: 3, parentElement: childSpan };
    expect(isEditableContextTarget(textNode)).toBe(true);

    // Non-editable island (contenteditable="false") inside editable container
    const nonEditableIsland: EditableTargetLike = {
      tagName: "DIV",
      contentEditable: "false",
      parentElement: editableParent,
      getAttribute: name => (name === "contenteditable" ? "false" : null),
    };
    expect(isEditableContextTarget(nonEditableIsland)).toBe(false);

    // Non-text inputs, buttons, and normal clip row elements
    const nonEditableInputs = ["checkbox", "radio", "button", "submit", "reset", "range", "color", "file"];
    for (const type of nonEditableInputs) {
      expect(isEditableContextTarget({ tagName: "INPUT", type })).toBe(false);
    }
    expect(isEditableContextTarget({ tagName: "BUTTON" })).toBe(false);
    expect(isEditableContextTarget({ tagName: "DIV" })).toBe(false);
    expect(isEditableContextTarget(null)).toBe(false);
    expect(isEditableContextTarget(undefined)).toBe(false);

    // Fallback via `closest()` when parentElement is omitted
    expect(
      isEditableContextTarget({
        tagName: "SPAN",
        closest: () => ({ tagName: "TEXTAREA" }),
      }),
    ).toBe(true);
    expect(
      isEditableContextTarget({
        tagName: "SPAN",
        closest: () => ({ tagName: "INPUT", type: "checkbox" }),
      }),
    ).toBe(false);
  });
});

describe("Selection & Context Menu Target Resolution", () => {
  const visible = [
    makeClip({ id: "a" }),
    makeClip({ id: "b" }),
    makeClip({ id: "c" }),
    makeClip({ id: "d" }),
  ];

  test("right-clicking a row inside an active multiselection preserves multiselection in selection order", () => {
    const resolved = resolveContextMenuTarget({
      clickedId: "c",
      activeId: "a",
      // Out-of-order + includes non-visible ID "hidden" + duplicate "a"
      selectedIds: ["c", "hidden", "a", "d", "a"],
      visibleItems: visible,
      trigger: "pointer",
    });

    expect(resolved).not.toBeNull();
    expect(resolved?.mode).toBe("multi");
    expect(resolved?.preserveSelection).toBe(true);
    expect(resolved?.primaryItem.id).toBe("c");
    expect(resolved?.anchorItemId).toBe("c");
    expect(resolved?.items.map(i => i.id)).toEqual(["c", "a", "d"]);
  });

  test("right-clicking an unselected row (or <=1 selected) targets that single row", () => {
    const unselectedClick = resolveContextMenuTarget({
      clickedId: "b",
      activeId: "a",
      selectedIds: ["a", "c"],
      visibleItems: visible,
      trigger: "pointer",
    });
    expect(unselectedClick?.mode).toBe("single");
    expect(unselectedClick?.preserveSelection).toBe(false);
    expect(unselectedClick?.primaryItem.id).toBe("b");
    expect(unselectedClick?.items.map(i => i.id)).toEqual(["b"]);

    const singleSelectedClick = resolveContextMenuTarget({
      clickedId: "a",
      activeId: "a",
      selectedIds: ["a", "hidden-only"],
      visibleItems: visible,
      trigger: "pointer",
    });
    expect(singleSelectedClick?.mode).toBe("single");
    expect(singleSelectedClick?.preserveSelection).toBe(false);
    expect(singleSelectedClick?.primaryItem.id).toBe("a");
  });

  test("keyboard invocation targets active multiselection in selection order or falls back to active/first visible item", () => {
    const multiAnchoredToActive = resolveContextMenuTarget({
      activeId: "c",
      selectedIds: ["d", "c", "a"],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(multiAnchoredToActive?.mode).toBe("multi");
    expect(multiAnchoredToActive?.preserveSelection).toBe(true);
    expect(multiAnchoredToActive?.anchorItemId).toBe("c");
    expect(multiAnchoredToActive?.items.map(i => i.id)).toEqual(["d", "c", "a"]);

    const multiActiveOutsideSelection = resolveContextMenuTarget({
      activeId: "b",
      selectedIds: ["d", "c"],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(multiActiveOutsideSelection?.mode).toBe("multi");
    expect(multiActiveOutsideSelection?.anchorItemId).toBe("d");
    expect(multiActiveOutsideSelection?.items.map(i => i.id)).toEqual(["d", "c"]);

    const singleActive = resolveContextMenuTarget({
      activeId: "b",
      selectedIds: [],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(singleActive?.mode).toBe("single");
    expect(singleActive?.primaryItem.id).toBe("b");

    const fallbackFirst = resolveContextMenuTarget({
      activeId: "non-existent",
      selectedIds: [],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(fallbackFirst?.mode).toBe("single");
    expect(fallbackFirst?.primaryItem.id).toBe("a");

    expect(
      resolveContextMenuTarget({
        activeId: "a",
        selectedIds: [],
        visibleItems: [],
        trigger: "keyboard",
      }),
    ).toBeNull();
  });

  test("resolveFocusedClipId extracts clip IDs from data-clip-id rows, #clip- IDs, nested checkboxes, and activeElement fallback", () => {
    // 1. Direct row with [data-clip-id]
    const rowWithDataAttr: FocusedClipTargetLike = {
      getAttribute: name => (name === "data-clip-id" ? "clip-row-b" : null),
      closest: selector => (selector === "[data-clip-id]" ? rowWithDataAttr : null),
    };
    expect(resolveFocusedClipId(rowWithDataAttr)).toBe("clip-row-b");

    // 2. Nested .row-chk checkbox button inside row B ([data-clip-id])
    const checkboxInsideDataRow: FocusedClipTargetLike = {
      closest: selector => (selector === "[data-clip-id]" ? rowWithDataAttr : null),
    };
    expect(resolveFocusedClipId(checkboxInsideDataRow)).toBe("clip-row-b");

    // 3. Nested button inside row B identified only via #clip-B
    const rowWithPrefixedId: FocusedClipTargetLike = {
      id: "clip-row-b-id",
      getAttribute: name => (name === "id" ? "clip-row-b-id" : null),
      closest: selector => (selector === '[id^="clip-"]' ? rowWithPrefixedId : null),
    };
    const checkboxInsidePrefixedRow: FocusedClipTargetLike = {
      closest: selector => (selector === '[id^="clip-"]' ? rowWithPrefixedId : null),
    };
    expect(resolveFocusedClipId(checkboxInsidePrefixedRow)).toBe("row-b-id");

    // 4. DOM Text node inside a child element without `closest` (walks parentElement)
    const parentRow: FocusedClipTargetLike = {
      getAttribute: name => (name === "data-clip-id" ? "row-parent" : null),
    };
    const spanChild: FocusedClipTargetLike = { parentElement: parentRow };
    const textNode: FocusedClipTargetLike = { nodeType: 3, parentElement: spanChild };
    expect(resolveFocusedClipId(textNode)).toBe("row-parent");

    // 5. Fallback from non-clip event.target (e.g. document.body) to document.activeElement
    const nonClipBody: FocusedClipTargetLike = { closest: () => null };
    expect(resolveFocusedClipId(nonClipBody, checkboxInsideDataRow)).toBe("clip-row-b");

    // 6. Empty attribute / bare "clip-" prefix / nulls return null
    const emptyAttrs: FocusedClipTargetLike = {
      id: "clip-",
      getAttribute: name => (name === "data-clip-id" ? "   " : name === "id" ? "clip-" : null),
      closest: () => emptyAttrs,
    };
    expect(resolveFocusedClipId(emptyAttrs)).toBeNull();
    expect(resolveFocusedClipId(null, null)).toBeNull();
  });

  test("keyboard invocation with focusedId targets focused row B over active row A, and preserves multiselection when focused row is inside it", () => {
    // Active is A, no multiselection, keyboard focus is on row B (e.g. B's .row-chk) -> MUST target B, never A
    const focusedOverActive = resolveContextMenuTarget({
      focusedId: "b",
      activeId: "a",
      selectedIds: [],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(focusedOverActive?.mode).toBe("single");
    expect(focusedOverActive?.preserveSelection).toBe(false);
    expect(focusedOverActive?.primaryItem.id).toBe("b");
    expect(focusedOverActive?.anchorItemId).toBe("b");
    expect(focusedOverActive?.items.map(i => i.id)).toEqual(["b"]);

    // Focused row B is OUTSIDE active multiselection [c, a] -> targets single row B
    const focusedOutsideMulti = resolveContextMenuTarget({
      focusedId: "b",
      activeId: "a",
      selectedIds: ["c", "a"],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(focusedOutsideMulti?.mode).toBe("single");
    expect(focusedOutsideMulti?.preserveSelection).toBe(false);
    expect(focusedOutsideMulti?.primaryItem.id).toBe("b");
    expect(focusedOutsideMulti?.items.map(i => i.id)).toEqual(["b"]);

    // Focused row A is INSIDE active multiselection [b, a] -> preserves [b, a] selection order, anchored to A
    const focusedInsideMulti = resolveContextMenuTarget({
      focusedId: "a",
      activeId: "c",
      selectedIds: ["b", "a"],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(focusedInsideMulti?.mode).toBe("multi");
    expect(focusedInsideMulti?.preserveSelection).toBe(true);
    expect(focusedInsideMulti?.primaryItem.id).toBe("a");
    expect(focusedInsideMulti?.anchorItemId).toBe("a");
    expect(focusedInsideMulti?.items.map(i => i.id)).toEqual(["b", "a"]);

    // Unknown/hidden focusedId falls back to active multiselection or activeId
    const staleFocusedFallback = resolveContextMenuTarget({
      focusedId: "hidden-id",
      activeId: "c",
      selectedIds: ["b", "a"],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(staleFocusedFallback?.mode).toBe("multi");
    expect(staleFocusedFallback?.anchorItemId).toBe("b");
    expect(staleFocusedFallback?.items.map(i => i.id)).toEqual(["b", "a"]);
  });

  test("multi-selection preserves [B, A] selection order, deduplicates repeats, and excludes non-visible IDs", () => {
    // Pointer trigger: selecting B then A preserves [B, A]
    const pointerOrder = resolveContextMenuTarget({
      clickedId: "a",
      activeId: "a",
      selectedIds: ["b", "missing-1", "a", "b", "missing-2"],
      visibleItems: visible,
      trigger: "pointer",
    });
    expect(pointerOrder?.mode).toBe("multi");
    expect(pointerOrder?.items.map(i => i.id)).toEqual(["b", "a"]);

    // Keyboard trigger: selecting B then A preserves [B, A]
    const keyboardOrder = resolveContextMenuTarget({
      focusedId: "b",
      activeId: "a",
      selectedIds: ["b", "missing-1", "a", "a"],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(keyboardOrder?.mode).toBe("multi");
    expect(keyboardOrder?.items.map(i => i.id)).toEqual(["b", "a"]);

    // Duplicate single ID must NOT promote single selection to multi-selection
    const duplicateSingle = resolveContextMenuTarget({
      clickedId: "b",
      activeId: "b",
      selectedIds: ["b", "b", "hidden"],
      visibleItems: visible,
      trigger: "pointer",
    });
    expect(duplicateSingle?.mode).toBe("single");
    expect(duplicateSingle?.preserveSelection).toBe(false);
    expect(duplicateSingle?.items.map(i => i.id)).toEqual(["b"]);
  });
});

describe("Declarative Context Menu Command Sets by Clip Type & Multi-Selection", () => {
  const fullCaps: ClipContextCapabilities = {
    nativeClipboard: true,
    canAutoPaste: true,
    canToggleOtpMask: true,
    otpMasked: true,
    canImageViewer: true,
    canOcr: true,
    canKeepOffline: true,
    canOpenFile: true,
    canDownloadFile: true,
    canToggleJwtDecode: true,
    canTogglePlainDiff: true,
    canEdit: true,
    canPasteStack: true,
    canSequentialPaste: true,
    spacesEnabled: true,
    workSafe: false,
    canQuickLook: true,
    canOpenInMain: true,
    canDeliveryProof: true,
    canSelectToggle: true,
    canTeamDispatch: true,
    canClearSelection: true,
    isMac: true,
  };

  test("single plain text & pinned remove labeling", () => {
    const plain = makeClip({ primary_type: "Text", preview_text: "Design notes", is_pinned: false });
    const sections = buildClipContextMenuSections({
      mode: "single",
      items: [plain],
      primaryItem: plain,
      surface: "main",
      capabilities: fullCaps,
    });
    const ids = flattenIds(sections);
    expect(ids).toContain("copy");
    expect(ids).toContain("auto-paste");
    expect(ids).toContain("edit-text");
    expect(ids).toContain("toggle-pin");
    expect(ids).toContain("toggle-paste-stack");
    expect(ids).toContain("move-space-work");
    expect(ids).not.toContain("move-space-personal");
    expect(ids).toContain("bridge-space-once");
    expect(ids).toContain("team-dispatch");
    expect(ids).toContain("remove");
    expect(ids).not.toContain("copy-plain");
    expect(ids).not.toContain("paste-plain");

    const removeEntry = sections.flatMap(s => s.entries).find(e => e.id === "remove");
    expect(removeEntry?.label).toBe("Remove");
    expect(removeEntry?.danger).toBe(true);

    const pinned = makeClip({ is_pinned: true, space_id: "work" });
    const pinnedSections = buildClipContextMenuSections({
      mode: "single",
      items: [pinned],
      primaryItem: pinned,
      surface: "main",
      capabilities: { ...fullCaps, workSafe: true },
    });
    const pinnedEntries = pinnedSections.flatMap(s => s.entries);
    expect(pinnedEntries.find(e => e.id === "toggle-pin")?.label).toBe("Unpin");
    expect(pinnedEntries.find(e => e.id === "remove")?.label).toBe("Remove pinned…");
    // Work Safe locks Personal Space & Bridge
    expect(pinnedEntries.some(e => e.id === "move-space-personal")).toBe(false);
    expect(pinnedEntries.some(e => e.id === "bridge-space-once")).toBe(false);
  });

  test("single rich HTML clip exposes plain-text copy/paste and diff toggle", () => {
    const rich = makeClip({
      primary_type: "Html",
      preview_text: "Formatted paragraph",
      html_content: "<p><strong>Formatted</strong> paragraph</p>",
    });
    const ids = flattenIds(
      buildClipContextMenuSections({
        mode: "single",
        items: [rich],
        primaryItem: rich,
        surface: "main",
        capabilities: fullCaps,
      }),
    );
    expect(ids).toEqual(
      expect.arrayContaining([
        "copy",
        "auto-paste",
        "copy-plain",
        "paste-plain",
        "toggle-plain-diff",
        "edit-text",
      ]),
    );
  });

  test("single URL includes copy-clean-url only when tracking params exist", () => {
    const tracked = makeClip({
      primary_type: "Url",
      preview_text: "https://unisync.dev/docs?page=2&utm_source=newsletter&fbclid=xyz",
      url_title: "UniSync Docs",
    });
    const trackedEntries = buildClipContextMenuSections({
      mode: "single",
      items: [tracked],
      primaryItem: tracked,
      surface: "main",
      capabilities: fullCaps,
    }).flatMap(s => s.entries);

    expect(trackedEntries.find(e => e.id === "copy")?.label).toBe("Copy link");
    expect(trackedEntries.some(e => e.id === "open-link")).toBe(true);
    expect(trackedEntries.find(e => e.id === "copy-clean-url")?.meta?.copyValue).toBe(
      "https://unisync.dev/docs?page=2",
    );
    expect(trackedEntries.some(e => e.id === "copy-markdown-link")).toBe(true);
    expect(trackedEntries.some(e => e.id === "copy-plain")).toBe(true);

    const clean = makeClip({
      primary_type: "Url",
      preview_text: "https://unisync.dev/docs?page=2",
    });
    const cleanIds = flattenIds(
      buildClipContextMenuSections({
        mode: "single",
        items: [clean],
        primaryItem: clean,
        surface: "main",
        capabilities: fullCaps,
      }),
    );
    expect(cleanIds).toContain("open-link");
    expect(cleanIds).toContain("copy-markdown-link");
    expect(cleanIds).not.toContain("copy-clean-url");
  });

  test("single image handles OCR extraction vs copy-ocr and keep-offline", () => {
    const freshImg = makeClip({
      primary_type: "Image",
      preview_text: "",
      mime_type: "image/png",
      image_width: 1440,
      image_height: 900,
      ocr_text: null,
      kept_offline: false,
    });
    const freshEntries = buildClipContextMenuSections({
      mode: "single",
      items: [freshImg],
      primaryItem: freshImg,
      surface: "main",
      capabilities: fullCaps,
    }).flatMap(s => s.entries);

    expect(freshEntries.find(e => e.id === "copy")?.label).toBe("Copy image");
    expect(freshEntries.map(e => e.id)).toEqual(
      expect.arrayContaining(["view-image", "run-ocr", "keep-offline"]),
    );
    expect(freshEntries.some(e => e.id === "copy-ocr")).toBe(false);
    expect(freshEntries.some(e => e.id === "edit-text")).toBe(false);

    const ocrImg = makeClip({
      primary_type: "Image",
      ocr_text: "Receipt total $18.40",
      kept_offline: true,
    });
    const ocrIds = flattenIds(
      buildClipContextMenuSections({
        mode: "single",
        items: [ocrImg],
        primaryItem: ocrImg,
        surface: "main",
        capabilities: fullCaps,
      }),
    );
    expect(ocrIds).toContain("copy-ocr");
    expect(ocrIds).not.toContain("run-ocr");
    expect(ocrIds).not.toContain("keep-offline");
  });

  test("single file, color, code, JSON, JWT, and contact entity actions", () => {
    const fileClip = makeClip({
      primary_type: "File",
      file_name: "architecture.pdf",
      blob_cached_locally: false,
      kept_offline: false,
    });
    const fileEntries = buildClipContextMenuSections({
      mode: "single",
      items: [fileClip],
      primaryItem: fileClip,
      surface: "main",
      capabilities: fullCaps,
    }).flatMap(s => s.entries);
    expect(fileEntries.find(e => e.id === "copy")?.label).toBe("Copy file");
    expect(fileEntries.find(e => e.id === "open-file")?.label).toBe("Open file");
    expect(fileEntries.find(e => e.id === "download-file")?.label).toBe("Download file…");
    expect(fileEntries.some(e => e.id === "keep-offline")).toBe(true);
    expect(fileEntries.some(e => e.id === "edit-text")).toBe(false);

    const colorClip = makeClip({
      primary_type: "Color",
      preview_text: "#2FE39A",
      color_info: { r: 47, g: 227, b: 154, a: 255, hex: "#2fe39a" },
    });
    const colorEntries = buildClipContextMenuSections({
      mode: "single",
      items: [colorClip],
      primaryItem: colorClip,
      surface: "main",
      capabilities: fullCaps,
    }).flatMap(s => s.entries);
    expect(colorEntries.find(e => e.id === "copy")?.label).toBe("Copy color");
    expect(colorEntries.find(e => e.id === "copy-color-hex")?.meta?.copyValue).toBe("#2FE39A");
    expect(colorEntries.find(e => e.id === "copy-color-rgb")?.meta?.copyValue).toBe(
      "rgb(47, 227, 154)",
    );
    expect(colorEntries.find(e => e.id === "copy-color-oklch")?.meta?.copyValue).toMatch(
      /^oklch\(/,
    );

    const codeJsonClip = makeClip({
      primary_type: "Text",
      is_code_snippet: true,
      code_language: "json",
      preview_text: '{"status":"ok","count":2}',
    });
    const codeEntries = buildClipContextMenuSections({
      mode: "single",
      items: [codeJsonClip],
      primaryItem: codeJsonClip,
      surface: "main",
      capabilities: fullCaps,
    }).flatMap(s => s.entries);
    expect(codeEntries.find(e => e.id === "copy")?.label).toBe("Copy code");
    expect(codeEntries.map(e => e.id)).toEqual(
      expect.arrayContaining([
        "copy-plain",
        "paste-plain",
        "copy-json-pretty",
        "copy-json-minify",
        "copy-code-fence",
      ]),
    );

    const jwtClip = makeClip({
      primary_type: "Text",
      preview_text: makeFakeJwt(),
      detected_entities: [
        { kind: "jwt", value: makeFakeJwt(), label: "JWT", action_url: null, metadata: null },
      ],
    });
    const jwtEntries = buildClipContextMenuSections({
      mode: "single",
      items: [jwtClip],
      primaryItem: jwtClip,
      surface: "main",
      capabilities: fullCaps,
    }).flatMap(s => s.entries);
    expect(jwtEntries.map(e => e.id)).toEqual(
      expect.arrayContaining(["toggle-jwt-decode", "copy-jwt-claims"]),
    );

    const contactClip = makeClip({
      primary_type: "Text",
      preview_text: "Reach out at hello@unisync.dev, +1-415-555-0199, or 1Z999AA10123456784",
      detected_entities: [
        {
          kind: "email",
          value: "hello@unisync.dev",
          label: "hello@unisync.dev",
          action_url: "mailto:hello@unisync.dev",
          metadata: null,
        },
        {
          kind: "phone",
          value: "+1-415-555-0199",
          label: "+1-415-555-0199",
          action_url: "tel:+14155550199",
          metadata: null,
        },
        {
          kind: "tracking_number",
          value: "1Z999AA10123456784",
          label: "UPS 1Z999AA10123456784",
          action_url: "https://www.ups.com/track?tracknum=1Z999AA10123456784",
          metadata: null,
        },
      ],
    });
    const contactEntries = buildClipContextMenuSections({
      mode: "single",
      items: [contactClip],
      primaryItem: contactClip,
      surface: "main",
      capabilities: fullCaps,
    }).flatMap(s => s.entries);
    const entityActions = contactEntries.filter(e => e.id === "open-entity-action");
    expect(entityActions).toHaveLength(3);

    const emailAction = entityActions.find(e => e.meta?.entityKind === "email");
    expect(emailAction?.label).toBe("Compose email");
    expect(emailAction?.label).not.toContain("hello@unisync.dev");
    expect(emailAction?.meta?.actionUrl).toBe("mailto:hello@unisync.dev");

    const phoneAction = entityActions.find(e => e.meta?.entityKind === "phone");
    expect(phoneAction?.label).toBe("Call phone number");
    expect(phoneAction?.label).not.toContain("555-0199");
    expect(phoneAction?.meta?.actionUrl).toBe("tel:+14155550199");

    const trackingAction = entityActions.find(e => e.meta?.entityKind === "tracking_number");
    expect(trackingAction?.label).toBe("Track package");
    expect(trackingAction?.label).not.toContain("1Z999AA10123456784");
    expect(trackingAction?.meta?.actionUrl).toBe(
      "https://www.ups.com/track?tracknum=1Z999AA10123456784",
    );
  });

  test("overlay surfaces (quick-shelf / copied-stack) never emit main-only actions", () => {
    const mainOnlyIds = [
      "edit-text",
      "delivery-proof",
      "toggle-otp-mask",
      "toggle-jwt-decode",
      "toggle-plain-diff",
      "view-image",
      "run-ocr",
    ] as const;

    const overlayCaps: ClipContextCapabilities = {
      nativeClipboard: true,
      canAutoPaste: true,
      canKeepOffline: true,
      canOpenFile: true,
      canDownloadFile: true,
      canPasteStack: true,
      canSequentialPaste: true,
      spacesEnabled: true,
      workSafe: false,
      canQuickLook: true,
      canOpenInMain: true,
      canSelectToggle: true,
      canTeamDispatch: true,
      canClearSelection: true,
      isMac: true,
    };

    const probeClips = [
      makeClip({ primary_type: "Text", preview_text: "Quick note" }),
      makeClip({
        primary_type: "Html",
        preview_text: "Formatted",
        html_content: "<b>Formatted</b>",
      }),
      makeClip({ primary_type: "Image", ocr_text: null, kept_offline: false }),
      makeClip({
        primary_type: "Text",
        preview_text: makeFakeJwt(),
        detected_entities: [
          { kind: "jwt", value: makeFakeJwt(), label: "JWT", action_url: null, metadata: null },
        ],
      }),
      makeClip({
        preview_text: "482913",
        otp_info: {
          code: "482913",
          normalized_code: "482913",
          service_name: "GitHub",
          channel: "sms",
          confidence: 0.99,
        },
        expires_at_ms: Date.now() + 240_000,
      }),
    ];

    for (const surface of ["quick-shelf", "copied-stack"] as const) {
      for (const clip of probeClips) {
        const ids = flattenIds(
          buildClipContextMenuSections({
            mode: "single",
            items: [clip],
            primaryItem: clip,
            surface,
            capabilities: overlayCaps,
          }),
        );
        for (const forbidden of mainOnlyIds) {
          expect(ids).not.toContain(forbidden);
        }
      }
    }
  });

  test("single OTP clip exposes dedicated ephemeral OTP actions only", () => {
    const otpClip = makeClip({
      preview_text: "482913",
      otp_info: {
        code: "482913",
        normalized_code: "482913",
        service_name: "GitHub",
        channel: "sms",
        confidence: 0.99,
      },
      expires_at_ms: Date.now() + 240_000,
    });

    const maskedSections = buildClipContextMenuSections({
      mode: "single",
      items: [otpClip],
      primaryItem: otpClip,
      surface: "main",
      capabilities: { ...fullCaps, nativeClipboard: true, canToggleOtpMask: true, otpMasked: true },
    });
    const maskedEntries = maskedSections.flatMap(s => s.entries);
    expect(maskedEntries.map(e => e.id)).toEqual([
      "paste-otp",
      "copy-otp",
      "toggle-otp-mask",
      "burn-otp",
      "dismiss-otp",
      "dismiss-otp-suppress",
    ]);
    expect(maskedEntries.find(e => e.id === "toggle-otp-mask")?.label).toBe("Reveal code");
    expect(maskedEntries.find(e => e.id === "burn-otp")?.danger).toBe(true);
    // Never exposes Edit, Paste Stack, Pin, or Team Dispatch
    expect(maskedEntries.some(e => e.id === "edit-text")).toBe(false);
    expect(maskedEntries.some(e => e.id === "toggle-paste-stack")).toBe(false);
    expect(maskedEntries.some(e => e.id === "team-dispatch")).toBe(false);
    expect(maskedEntries.some(e => e.id === "toggle-pin")).toBe(false);

    const unmaskedNoNative = buildClipContextMenuSections({
      mode: "single",
      items: [otpClip],
      primaryItem: otpClip,
      surface: "main",
      capabilities: { ...fullCaps, nativeClipboard: false, canToggleOtpMask: true, otpMasked: false },
    }).flatMap(s => s.entries);
    expect(unmaskedNoNative.some(e => e.id === "paste-otp")).toBe(false);
    expect(unmaskedNoNative.find(e => e.id === "toggle-otp-mask")?.label).toBe("Mask code");
  });

  test("multi-selection uses uniform pin/unpin, workSafe space guards, stack, team, and batch remove", () => {
    const mixed = [
      makeClip({ id: "1", is_pinned: true, space_id: "personal" }),
      makeClip({ id: "2", is_pinned: false, space_id: "work" }),
      makeClip({ id: "3", is_pinned: false, space_id: "personal" }),
    ];
    const mixedEntries = buildClipContextMenuSections({
      mode: "multi",
      items: mixed,
      primaryItem: mixed[0],
      surface: "main",
      capabilities: fullCaps,
    }).flatMap(s => s.entries);

    expect(mixedEntries.map(e => e.id)).toEqual([
      "load-paste-stack",
      "paste-sequential",
      "batch-pin",
      "batch-move-work",
      "batch-move-personal",
      "batch-team-dispatch",
      "clear-selection",
      "batch-remove",
    ]);
    expect(mixedEntries.find(e => e.id === "batch-pin")?.label).toBe("Pin 3 clips");
    expect(mixedEntries.find(e => e.id === "batch-remove")?.label).toBe("Remove 3 clips…");
    expect(mixedEntries.find(e => e.id === "batch-remove")?.danger).toBe(true);

    // All pinned + all already in Work Space + Work Safe ON
    const allPinnedWork = [
      makeClip({ id: "w1", is_pinned: true, space_id: "work" }),
      makeClip({ id: "w2", is_pinned: true, space_id: "work" }),
    ];
    const workSafeEntries = buildClipContextMenuSections({
      mode: "multi",
      items: allPinnedWork,
      primaryItem: allPinnedWork[0],
      surface: "quick-shelf",
      capabilities: {
        ...fullCaps,
        canAutoPaste: false,
        workSafe: true,
      },
    }).flatMap(s => s.entries);

    expect(workSafeEntries.find(e => e.id === "batch-unpin")?.label).toBe("Unpin 2 clips");
    expect(workSafeEntries.some(e => e.id === "batch-pin")).toBe(false);
    expect(workSafeEntries.some(e => e.id === "batch-move-work")).toBe(false);
    expect(workSafeEntries.some(e => e.id === "batch-move-personal")).toBe(false);
    // paste-sequential requires canAutoPaste
    expect(workSafeEntries.some(e => e.id === "paste-sequential")).toBe(false);
  });

  test("Team Inbox context menu builds copy, save, optional sensitive reveal, and dismiss", () => {
    const sensitiveItem = makeTeamItem({ marked_sensitive: true, promoted_paste_id: null });
    const hiddenEntries = buildTeamInboxContextMenuSections(sensitiveItem, { revealed: false }).flatMap(
      s => s.entries,
    );
    expect(hiddenEntries.map(e => e.id)).toEqual([
      "team-copy",
      "team-save",
      "team-toggle-reveal",
      "team-dismiss",
    ]);
    expect(hiddenEntries.find(e => e.id === "team-toggle-reveal")?.label).toBe(
      "Reveal sensitive preview",
    );
    expect(hiddenEntries.find(e => e.id === "team-save")?.disabled).toBe(false);
    expect(hiddenEntries.find(e => e.id === "team-dismiss")?.danger).toBe(true);

    const revealedEntries = buildTeamInboxContextMenuSections(sensitiveItem, { revealed: true }).flatMap(
      s => s.entries,
    );
    expect(revealedEntries.find(e => e.id === "team-toggle-reveal")?.label).toBe(
      "Hide sensitive preview",
    );

    const savedNormal = makeTeamItem({ marked_sensitive: false, promoted_paste_id: "paste-99" });
    const savedEntries = buildTeamInboxContextMenuSections(savedNormal, { revealed: true }).flatMap(
      s => s.entries,
    );
    expect(savedEntries.map(e => e.id)).toEqual(["team-copy", "team-save", "team-dismiss"]);
    expect(savedEntries.find(e => e.id === "team-save")?.disabled).toBe(true);
  });

  test("Team Inbox context menu honestly handles Image, File, and 160-char preview payloads", () => {
    // 1. Image item: MUST omit `team-copy` (even when backend fallback preview_text is "Image item")
    const teamImage = makeTeamItem({
      primary_type: "Image",
      preview_text: "Image item",
      image_width: 1280,
      image_height: 720,
      promoted_paste_id: null,
    });
    const imageEntries = buildTeamInboxContextMenuSections(teamImage, { revealed: true }).flatMap(
      s => s.entries,
    );
    expect(imageEntries.some(e => e.id === "team-copy")).toBe(false);
    expect(imageEntries.map(e => e.id)).toEqual(["team-save", "team-dismiss"]);
    expect(imageEntries.find(e => e.id === "team-save")?.label).toBe("Save to My Clips");

    // 2. File item with non-empty file_name: labels "Copy file name" with trimmed file_name payload
    const teamFile = makeTeamItem({
      primary_type: "File",
      preview_text: "File item",
      file_name: "  quarterly-roadmap.pdf  ",
    });
    const fileEntries = buildTeamInboxContextMenuSections(teamFile, { revealed: true }).flatMap(
      s => s.entries,
    );
    const fileCopy = fileEntries.find(e => e.id === "team-copy");
    expect(fileCopy?.label).toBe("Copy file name");
    expect(fileCopy?.meta?.copyValue).toBe("quarterly-roadmap.pdf");

    // 3. File item with empty/missing file_name: omits `team-copy`
    const teamUnnamedFile = makeTeamItem({
      primary_type: "File",
      preview_text: "File item",
      file_name: "   ",
    });
    const unnamedFileEntries = buildTeamInboxContextMenuSections(teamUnnamedFile, {
      revealed: true,
    }).flatMap(s => s.entries);
    expect(unnamedFileEntries.some(e => e.id === "team-copy")).toBe(false);
    expect(unnamedFileEntries.map(e => e.id)).toEqual(["team-save", "team-dismiss"]);

    // 4. Truncated 160-char Text item: labels "Copy preview" with preview_text payload
    const truncatedText = "A".repeat(160);
    const teamLongText = makeTeamItem({
      primary_type: "Text",
      preview_text: truncatedText,
      total_size_bytes: 4096,
    });
    const textEntries = buildTeamInboxContextMenuSections(teamLongText, { revealed: true }).flatMap(
      s => s.entries,
    );
    const textCopy = textEntries.find(e => e.id === "team-copy");
    expect(textCopy?.label).toBe("Copy preview");
    expect(textCopy?.meta?.copyValue).toBe(truncatedText);

    // 5. Truncated 160-char URL item: labels "Copy link preview" (never misrepresenting as full URL)
    const truncatedUrl = `https://unisync.dev/releases/${"segment-".repeat(20)}`.slice(0, 160);
    const teamLongUrl = makeTeamItem({
      primary_type: "Url",
      preview_text: truncatedUrl,
      total_size_bytes: 280,
    });
    const urlEntries = buildTeamInboxContextMenuSections(teamLongUrl, { revealed: true }).flatMap(
      s => s.entries,
    );
    const urlCopy = urlEntries.find(e => e.id === "team-copy");
    expect(urlCopy?.label).toBe("Copy link preview");
    expect(urlCopy?.meta?.copyValue).toBe(truncatedUrl);

    // 6. Empty/whitespace preview_text on Text/Url omits `team-copy`
    const emptyText = makeTeamItem({ primary_type: "Text", preview_text: "   \n  " });
    expect(
      buildTeamInboxContextMenuSections(emptyText, { revealed: true })
        .flatMap(s => s.entries)
        .some(e => e.id === "team-copy"),
    ).toBe(false);
  });
});

describe("Privacy, Shield Redaction & Header Sanitization", () => {
  test("redacts OTP codes, API keys, JWTs, passwords, sensitive filenames, and secret OCR text", () => {
    const otpClip = makeClip({
      preview_text: "482913",
      otp_info: {
        code: "482913",
        normalized_code: "482913",
        service_name: "GitHub",
        channel: "sms",
        confidence: 0.99,
      },
      expires_at_ms: Date.now() + 180_000,
    });
    expect(isClipSensitiveForContextMenu(otpClip)).toBe(true);
    const otpHeader = getSafeContextMenuHeader([otpClip]);
    expect(otpHeader.sensitive).toBe(true);
    expect(otpHeader.title).toContain("••• •••");
    expect(otpHeader.title).not.toContain("482913");
    expect(otpHeader.subtitle).not.toContain("482913");

    const stripeSecret = ["sk", "live", "51N9xAbCdEfGhIjKlMnOpQrSt"].join("_");
    const secretClip = makeClip({ preview_text: stripeSecret });
    expect(isClipSensitiveForContextMenu(secretClip)).toBe(true);
    const secretHeader = getSafeContextMenuHeader([secretClip]);
    expect(secretHeader.sensitive).toBe(true);
    expect(secretHeader.title).not.toContain("sk_live");
    expect(secretHeader.title).not.toContain("51N9x");

    const jwtRaw = makeFakeJwt();
    const jwtClip = makeClip({ preview_text: jwtRaw });
    expect(isClipSensitiveForContextMenu(jwtClip)).toBe(true);
    const jwtHeader = getSafeContextMenuHeader([jwtClip]);
    expect(jwtHeader.sensitive).toBe(true);
    expect(jwtHeader.title).not.toContain("eyJ");
    expect(jwtHeader.title).not.toContain("user_secret_42");

    const vaultClip = makeClip({
      preview_text: "MyVaultP@ssw0rd!99",
      source_app_name: "1Password",
      source_app_id: "com.1password.1password",
    });
    expect(isClipSensitiveForContextMenu(vaultClip)).toBe(true);
    const vaultHeader = getSafeContextMenuHeader([vaultClip]);
    expect(vaultHeader.title).not.toContain("MyVault");

    const envFileClip = makeClip({
      primary_type: "File",
      file_name: ".env.production",
      preview_text: ".env.production",
    });
    expect(isClipSensitiveForContextMenu(envFileClip)).toBe(true);
    const envHeader = getSafeContextMenuHeader([envFileClip]);
    expect(envHeader.title).not.toContain(".env.production");

    const awsKey = ["AKIA", "IOSFODNN7EXAMPLE"].join("");
    const ocrSecretImg = makeClip({
      primary_type: "Image",
      preview_text: "",
      ocr_text: `AWS_ACCESS_KEY_ID=${awsKey}`,
    });
    expect(isClipSensitiveForContextMenu(ocrSecretImg)).toBe(true);
    const ocrHeader = getSafeContextMenuHeader([ocrSecretImg]);
    expect(ocrHeader.title).not.toContain("AKIA");
    expect(ocrHeader.subtitle).not.toContain("AKIA");

    // Contact actions are also suppressed on sensitive clips
    const sensitiveWithEmail = makeClip({
      preview_text: `${stripeSecret} contact secops@corp.test`,
      detected_entities: [
        {
          kind: "email",
          value: "secops@corp.test",
          label: "secops@corp.test",
          action_url: "mailto:secops@corp.test",
          metadata: null,
        },
      ],
    });
    const sensitiveActionIds = flattenIds(
      buildClipContextMenuSections({
        mode: "single",
        items: [sensitiveWithEmail],
        primaryItem: sensitiveWithEmail,
        surface: "main",
        capabilities: { canEdit: true },
      }),
    );
    expect(sensitiveActionIds).not.toContain("open-entity-action");
  });

  test("strips URL userinfo, query tokens, and hashes to hostname only", () => {
    const tokenUrl = makeClip({
      primary_type: "Url",
      preview_text: "https://alice:hunter2@auth.example.com/callback?token=secret_tok_999&utm_source=x#access_token=abc",
      url_title: "https://auth.example.com?token=secret_tok_999",
    });
    const header = getSafeContextMenuHeader([tokenUrl]);
    expect(header.title).toBe("auth.example.com");
    expect(header.title).not.toContain("alice");
    expect(header.title).not.toContain("hunter2");
    expect(header.title).not.toContain("secret_tok_999");
    expect(header.title).not.toContain("access_token");

    // Plain text containing an embedded URL is also sanitized
    const textWithUrl = makeClip({
      primary_type: "Text",
      preview_text: "Invite https://bob:pw@app.unisync.dev/join?code=secret123#frag",
    });
    const textHeader = getSafeContextMenuHeader([textWithUrl]);
    expect(textHeader.title).toBe("Invite app.unisync.dev");
    expect(textHeader.title).not.toContain("secret123");
    expect(textHeader.title).not.toContain("bob");
  });

  test("masks unrevealed sensitive Team Inbox items and never leaks raw OCR", () => {
    const teamSensitive = makeTeamItem({
      marked_sensitive: true,
      preview_text: "TOP_SECRET_DEPLOY_KEY_999",
      file_name: "prod-credentials.json",
    });
    const hiddenHeader = getSafeTeamContextMenuHeader(teamSensitive, false);
    expect(hiddenHeader.sensitive).toBe(true);
    expect(hiddenHeader.title).toBe("Shielded team clip");
    expect(hiddenHeader.title).not.toContain("TOP_SECRET");
    expect(hiddenHeader.subtitle).not.toContain("TOP_SECRET");

    const teamImg = makeTeamItem({
      primary_type: "Image",
      image_width: 800,
      image_height: 600,
      ocr_text: "Private receipt number 8839201",
    });
    const imgHeader = getSafeTeamContextMenuHeader(teamImg, true);
    expect(imgHeader.title).toBe("Shared image · 800 × 600");
    expect(imgHeader.title).not.toContain("8839201");

    // Team Inbox URL strips userinfo, query tokens, and hashes even when revealed
    const teamUrl = makeTeamItem({
      primary_type: "Url",
      marked_sensitive: true,
      preview_text:
        "https://alice:hunter2@team.example.com/invite?token=tok_team_secret#session=xyz",
    });
    const teamUrlHeader = getSafeTeamContextMenuHeader(teamUrl, true);
    expect(teamUrlHeader.title).toBe("team.example.com");
    expect(teamUrlHeader.sensitive).toBe(true);
    expect(teamUrlHeader.shieldLabel).toBe("Sensitive");
    expect(teamUrlHeader.title).not.toContain("alice");
    expect(teamUrlHeader.title).not.toContain("hunter2");
    expect(teamUrlHeader.title).not.toContain("tok_team_secret");
    expect(teamUrlHeader.title).not.toContain("session=xyz");
  });

  test("multi-selection header summarizes shielded OTP and secret clips without leaking raw values", () => {
    const stripeSecret = ["sk", "live", "51N9xAbCdEfGhIjKlMnOpQrSt"].join("_");
    const mixedSelection = [
      makeClip({
        id: "m-otp",
        preview_text: "482913",
        otp_info: {
          code: "482913",
          normalized_code: "482913",
          service_name: "GitHub",
          channel: "sms",
          confidence: 0.99,
        },
        expires_at_ms: Date.now() + 180_000,
      }),
      makeClip({
        id: "m-secret",
        preview_text: stripeSecret,
        is_pinned: true,
      }),
      makeClip({
        id: "m-normal",
        preview_text: "Meeting notes",
      }),
    ];

    const multiHeader = getSafeContextMenuHeader(mixedSelection);
    expect(multiHeader.title).toBe("3 clips selected");
    expect(multiHeader.subtitle).toBe("1 pinned");
    expect(multiHeader.sensitive).toBe(true);
    expect(multiHeader.shieldLabel).toBe("2 shielded");
    const serialized = `${multiHeader.title} ${multiHeader.subtitle ?? ""} ${multiHeader.shieldLabel ?? ""}`;
    expect(serialized).not.toContain("482913");
    expect(serialized).not.toContain("sk_live");
    expect(serialized).not.toContain("51N9x");
  });
});

describe("Viewport Edge Placement & Keyboard Navigation Math", () => {
  test("computes bottom-right, flip-left, flip-up, corner-flip, rect anchor, and compact overlay clamping", () => {
    // 1. Comfortable bottom-right placement
    const standard = computeContextMenuPosition({
      anchor: anchorFromPointer(120, 140),
      menu: { width: 220, height: 240 },
      viewport: { width: 1040, height: 720 },
    });
    expect(standard).toEqual({
      left: 120,
      top: 140,
      maxHeight: 704,
      placementX: "right",
      placementY: "bottom",
    });

    // 2. Flip left near right edge
    const flipLeft = computeContextMenuPosition({
      anchor: anchorFromPointer(960, 120),
      menu: { width: 220, height: 200 },
      viewport: { width: 1040, height: 720 },
    });
    expect(flipLeft.placementX).toBe("left");
    expect(flipLeft.placementY).toBe("bottom");
    expect(flipLeft.left).toBe(740);
    expect(flipLeft.left + 220).toBeLessThanOrEqual(1032);

    // 3. Flip up near bottom edge
    const flipUp = computeContextMenuPosition({
      anchor: anchorFromPointer(120, 660),
      menu: { width: 220, height: 240 },
      viewport: { width: 1040, height: 720 },
    });
    expect(flipUp.placementX).toBe("right");
    expect(flipUp.placementY).toBe("top");
    expect(flipUp.top).toBe(420);

    // 4. Flip both near bottom-right corner
    const flipBoth = computeContextMenuPosition({
      anchor: anchorFromPointer(1010, 690),
      menu: { width: 220, height: 240 },
      viewport: { width: 1040, height: 720 },
    });
    expect(flipBoth.placementX).toBe("left");
    expect(flipBoth.placementY).toBe("top");
    expect(flipBoth.left).toBe(790);
    expect(flipBoth.top).toBe(450);

    // 5. Rect anchor (keyboard Shift+F10) on bottom row flips above the row
    const rectFlip = computeContextMenuPosition({
      anchor: anchorFromElementRect({ left: 14, top: 368, right: 318, bottom: 406 }),
      menu: { width: 220, height: 260 },
      viewport: { width: 332, height: 426 },
      padding: 8,
      gap: 4,
    });
    expect(rectFlip.placementY).toBe("top");
    expect(rectFlip.top).toBe(104);
    expect(rectFlip.left).toBe(14);
    expect(rectFlip.maxHeight).toBe(410);

    // 6. Tight CopiedStack overlay (332x426) clamping
    const stackClamp = computeContextMenuPosition({
      anchor: anchorFromPointer(290, 390),
      menu: { width: 224, height: 300 },
      viewport: { width: 332, height: 426 },
    });
    expect(stackClamp.left).toBeGreaterThanOrEqual(8);
    expect(stackClamp.left + 224).toBeLessThanOrEqual(324);
    expect(stackClamp.top).toBeGreaterThanOrEqual(8);
    expect(stackClamp.top + 300).toBeLessThanOrEqual(418);
    expect(stackClamp.maxHeight).toBe(410);

    // 7. Tight QuickShelf overlay (960x260) clamps tall menu safely with maxHeight
    const shelfClamp = computeContextMenuPosition({
      anchor: anchorFromPointer(860, 140),
      menu: { width: 228, height: 380 },
      viewport: { width: 960, height: 260 },
    });
    expect(shelfClamp.maxHeight).toBe(244);
    expect(shelfClamp.top).toBe(8);
    expect(shelfClamp.left).toBeGreaterThanOrEqual(8);
    expect(shelfClamp.left + 228).toBeLessThanOrEqual(952);

    // 8. Top-left viewport padding clamp for pointer near (0, 0)
    const topLeftClamp = computeContextMenuPosition({
      anchor: anchorFromPointer(2, 2),
      menu: { width: 220, height: 200 },
      viewport: { width: 1040, height: 720 },
    });
    expect(topLeftClamp.left).toBe(8);
    expect(topLeftClamp.top).toBe(8);
    expect(topLeftClamp.placementX).toBe("right");
    expect(topLeftClamp.placementY).toBe("bottom");

    // 9. Right-edge rect anchor on 268px QuickShelf (maxHeight === 252)
    const shelfRightRect = computeContextMenuPosition({
      anchor: anchorFromElementRect({ left: 790, top: 44, right: 948, bottom: 208 }),
      menu: { width: 228, height: 320 },
      viewport: { width: 960, height: 268 },
    });
    expect(shelfRightRect.maxHeight).toBe(252);
    expect(shelfRightRect.placementX).toBe("left");
    expect(shelfRightRect.left).toBe(720);
    expect(shelfRightRect.left + 228).toBeLessThanOrEqual(952);
    expect(shelfRightRect.top).toBe(8);
    expect(shelfRightRect.top + shelfRightRect.maxHeight).toBeLessThanOrEqual(260);
  });

  test("findNextEnabledMenuIndex wraps at ends and skips disabled entries", () => {
    const entries = [
      { disabled: true },
      { disabled: false },
      { disabled: true },
      { disabled: true },
      { disabled: false },
      { disabled: true },
    ];
    expect(findNextEnabledMenuIndex(entries, -1, "first")).toBe(1);
    expect(findNextEnabledMenuIndex(entries, -1, "last")).toBe(4);
    expect(findNextEnabledMenuIndex(entries, -1, "next")).toBe(1);
    expect(findNextEnabledMenuIndex(entries, -1, "prev")).toBe(4);
    expect(findNextEnabledMenuIndex(entries, 1, "next")).toBe(4);
    expect(findNextEnabledMenuIndex(entries, 4, "next")).toBe(1);
    expect(findNextEnabledMenuIndex(entries, 4, "prev")).toBe(1);
    expect(findNextEnabledMenuIndex(entries, 1, "prev")).toBe(4);

    expect(findNextEnabledMenuIndex([{ disabled: true }, { disabled: true }], 0, "next")).toBe(-1);
    expect(findNextEnabledMenuIndex([], 0, "first")).toBe(-1);
  });

  test("computeScrollTopForItem scrolls off-screen menu items into view in a constrained 256px Quick Shelf viewport", () => {
    // Simulated 13-item URL menu inside a 256px Quick Shelf (240px menu maxHeight):
    // header (46px) + 13 rows (30px each, indices 0..12, with 3 section separators of 9px)
    const containerClientHeight = 240;
    const itemOffsetHeight = 30;
    const padding = 4;
    const firstItemTop = 51; // Copy link (below 46px header + 5px menu padding)
    const removeItemTop = 438; // 13th item ("Remove") well below 240px fold

    // 1. Top item already visible at scrollTop = 0 -> no jump
    expect(
      computeScrollTopForItem({
        containerScrollTop: 0,
        containerClientHeight,
        itemOffsetTop: firstItemTop,
        itemOffsetHeight,
        padding,
      }),
    ).toBe(0);

    // 2. Pressing `End` focuses `Remove` (bottom = 468 > 236) -> minimal scroll to align bottom edge
    const afterEnd = computeScrollTopForItem({
      containerScrollTop: 0,
      containerClientHeight,
      itemOffsetTop: removeItemTop,
      itemOffsetHeight,
      padding,
    });
    expect(afterEnd).toBe(removeItemTop + itemOffsetHeight + padding - containerClientHeight);
    expect(afterEnd).toBe(232);
    // Verify `Remove` is now fully inside [afterEnd + padding, afterEnd + containerClientHeight - padding]
    expect(removeItemTop).toBeGreaterThanOrEqual(afterEnd + padding);
    expect(removeItemTop + itemOffsetHeight).toBeLessThanOrEqual(
      afterEnd + containerClientHeight - padding,
    );

    // 3. Focusing an already-visible item near the bottom does not jump scrollTop
    expect(
      computeScrollTopForItem({
        containerScrollTop: afterEnd,
        containerClientHeight,
        itemOffsetTop: 348,
        itemOffsetHeight,
        padding,
      }),
    ).toBe(afterEnd);

    // 4. Pressing `Home` focuses top item above viewport -> minimal scroll up to align top edge
    const afterHome = computeScrollTopForItem({
      containerScrollTop: afterEnd,
      containerClientHeight,
      itemOffsetTop: firstItemTop,
      itemOffsetHeight,
      padding,
    });
    expect(afterHome).toBe(firstItemTop - padding);
    expect(afterHome).toBe(47);

    // 5. Partially clipped item below viewport scrolls only the clipped overflow distance
    expect(
      computeScrollTopForItem({
        containerScrollTop: 0,
        containerClientHeight: 240,
        itemOffsetTop: 225,
        itemOffsetHeight: 30,
      }),
    ).toBe(15);

    // 6. Partially clipped item above viewport scrolls up only the clipped distance
    expect(
      computeScrollTopForItem({
        containerScrollTop: 100,
        containerClientHeight: 240,
        itemOffsetTop: 88,
        itemOffsetHeight: 30,
      }),
    ).toBe(88);

    // 7. Edge cases: zero viewport height keeps scrollTop; top clamp prevents negative values; tall item aligns top
    expect(
      computeScrollTopForItem({
        containerScrollTop: 40,
        containerClientHeight: 0,
        itemOffsetTop: 200,
        itemOffsetHeight: 30,
      }),
    ).toBe(40);
    expect(
      computeScrollTopForItem({
        containerScrollTop: 20,
        containerClientHeight: 240,
        itemOffsetTop: 2,
        itemOffsetHeight: 30,
        padding: 5,
      }),
    ).toBe(0);
    expect(
      computeScrollTopForItem({
        containerScrollTop: 0,
        containerClientHeight: 24,
        itemOffsetTop: 60,
        itemOffsetHeight: 40,
      }),
    ).toBe(60);
  });
});

describe("ClipContextMenu SSR Smoke & Privacy Rendering", () => {
  const noop = () => {};

  test("renders single clip menu with accessible roles, classes, and Solar icons", () => {
    const clip = makeClip({ primary_type: "Text", preview_text: "Release checklist" });
    const sections = buildClipContextMenuSections({
      mode: "single",
      items: [clip],
      primaryItem: clip,
      surface: "main",
      capabilities: { canAutoPaste: true, canEdit: true, canPasteStack: true, isMac: true },
    });
    const html = renderToStaticMarkup(
      React.createElement(ClipContextMenu, {
        open: true,
        anchor: anchorFromPointer(100, 120),
        sections,
        header: getSafeContextMenuHeader([clip]),
        onSelect: noop,
        onClose: noop,
      }),
    );

    expect(html).toContain('role="menu"');
    expect(html).toContain('role="menuitem"');
    expect(html).toContain("clip-ctx-menu");
    expect(html).toContain("clip-ctx-header-title");
    expect(html).toContain("Release checklist");
    expect(html).toContain('data-action-id="copy"');
    expect(html).toContain('data-action-id="remove"');
    expect(html).toContain("is-danger");
    expect(html).toContain("aether-icon");
  });

  test("renders multi-selection menu cleanly with batch count and actions", () => {
    const items = [
      makeClip({ id: "1", is_pinned: false }),
      makeClip({ id: "2", is_pinned: false }),
      makeClip({ id: "3", is_pinned: false }),
    ];
    const sections = buildClipContextMenuSections({
      mode: "multi",
      items,
      primaryItem: items[0],
      surface: "main",
      capabilities: { canPasteStack: true, canTeamDispatch: true, canClearSelection: true },
    });
    const html = renderToStaticMarkup(
      React.createElement(ClipContextMenu, {
        open: true,
        anchor: anchorFromElementRect({ left: 12, top: 80, right: 300, bottom: 130 }),
        sections,
        header: getSafeContextMenuHeader(items),
        onSelect: noop,
        onClose: noop,
      }),
    );

    expect(html).toContain("3 clips selected");
    expect(html).toContain("Pin 3 clips");
    expect(html).toContain("Remove 3 clips…");
    expect(html).toContain('data-active="true"');
  });

  test("renders OTP and shielded clips without leaking raw code, secret, or filename", () => {
    const otp = makeClip({
      preview_text: "482913",
      otp_info: {
        code: "482913",
        normalized_code: "482913",
        service_name: "Linear",
        channel: "sms",
        confidence: 0.99,
      },
      expires_at_ms: Date.now() + 180_000,
    });
    const otpHtml = renderToStaticMarkup(
      React.createElement(ClipContextMenu, {
        open: true,
        anchor: anchorFromPointer(160, 160),
        sections: buildClipContextMenuSections({
          mode: "single",
          items: [otp],
          primaryItem: otp,
          surface: "main",
          capabilities: { nativeClipboard: true, canToggleOtpMask: true, otpMasked: true },
        }),
        header: getSafeContextMenuHeader([otp]),
        onSelect: noop,
        onClose: noop,
      }),
    );
    expect(otpHtml).toContain("is-shielded");
    expect(otpHtml).toContain("clip-ctx-shield-badge");
    expect(otpHtml).toContain("••• •••");
    expect(otpHtml).not.toContain("482913");

    const jwtRaw = makeFakeJwt();
    const jwtClip = makeClip({ preview_text: jwtRaw });
    const jwtHtml = renderToStaticMarkup(
      React.createElement(ClipContextMenu, {
        open: true,
        anchor: anchorFromPointer(160, 160),
        sections: buildClipContextMenuSections({
          mode: "single",
          items: [jwtClip],
          primaryItem: jwtClip,
          surface: "main",
          capabilities: { canToggleJwtDecode: true },
        }),
        header: getSafeContextMenuHeader([jwtClip]),
        onSelect: noop,
        onClose: noop,
      }),
    );
    expect(jwtHtml).toContain("is-shielded");
    expect(jwtHtml).toContain("Protected token");
    expect(jwtHtml).not.toContain("eyJ");
    expect(jwtHtml).not.toContain("user_secret_42");
    expect(jwtHtml).not.toContain("signaturepayload987654321");
  });

  test("suppresses rendering completely when privacyVeil is true or open is false", () => {
    const clip = makeClip({ preview_text: "Hidden under veil" });
    const sections = buildClipContextMenuSections({
      mode: "single",
      items: [clip],
      primaryItem: clip,
      surface: "main",
      capabilities: {},
    });

    const veiledHtml = renderToStaticMarkup(
      React.createElement(ClipContextMenu, {
        open: true,
        privacyVeil: true,
        anchor: anchorFromPointer(80, 80),
        sections,
        header: getSafeContextMenuHeader([clip]),
        onSelect: noop,
        onClose: noop,
      }),
    );
    expect(veiledHtml).toBe("");

    const closedHtml = renderToStaticMarkup(
      React.createElement(ClipContextMenu, {
        open: false,
        anchor: anchorFromPointer(80, 80),
        sections,
        header: getSafeContextMenuHeader([clip]),
        onSelect: noop,
        onClose: noop,
      }),
    );
    expect(closedHtml).toBe("");
  });
});

function makeMockStorage(): PendingRemovalStorage & { dump: () => Record<string, string> } {
  const map = new Map<string, string>();
  return {
    getItem: key => map.get(key) ?? null,
    setItem: (key, value) => {
      map.set(key, value);
    },
    dump: () => Object.fromEntries(map.entries()),
  };
}

function makeFakeTimerScheduler() {
  let nextHandle = 1;
  const scheduled = new Map<number, { fn: () => void; ms: number }>();
  const cleared: number[] = [];

  return {
    scheduled,
    cleared,
    setTimer: (fn: () => void, ms: number): ReturnType<typeof setTimeout> => {
      const id = nextHandle++;
      scheduled.set(id, { fn, ms });
      return id as unknown as ReturnType<typeof setTimeout>;
    },
    clearTimer: (handle: ReturnType<typeof setTimeout>) => {
      const id = handle as unknown as number;
      if (scheduled.delete(id)) {
        cleared.push(id);
      }
    },
    fireNext: () => {
      const first = scheduled.entries().next().value;
      if (!first) return false;
      const [id, entry] = first;
      scheduled.delete(id);
      entry.fn();
      return true;
    },
  };
}

describe("Shared Pending Removal Safeguard, Privacy Redaction, Team Copy & Focus Reconciliation", () => {
  test("Defect #1: createPendingRemovalController delays 6 removals for 60s, retains all 6 batches across storage rehydration, and cancels uncommitted timers cleanly on Undo", async () => {
    const storage = makeMockStorage();
    const timers = makeFakeTimerScheduler();
    let nowMs = 1_000_000;
    const deleteCalls: { id: string; localOnly?: boolean }[] = [];
    const restoreCalls: string[] = [];

    const controller = createPendingRemovalController({
      enabled: true,
      undoMs: PENDING_UNDO_MS,
      storage,
      now: () => nowMs,
      setTimer: timers.setTimer,
      clearTimer: timers.clearTimer,
      deleteItem: async (id, localOnly) => {
        deleteCalls.push({ id, localOnly });
        return true;
      },
      restoreItem: async id => {
        restoreCalls.push(id);
        return true;
      },
    });

    // Enqueue 6 individual clips within 60s
    for (let i = 1; i <= 6; i += 1) {
      nowMs += 1_000;
      const batch = controller.enqueue([`clip-${i}`], false);
      expect(batch).not.toBeNull();
    }

    // Zero immediate backend deletes, and all 6 unexpired batches retained (no 5-batch cap)
    expect(deleteCalls).toEqual([]);
    expect(controller.getPending()).toHaveLength(6);
    expect(controller.getHiddenIds().size).toBe(6);
    expect(controller.canUndo()).toBe(true);
    expect(timers.scheduled.size).toBe(1);

    // Persisted & rehydrated with all 6 unexpired batches intact
    expect(readPendingRemovals(storage)).toHaveLength(6);
    const rehydrated = createPendingRemovalController({
      enabled: false,
      storage,
      now: () => nowMs,
      setTimer: timers.setTimer,
      clearTimer: timers.clearTimer,
    });
    expect(rehydrated.getPending().map(b => b.ids[0])).toEqual([
      "clip-1",
      "clip-2",
      "clip-3",
      "clip-4",
      "clip-5",
      "clip-6",
    ]);
    rehydrated.dispose();

    // Undo all 6 uncommitted batches in LIFO order -> cancels timers without invoking restoreItem
    for (let remaining = 5; remaining >= 0; remaining -= 1) {
      const undone = await controller.undo();
      expect(undone).toBe(true);
      expect(controller.getPending()).toHaveLength(remaining);
    }
    expect(restoreCalls).toEqual([]);
    expect(deleteCalls).toEqual([]);
    expect(timers.scheduled.size).toBe(0);
    expect(timers.cleared.length).toBeGreaterThan(0);
    expect(readPendingRemovals(storage)).toEqual([]);
    controller.dispose();
  });

  test("Defect #1: Undo awaits an in-flight deleteItem promise BEFORE invoking restoreItem", async () => {
    const storage = makeMockStorage();
    const timers = makeFakeTimerScheduler();
    let nowMs = 2_000_000;
    const events: string[] = [];
    let resolveDelete: ((ok: boolean) => void) | null = null;

    const controller = createPendingRemovalController({
      enabled: true,
      undoMs: PENDING_UNDO_MS,
      storage,
      now: () => nowMs,
      setTimer: timers.setTimer,
      clearTimer: timers.clearTimer,
      deleteItem: id => {
        events.push(`delete:start:${id}`);
        return new Promise<boolean>(resolve => {
          resolveDelete = ok => {
            events.push(`delete:end:${id}`);
            resolve(ok);
          };
        });
      },
      restoreItem: async id => {
        events.push(`restore:${id}`);
        return true;
      },
    });

    const batch = controller.enqueue(["clip-inflight"], false);
    expect(batch).not.toBeNull();

    // Advance past 60s and fire timer so deleteItem is mid-flight
    nowMs += PENDING_UNDO_MS + 10;
    expect(timers.fireNext()).toBe(true);
    expect(controller.isCommitting(batch!.id)).toBe(true);
    expect(events).toEqual(["delete:start:clip-inflight"]);

    // Invoke undo while deleteItem is still in flight
    const undoPromise = controller.undo();
    await Promise.resolve();
    // restoreItem MUST NOT run before deleteItem finishes
    expect(events).toEqual(["delete:start:clip-inflight"]);

    resolveDelete!(true);
    const restored = await undoPromise;
    expect(restored).toBe(true);
    expect(events).toEqual([
      "delete:start:clip-inflight",
      "delete:end:clip-inflight",
      "restore:clip-inflight",
    ]);
    expect(controller.getPending()).toEqual([]);
    controller.dispose();
  });

  test("Defect #1: surfaces deleteItem and restoreItem failures via onError rather than swallowing them", async () => {
    const storage = makeMockStorage();
    const timers = makeFakeTimerScheduler();
    let nowMs = 3_000_000;
    const errors: { phase: "delete" | "restore"; message: string; failedIds: string[] }[] = [];

    const controller = createPendingRemovalController({
      enabled: true,
      undoMs: PENDING_UNDO_MS,
      storage,
      now: () => nowMs,
      setTimer: timers.setTimer,
      clearTimer: timers.clearTimer,
      deleteItem: async id => {
        if (id === "clip-fail-delete") {
          throw new Error("delete I/O error");
        }
        return true;
      },
      restoreItem: async id => {
        if (id === "clip-fail-restore") {
          throw new Error("restore denied");
        }
        return true;
      },
      onError: (phase, error, failedIds) => {
        errors.push({
          phase,
          message: error instanceof Error ? error.message : String(error),
          failedIds,
        });
      },
    });

    // 1. Delete failure surfaces via onError("delete", ...)
    controller.enqueue(["clip-fail-delete"], false);
    nowMs += PENDING_UNDO_MS + 10;
    expect(timers.fireNext()).toBe(true);
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(errors).toEqual([
      { phase: "delete", message: "delete I/O error", failedIds: ["clip-fail-delete"] },
    ]);

    // 2. Restore failure on a committed batch surfaces via onError("restore", ...)
    controller.enqueue(["clip-fail-restore"], false);
    nowMs += PENDING_UNDO_MS + 10;
    expect(timers.fireNext()).toBe(true);
    await new Promise(resolve => setTimeout(resolve, 0));

    const restored = await controller.undo();
    expect(restored).toBe(false);
    expect(errors).toEqual([
      { phase: "delete", message: "delete I/O error", failedIds: ["clip-fail-delete"] },
      { phase: "restore", message: "restore denied", failedIds: ["clip-fail-restore"] },
    ]);
    controller.dispose();
  });

  test("Defect #1: cross-window controllers share storage commit leases, merge concurrent writes, and restore on cross-window mid-commit Undo", async () => {
    const storage = makeMockStorage();
    const mainTimers = makeFakeTimerScheduler();
    const overlayTimers = makeFakeTimerScheduler();
    let nowMs = 4_000_000;
    const events: string[] = [];
    const deferredDeletes = new Map<string, (ok: boolean) => void>();

    const makeDeleteItem = (source: string) => (id: string) => {
      events.push(`${source}:delete:start:${id}`);
      return new Promise<boolean>(resolve => {
        deferredDeletes.set(id, ok => {
          events.push(`${source}:delete:end:${id}`);
          resolve(ok);
        });
      });
    };
    const makeRestoreItem = (source: string) => async (id: string) => {
      events.push(`${source}:restore:${id}`);
      return true;
    };

    // 1. Cold rehydration on an already-expired persisted batch: only ONE controller commits
    //    while the second defers on the fresh 15s storage commit lease.
    writePendingRemovals(
      [{ id: "batch-cold", ids: ["clip-cold"], expires: nowMs - 10, localOnly: false }],
      storage,
    );

    const main = createPendingRemovalController({
      instanceId: "main",
      enabled: false,
      undoMs: PENDING_UNDO_MS,
      storage,
      now: () => nowMs,
      setTimer: mainTimers.setTimer,
      clearTimer: mainTimers.clearTimer,
      deleteItem: makeDeleteItem("main"),
      restoreItem: makeRestoreItem("main"),
    });
    const overlay = createPendingRemovalController({
      instanceId: "overlay",
      enabled: false,
      undoMs: PENDING_UNDO_MS,
      storage,
      now: () => nowMs,
      setTimer: overlayTimers.setTimer,
      clearTimer: overlayTimers.clearTimer,
      deleteItem: makeDeleteItem("overlay"),
      restoreItem: makeRestoreItem("overlay"),
    });

    main.setEnabled(true);
    overlay.setEnabled(true);

    expect(events).toEqual(["main:delete:start:clip-cold"]);
    expect(main.isCommitting("batch-cold")).toBe(true);
    expect(overlay.isCommitting("batch-cold")).toBe(false);
    expect(overlayTimers.scheduled.size).toBe(1);
    const deferredDelay = Array.from(overlayTimers.scheduled.values())[0]?.ms;
    expect(deferredDelay).toBe(15_000);

    // 2. Enqueueing a new batch in `overlay` while `main` is mid-commit is preserved in storage
    //    after `main`'s commit completes (merge-before-write never drops `overlay`'s batch).
    const overlayBatch = overlay.enqueue(["clip-overlay-new"], false);
    expect(overlayBatch).not.toBeNull();
    expect(readPendingRemovals(storage).map(b => b.id)).toEqual(["batch-cold", overlayBatch!.id]);

    deferredDeletes.get("clip-cold")!(true);
    await new Promise(resolve => setTimeout(resolve, 0));

    expect(events).toEqual(["main:delete:start:clip-cold", "main:delete:end:clip-cold"]);
    expect(readPendingRemovals(storage).map(b => b.ids[0])).toEqual(["clip-overlay-new"]);

    // Clear `overlayBatch` so the next batch is the latest undo target in shared storage
    expect(await overlay.undo()).toBe(true);
    expect(readPendingRemovals(storage)).toEqual([]);

    // 3. Calling `overlay.undo()` while `main`'s 2-item commit is mid-flight halts before
    //    deleting item #2 and restores item #1 strictly AFTER `deleteItem` settles.
    events.length = 0;
    const raceBatch = main.enqueue(["clip-race-1", "clip-race-2"], false);
    expect(raceBatch).not.toBeNull();

    nowMs += PENDING_UNDO_MS + 10;
    expect(mainTimers.fireNext()).toBe(true);
    expect(main.isCommitting(raceBatch!.id)).toBe(true);
    expect(events).toEqual(["main:delete:start:clip-race-1"]);

    // Overlay undoes the batch from shared storage while `main`'s `deleteItem` is still in flight
    expect(await overlay.undo()).toBe(true);
    await Promise.resolve();
    expect(events).toEqual(["main:delete:start:clip-race-1"]);

    deferredDeletes.get("clip-race-1")!(true);
    await new Promise(resolve => setTimeout(resolve, 0));

    expect(events).toEqual([
      "main:delete:start:clip-race-1",
      "main:delete:end:clip-race-1",
      "main:restore:clip-race-1",
    ]);
    expect(deferredDeletes.has("clip-race-2")).toBe(false);
    expect(main.getPending()).toEqual([]);
    expect(readPendingRemovals(storage)).toEqual([]);

    main.dispose();
    overlay.dispose();
  });

  test("Defect #4 Path 1: redactToastForPrivacyVeil strips path details, actions, and arrival titles while veiled and preserves them when unveiled", () => {
    const downloadToast = {
      title: "Saved to Downloads",
      detail: "/Users/alice/Downloads/board-compensation-2026.pdf",
      actionLabel: "Reveal in Finder",
    };

    const unveiledDownload = redactToastForPrivacyVeil(downloadToast, false);
    expect(unveiledDownload).toEqual({
      title: "Saved to Downloads",
      detail: "/Users/alice/Downloads/board-compensation-2026.pdf",
      showAction: true,
    });

    const veiledDownload = redactToastForPrivacyVeil(downloadToast, true);
    expect(veiledDownload).toEqual({
      title: "Saved to Downloads",
      detail: undefined,
      showAction: false,
    });

    const arrivalToast = {
      title: "Copied secret token from Studio Mac",
      detail: "sk_live_secret_value",
      actionLabel: "Inspect",
      arrival: { id: "clip-arrived-1" },
    };

    const unveiledArrival = redactToastForPrivacyVeil(arrivalToast, false);
    expect(unveiledArrival.title).toBe("Copied secret token from Studio Mac");
    expect(unveiledArrival.detail).toBe("sk_live_secret_value");
    expect(unveiledArrival.showAction).toBe(true);

    const veiledArrival = redactToastForPrivacyVeil(arrivalToast, true);
    expect(veiledArrival.title).toBe("Clip synced (hidden by Privacy Veil)");
    expect(veiledArrival.detail).toBeUndefined();
    expect(veiledArrival.showAction).toBe(false);
    expect(veiledArrival.title).not.toContain("secret");
  });

  test("Defect #4 Path 2: resolveOverlayPrivacyVeil preserves active privacy_veil across cache/status refreshes even when capture and arrivals are enabled", () => {
    // 1. Overlay opened with explicit privacy_veil: true while capture & arrivals are active
    const opened = resolveOverlayPrivacyVeil(false, true, {
      capture_paused: false,
      arrivals_paused: false,
    });
    expect(opened).toBe(true);

    // 2. Subsequent cache/status refresh with capture & arrivals enabled (and no explicit privacy_veil)
    //    MUST preserve the active veil instead of resetting it to false
    expect(
      resolveOverlayPrivacyVeil(opened, null, {
        capture_paused: false,
        arrivals_paused: false,
        capture_enabled: true,
        remote_arrivals: true,
      }),
    ).toBe(true);
    expect(resolveOverlayPrivacyVeil(opened, undefined, null)).toBe(true);

    // 3. Only unveils when explicitly set to false via event or status.privacy_veil
    expect(
      resolveOverlayPrivacyVeil(opened, false, {
        capture_paused: true,
        arrivals_paused: true,
      }),
    ).toBe(false);
    expect(
      resolveOverlayPrivacyVeil(opened, null, {
        privacy_veil: false,
        capture_paused: false,
        arrivals_paused: false,
      }),
    ).toBe(false);

    // 4. When unveiled with no explicit signal, derives from both capture & arrivals paused
    expect(
      resolveOverlayPrivacyVeil(false, null, {
        capture_paused: false,
        arrivals_paused: false,
      }),
    ).toBe(false);
    expect(
      resolveOverlayPrivacyVeil(false, null, {
        capture_paused: true,
        arrivals_paused: true,
      }),
    ).toBe(true);
  });

  test("Defect #6: resolveTeamCopyPayload omits Image items, copies file_name for Files, and labels Text/URL previews honestly", () => {
    const imgItem = makeTeamItem({
      primary_type: "Image",
      preview_text: "Image item",
      file_name: "screenshot.png",
    });
    expect(resolveTeamCopyPayload(imgItem)).toBeNull();
    expect(resolveTeamCopyPayload(imgItem, "Image item")).toBeNull();

    const fileItem = makeTeamItem({
      primary_type: "File",
      preview_text: "File item",
      file_name: "  architecture-spec.pdf  ",
    });
    expect(resolveTeamCopyPayload(fileItem)).toEqual({
      value: "architecture-spec.pdf",
      toastTitle: "Copied file name",
    });

    const emptyFile = makeTeamItem({
      primary_type: "File",
      preview_text: "File item",
      file_name: "   ",
    });
    expect(resolveTeamCopyPayload(emptyFile)).toBeNull();

    const truncatedText = "T".repeat(160);
    const textItem = makeTeamItem({
      primary_type: "Text",
      preview_text: truncatedText,
    });
    const textCopyEntry = buildTeamInboxContextMenuSections(textItem, { revealed: true })
      .flatMap(s => s.entries)
      .find(e => e.id === "team-copy");
    expect(resolveTeamCopyPayload(textItem, textCopyEntry?.meta?.copyValue)).toEqual({
      value: truncatedText,
      toastTitle: "Copied preview",
    });

    const truncatedUrl = `https://unisync.dev/releases/${"item-".repeat(30)}`.slice(0, 160);
    const urlItem = makeTeamItem({
      primary_type: "Url",
      preview_text: truncatedUrl,
    });
    const urlCopyEntry = buildTeamInboxContextMenuSections(urlItem, { revealed: true })
      .flatMap(s => s.entries)
      .find(e => e.id === "team-copy");
    expect(resolveTeamCopyPayload(urlItem, urlCopyEntry?.meta?.copyValue)).toEqual({
      value: truncatedUrl,
      toastTitle: "Copied link preview",
    });
  });

  test("Defect #10: reconcileFocusMainItem clears conflicting filters/tab/space to reveal clip B and strictly blocks Personal clips under Work Safe", () => {
    const clipB = makeClip({
      id: "clip-b",
      primary_type: "Text",
      preview_text: "Sprint handoff notes",
      is_pinned: false,
      tags: ["handoff"],
      origin_device_id: "dev-mac",
      smart_lens: "notes",
      space_id: "personal",
    });

    // Main window filtered to an unrelated pinned Image clip A on another device/space in Team Inbox
    const conflictingState: FocusMainItemFiltersState = {
      query: "clip-a-only-search",
      kind: "Image",
      smartLens: "media",
      tag: "urgent",
      pinned: true,
      originDeviceId: "dev-windows",
      spacesEnabled: true,
      workSafe: false,
      activeSpace: "work",
      splitScope: "team-inbox",
    };

    const reconciled = reconcileFocusMainItem(clipB, conflictingState, new Set(["clip-a"]));
    expect(reconciled).toEqual({
      blockedByWorkSafe: false,
      switchToClipsView: true,
      nextSpace: "personal",
      clearQuery: true,
      clearKind: true,
      clearSmartLens: true,
      clearTag: true,
      clearPinned: true,
      clearOriginDeviceId: true,
      needsFilterReset: true,
    });

    // Already visible in clips view -> keeps active matching filters untouched
    const alreadyVisible = reconcileFocusMainItem(
      clipB,
      {
        query: "handoff",
        kind: "Text",
        smartLens: "notes",
        tag: "handoff",
        pinned: false,
        originDeviceId: "dev-mac",
        spacesEnabled: true,
        workSafe: false,
        activeSpace: "personal",
        splitScope: "clips",
      },
      new Set(["clip-a", "clip-b"]),
    );
    expect(alreadyVisible.blockedByWorkSafe).toBe(false);
    expect(alreadyVisible.switchToClipsView).toBe(false);
    expect(alreadyVisible.needsFilterReset).toBe(false);

    // Work Safe ON -> strictly refuses revealing Personal Space clip B
    const blockedByWorkSafe = reconcileFocusMainItem(
      clipB,
      { ...conflictingState, workSafe: true, splitScope: "clips" },
      new Set(["clip-a"]),
    );
    expect(blockedByWorkSafe.blockedByWorkSafe).toBe(true);
    expect(blockedByWorkSafe.reason).toContain("Work Safe");
    expect(blockedByWorkSafe.nextSpace).toBeNull();
    expect(blockedByWorkSafe.needsFilterReset).toBe(false);
    expect(blockedByWorkSafe.switchToClipsView).toBe(false);

    // Work Safe ON -> Work Space clip W IS allowed and reconciles stale query
    const workClip = makeClip({
      id: "clip-w",
      preview_text: "Quarterly OKR plan",
      space_id: "work",
    });
    const allowedWork = reconcileFocusMainItem(
      workClip,
      {
        query: "non-matching",
        kind: null,
        smartLens: null,
        tag: "",
        pinned: false,
        originDeviceId: null,
        spacesEnabled: true,
        workSafe: true,
        activeSpace: "work",
        splitScope: "team-inbox",
      },
      new Set(["clip-other-work"]),
    );
    expect(allowedWork.blockedByWorkSafe).toBe(false);
    expect(allowedWork.switchToClipsView).toBe(true);
    expect(allowedWork.nextSpace).toBeNull();
    expect(allowedWork.clearQuery).toBe(true);
    expect(allowedWork.needsFilterReset).toBe(true);
  });
});
