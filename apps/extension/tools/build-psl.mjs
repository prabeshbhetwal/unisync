import { readFile, writeFile } from "node:fs/promises";
import { domainToASCII } from "node:url";
const [, , input, output] = process.argv;
const text = await readFile(input, "utf8");
const version = /^\/\/ VERSION: (.+)$/m.exec(text)?.[1] ?? "unknown";
const rules = [];
for (const line of text.split("\n")) {
  const raw = line.trim().split(/\s+/)[0];
  if (!raw || raw.startsWith("//")) continue;
  const mark = raw.startsWith("!") ? "!" : raw.startsWith("*.") ? "*." : "";
  const ascii = domainToASCII(raw.slice(mark.length));
  if (!/^[a-z0-9.-]+$/.test(ascii)) throw new Error(`unusable rule: ${raw}`);
  rules.push(mark + ascii);
}
rules.sort();
await writeFile(output, `// Generated from the Mozilla Public Suffix List (https://publicsuffix.org/list/), version ${version}.
// This Source Code Form is subject to the terms of the Mozilla Public License, v. 2.0.
// If a copy of the MPL was not distributed with this file, you can obtain one at https://mozilla.org/MPL/2.0/.
// Regenerate with: node apps/extension/tools/build-psl.mjs <public_suffix_list.dat> apps/extension/psl.js
(() => {
  "use strict";
  const RULES = new Set("${rules.join(" ")}".split(" "));

  // The registrable domain ("example.co.uk") of a host name, or "" when it has
  // none: IP addresses, single labels and bare public suffixes.
  function registrableDomain(host) {
    const name = String(host || "").toLowerCase().replace(/\\.+$/, "");
    if (!name || name.includes(":") || /^[0-9.]+$/.test(name)) return "";
    const labels = name.split(".");
    if (labels.length < 2 || labels.some((label) => !label)) return "";
    let suffixLength = 1;
    for (let start = 0; start < labels.length; start++) {
      const candidate = labels.slice(start).join(".");
      if (RULES.has("!" + candidate)) {
        suffixLength = labels.length - start - 1;
        break;
      }
      const length = labels.length - start;
      if (RULES.has(candidate)) suffixLength = Math.max(suffixLength, length);
      if (start > 0 && RULES.has("*." + candidate)) suffixLength = Math.max(suffixLength, length + 1);
    }
    return labels.length > suffixLength ? labels.slice(-(suffixLength + 1)).join(".") : "";
  }

  globalThis.unisyncRegistrableDomain = registrableDomain;
})();
`);
console.log(rules.length, version);
