import type { FileTransferDto, TransferStatus } from "./types";

const statusOrder: Record<TransferStatus, number> = {
  offered: 0,
  transferring: 1,
  failed: 2,
  completed: 3,
  declined: 3,
  cancelled: 3,
};

function isFinished(transfer: FileTransferDto): boolean {
  return transfer.status === "completed" || transfer.status === "declined" || transfer.status === "cancelled";
}

function isOlder(incoming: FileTransferDto, current: FileTransferDto): boolean {
  // A failed transfer can resume under the same ID with a newer timestamp.
  if (isFinished(current) && incoming.status !== current.status) return true;
  if (incoming.updated_at_ms !== current.updated_at_ms) {
    return incoming.updated_at_ms < current.updated_at_ms;
  }
  // A retry can start in the same millisecond as a failure.
  if (current.status === "failed" && incoming.status !== "failed") return false;
  const incomingOrder = statusOrder[incoming.status];
  const currentOrder = statusOrder[current.status];
  if (incomingOrder !== currentOrder) return incomingOrder < currentOrder;
  return incoming.completed_files < current.completed_files ||
    incoming.transferred_bytes < current.transferred_bytes;
}

export function createTransferFeed(
  listTransfers: () => Promise<FileTransferDto[]>,
  subscribe: (receive: (transfer: FileTransferDto) => void) => Promise<() => void>,
  publish: (transfers: FileTransferDto[]) => void,
) {
  let transfers: FileTransferDto[] = [];
  let pending: Set<string> | undefined;

  function update(next: FileTransferDto[]) {
    transfers = next;
    publish(next);
  }

  function receive(transfer: FileTransferDto) {
    const index = transfers.findIndex(current => current.transfer_id === transfer.transfer_id);
    if (index === -1) {
      // A completion notification can wait on OS download marking. A user may
      // have cleared this transfer in the meantime. Check the current list.
      if (isFinished(transfer) || transfer.status === "failed") {
        void refresh();
        return;
      }
      pending?.add(transfer.transfer_id);
      update([transfer, ...transfers]);
    } else if (!isOlder(transfer, transfers[index])) {
      const next = [...transfers];
      next[index] = transfer;
      update(next);
    }
  }

  async function refresh() {
    const addedWhilePending = new Set<string>();
    const atStart = new Map(transfers.map(transfer => [transfer.transfer_id, transfer]));
    pending = addedWhilePending;
    try {
      const fetched = await listTransfers();
      if (pending !== addedWhilePending) return;

      const currentById = new Map(transfers.map(transfer => [transfer.transfer_id, transfer]));
      const fetchedIds = new Set(fetched.map(transfer => transfer.transfer_id));
      // A read can miss a transfer first seen live while it was pending. Honor other omissions from the
      // backend, including finished transfers that have been cleared.
      const newTransfers = transfers.filter(transfer =>
        addedWhilePending.has(transfer.transfer_id) &&
        !fetchedIds.has(transfer.transfer_id),
      );
      update([...newTransfers, ...fetched.map(transfer => {
        const current = currentById.get(transfer.transfer_id);
        // A failed send and its retry can have the same timestamp. When a
        // transition arrived live during this read, keep that newer observation.
        if (current && current !== atStart.get(transfer.transfer_id) &&
            current.updated_at_ms === transfer.updated_at_ms &&
            (current.status === "failed" || transfer.status === "failed") &&
            !isFinished(transfer)) return current;
        return current && isOlder(transfer, current) ? current : transfer;
      })]);
    } catch {
      // A failed read leaves the last usable list and live updates intact.
    } finally {
      if (pending === addedWhilePending) pending = undefined;
    }
  }

  function start() {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    function loadInitialTransfers() {
      if (!disposed) void refresh();
    }
    // Read once the listener is ready to cover offers sent during registration.
    void subscribe(transfer => {
      if (!disposed) receive(transfer);
    }).then(stop => {
      if (disposed) stop();
      else unlisten = stop;
      loadInitialTransfers();
    }, loadInitialTransfers);
    return () => {
      disposed = true;
      pending = undefined;
      unlisten?.();
    };
  }

  return { refresh, start };
}
