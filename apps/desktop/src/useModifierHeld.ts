import { useEffect, useState } from "react";
import { isPrimaryModifier } from "./shortcuts";

/** True while Command (macOS) or Ctrl is down, to show number hints only when they work. */
export function useModifierHeld(): boolean {
  const [held, setHeld] = useState(false);
  useEffect(() => {
    const track = (event: KeyboardEvent) => setHeld(isPrimaryModifier(event));
    const clear = () => setHeld(false);
    window.addEventListener("keydown", track, true);
    window.addEventListener("keyup", track, true);
    window.addEventListener("blur", clear);
    return () => {
      window.removeEventListener("keydown", track, true);
      window.removeEventListener("keyup", track, true);
      window.removeEventListener("blur", clear);
    };
  }, []);
  return held;
}
