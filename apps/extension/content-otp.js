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

  function domainMatchScore(pageHostname, domainHint, serviceName) {
    const host = normalizeHostname(pageHostname);
    if (!host) return 0;
    const hint = normalizeHostname(domainHint);
    if (hint) {
      if (host === hint) return 300;
      if (host.endsWith("." + hint) || hint.endsWith("." + host)) return 200;
      const hintStem = hint.split(".")[0];
      if (hintStem && hintStem.length >= 3 && host.split(".").includes(hintStem)) {
        return 120;
      }
    }
    if (serviceName) {
      const svc = String(serviceName)
        .trim()
        .toLowerCase()
        .replace(/[^a-z0-9]/g, "");
      if (svc.length >= 3) {
        const hostCompact = host.replace(/[^a-z0-9.]/g, "");
        if (hostCompact.split(".").some((part) => part === svc || part.includes(svc))) {
          return 100;
        }
      }
    }
    return 0;
  }

  function isDomainMuted(hostname, mutedDomains) {
    const host = normalizeHostname(hostname);
    if (!host || !Array.isArray(mutedDomains) || !mutedDomains.length) return false;
    return mutedDomains.some((entry) => {
      const muted = normalizeHostname(entry);
      return Boolean(muted) && (host === muted || host.endsWith("." + muted));
    });
  }

  function rankOtpsForHostname(items, hostname, now = Date.now()) {
    const scored = [];
    for (const item of items || []) {
      const otp = item?.otp_info || item?.otpInfo;
      if (!otp) continue;
      const normalized = otp.normalized_code || otp.normalizedCode || normalizeOtpCode(otp.code);
      if (!normalized) continue;
      const exp = item.expires_at_ms ?? item.expiresAtMs;
      if (typeof exp === "number" && Number.isFinite(exp) && exp > 0 && exp <= now) continue;
      const score = domainMatchScore(
        hostname,
        otp.domain_hint || otp.domainHint,
        otp.service_name || otp.serviceName,
      );
      const ts =
        item.updated_ms ??
        item.created_ms ??
        item.updatedAt ??
        item.createdAt ??
        item.updated ??
        item.created ??
        0;
      scored.push({ item, score, ts, conf: Number(otp.confidence) || 0 });
    }
    scored.sort((a, b) => b.score - a.score || b.ts - a.ts || b.conf - a.conf);
    return scored.map((entry) => entry.item);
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

  function isStrictSingleCharBox(input) {
    const maxLenAttr = getAttr(input, "maxlength").trim();
    if (maxLenAttr === "1" || input.maxLength === 1) return true;
    const sizeAttr = getAttr(input, "size").trim();
    if (sizeAttr === "1" || input.size === 1) return true;
    const pattern = getAttr(input, "pattern").trim();
    return /^\^?(?:\[0-9\]|\\d|\[0-9a-zA-Z\]|\[a-zA-Z0-9\])(?:\{1\})?\$?$/.test(pattern);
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
          const allStrict = visibleEditable.every(isStrictSingleCharBox);
          const containerMeta = splitIdentifierWords(
            [
              getAttr(container, "class"),
              getAttr(container, "id"),
              getAttr(container, "aria-label"),
              getAttr(container, "data-testid"),
              ...visibleEditable.map((el) => collectInputMetadata(el)),
            ].join(" "),
          );
          const hasExplicitOtp = visibleEditable.some((el) =>
            getAutocompleteTokens(el).includes("one-time-code"),
          );
          const hasNumericMode = visibleEditable.every((el) => {
            const mode = getAttr(el, "inputmode").trim().toLowerCase();
            const t = getAttr(el, "type").trim().toLowerCase();
            return mode === "numeric" || mode === "decimal" || t === "tel" || t === "number";
          });
          if (RE_EXCLUDED_CARD_OR_SENSITIVE.test(containerMeta) && !hasExplicitOtp) {
            return null;
          }
          if (allStrict || hasExplicitOtp || (hasNumericMode && RE_POSITIVE_OTP.test(containerMeta))) {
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
      const chars = Array.from(code).slice(0, boxes.length);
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
      font-family: Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif !important;
    }
    .unisync-otp-chip {
      pointer-events: auto;
      display: inline-flex;
      flex-direction: column;
      gap: 6px;
      min-width: 260px;
      max-width: min(360px, calc(100vw - 16px));
      padding: 10px 12px;
      border-radius: 12px;
      background: #ffffff;
      color: #17191e;
      border: 1px solid #dedad0;
      box-shadow: 0 8px 24px -6px rgba(20, 22, 28, 0.18), 0 2px 6px rgba(20, 22, 28, 0.08);
      font-size: 13px;
      line-height: 1.35;
      box-sizing: border-box;
      font-variant-numeric: tabular-nums;
    }
    @media (prefers-color-scheme: dark) {
      .unisync-otp-chip:not([data-theme="light"]) {
        background: #1b1e26;
        color: #f4f5f7;
        border-color: #323746;
        box-shadow: 0 12px 30px -6px rgba(0, 0, 0, 0.55), 0 2px 8px rgba(0, 0, 0, 0.35);
      }
      .unisync-otp-chip:not([data-theme="light"]) .meta {
        color: #9da4b3;
      }
      .unisync-otp-chip:not([data-theme="light"]) .secondary-btn {
        background: #252936;
        color: #c7ccd8;
        border-color: #373d4f;
      }
      .unisync-otp-chip:not([data-theme="light"]) .secondary-btn:hover {
        background: #2f3545;
      }
      .unisync-otp-chip:not([data-theme="light"]) .countdown {
        background: #262b38;
        color: #c9d1e0;
      }
    }
    .unisync-otp-chip[data-theme="dark"] {
      background: #1b1e26;
      color: #f4f5f7;
      border-color: #323746;
      box-shadow: 0 12px 30px -6px rgba(0, 0, 0, 0.55), 0 2px 8px rgba(0, 0, 0, 0.35);
    }
    .unisync-otp-chip[data-theme="dark"] .meta { color: #9da4b3; }
    .unisync-otp-chip[data-theme="dark"] .secondary-btn {
      background: #252936;
      color: #c7ccd8;
      border-color: #373d4f;
    }
    .unisync-otp-chip[data-theme="dark"] .countdown {
      background: #262b38;
      color: #c9d1e0;
    }
    .row {
      display: flex;
      align-items: center;
      gap: 8px;
    }
    .brand-icon {
      width: 18px;
      height: 18px;
      flex: none;
      border-radius: 5px;
      background: #4b48e0;
      color: #ffffff;
      display: grid;
      place-items: center;
    }
    .paste-btn {
      flex: 1;
      display: inline-flex;
      align-items: center;
      justify-content: flex-start;
      gap: 6px;
      background: #4b48e0;
      color: #ffffff;
      border: 0;
      border-radius: 8px;
      padding: 6px 10px;
      font: 600 13px/1.2 Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      cursor: pointer;
      white-space: nowrap;
    }
    .paste-btn:hover { background: #3f3ccb; }
    .paste-btn:focus-visible,
    .secondary-btn:focus-visible,
    .close-btn:focus-visible {
      outline: 2px solid #4b48e0;
      outline-offset: 2px;
    }
    .code-text {
      font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      letter-spacing: 0.06em;
      font-weight: 700;
    }
    .countdown {
      font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
      font-size: 11px;
      font-weight: 600;
      padding: 2px 6px;
      border-radius: 99px;
      background: #f2f0ea;
      color: #4b505b;
      flex: none;
    }
    .countdown.urgent {
      background: #fee2e2;
      color: #b91c1c;
    }
    .close-btn {
      background: transparent;
      border: 0;
      color: inherit;
      opacity: 0.65;
      cursor: pointer;
      font-size: 16px;
      line-height: 1;
      width: 24px;
      height: 24px;
      border-radius: 6px;
      display: grid;
      place-items: center;
      padding: 0;
      flex: none;
    }
    .close-btn:hover { opacity: 1; background: rgba(128, 128, 128, 0.14); }
    .meta {
      font-size: 11px;
      color: #5d626e;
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
    .actions {
      display: flex;
      align-items: center;
      gap: 6px;
      flex-wrap: wrap;
    }
    .secondary-btn {
      background: #f6f4ef;
      color: #4b505b;
      border: 1px solid #dedad0;
      border-radius: 6px;
      padding: 3px 7px;
      font-size: 11px;
      font-weight: 500;
      cursor: pointer;
    }
    .secondary-btn:hover { background: #ece8e0; }
  `;

  function buildBrandSvg(doc) {
    const ns = "http://www.w3.org/2000/svg";
    const svg = doc.createElementNS(ns, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("width", "12");
    svg.setAttribute("height", "12");
    svg.setAttribute("fill", "none");
    svg.setAttribute("aria-hidden", "true");
    const path = doc.createElementNS(ns, "path");
    path.setAttribute(
      "d",
      "M8 1.5L13.5 4.7V11.3L8 14.5L2.5 11.3V4.7L8 1.5ZM8 5.2V10.8M5.4 7.8L8 10.4L10.6 7.8",
    );
    path.setAttribute("stroke", "currentColor");
    path.setAttribute("stroke-width", "1.6");
    path.setAttribute("stroke-linecap", "round");
    path.setAttribute("stroke-linejoin", "round");
    svg.appendChild(path);
    return svg;
  }

  function createChipController(doc, win, bridge) {
    let host = null;
    let shadow = null;
    let chipEl = null;
    let currentTarget = null;
    let currentOtp = null;
    let currentSettings = { enabled: true, burnAfterPaste: false, maskByDefault: false, mutedDomains: [] };
    let revealed = false;
    let countdownTimer = null;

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
      const vw = win.innerWidth || 1024;
      const vh = win.innerHeight || 768;
      const chipRect = typeof chipEl.getBoundingClientRect === "function"
        ? chipEl.getBoundingClientRect()
        : { width: 290, height: 86 };
      const width = chipRect.width || 290;
      const height = chipRect.height || 86;
      const gap = 8;
      let top = rect.bottom + gap;
      if (top + height > vh - 8 && rect.top - height - gap >= 8) {
        top = rect.top - height - gap;
      }
      const left = Math.max(8, Math.min(rect.left, vw - width - 8));
      chipEl.style.position = "fixed";
      chipEl.style.left = `${Math.round(left)}px`;
      chipEl.style.top = `${Math.round(Math.max(8, top))}px`;
    }

    async function acceptOtp() {
      if (!currentTarget || !currentOtp) return;
      const otp = currentOtp;
      const target = currentTarget;
      const info = otp.otp_info || otp.otpInfo;
      const code = info?.normalized_code || info?.normalizedCode || info?.code || "";
      const result = fillOtpTarget(target, code);
      hide();
      if (result.filled && bridge?.consumeOtp) {
        try {
          await bridge.consumeOtp(otp.id, Boolean(currentSettings.burnAfterPaste));
        } catch {
          /* non-fatal */
        }
      }
    }

    function render(target, otp, settings) {
      destroyCountdown();
      currentTarget = target;
      currentOtp = otp;
      currentSettings = settings || currentSettings;
      revealed = !currentSettings.maskByDefault;

      if (!host) {
        host = doc.createElement("div");
        host.setAttribute("data-unisync-otp-host", "true");
        shadow = host.attachShadow({ mode: "open" });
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
        shadow.appendChild(chipEl);
        (doc.documentElement || doc.body).appendChild(host);
      }

      const info = otp.otp_info || otp.otpInfo || {};
      const rawCode = info.normalized_code || info.normalizedCode || info.code || "";
      const service = info.service_name || info.serviceName || "Verification code";
      const origin = otp.origin_device_name || otp.source || "";
      const originPart = origin ? ` · from ${origin}` : "";
      const expiresAtMs = otp.expires_at_ms ?? otp.expiresAtMs;

      chipEl.textContent = "";
      if (currentSettings.theme === "dark" || currentSettings.theme === "light") {
        chipEl.setAttribute("data-theme", currentSettings.theme);
      } else {
        chipEl.removeAttribute("data-theme");
      }

      const topRow = doc.createElement("div");
      topRow.className = "row";

      const iconWrap = doc.createElement("span");
      iconWrap.className = "brand-icon";
      iconWrap.appendChild(buildBrandSvg(doc));

      const pasteBtn = doc.createElement("button");
      pasteBtn.type = "button";
      pasteBtn.className = "paste-btn";
      const pastePrefix = doc.createElement("span");
      pastePrefix.textContent = "Paste ";
      const codeSpan = doc.createElement("span");
      codeSpan.className = "code-text";
      codeSpan.textContent = revealed ? formatOtpCode(rawCode) : maskOtpCode(rawCode);
      pasteBtn.appendChild(pastePrefix);
      pasteBtn.appendChild(codeSpan);
      pasteBtn.addEventListener("click", () => void acceptOtp());

      const countdownEl = doc.createElement("span");
      countdownEl.className = "countdown";

      const updateCountdown = () => {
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
      if (expiresAtMs) {
        countdownTimer = setInterval(updateCountdown, 1000);
      }

      const closeBtn = doc.createElement("button");
      closeBtn.type = "button";
      closeBtn.className = "close-btn";
      closeBtn.setAttribute("aria-label", "Close UniSync auto-fill");
      closeBtn.textContent = "×";
      closeBtn.addEventListener("click", hide);

      topRow.append(iconWrap, pasteBtn, countdownEl, closeBtn);

      const metaRow = doc.createElement("div");
      metaRow.className = "meta";
      const metaLabel = doc.createElement("span");
      metaLabel.className = "meta-label";
      metaLabel.textContent = `${service}${originPart}`;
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
          codeSpan.textContent = revealed ? formatOtpCode(rawCode) : maskOtpCode(rawCode);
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
      isVisible: () => Boolean(chipEl && host && host.parentNode),
      getCurrentTarget: () => currentTarget,
      getShadowRoot: () => shadow,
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

  function initContentOtp(doc = document, win = window, customBridge = null) {
    if (!doc || !win) return null;
    if (doc.contentType && !/html|xhtml/i.test(doc.contentType)) return null;

    const extensionApi = globalThis.browser ?? globalThis.chrome;
    const hostname = normalizeHostname(win.location?.hostname || "");
    const bridge = customBridge || (extensionApi?.runtime?.sendMessage ? createRuntimeBridge(extensionApi, hostname) : null);
    if (!bridge) return null;

    const chip = createChipController(doc, win, bridge);
    let requestSeq = 0;

    async function handleTargetInteraction(eventTarget) {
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
      const ranked = rankOtpsForHostname(resp?.items || [], hostname, Date.now());
      if (!ranked.length) {
        chip.hide();
        return;
      }
      chip.render(target, ranked[0], settings);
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
        if (focusedNow && curr && curr.inputs.includes(focusedNow)) return;
        if (focusedNow && hostEl && hostEl.contains(focusedNow)) return;
        chip.hide();
      }, 120);
    };
    const onKeyDown = (e) => {
      if (!chip.isVisible()) return;
      if (e.key === "Escape") {
        e.preventDefault();
        chip.hide();
        return;
      }
      if (e.key === "Enter") {
        const curr = chip.getCurrentTarget();
        const isOnTarget = curr && curr.inputs.includes(e.target);
        const allEmpty = curr && curr.inputs.every((inp) => !String(inp.value || "").trim());
        if (isOnTarget && allEmpty) {
          e.preventDefault();
          void chip.acceptOtp();
        }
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
    domainMatchScore,
    isDomainMuted,
    rankOtpsForHostname,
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
