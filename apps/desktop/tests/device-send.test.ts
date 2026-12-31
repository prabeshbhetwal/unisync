import { expect, test } from "bun:test";
import { describeClipSend } from "../src/device-send";

test("a started file transfer does not claim delivery", () => {
  expect(describeClipSend([{ status: "transfer_started" }], "Mac")).toEqual({
    title: "Transfer started to Mac",
    detail: "Check Transfers for progress and delivery",
    tone: "info",
  });
});

test("mixed sends report file offers, text delivery, pending sync, and errors separately", () => {
  const message = describeClipSend([
    { status: "transfer_started" },
    { status: "history_delivered" },
    { status: "history_pending" },
    { status: "failed", error: "Check Space permissions." },
  ], "Mac");
  expect(message.detail).toBe("1 clip queued for transfer · 1 clip delivered · 1 clip awaiting confirmation · 1 clip failed · Check Space permissions.");
});

test("text sends retain delivered and waiting states", () => {
  expect(describeClipSend([{ status: "history_delivered" }], "Phone").title).toBe("Delivered to Phone");
  expect(describeClipSend([{ status: "history_pending" }], "Phone").title).toBe("Waiting for Phone");
});
