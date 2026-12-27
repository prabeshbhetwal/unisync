import { useCallback, useEffect, useRef, useState } from "react";

/** How long after opening the choice still follows the newest clip while the list loads. */
const OPENING_MS = 700;

type Choice = { scope: string; id: string | null; byPerson: boolean };

/**
 * The chosen row of an overlay list. `ids` are all matching clips, best first. The choice belongs
 * to a clip, not a position, so a clip arriving can't move it. A new `scope` (search, filter or
 * opening) starts at the first match, so a key pressed right after typing acts on a match.
 *
 * Until the person chooses, the first match is chosen. Once they have, no other clip takes its
 * place: when their clip is gone, `chosenId` is null until they choose again.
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

  const kept = choice.scope === scope && choice.id !== null ? choice : null;
  const present = kept !== null && ids.includes(kept.id!);
  const chosenId = present ? kept.id : kept?.byPerson ? null : ids[0] ?? null;

  // Keeps the first row chosen by its clip, once the list has had time to load.
  useEffect(() => {
    if (kept?.byPerson) return;
    const loading = Date.now() - openedAt.current < OPENING_MS;
    const id = present && !loading ? kept.id : ids[0] ?? null;
    if (choice.scope !== scope || choice.id !== id) setChoice({ scope, id, byPerson: false });
  }, [ids, scope]);

  const choose = useCallback((id: string) => setChoice({ scope: scopeRef.current, id, byPerson: true }), []);
  const noteFocus = useCallback((id: string) => setChoice(previous =>
    previous.scope === scopeRef.current && previous.id === id
      ? previous
      : { scope: scopeRef.current, id, byPerson: Date.now() - openedAt.current >= OPENING_MS }), []);
  return { chosenId, choose, noteFocus };
}
