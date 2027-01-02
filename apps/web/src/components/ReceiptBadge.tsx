import { useEffect, useRef } from "react";
import type { ReceiptInfo, ReceiptState } from "../clips";

export function ReceiptGlyph({ state }: { state: ReceiptState }) {
  if (state === "limit") {
    return (
      <svg className="tc-svg" viewBox="0 0 10 10" aria-hidden="true">
        <path d="M5 2v5.5M2.7 5.3 5 7.6 7.3 5.3" />
      </svg>
    );
  }
  if (state === "local") {
    return (
      <svg className="tc-svg" viewBox="0 0 10 10" aria-hidden="true">
        <path d="M2.5 5.3 4.3 7.1 7.7 3.3" />
      </svg>
    );
  }
  return (
    <svg className="tc-svg" viewBox="0 0 12 10" aria-hidden="true">
      <path d="M1.3 5.3 3.1 7.1 6.3 3.3" />
      <path d="M4.6 5.3 6.4 7.1 10.2 3.1" />
    </svg>
  );
}

export function ReceiptBadge({
  receipt,
  open,
  onToggle,
  onClose,
}: {
  receipt: ReceiptInfo;
  open: boolean;
  onToggle: () => void;
  onClose: () => void;
}) {
  const wrapRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      if (wrapRef.current && !wrapRef.current.contains(e.target as Node)) {
        onClose();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [open, onClose]);

  return (
    <div
      ref={wrapRef}
      className="receipt-wrap"
      onClick={(e) => e.stopPropagation()}
    >
      <button
        type="button"
        className={`tick-circle tick-hit rc-${receipt.state}`}
        title={`${receipt.label} — ${receipt.detail}`}
        aria-label={`Delivery receipt: ${receipt.label}. ${receipt.detail}`}
        aria-expanded={open}
        onClick={onToggle}
      >
        <span
          className={`tick-circle tick-visual rc-${receipt.state}`}
          aria-hidden="true"
        >
          <ReceiptGlyph state={receipt.state} />
        </span>
      </button>
      {open && (
        <div
          className="receipt-flyout open"
          role="dialog"
          aria-label="Delivery receipt breakdown"
        >
          <div className="rp-head">
            <strong>{receipt.label}</strong>
            <span>{receipt.shortLabel}</span>
          </div>
          <div className="rp-rows">
            {receipt.devices.map((dev, idx) => (
              <div className="rp-row" key={`${dev.name}-${idx}`}>
                <span className="rp-l">
                  <span
                    className={`tick-circle tick-static rc-${dev.state}`}
                    aria-hidden="true"
                  >
                    <ReceiptGlyph state={dev.state} />
                  </span>
                  <span className="rp-name">{dev.name}</span>
                </span>
                <span className="rp-r">{dev.status}</span>
              </div>
            ))}
          </div>
          <div className="rp-foot">
            <span>{receipt.detail}</span>
          </div>
        </div>
      )}
    </div>
  );
}
