import { useRef } from "react";
import { platformName } from "./clips";
import { useDialog } from "./dialog";
import { CloseIcon } from "./icons";
import type { DeliveryReceiptSummary } from "./receipts";

/** Where a clip has been received, device by device. */
export function DeliveryDialog({ title, receipt, onClose }: { title: string; receipt: DeliveryReceiptSummary; onClose: () => void }) {
  const dialog = useRef<HTMLDivElement>(null);
  useDialog(dialog, { onClose });
  return (
    <div className="modal-scrim" onClick={onClose}>
      <div ref={dialog} className="modal-glass" role="dialog" aria-modal="true" aria-labelledby="delivery-title" onClick={event => event.stopPropagation()}>
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 10 }}>
          <div style={{ minWidth: 0 }}>
            <h2 id="delivery-title" className="trunc" style={{ fontSize: 14, fontWeight: 600 }}>{title}</h2>
            <p style={{ fontSize: 12, color: "var(--ink-2)", marginTop: 2 }}>{receipt.summaryText}</p>
          </div>
          <button type="button" className="btn xs icon-only" aria-label="Close" onClick={onClose}>
            <CloseIcon size={12} aria-hidden="true" />
          </button>
        </div>
        <ul className="dev-list" style={{ maxHeight: 260 }}>
          {receipt.rows.map(row => (
            <li className="dev-row" key={row.deviceId}>
              <span className="trunc" style={{ fontSize: 12, fontWeight: 600 }}>
                {row.deviceName} <span style={{ color: "var(--ink-3)", fontWeight: 400 }}>{platformName(row.platform)}</span>
              </span>
              <span style={{ fontSize: 12, flexShrink: 0, color: row.acked ? "var(--ink-1)" : "var(--ink-3)" }}>{row.statusLabel}</span>
            </li>
          ))}
        </ul>
        <div style={{ display: "flex", justifyContent: "flex-end" }}>
          <button type="button" className="btn sm" data-autofocus onClick={onClose}>Close</button>
        </div>
      </div>
    </div>
  );
}
