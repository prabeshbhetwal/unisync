import { api } from "./api";

/** On a Mac without the permission, choosing a clip only copies it. This says so and opens the way to change it. */
export function PastePermissionButton({ onProblem }: { onProblem: (error: unknown) => void }) {
  return (
    <button
      type="button"
      className="foot-link"
      title="Clips are only copied until macOS lets UniSync paste. Turn UniSync on under Privacy & Security, Accessibility."
      onClick={() => void api.requestPastePermission().catch(onProblem)}
    >
      <span className="dot amb" aria-hidden="true" />
      Copies only. Turn on pasting
    </button>
  );
}
