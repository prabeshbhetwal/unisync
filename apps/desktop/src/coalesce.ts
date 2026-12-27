export interface Coalescer {
  schedule: () => void;
  /** Runs now and drops anything scheduled. */
  flush: () => void;
  cancel: () => void;
}

/**
 * Joins bursts of events into one call: it waits for `waitMs` of quiet, but never longer than
 * `maxWaitMs` from the first event, so a steady stream cannot postpone the call for ever.
 */
export function createCoalescer(run: () => void, { waitMs, maxWaitMs }: { waitMs: number; maxWaitMs: number }): Coalescer {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let deadline = 0;
  const cancel = () => {
    clearTimeout(timer);
    timer = undefined;
    deadline = 0;
  };
  const flush = () => {
    cancel();
    run();
  };
  return {
    cancel,
    flush,
    schedule: () => {
      const now = Date.now();
      if (!deadline) deadline = now + maxWaitMs;
      // Past the deadline the pending timer must be left to fire, however busy the event loop is.
      else if (now >= deadline) return;
      clearTimeout(timer);
      timer = setTimeout(flush, Math.max(0, Math.min(waitMs, deadline - now)));
    },
  };
}
