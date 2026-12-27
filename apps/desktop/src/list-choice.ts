import { useCallback, useEffect, useRef, useState } from "react";

/** How long after opening the choice still follows the newest clip while the list loads. */
const OPENING_MS = 700;

type Choice = { scope: string; id: string | null; byPerson: boolean };

/**
 * The chosen row of an overlay list. The choice belongs to a clip, not a position, so a clip
 * arriving can't move it. A new `scope` (search, filter or opening) starts at the first row, and
 * the id returned is always one of `ids`, so a key pressed right after typing acts on a match.
 *
 * `choose` is a choice the person made. `noteFocus` follows keyboard focus, which can also return
 * to an old row by itself when the window opens.
 */
export function useListChoice(ids: readonly string[], scope: string, opening: number): {
  chosenId: string | null;
  choose: (id: string) => void;
  noteFocus: (id: string) => void;
} {
  const [choice, setChoice] = useState<Choice>({ scope, id: null, byPerson: false });
  const scopeRef = useRef(scope);
  scopeRef.current = scope;
  const openedAt = useRef(0);
  useEffect(() => { openedAt.current = Date.now(); }, [opening]);

  const current = choice.scope === scope && choice.id !== null && ids.includes(choice.id) ? choice : null;
  const chosenId = current?.id ?? ids[0] ?? null;

  // Keeps the first row chosen by its clip, once the list has had time to load.
  useEffect(() => {
    const loading = Date.now() - openedAt.current < OPENING_MS;
    const id = current && (current.byPerson || !loading) ? current.id : ids[0] ?? null;
    if (choice.scope !== scope || choice.id !== id) setChoice({ scope, id, byPerson: false });
  }, [ids, scope]);

  const choose = useCallback((id: string) => setChoice({ scope: scopeRef.current, id, byPerson: true }), []);
  const noteFocus = useCallback((id: string) => setChoice(previous =>
    previous.scope === scopeRef.current && previous.id === id ? previous : { scope: scopeRef.current, id, byPerson: false }), []);
  return { chosenId, choose, noteFocus };
}
