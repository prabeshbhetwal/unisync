import { expect, test } from "bun:test";
import { createTransferFeed } from "../src/transfer-feed";
import type { FileTransferDto } from "../src/types";

function transfer(id: string, overrides: Partial<FileTransferDto> = {}): FileTransferDto {
  return {
    transfer_id: id,
    direction: "incoming",
    peer_device_id: id,
    peer_device_name: id,
    entries: [{ file_index: 0, relative_path: "example.txt", size_bytes: 100, is_dir: false }],
    total_files: 1,
    completed_files: 0,
    total_bytes: 100,
    transferred_bytes: 0,
    bytes_per_sec: 0,
    eta_secs: null,
    current_file: null,
    status: "offered",
    note: null,
    save_dir: null,
    saved_paths: [],
    error: null,
    created_at_ms: 10,
    updated_at_ms: 10,
    ...overrides,
  };
}

function setup(waitToListen = false) {
  const reads: ((snapshot: FileTransferDto[]) => void)[] = [];
  let visible: FileTransferDto[] = [];
  let listener: ((row: FileTransferDto) => void) | undefined;
  let finishListening!: () => void;
  const ready = new Promise<void>(resolve => { finishListening = resolve; });
  const feed = createTransferFeed(
    () => new Promise(resolve => { reads.push(resolve); }),
    async receive => {
      if (waitToListen) await ready;
      listener = receive;
      return () => { listener = undefined; };
    },
    next => { visible = next; },
  );
  const stop = feed.start();
  return {
    feed, stop, reads, finishListening,
    emit: (row: FileTransferDto) => listener?.(row),
    visible: () => visible,
  };
}

test("the startup read waits for the listener and keeps incoming offers that arrive during the read", async () => {
  const app = setup(true);
  expect(app.reads).toHaveLength(0);
  app.finishListening();
  await Promise.resolve();
  await Promise.resolve();
  expect(app.reads).toHaveLength(1);

  const offerBeforeListener = transfer("synthetic Mac");
  const newLinuxOffer = transfer("synthetic Linux");
  const newPcOffer = transfer("synthetic PC");
  app.emit(newLinuxOffer);
  app.emit(newPcOffer);
  app.reads[0]([offerBeforeListener]);
  await Promise.resolve();
  expect(app.visible()).toEqual([newPcOffer, newLinuxOffer, offerBeforeListener]);
});

test("stale refreshes and late events cannot roll back progress or completion", async () => {
  const app = setup();
  await Promise.resolve();
  const offer = transfer("transfer");
  app.reads[0]([offer]);
  await Promise.resolve();
  const read = app.feed.refresh();
  const progress = { ...offer, status: "transferring", transferred_bytes: 60 } as const;
  app.emit(progress);
  app.reads[1]([{ ...progress, transferred_bytes: 20 }]);
  await read;
  expect(app.visible()).toEqual([progress]);

  const laterRead = app.feed.refresh();
  const completed = { ...progress, status: "completed", transferred_bytes: 100, completed_files: 1 } as const;
  app.emit(completed);
  app.reads[2]([offer]);
  await laterRead;
  app.emit(progress);
  expect(app.visible()).toEqual([completed]);
});

test("a newer snapshot can advance beyond a live event and resume a failed transfer", async () => {
  const app = setup();
  await Promise.resolve();
  const progress = transfer("transfer", { status: "transferring", transferred_bytes: 60 });
  app.emit(progress);
  const failed = { ...progress, status: "failed", updated_at_ms: 11 } as const;
  app.reads[0]([failed]);
  await Promise.resolve();
  expect(app.visible()).toEqual([failed]);

  const resumed = { ...progress, updated_at_ms: 12 };
  app.emit(resumed);
  app.emit(failed);
  expect(app.visible()).toEqual([resumed]);
});

test("a transfer that arrives and finishes during a read stays visible until a later read omits it", async () => {
  const app = setup();
  await Promise.resolve();
  const offer = transfer("quick-transfer");
  const finished = { ...offer, status: "completed", transferred_bytes: 100, completed_files: 1 } as const;
  app.emit(offer);
  app.emit(finished);
  app.reads[0]([]);
  await Promise.resolve();
  expect(app.visible()).toEqual([finished]);

  const read = app.feed.refresh();
  app.reads[1]([]);
  await read;
  expect(app.visible()).toEqual([]);
});

test("a newer snapshot removes cleared and out-of-scope transfers without accepting an older read", async () => {
  const app = setup();
  await Promise.resolve();
  const finished = transfer("cleared", { status: "completed" });
  const outOfScope = transfer("revoked");
  app.reads[0]([finished, outOfScope]);
  await Promise.resolve();

  const staleRead = app.feed.refresh();
  const latestRead = app.feed.refresh();
  app.emit({ ...outOfScope, status: "transferring", transferred_bytes: 50 });
  app.reads[2]([]);
  await latestRead;
  app.reads[1]([finished, outOfScope]);
  await staleRead;
  expect(app.visible()).toEqual([]);
});

test("a delayed download marker cannot bring back an already cleared receipt", async () => {
  const app = setup();
  await Promise.resolve();
  const completed = transfer("closed", { status: "completed", saved_paths: ["scan.png"] });
  app.reads[0]([completed]);
  await Promise.resolve();
  const read = app.feed.refresh();
  app.reads[1]([]);
  await read;
  app.emit(completed);
  expect(app.visible()).toEqual([]);
  app.reads[2]([]);
  await Promise.resolve();
  expect(app.visible()).toEqual([]);
});

test("a late failure cannot resurrect a cleared send", async () => {
  const app = setup();
  await Promise.resolve();
  const failed = transfer("forgotten", { status: "failed" });
  app.reads[0]([failed]);
  await Promise.resolve();
  const refresh = app.feed.refresh();
  app.reads[1]([]);
  await refresh;
  app.emit(failed);
  expect(app.visible()).toEqual([]);
  app.reads[2]([]);
  await Promise.resolve();
  expect(app.visible()).toEqual([]);
});

test("a same-millisecond failure or retry wins over a read already in progress", async () => {
  const app = setup();
  await Promise.resolve();
  const offer = transfer("started");
  const failed = transfer("started", { status: "failed" });
  app.reads[0]([offer]);
  await Promise.resolve();
  const beforeFailure = app.feed.refresh();
  app.emit(failed);
  app.reads[1]([offer]);
  await beforeFailure;
  expect(app.visible()).toEqual([failed]);
  const beforeRetry = app.feed.refresh();
  app.emit(offer);
  app.reads[2]([failed]);
  await beforeRetry;
  expect(app.visible()).toEqual([offer]);
});

test("a failed transfer can retry in the same millisecond and completion stays terminal", async () => {
  const app = setup();
  await Promise.resolve();
  const failed = transfer("retry", { status: "failed" });
  app.reads[0]([failed]);
  await Promise.resolve();
  const offered = transfer("retry");
  app.emit(offered);
  expect(app.visible()).toEqual([offered]);
  const done = transfer("retry", { status: "completed", updated_at_ms: 11 });
  app.emit(done);
  app.emit({ ...failed, updated_at_ms: 12 });
  expect(app.visible()).toEqual([done]);
});

test("stopping the feed drops pending read results and unregisters live updates", async () => {
  const app = setup();
  await Promise.resolve();
  app.stop();
  const offer = transfer("transfer");
  app.emit(offer);
  app.reads[0]([offer]);
  await Promise.resolve();
  expect(app.visible()).toEqual([]);
});
