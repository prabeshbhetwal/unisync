(() => {
  "use strict";

  const ALLOWED_INPUT_TYPES = new Set(["", "text", "tel", "number"]);
  const EXCLUDED_AUTOCOMPLETE_TOKENS = new Set([
    "current-password",
    "new-password",
    "cc-number",
    "cc-csc",
    "cc-exp",
    "cc-exp-month",
    "cc-exp-year",
    "cc-name",
    "cc-given-name",
    "cc-family-name",
    "postal-code",
    "zip",
    "tel",
    "tel-national",
    "tel-local",
    "tel-country-code",
    "username",
    "email",
    "street-address",
    "address-line1",
    "address-line2",
    "bday",
    "organization",
    "search",
  ]);
  const SPLIT_GRID_LENGTHS = new Set([4, 6, 7, 8]);

  const RE_EXCLUDED_CARD_OR_SENSITIVE =
    /\b(?:cvv|cvc|csc|card[\s_-]?code|card[\s_-]?number|credit[\s_-]?card|debit[\s_-]?card|cc[\s_-]?num|cc[\s_-]?csc|expir(?:y|ation)|routing[\s_-]?number|account[\s_-]?number|iban|ssn|social[\s_-]?security)\b/i;
  const RE_EXCLUDED_PASSWORD =
    /\b(?:password|passwd|pwd|current[\s_-]?password|new[\s_-]?password|confirm[\s_-]?password)\b/i;
  const RE_EXCLUDED_POSTAL = /\b(?:postal|zip[\s_-]?code|postcode|zipcode|\bzip\b)\b/i;
  const RE_EXCLUDED_SEARCH = /\b(?:search|query|filter|lookup)\b/i;
  const RE_EXCLUDED_PHONE = /\b(?:phone|mobile|cell|telephone|tel[\s_-]?num|phone[\s_-]?number)\b/i;

  const RE_POSITIVE_OTP =
    /\b(?:otp|one[\s_-]?time(?:[\s_-]?(?:code|pass(?:code|word)|pin))?|verification[\s_-]?code|verify[\s_-]?code|security[\s_-]?code|2fa|two[\s_-]?factor|mfa|multi[\s_-]?factor|passcode|auth(?:entication)?[\s_-]?code|confirm(?:ation)?[\s_-]?code|login[\s_-]?code|sign[\s_-]?in[\s_-]?code|sms[\s_-]?code|email[\s_-]?code|totp|token[\s_-]?code|verification[\s_-]?pin|security[\s_-]?pin|access[\s_-]?code)\b/i;

  // Wording that marks a row of single-character boxes as a code entry. A PIN or
  // licence key row has none of it.
  const RE_CODE_WORDING =
    /\b(?:code\s(?:we\s)?(?:sent|texted|emailed)|\d[\s-]?digit\s(?:verification\s)?code)\b/i;

  const RE_PAYMENT_CONTEXT =
    /\b(?:cvv|cvc|csc|cc-csc|cc-number|credit[\s_-]?card|debit[\s_-]?card|card[\s_-]?number|cardholder|billing|expir(?:y|ation))\b/i;

  function splitIdentifierWords(raw) {
    return String(raw || "")
      .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
      .replace(/[_\-.]+/g, " ")
      .replace(/\s+/g, " ")
      .trim();
  }

  function normalizeOtpCode(raw) {
    const trimmed = String(raw || "").trim();
    const dashIdx = trimmed.indexOf("-");
    if (dashIdx > 0 && dashIdx <= 3) {
      const prefix = trimmed.slice(0, dashIdx);
      const restCompact = trimmed.slice(dashIdx + 1).replace(/[\s-\u00A0]/g, "");
      if (/^[A-Za-z]{1,3}$/.test(prefix) && /^\d{4,8}$/.test(restCompact)) {
        return restCompact;
      }
    }
    return trimmed.replace(/[\s-\u00A0]/g, "");
  }

  function formatOtpCode(raw) {
    const norm = normalizeOtpCode(raw);
    if (/^\d{6}$/.test(norm)) return norm.slice(0, 3) + " " + norm.slice(3);
    if (/^\d{8}$/.test(norm)) return norm.slice(0, 4) + " " + norm.slice(4);
    return norm || String(raw || "").trim();
  }

  function maskOtpCode(raw) {
    return formatOtpCode(raw).replace(/[A-Za-z0-9]/g, "•");
  }

  function formatCountdown(expiresAtMs, now = Date.now()) {
    if (!expiresAtMs || !Number.isFinite(expiresAtMs)) return "";
    const remainingSecs = Math.max(0, Math.ceil((expiresAtMs - now) / 1000));
    if (remainingSecs <= 0) return "Expired";
    const mins = Math.floor(remainingSecs / 60);
    const secs = remainingSecs % 60;
    return `${mins}:${String(secs).padStart(2, "0")}`;
  }

  function normalizeHostname(raw) {
    if (!raw) return "";
    let host = String(raw).trim().toLowerCase();
    if (host.includes("://")) {
      try {
        host = new URL(host).hostname.toLowerCase();
      } catch {
        /* keep raw */
      }
    }
    host = host.split(/[/?#:]/)[0].replace(/^\.+|\.+$/g, "");
    return host.replace(/^www\./, "");
  }

  function isDomainMuted(hostname, mutedDomains) {
    const host = normalizeHostname(hostname);
    if (!host || !Array.isArray(mutedDomains) || !mutedDomains.length) return false;
    return mutedDomains.some((entry) => {
      const muted = normalizeHostname(entry);
      return Boolean(muted) && (host === muted || host.endsWith("." + muted));
    });
  }

  // The background's best code for this site that also fits the field.
  function pickOtp(items, target, now = Date.now()) {
    const fitting = (items || []).filter((item) => {
      const otp = item?.otp_info || item?.otpInfo;
      if (item?.site_match !== true || !otp) return false;
      const code = otp.normalized_code || otp.normalizedCode || normalizeOtpCode(otp.code);
      if (!code || (target?.kind === "grid" && code.length !== target.length)) return false;
      const exp = item.expires_at_ms ?? item.expiresAtMs;
      return !(typeof exp === "number" && exp > 0 && exp <= now);
    });
    return fitting[0] || null;
  }

  function surroundingText(container) {
    const parts = [];
    for (let depth = 0; depth < 3 && container; depth++) {
      const tag = String(container.tagName || "").toUpperCase();
      if (tag === "BODY" || tag === "HTML") break;
      const text = String(container.textContent || "").trim();
      if (text.length <= 400) parts.push(text);
      container = container.parentElement;
    }
    return parts.join(" ");
  }

  function getAttr(el, name) {
    if (!el) return "";
    if (typeof el.getAttribute === "function") {
      const val = el.getAttribute(name);
      if (val !== null && val !== undefined) return String(val);
    }
    if (name in el && el[name] !== undefined && el[name] !== null) {
      return String(el[name]);
    }
    return "";
  }

  function isInputElement(el) {
    return Boolean(el && String(el.tagName || "").toUpperCase() === "INPUT");
  }

  function isInputVisibleAndEditable(input) {
    if (!isInputElement(input)) return false;
    if (input.disabled || input.readOnly || input.hidden) return false;
    const type = getAttr(input, "type").trim().toLowerCase();
    if (!ALLOWED_INPUT_TYPES.has(type)) return false;
    if (getAttr(input, "aria-hidden") === "true") return false;
    if (typeof globalThis.getComputedStyle === "function" && input.ownerDocument?.defaultView) {
      try {
        const style = input.ownerDocument.defaultView.getComputedStyle(input);
        if (style && (style.display === "none" || style.visibility === "hidden")) return false;
      } catch {
        /* ignore detached/mock nodes */
      }
    }
    return true;
  }

  function getAutocompleteTokens(input) {
    return getAttr(input, "autocomplete")
      .trim()
      .toLowerCase()
      .split(/\s+/)
      .filter(Boolean);
  }

  function collectLabelText(input) {
    const parts = [];
    const doc = input.ownerDocument || (typeof document !== "undefined" ? document : null);
    if (input.labels && input.labels.length) {
      for (const lbl of Array.from(input.labels)) {
        if (lbl?.textContent) parts.push(lbl.textContent);
      }
    }
    const id = getAttr(input, "id").trim();
    if (id && doc && typeof doc.querySelectorAll === "function") {
      try {
        const safeId =
          typeof CSS !== "undefined" && typeof CSS.escape === "function"
            ? CSS.escape(id)
            : id.replace(/["\\]/g, "\\$&");
        for (const lbl of doc.querySelectorAll(`label[for="${safeId}"]`)) {
          if (lbl?.textContent) parts.push(lbl.textContent);
        }
      } catch {
        /* ignore selector issues */
      }
    }
    if (typeof input.closest === "function") {
      const wrapLabel = input.closest("label");
      if (wrapLabel?.textContent) parts.push(wrapLabel.textContent);
    }
    const labelledBy = getAttr(input, "aria-labelledby").trim();
    if (labelledBy && doc && typeof doc.getElementById === "function") {
      for (const refId of labelledBy.split(/\s+/)) {
        const ref = doc.getElementById(refId);
        if (ref?.textContent) parts.push(ref.textContent);
      }
    }
    const describedBy = getAttr(input, "aria-describedby").trim();
    if (describedBy && doc && typeof doc.getElementById === "function") {
      for (const refId of describedBy.split(/\s+/)) {
        const ref = doc.getElementById(refId);
        if (ref?.textContent) parts.push(ref.textContent.slice(0, 120));
      }
    }
    // Also inspect immediate previous sibling label/span/p if short
    const prev = input.previousElementSibling;
    if (prev && /^(LABEL|SPAN|P|DIV|H[1-6])$/.test(String(prev.tagName || "").toUpperCase())) {
      const txt = (prev.textContent || "").trim();
      if (txt && txt.length <= 80) parts.push(txt);
    }
    return parts.join(" ");
  }

  function collectInputMetadata(input) {
    const rawPieces = [
      getAttr(input, "name"),
      getAttr(input, "id"),
      getAttr(input, "aria-label"),
      getAttr(input, "placeholder"),
      getAttr(input, "title"),
      getAttr(input, "data-testid"),
      getAttr(input, "data-test"),
      collectLabelText(input),
    ];
    return splitIdentifierWords(rawPieces.filter(Boolean).join(" "));
  }

  function hasPaymentFormContext(input) {
    const container =
      (typeof input.closest === "function" && input.closest("form")) || input.parentElement;
    if (!container) return false;
    const allInputs =
      typeof container.querySelectorAll === "function"
        ? Array.from(container.querySelectorAll("input"))
        : [];
    for (const peer of allInputs) {
      if (peer === input) continue;
      const ac = getAttr(peer, "autocomplete").toLowerCase();
      if (/\bcc-(?:number|exp|csc|name)\b/.test(ac)) return true;
      const peerMeta = splitIdentifierWords(
        [getAttr(peer, "name"), getAttr(peer, "id"), getAttr(peer, "placeholder")].join(" "),
      );
      if (/\b(?:card number|credit card|debit card|cardholder|expiration|expiry)\b/i.test(peerMeta)) {
        return true;
      }
    }
    const textSnippet = String(container.textContent || "").slice(0, 400);
    return RE_PAYMENT_CONTEXT.test(textSnippet);
  }

  function isExcludedInput(input, metadataText) {
    if (!isInputVisibleAndEditable(input)) return true;
    const acTokens = getAutocompleteTokens(input);
    const hasExplicitOtp = acTokens.includes("one-time-code");
    if (!hasExplicitOtp && acTokens.some((tok) => EXCLUDED_AUTOCOMPLETE_TOKENS.has(tok))) {
      return true;
    }
    const meta = metadataText !== undefined ? metadataText : collectInputMetadata(input);
    if (RE_EXCLUDED_CARD_OR_SENSITIVE.test(meta)) return true;
    if (RE_EXCLUDED_PASSWORD.test(meta)) return true;
    if (RE_EXCLUDED_POSTAL.test(meta)) return true;
    if (RE_EXCLUDED_SEARCH.test(meta)) return true;
    if (RE_EXCLUDED_PHONE.test(meta) && !RE_POSITIVE_OTP.test(meta) && !hasExplicitOtp) {
      return true;
    }
    if (
      !hasExplicitOtp &&
      /\bsecurity[\s_-]?code\b/i.test(meta) &&
      hasPaymentFormContext(input)
    ) {
      return true;
    }
    return false;
  }

  function isSingleCharBox(input) {
    if (!isInputVisibleAndEditable(input)) return false;
    const maxLenAttr = getAttr(input, "maxlength").trim();
    if (maxLenAttr === "1" || input.maxLength === 1) return true;
    const sizeAttr = getAttr(input, "size").trim();
    if (sizeAttr === "1" || input.size === 1) return true;
    const pattern = getAttr(input, "pattern").trim();
    if (/^\^?(?:\[0-9\]|\\d|\[0-9a-zA-Z\]|\[a-zA-Z0-9\])(?:\{1\})?\$?$/.test(pattern)) {
      return true;
    }
    const inputMode = getAttr(input, "inputmode").trim().toLowerCase();
    const type = getAttr(input, "type").trim().toLowerCase();
    if (
      (inputMode === "numeric" || inputMode === "decimal" || type === "tel" || type === "number") &&
      (maxLenAttr === "" || maxLenAttr === "1")
    ) {
      // Allow numeric inputmode boxes inside a dedicated OTP grid if no contradictory long maxlength
      const numericMaxLen = parseInt(maxLenAttr, 10);
      if (!Number.isFinite(numericMaxLen) || numericMaxLen === 1) {
        return true;
      }
    }
    return false;
  }

  function detectSplitOtpGrid(input) {
    if (!isSingleCharBox(input)) return null;
    if (isExcludedInput(input)) return null;

    let container = input.parentElement;
    for (let depth = 0; depth < 3 && container; depth++) {
      const tag = String(container.tagName || "").toUpperCase();
      if (tag === "BODY" || tag === "HTML") break;
      const allInputs =
        typeof container.querySelectorAll === "function"
          ? Array.from(container.querySelectorAll("input"))
          : Array.from(container.children || []).filter(isInputElement);

      const visibleEditable = allInputs.filter((el) => {
        const t = getAttr(el, "type").trim().toLowerCase();
        if (t === "hidden" || t === "submit" || t === "button" || t === "reset") return false;
        return !el.disabled && !el.hidden;
      });

      if (SPLIT_GRID_LENGTHS.has(visibleEditable.length) && visibleEditable.includes(input)) {
        const allValid = visibleEditable.every(
          (el) => isSingleCharBox(el) && !isExcludedInput(el),
        );
        if (allValid) {
          const containerMeta = splitIdentifierWords(
            [
              getAttr(container, "class"),
              getAttr(container, "id"),
              getAttr(container, "aria-label"),
              getAttr(container, "data-testid"),
              ...visibleEditable.map((el) => collectInputMetadata(el)),
              surroundingText(container),
            ].join(" "),
          );
          const hasExplicitOtp = visibleEditable.some((el) =>
            getAutocompleteTokens(el).includes("one-time-code"),
          );
          if (RE_EXCLUDED_CARD_OR_SENSITIVE.test(containerMeta) && !hasExplicitOtp) {
            return null;
          }
          if (hasExplicitOtp || RE_POSITIVE_OTP.test(containerMeta) || RE_CODE_WORDING.test(containerMeta)) {
            return {
              kind: "grid",
              inputs: visibleEditable,
              anchor: visibleEditable[0],
              focused: input,
              length: visibleEditable.length,
              reason: "split-grid",
            };
          }
        }
      }
      container = container.parentElement;
    }
    return null;
  }

  function detectOtpTarget(input) {
    if (!isInputVisibleAndEditable(input)) return null;

    // 1. Check split multi-box OTP grid first (many frameworks attach autocomplete="one-time-code" to box 0)
    const grid = detectSplitOtpGrid(input);
    if (grid) return grid;

    const meta = collectInputMetadata(input);
    if (isExcludedInput(input, meta)) return null;

    // 2. Explicit <input autocomplete="one-time-code">
    const acTokens = getAutocompleteTokens(input);
    if (acTokens.includes("one-time-code")) {
      return {
        kind: "single",
        inputs: [input],
        anchor: input,
        focused: input,
        length: 1,
        reason: "autocomplete",
      };
    }

    // 3. Heuristic OTP / 2FA input detection
    if (RE_POSITIVE_OTP.test(meta)) {
      return {
        kind: "single",
        inputs: [input],
        anchor: input,
        focused: input,
        length: 1,
        reason: "heuristic",
      };
    }

    return null;
  }

  function dispatchEventSafe(target, event) {
    if (target && typeof target.dispatchEvent === "function") {
      target.dispatchEvent(event);
    }
  }

  function makeEvent(win, CtorName, type, init) {
    const Ctor = (win && win[CtorName]) || globalThis[CtorName];
    if (typeof Ctor === "function") {
      try {
        return new Ctor(type, init);
      } catch {
        /* fall back to generic Event */
      }
    }
    const EventCtor = (win && win.Event) || globalThis.Event;
    if (typeof EventCtor === "function") {
      return new EventCtor(type, { bubbles: Boolean(init?.bubbles), cancelable: Boolean(init?.cancelable) });
    }
    return { type, ...init };
  }

  function setNativeInputValue(input, nextValue) {
    const win = input?.ownerDocument?.defaultView || globalThis;
    const htmlInputProto =
      (win && win.HTMLInputElement && win.HTMLInputElement.prototype) ||
      (typeof HTMLInputElement !== "undefined" ? HTMLInputElement.prototype : null);
    const protoDescriptor =
      (htmlInputProto && Object.getOwnPropertyDescriptor(htmlInputProto, "value")) ||
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input) || {}, "value");

    const previousValue = input.value;
    if (protoDescriptor && typeof protoDescriptor.set === "function") {
      protoDescriptor.set.call(input, nextValue);
    } else {
      input.value = nextValue;
    }

    // Notify React 16-19's internal value tracker so controlled components always fire onChange
    const tracker = input._valueTracker;
    if (tracker && typeof tracker.setValue === "function") {
      tracker.setValue(previousValue === nextValue ? "" : previousValue);
    }

    dispatchEventSafe(
      input,
      makeEvent(win, "InputEvent", "input", {
        bubbles: true,
        cancelable: true,
        data: nextValue,
        inputType: "insertText",
      }),
    );
    dispatchEventSafe(
      input,
      makeEvent(win, "Event", "change", {
        bubbles: true,
        cancelable: false,
      }),
    );
  }

  function trySyntheticPaste(input, code) {
    const win = input?.ownerDocument?.defaultView || globalThis;
    const clipboardData = {
      getData(type) {
        return type === "text/plain" || type === "text" ? code : "";
      },
      types: ["text/plain"],
    };
    let pasteEvt;
    const ClipCtor = (win && win.ClipboardEvent) || globalThis.ClipboardEvent;
    if (typeof ClipCtor === "function") {
      try {
        pasteEvt = new ClipCtor("paste", { bubbles: true, cancelable: true });
      } catch {
        pasteEvt = makeEvent(win, "Event", "paste", { bubbles: true, cancelable: true });
      }
    } else {
      pasteEvt = makeEvent(win, "Event", "paste", { bubbles: true, cancelable: true });
    }
    try {
      Object.defineProperty(pasteEvt, "clipboardData", { value: clipboardData });
    } catch {
      /* ignore readonly */
    }
    dispatchEventSafe(input, pasteEvt);
  }

  function fillOtpTarget(target, rawCode) {
    if (!target || !Array.isArray(target.inputs) || !target.inputs.length) {
      return { filled: false, count: 0, value: "" };
    }
    const code = normalizeOtpCode(rawCode);
    if (!code) return { filled: false, count: 0, value: "" };

    if (target.kind === "grid") {
      const boxes = target.inputs;
      // Never truncate a code to fit, or leave boxes half filled.
      if (Array.from(code).length !== boxes.length) return { filled: false, count: 0, value: "" };
      const chars = Array.from(code);
      const win = boxes[0]?.ownerDocument?.defaultView || globalThis;
      for (let i = 0; i < chars.length; i++) {
        const box = boxes[i];
        if (typeof box.focus === "function") box.focus();
        setNativeInputValue(box, chars[i]);
        dispatchEventSafe(
          box,
          makeEvent(win, "KeyboardEvent", "keyup", {
            key: chars[i],
            bubbles: true,
            cancelable: true,
          }),
        );
      }
      // Fallback for custom components that only intercept paste on the first box
      const populatedCount = chars.filter((ch, i) => String(boxes[i].value || "") === ch).length;
      if (populatedCount < chars.length && boxes[0]) {
        if (typeof boxes[0].focus === "function") boxes[0].focus();
        trySyntheticPaste(boxes[0], chars.join(""));
      }
      const lastBox = boxes[Math.max(0, chars.length - 1)];
      if (lastBox && typeof lastBox.focus === "function") {
        lastBox.focus();
      }
      return { filled: true, count: chars.length, value: chars.join("") };
    }

    const input = target.inputs[0];
    if (typeof input.focus === "function") input.focus();
    setNativeInputValue(input, code);
    if (typeof input.setSelectionRange === "function") {
      try {
        input.setSelectionRange(code.length, code.length);
      } catch {
        /* type="number" does not support setSelectionRange */
      }
    }
    return { filled: true, count: 1, value: code };
  }

  const CHIP_STYLES = `
    :host {
      all: initial !important;
      position: fixed !important;
      z-index: 2147483647 !important;
      top: 0 !important;
      left: 0 !important;
      pointer-events: none !important;
      font-family: "Inter Variable", "Inter", "SF Pro Display", -apple-system, BlinkMacSystemFont, "Segoe UI", system-ui, sans-serif !important;
    }
    .unisync-otp-chip {
      pointer-events: auto;
      display: inline-flex;
      flex-direction: column;
      gap: 6px;
      width: max-content;
      max-width: min(360px, calc(100vw - 16px));
      max-height: calc(100dvh - 16px);
      overflow: auto;
      overscroll-behavior: contain;
      padding: 10px 12px;
      border-radius: 12px;
      background: linear-gradient(160deg, rgba(30, 35, 45, 0.97) 0%, rgba(16, 20, 27, 0.98) 100%);
      color: #F3F5FA;
      border: 1px solid rgba(255, 255, 255, 0.14);
      box-shadow: inset 0 1px 0 rgba(255, 255, 255, 0.16), 0 18px 44px -12px rgba(0, 0, 0, 0.80);
      font-size: 12.5px;
      line-height: 1.4;
      box-sizing: border-box;
      font-variant-numeric: tabular-nums;
      font-feature-settings: "cv02" 1, "cv03" 1, "cv04" 1, "cv11" 1;
    }
    .unisync-otp-chip .meta { color: #A6AEBD; }
    .unisync-otp-chip .secondary-btn {
      background: rgba(8, 10, 14, 0.76);
      color: #A6AEBD;
      border: 1px solid rgba(255, 255, 255, 0.12);
    }
    .unisync-otp-chip .secondary-btn:hover {
      background: rgba(255, 255, 255, 0.085);
      color: #F3F5FA;
      border-color: rgba(255, 255, 255, 0.24);
    }
    .unisync-otp-chip .countdown {
      background: rgba(245, 185, 78, 0.13);
      border: 1px solid rgba(245, 185, 78, 0.38);
      color: #F5B94E;
    }
    .unisync-otp-chip .countdown.urgent {
      background: rgba(244, 126, 150, 0.13);
      border-color: rgba(244, 126, 150, 0.36);
      color: #F47E96;
    }
    @media (prefers-color-scheme: light) {
      .unisync-otp-chip:not([data-theme="dark"]) {
        background: linear-gradient(160deg, rgba(255, 255, 255, 0.99) 0%, rgba(244, 242, 237, 0.98) 100%);
        color: #11141B;
        border-color: rgba(15, 20, 30, 0.13);
        box-shadow: inset 0 1px 1px rgba(255, 255, 255, 0.96), 0 16px 36px -12px rgba(20, 24, 34, 0.18), 0 1px 2px rgba(20, 24, 34, 0.07);
      }
      .unisync-otp-chip:not([data-theme="dark"]) .meta { color: #4B5361; }
      .unisync-otp-chip:not([data-theme="dark"]) .secondary-btn {
        background: rgba(226, 224, 218, 0.65);
        color: #4B5361;
        border-color: rgba(15, 20, 30, 0.13);
      }
      .unisync-otp-chip:not([data-theme="dark"]) .secondary-btn:hover {
        background: rgba(15, 20, 30, 0.085);
        color: #11141B;
      }
      .unisync-otp-chip:not([data-theme="dark"]) .countdown {
        background: rgba(140, 80, 6, 0.11);
        border-color: rgba(140, 80, 6, 0.34);
        color: #8C5006;
      }
      .unisync-otp-chip:not([data-theme="dark"]) .countdown.urgent {
        background: rgba(169, 47, 76, 0.11);
        border-color: rgba(169, 47, 76, 0.34);
        color: #A92F4C;
      }
    }
    .unisync-otp-chip[data-theme="light"] {
      background: linear-gradient(160deg, rgba(255, 255, 255, 0.99) 0%, rgba(244, 242, 237, 0.98) 100%);
      color: #11141B;
      border-color: rgba(15, 20, 30, 0.13);
      box-shadow: inset 0 1px 1px rgba(255, 255, 255, 0.96), 0 16px 36px -12px rgba(20, 24, 34, 0.18), 0 1px 2px rgba(20, 24, 34, 0.07);
    }
    .unisync-otp-chip[data-theme="light"] .meta { color: #4B5361; }
    .unisync-otp-chip[data-theme="light"] .secondary-btn {
      background: rgba(226, 224, 218, 0.65);
      color: #4B5361;
      border-color: rgba(15, 20, 30, 0.13);
    }
    .unisync-otp-chip[data-theme="light"] .secondary-btn:hover {
      background: rgba(15, 20, 30, 0.085);
      color: #11141B;
    }
    .unisync-otp-chip[data-theme="light"] .countdown {
      background: rgba(140, 80, 6, 0.11);
      border-color: rgba(140, 80, 6, 0.34);
      color: #8C5006;
    }
    .unisync-otp-chip[data-theme="light"] .countdown.urgent {
      background: rgba(169, 47, 76, 0.11);
      border-color: rgba(169, 47, 76, 0.34);
      color: #A92F4C;
    }
    .row {
      display: flex;
      align-items: center;
      gap: 8px;
      flex-wrap: wrap;
    }
    .brand-icon {
      width: 20px;
      height: 20px;
      flex: none;
      display: grid;
      place-items: center;
    }
    .paste-btn {
      flex: 1;
      display: inline-flex;
      align-items: center;
      justify-content: flex-start;
      gap: 6px;
      background: var(--otp-accent, #60A5FA);
      color: var(--otp-on-accent, #04152D);
      border: 0;
      border-radius: 8px;
      padding: 6px 10px;
      font: 600 12px/1.2 "Inter Variable", "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      cursor: pointer;
      white-space: nowrap;
    }
    .paste-btn:hover { background: var(--otp-accent-hover, #3B82F6); }
    .paste-btn:focus-visible,
    .secondary-btn:focus-visible,
    .close-btn:focus-visible {
      outline: 2px solid var(--otp-focus, #60A5FA);
      outline-offset: 2px;
    }
    .code-text {
      font-family: "Geist Mono Variable", "Geist Mono", "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-weight: 600;
    }
    .countdown {
      font-family: "Geist Mono Variable", "Geist Mono", "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 12px;
      font-weight: 600;
      padding: 2px 6px;
      border-radius: 9999px;
      flex: none;
    }
    .close-btn {
      background: transparent;
      border: 0;
      color: inherit;
      opacity: 0.7;
      cursor: pointer;
      width: 24px;
      height: 24px;
      border-radius: 8px;
      display: grid;
      place-items: center;
      padding: 0;
      flex: none;
    }
    .close-btn:hover { opacity: 1; background: rgba(128, 128, 128, 0.16); }
    .meta {
      font-size: 12px;
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 8px;
    }
    .meta-label {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    @media (prefers-reduced-motion: reduce) {
      *, *::before, *::after { animation: none !important; transition: none !important; }
    }
    .announce {
      position: absolute;
      width: 1px;
      height: 1px;
      overflow: hidden;
      clip-path: inset(50%);
    }
    .actions {
      display: flex;
      align-items: center;
      gap: 6px;
      flex-wrap: wrap;
    }
    .secondary-btn {
      border-radius: 8px;
      padding: 3px 7px;
      min-height: 24px;
      font-size: 12px;
      font-weight: 500;
      cursor: pointer;
    }
  `;

  function buildBrandSvg(doc) {
    const logo = globalThis.UNISYNC_OTP_DESIGN?.logo;
    if (!logo) return null;
    const svg = doc.importNode(new DOMParser().parseFromString(logo, "image/svg+xml").documentElement, true);
    svg.setAttribute("width", "18");
    svg.setAttribute("height", "18");
    svg.setAttribute("aria-hidden", "true");
    return svg;
  }

  function buildCloseSvg(doc) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = doc.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("width", "13");
    svg.setAttribute("height", "13");
    svg.setAttribute("fill", "none");
    svg.setAttribute("aria-hidden", "true");
    const path = doc.createElementNS(ns, "path");
    path.setAttribute("d", "M6.5 6.5L17.5 17.5M17.5 6.5L6.5 17.5");
    path.setAttribute("stroke", "currentColor");
    path.setAttribute("stroke-width", "1.75");
    path.setAttribute("stroke-linecap", "round");
    path.setAttribute("stroke-linejoin", "round");
    svg.appendChild(path);
    return svg;
  }

  function createChipController(doc, win, bridge, onAccept) {
    let host = null;
    let shadow = null;
    let chipEl = null;
    let currentTarget = null;
    let currentOtp = null;
    let currentSettings = { enabled: true, burnAfterPaste: false, maskByDefault: false, mutedDomains: [] };
    let revealed = false;
    let countdownTimer = null;
    let primaryButton = null;
    let announcement = null;
    let accepting = false;

    function destroyCountdown() {
      if (countdownTimer) {
        clearInterval(countdownTimer);
        countdownTimer = null;
      }
    }

    function hide() {
      destroyCountdown();
      currentTarget = null;
      currentOtp = null;
      if (host && host.parentNode) {
        host.parentNode.removeChild(host);
      }
      host = null;
      shadow = null;
      chipEl = null;
      primaryButton = null;
      announcement = null;
    }

    function positionChip() {
      if (!chipEl || !currentTarget) return;
      const anchor = currentTarget.anchor || currentTarget.inputs[0];
      if (!anchor || typeof anchor.getBoundingClientRect !== "function") return;
      let rect = anchor.getBoundingClientRect();
      if (currentTarget.kind === "grid" && currentTarget.inputs.length > 1) {
        const firstRect = currentTarget.inputs[0].getBoundingClientRect();
        const lastRect = currentTarget.inputs[currentTarget.inputs.length - 1].getBoundingClientRect();
        rect = {
          left: Math.min(firstRect.left, lastRect.left),
          right: Math.max(firstRect.right, lastRect.right),
          top: Math.min(firstRect.top, lastRect.top),
          bottom: Math.max(firstRect.bottom, lastRect.bottom),
          width: Math.max(firstRect.right, lastRect.right) - Math.min(firstRect.left, lastRect.left),
          height: Math.max(firstRect.bottom, lastRect.bottom) - Math.min(firstRect.top, lastRect.top),
        };
      }
      const viewport = win.visualViewport;
      const vw = viewport?.width || win.innerWidth || 1024;
      const vh = viewport?.height || win.innerHeight || 768;
      const x = viewport?.offsetLeft || 0;
      const y = viewport?.offsetTop || 0;
      const gap = 8;
      chipEl.style.maxWidth = Math.max(0, vw - 2 * gap) + "px";
      chipEl.style.maxHeight = Math.max(0, vh - 2 * gap) + "px";
      const chipRect = typeof chipEl.getBoundingClientRect === "function"
        ? chipEl.getBoundingClientRect()
        : { width: 290, height: 86 };
      const width = chipRect.width || 290;
      const height = chipRect.height || 86;
      let top = rect.bottom + gap;
      if (top + height > y + vh - gap && rect.top - height - gap >= y + gap) {
        top = rect.top - height - gap;
      }
      const left = Math.max(x + gap, Math.min(rect.left, x + vw - width - gap));
      top = Math.max(y + gap, Math.min(top, y + vh - height - gap));
      chipEl.style.position = "fixed";
      chipEl.style.left = Math.round(left) + "px";
      chipEl.style.top = Math.round(top) + "px";
    }

    async function acceptOtp() {
      if (accepting || !currentTarget || !currentOtp) return;
      const otp = currentOtp;
      const expiresAt = otp.expires_at_ms ?? otp.expiresAtMs;
      if (expiresAt && expiresAt <= Date.now()) {
        hide();
        return;
      }
      const target = currentTarget;
      const info = otp.otp_info || otp.otpInfo;
      const code = info?.normalized_code || info?.normalizedCode || info?.code || "";
      accepting = true;
      onAccept?.();
      try {
        // Filling may focus the field again. Ignore that focus until the code
        // has been consumed so a stale candidate cannot reopen the prompt.
        const result = fillOtpTarget(target, code);
        hide();
        if (result.filled && bridge?.consumeOtp) {
          try {
            await bridge.consumeOtp(otp.id, Boolean(currentSettings.burnAfterPaste));
          } catch {
            /* non-fatal */
          }
        }
      } finally {
        accepting = false;
      }
    }

    function render(target, otp, settings) {
      destroyCountdown();
      currentTarget = target;
      currentOtp = otp;
      currentSettings = settings || currentSettings;
      revealed = !currentSettings.maskByDefault;

      if (!host || !host.parentNode) {
        host = doc.createElement("div");
        host.setAttribute("data-unisync-otp-host", "true");
        // Keep the code and controls private to the extension until the user
        // chooses to fill the focused field.
        shadow = host.attachShadow({ mode: "closed" });
        const style = doc.createElement("style");
        style.textContent = CHIP_STYLES;
        shadow.appendChild(style);
        chipEl = doc.createElement("div");
        chipEl.className = "unisync-otp-chip";
        chipEl.setAttribute("role", "dialog");
        chipEl.setAttribute("aria-label", "UniSync verification code auto-fill");
        chipEl.addEventListener("mousedown", (e) => {
          // Keep focus on the OTP input while clicking chip actions
          e.preventDefault();
        });
        announcement = doc.createElement("div");
        announcement.className = "announce";
        announcement.setAttribute("role", "status");
        shadow.append(announcement, chipEl);
        (doc.documentElement || doc.body).appendChild(host);
      }

      const info = otp.otp_info || otp.otpInfo || {};
      const rawCode = info.normalized_code || info.normalizedCode || info.code || "";
      const service = info.service_name || info.serviceName || "Verification code";
      const origin = otp.origin_device_name || otp.source || "";
      const originPart = origin ? ` · from ${origin}` : "";
      const expiresAtMs = otp.expires_at_ms ?? otp.expiresAtMs;

      chipEl.textContent = "";
      const theme = currentSettings.theme === "light" || currentSettings.theme === "dark"
        ? currentSettings.theme
        : win.matchMedia?.("(prefers-color-scheme: light)").matches ? "light" : "dark";
      chipEl.setAttribute("data-theme", theme);
      const palettes = globalThis.UNISYNC_OTP_DESIGN?.accents;
      const accent = (palettes?.[currentSettings.accent] ?? palettes?.indigo)?.[theme];
      if (accent) {
        chipEl.style.setProperty("--otp-accent", accent.solid);
        chipEl.style.setProperty("--otp-on-accent", accent.onSolid);
        chipEl.style.setProperty("--otp-accent-hover", accent.solidHover);
        chipEl.style.setProperty("--otp-focus", accent.ring);
      }
      const live = announcement;
      win.requestAnimationFrame?.(() => {
        if (announcement === live && live) {
          live.textContent = "UniSync verification code available. Press Down Arrow to reach Paste code.";
        }
      });

      const topRow = doc.createElement("div");
      topRow.className = "row";

      const iconWrap = doc.createElement("span");
      iconWrap.className = "brand-icon";
      const brand = buildBrandSvg(doc);
      if (brand) iconWrap.appendChild(brand);

      const pasteBtn = doc.createElement("button");
      pasteBtn.type = "button";
      pasteBtn.className = "paste-btn";
      pasteBtn.title = "Press the down arrow in the code field to reach this button";
      const pastePrefix = doc.createElement("span");
      pastePrefix.textContent = "Paste ";
      const codeSpan = doc.createElement("span");
      codeSpan.className = "code-text";
      codeSpan.setAttribute("aria-hidden", "true");
      const showCode = () => {
        codeSpan.textContent = revealed ? formatOtpCode(rawCode) : maskOtpCode(rawCode);
        pasteBtn.setAttribute("aria-label", revealed ? `Paste code ${formatOtpCode(rawCode)}` : "Paste code");
      };
      showCode();
      pasteBtn.appendChild(pastePrefix);
      pasteBtn.appendChild(codeSpan);
      pasteBtn.addEventListener("click", (event) => {
        if (event.isTrusted) void acceptOtp();
      });

      const countdownEl = doc.createElement("span");
      countdownEl.className = "countdown";
      countdownEl.setAttribute("aria-hidden", "true");

      const updateCountdown = () => {
        if (!host || !host.parentNode) {
          hide();
          return;
        }
        if (!expiresAtMs) {
          countdownEl.style.display = "none";
          return;
        }
        const remaining = expiresAtMs - Date.now();
        if (remaining <= 0) {
          hide();
          return;
        }
        countdownEl.style.display = "";
        countdownEl.textContent = formatCountdown(expiresAtMs);
        countdownEl.classList.toggle("urgent", remaining < 60_000);
      };
      updateCountdown();
      if (!chipEl || !host || !host.parentNode) {
        return;
      }
      if (expiresAtMs) {
        countdownTimer = setInterval(updateCountdown, 1000);
      }

      const closeBtn = doc.createElement("button");
      closeBtn.type = "button";
      closeBtn.className = "close-btn";
      closeBtn.setAttribute("aria-label", "Close UniSync auto-fill");
      closeBtn.appendChild(buildCloseSvg(doc));
      closeBtn.addEventListener("click", hide);

      topRow.append(iconWrap, pasteBtn, countdownEl, closeBtn);
      primaryButton = pasteBtn;

      const metaRow = doc.createElement("div");
      metaRow.className = "meta";
      const metaLabel = doc.createElement("span");
      metaLabel.className = "meta-label";
      const site = info.domain_hint || info.domainHint || "";
      const sitePart = site ? `Code for ${site} · ` : "";
      metaLabel.textContent = `${sitePart}${service}${originPart}`;
      metaRow.appendChild(metaLabel);

      const actionsRow = doc.createElement("div");
      actionsRow.className = "actions";

      if (currentSettings.maskByDefault) {
        const revealBtn = doc.createElement("button");
        revealBtn.type = "button";
        revealBtn.className = "secondary-btn";
        revealBtn.textContent = "Reveal";
        revealBtn.addEventListener("click", () => {
          revealed = !revealed;
          showCode();
          revealBtn.textContent = revealed ? "Hide" : "Reveal";
        });
        actionsRow.appendChild(revealBtn);
      }

      const dismissBtn = doc.createElement("button");
      dismissBtn.type = "button";
      dismissBtn.className = "secondary-btn";
      dismissBtn.textContent = "Not an OTP";
      dismissBtn.addEventListener("click", async () => {
        const id = otp.id;
        hide();
        if (bridge?.dismissOtp) {
          try {
            await bridge.dismissOtp(id, false);
          } catch {
            /* non-fatal */
          }
        }
      });

      const muteBtn = doc.createElement("button");
      muteBtn.type = "button";
      muteBtn.className = "secondary-btn";
      muteBtn.textContent = "Mute site";
      muteBtn.addEventListener("click", async () => {
        hide();
        if (bridge?.muteCurrentSite) {
          try {
            await bridge.muteCurrentSite();
          } catch {
            /* non-fatal */
          }
        }
      });

      actionsRow.append(dismissBtn, muteBtn);
      chipEl.append(topRow, metaRow, actionsRow);
      positionChip();
    }

    return {
      render,
      hide,
      positionChip,
      acceptOtp,
      focusPrimary: () => primaryButton?.focus?.(),
      isVisible: () => Boolean(chipEl && host && host.parentNode),
      isAccepting: () => accepting,
      getCurrentTarget: () => currentTarget,
      getShadowRoot: () => shadow,
      getHostElement: () => host,
    };
  }

  function createRuntimeBridge(extensionApi, hostname) {
    function send(payload) {
      if (typeof globalThis.browser?.runtime?.sendMessage === "function") {
        return globalThis.browser.runtime.sendMessage(payload);
      }
      return new Promise((resolve, reject) => {
        try {
          extensionApi.runtime.sendMessage(payload, (reply) => {
            const err = extensionApi.runtime.lastError;
            if (err) reject(new Error(err.message || String(err)));
            else resolve(reply);
          });
        } catch (err) {
          reject(err);
        }
      });
    }

    return {
      async getActiveOtps() {
        return send({ type: "get_active_otps", hostname });
      },
      async consumeOtp(itemId, burn) {
        return send({ type: "consume_otp", item_id: itemId, burn: Boolean(burn) });
      },
      async dismissOtp(itemId, suppressSender) {
        return send({
          type: "dismiss_otp",
          item_id: itemId,
          suppress_sender: Boolean(suppressSender),
        });
      },
      async muteCurrentSite() {
        return send({ type: "mute_otp_domain", domain: hostname });
      },
    };
  }

  function isCrossOriginFrame(win) {
    try {
      return Boolean(win.top) && win.top !== win && win.top.location.origin !== win.location.origin;
    } catch {
      return true;
    }
  }

  function initContentOtp(doc = document, win = window, customBridge = null) {
    if (!doc || !win || isCrossOriginFrame(win)) return null;
    if (doc.contentType && !/html|xhtml/i.test(doc.contentType)) return null;

    const extensionApi = globalThis.browser ?? globalThis.chrome;
    const hostname = normalizeHostname(win.location?.hostname || "");
    const bridge = customBridge || (extensionApi?.runtime?.sendMessage ? createRuntimeBridge(extensionApi, hostname) : null);
    if (!bridge) return null;

    let requestSeq = 0;
    const chip = createChipController(doc, win, bridge, () => { requestSeq += 1; });

    async function handleTargetInteraction(eventTarget) {
      if (chip.isAccepting()) return;
      const target = detectOtpTarget(eventTarget);
      if (!target) {
        if (chip.isVisible()) {
          const active = chip.getCurrentTarget();
          if (!active || !active.inputs.includes(eventTarget)) {
            chip.hide();
          }
        }
        return;
      }
      const seq = ++requestSeq;
      let resp;
      try {
        resp = await bridge.getActiveOtps();
      } catch {
        return;
      }
      if (seq !== requestSeq) return;
      const settings = resp?.settings || { enabled: true, burnAfterPaste: false, maskByDefault: false, mutedDomains: [] };
      if (settings.enabled === false) {
        chip.hide();
        return;
      }
      if (isDomainMuted(hostname, settings.mutedDomains)) {
        chip.hide();
        return;
      }
      const otp = pickOtp(resp?.items, target, Date.now());
      if (!otp) {
        chip.hide();
        return;
      }
      chip.render(target, otp, settings);
    }

    const onFocusIn = (e) => {
      if (isInputElement(e.target)) {
        void handleTargetInteraction(e.target);
      }
    };
    const onClick = (e) => {
      if (isInputElement(e.target)) {
        void handleTargetInteraction(e.target);
      } else if (chip.isVisible()) {
        const hostEl = doc.querySelector("[data-unisync-otp-host]");
        if (hostEl && !hostEl.contains(e.target)) {
          chip.hide();
        }
      }
    };
    const onFocusOut = (e) => {
      if (!chip.isVisible()) return;
      const next = e.relatedTarget;
      const active = chip.getCurrentTarget();
      if (next && active && active.inputs.includes(next)) return;
      const hostEl = doc.querySelector("[data-unisync-otp-host]");
      if (next && hostEl && hostEl.contains(next)) return;
      setTimeout(() => {
        if (!chip.isVisible()) return;
        const focusedNow = doc.activeElement;
        const curr = chip.getCurrentTarget();
        const liveHost = chip.getHostElement();
        if (focusedNow && curr && curr.inputs.includes(focusedNow)) return;
        if (focusedNow && liveHost && liveHost.contains(focusedNow)) return;
        chip.hide();
      }, 120);
    };
    const onKeyDown = (e) => {
      if (!chip.isVisible()) return;
      if (e.key === "Escape") {
        e.preventDefault();
        const field = chip.getCurrentTarget()?.anchor;
        const fromChip = e.target === chip.getHostElement();
        chip.hide();
        if (fromChip) field?.focus?.();
        return;
      }
      if (e.key === "ArrowDown" && chip.getCurrentTarget()?.inputs.includes(e.target)) {
        e.preventDefault();
        chip.focusPrimary();
      }
    };
    const onReposition = () => {
      if (chip.isVisible()) chip.positionChip();
    };

    doc.addEventListener("focusin", onFocusIn, true);
    doc.addEventListener("click", onClick, true);
    doc.addEventListener("focusout", onFocusOut, true);
    doc.addEventListener("keydown", onKeyDown, true);
    win.addEventListener("scroll", onReposition, true);
    win.addEventListener("resize", onReposition, true);
    win.visualViewport?.addEventListener("resize", onReposition);
    win.visualViewport?.addEventListener("scroll", onReposition);

    return {
      chip,
      handleTargetInteraction,
      destroy() {
        chip.hide();
        doc.removeEventListener("focusin", onFocusIn, true);
        doc.removeEventListener("click", onClick, true);
        doc.removeEventListener("focusout", onFocusOut, true);
        doc.removeEventListener("keydown", onKeyDown, true);
        win.removeEventListener("scroll", onReposition, true);
        win.removeEventListener("resize", onReposition, true);
        win.visualViewport?.removeEventListener("resize", onReposition);
        win.visualViewport?.removeEventListener("scroll", onReposition);
      },
    };
  }

  const api = {
    detectOtpTarget,
    detectSplitOtpGrid,
    isExcludedInput,
    fillOtpTarget,
    setNativeInputValue,
    normalizeOtpCode,
    formatOtpCode,
    maskOtpCode,
    formatCountdown,
    normalizeHostname,
    isDomainMuted,
    pickOtp,
    createChipController,
    initContentOtp,
  };

  if (typeof globalThis !== "undefined") {
    globalThis.__UNISYNC_OTP_AUTOFILL__ = api;
  }
  if (typeof module === "object" && module && module.exports) {
    module.exports = api;
  }

  // Auto-boot inside real browser extension content-script contexts
  if (
    typeof window !== "undefined" &&
    typeof document !== "undefined" &&
    !globalThis.__UNISYNC_OTP_TEST_MODE__ &&
    (globalThis.browser?.runtime?.sendMessage || globalThis.chrome?.runtime?.sendMessage)
  ) {
    initContentOtp(document, window);
  }
})();
