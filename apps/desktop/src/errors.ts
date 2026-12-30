export interface ErrorDescription {
  /** What happened and what to do, in plain words. */
  message: string;
  /** The original text, for support. */
  raw: string;
}

const KNOWN: readonly [RegExp, string][] = [
  [/(invalid|wrong|incorrect|bad).{0,12}\bpin\b|\bpin\b.{0,20}(invalid|wrong|incorrect|did ?n.t match|mismatch|rejected|expired)/i,
    "That PIN didn't work. Check the code on the other device and try again."],
  [/accessibility/i, "UniSync needs Accessibility permission to paste for you. Turn it on in System Settings, then try again."],
  [/no space left|disk (is )?full|not enough (disk )?space|os error 112/i, "This disk is full. Free some space and try again."],
  [/database (is )?(locked|busy)|sqlite.?busy/i, "UniSync is busy saving. Wait a moment and try again."],
  [/pairing via Direct\(.*\) timed out/i,
    "Pairing timed out. Check that both devices are awake and on the same network. On a Mac, check UniSync in System Settings → Privacy & Security → Local Network."],
  [/timed? ?out|deadline.*elapsed/i, "It took too long to answer. Check that the other device is awake and online, then try again."],
  [/connection (refused|reset|closed|lost|aborted)|not connected|unreachable|no route to host|os error (10060|10061|111|113)/i,
    "The other device can't be reached. Check that it's on and online, then try again."],
  [/failed to (fetch|send request)|dns|name resolution|error sending request/i, "UniSync can't reach the internet. Check your connection and try again."],
  [/item not found|clip not found|no such item|unknown item|no longer (exists|available)/i, "This clip is no longer available."],
  [/(access|permission) (is )?denied|not permitted|os error (5|13)\b/i, "The system didn't allow it. Check the permissions for that file or folder."],
  [/no such file|cannot find the (file|path)|os error [23]\b/i, "The file is no longer there."],
];

export function describeError(error: unknown): ErrorDescription {
  const raw = (error instanceof Error ? error.message : typeof error === "string" ? error : String(error ?? "")).trim();
  const text = raw.replace(/^(error:\s*)+/i, "").replace(/\s*\((CD|PRO)-\d+[^)]*\)/g, "")
    // The engine's own name for the devices someone has linked.
    .replace(/\bin Personal Circle\b/g, "in your device group")
    .replace(/\b(?:Personal |Device )?Circle\b/g, "device group");
  const known = KNOWN.find(([pattern]) => pattern.test(text));
  return { message: known ? known[1] : text || "Something went wrong. Try again.", raw: raw || text };
}

/** Shared callbacks pass only a title and detail, so a title that names a failure is shown as one. */
export function isFailureTitle(title: string): boolean {
  return /^(couldn['’]t|could not|can['’]t|some .*(couldn['’]t|failed))|\bfailed\b/i.test(title);
}
