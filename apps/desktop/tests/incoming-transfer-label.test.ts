import { expect, test } from "bun:test";
import { incomingTransferLabel } from "../src/file-actions";
import type { FileTransferDto } from "../src/types";

function transfer(overrides: Partial<FileTransferDto> = {}): FileTransferDto {
  return {
    transfer_id: "transfer",
    direction: "incoming",
    peer_device_id: "phone",
    peer_device_name: "Phone",
    entries: [],
    total_files: 1,
    completed_files: 1,
    total_bytes: 100,
    transferred_bytes: 100,
    bytes_per_sec: 0,
    eta_secs: null,
    current_file: null,
    status: "completed",
    note: null,
    save_dir: "/Users/test/Downloads",
    saved_paths: ["/Users/test/Downloads/image.png"],
    error: null,
    created_at_ms: 0,
    updated_at_ms: 1,
    ...overrides,
  };
}

test("a completed auto-accepted transfer is visible without first seeing its offer", () => {
  expect(incomingTransferLabel([transfer()])).toBe("1 transfer received");
});

test("receipts stay visible alongside offers and active transfers", () => {
  expect(incomingTransferLabel([
    transfer({ status: "offered", saved_paths: [] }),
    transfer({ status: "transferring", saved_paths: [] }),
    transfer(),
  ])).toBe("1 incoming transfer · 1 receiving · 1 transfer received");
});

test("outgoing, failed, and unsaved transfers do not appear as received", () => {
  expect(incomingTransferLabel([
    transfer({ direction: "outgoing" }),
    transfer({ status: "failed" }),
    transfer({ saved_paths: [] }),
  ])).toBe("");
});
