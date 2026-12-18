import { describe, expect, test } from "bun:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import {
  anchorFromElementRect,
  anchorFromPointer,
  buildClipContextMenuSections,
  buildTeamInboxContextMenuSections,
  computeContextMenuPosition,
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
  type ClipContextCapabilities,
  type EditableTargetLike,
} from "../src/clip-context-menu";
import { ClipContextMenu } from "../src/ClipContextMenu";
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

  test("right-clicking a row inside an active multiselection preserves multiselection in visible order", () => {
    const resolved = resolveContextMenuTarget({
      clickedId: "c",
      activeId: "a",
      // Out-of-order + includes non-visible ID "hidden"
      selectedIds: ["c", "hidden", "a", "d"],
      visibleItems: visible,
      trigger: "pointer",
    });

    expect(resolved).not.toBeNull();
    expect(resolved?.mode).toBe("multi");
    expect(resolved?.preserveSelection).toBe(true);
    expect(resolved?.primaryItem.id).toBe("c");
    expect(resolved?.anchorItemId).toBe("c");
    expect(resolved?.items.map(i => i.id)).toEqual(["a", "c", "d"]);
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

  test("keyboard invocation targets active multiselection or falls back to active/first visible item", () => {
    const multiAnchoredToActive = resolveContextMenuTarget({
      activeId: "c",
      selectedIds: ["d", "c", "a"],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(multiAnchoredToActive?.mode).toBe("multi");
    expect(multiAnchoredToActive?.preserveSelection).toBe(true);
    expect(multiAnchoredToActive?.anchorItemId).toBe("c");
    expect(multiAnchoredToActive?.items.map(i => i.id)).toEqual(["a", "c", "d"]);

    const multiActiveOutsideSelection = resolveContextMenuTarget({
      activeId: "b",
      selectedIds: ["d", "c"],
      visibleItems: visible,
      trigger: "keyboard",
    });
    expect(multiActiveOutsideSelection?.mode).toBe("multi");
    expect(multiActiveOutsideSelection?.anchorItemId).toBe("c");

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
