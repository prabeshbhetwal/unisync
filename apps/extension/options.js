const extension = globalThis.browser ?? globalThis.chrome;
import { initAppearance } from "./appearance.js";
await initAppearance();
async function check() {
  const result = document.getElementById("bridge");
  try {
    const { desktopActive } = await extension.runtime.sendMessage({
      type: "PROBE_DESKTOP",
    });
    result.textContent = desktopActive
      ? "E2EE · Desktop linked"
      : "Local only · Capture uses the browser clipboard.";
  } catch {
    result.textContent = "Desktop bridge unavailable.";
  }
}
document.getElementById("test").onclick = check;
const state = await extension.runtime.sendMessage({ type: "GET_STATE" });
document.getElementById("count").textContent =
  state.error ||
  state.items.filter((item) => !item.removedUntil).length +
    " clips stored locally.";
void check();
