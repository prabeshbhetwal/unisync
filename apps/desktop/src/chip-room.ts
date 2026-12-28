import { useSyncExternalStore } from "react";

const STEPS: readonly [minWidth: number, chips: number][] = [[1120, 7], [960, 6], [840, 5], [0, 4]];

export function chipsForWidth(width: number): number {
  return STEPS.find(([minWidth]) => width >= minWidth)![1];
}

function subscribe(changed: () => void) {
  window.addEventListener("resize", changed);
  return () => window.removeEventListener("resize", changed);
}

/** How many filters fit beside search. Only a change of step renders, not every pixel of a resize. */
export function useChipRoom(): number {
  return useSyncExternalStore(subscribe, () => chipsForWidth(window.innerWidth), () => chipsForWidth(1120));
}
