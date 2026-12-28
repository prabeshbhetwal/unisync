import { useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { api } from "./api";
import { useDialog } from "./dialog";
import { describeError } from "./errors";
import type { TeamArrivalOfferDto, TeamCircleDto, TeamNearbyJoinRequestDto } from "./types";

export type TeamActivity = {
  requests: TeamNearbyJoinRequestDto[];
  waiting: TeamNearbyJoinRequestDto[];
  offers: TeamArrivalOfferDto[];
};

export const emptyActivity: TeamActivity = { requests: [], waiting: [], offers: [] };

export const getTeamActivity = () => invoke<TeamActivity>("team_activity");
export const askToJoinTeam = (deviceId: string) =>
  invoke<TeamNearbyJoinRequestDto>("ask_to_join_team", { deviceId });

// A request to a device has no target circle until its owner chooses one.
// A request made from a specific circle's listing cannot be redirected.
export function eligibleCircles(request: TeamNearbyJoinRequestDto, circles: TeamCircleDto[]) {
  return circles.filter(c =>
    (c.local_role === "host" || c.local_role === "co_host") &&
    c.join_policy === "code_and_nearby" &&
    (request.team_circle_id === "0".repeat(32) || request.team_circle_id === c.team_circle_id));
}

export function TeamRequestDialog({ request, circles, onDecision, onFailure }: {
  request: TeamNearbyJoinRequestDto;
  circles: TeamCircleDto[];
  onDecision: (id?: string) => void;
  onFailure: (message: string) => void;
}) {
  const choices = eligibleCircles(request, circles);
  const chooses = request.team_circle_id === "0".repeat(32);
  const [selected, setSelected] = useState(chooses ? "" : request.team_circle_id);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const circle = choices.find(c => c.team_circle_id === selected);
  const creating = chooses && selected === "new";
  const dialog = useRef<HTMLDivElement>(null);
  // Closing without an answer would leave the other person waiting, so Escape does nothing here.
  useDialog(dialog, { onClose: () => {} });
  async function respond(approve: boolean) {
    if (busy) return;
    setBusy(true);
    try {
      const teamCircleId = circle?.team_circle_id;
      if (approve && !teamCircleId && !(creating && name.trim())) return;
      const created = await invoke<string | null>("respond_team_nearby_join", {
        requestId: request.request_id, approve, verificationCode: request.verification_code,
        teamCircleId: approve && teamCircleId ? teamCircleId : null,
        ...(approve && creating ? { newCircleName: name.trim() } : {}),
      });
      onDecision(approve ? created ?? teamCircleId : undefined);
    } catch {
      if (!approve) {
        // A withdrawn request may disappear before Decline reaches the engine.
        // Only show a retry while that same prompt is still on screen.
        setError("Couldn’t decline this request. Try again.");
        onDecision();
        return;
      }
      const message = "Couldn’t complete this request. Check the team and ask them to try again.";
      setError(message);
      onFailure(message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="Team request" ref={dialog}>
      <div className="modal-glass" style={{ maxWidth: 440 }}>
        <strong style={{ fontSize: 15 }}>{request.display_name} wants to join from {request.device_name}</strong>
        <p>Compare this code on both screens. Only items you choose to send will be shared. Your clipboard history stays private.</p>
        <strong className="mono" style={{ fontSize: 22 }}>{request.verification_code}</strong>
        {chooses ? (
          <select aria-label="Choose a team" value={selected} onChange={e => setSelected(e.target.value)} disabled={busy}>
            <option value="">Choose a team…</option>
            {choices.map(c => <option key={c.team_circle_id} value={c.team_circle_id}>{c.name}</option>)}
            <option value="new">Create a new team…</option>
          </select>
        ) : <strong>{circle?.name ?? "This team is unavailable"}</strong>}
        {creating && <input aria-label="New team name" placeholder="Team name" value={name} maxLength={64}
          onChange={e => setName(e.target.value)} disabled={busy} />}
        {error && <p role="alert" className="inline-alert">{error}</p>}
        <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
          <button className="btn sm" disabled={busy} onClick={() => void respond(false)}>Decline</button>
          <button className="btn sm pri" disabled={busy || (!circle && !(creating && name.trim()))}
            onClick={() => void respond(true)}>{creating ? "Create and add" : "Add to team"}</button>
        </div>
      </div>
    </div>
  );
}

/** The first two things being offered and how many more there are. */
export function offerContents(offer: TeamArrivalOfferDto): string {
  const names = offer.items.slice(0, 2).map(item => item.marked_sensitive
    ? "Private item"
    : (item.file_name || item.preview_text || "").replace(/\s+/g, " ").trim().slice(0, 60) || "Item");
  const more = offer.items.length - names.length;
  return names.join(", ") + (more > 0 ? ` and ${more} more` : "");
}

export function IncomingShare({ offer, refresh }: { offer: TeamArrivalOfferDto; refresh: () => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [answered, setAnswered] = useState(false);
  const [review, setReview] = useState(false);
  async function respond(accept: boolean) {
    if (accept && offer.has_sensitive_items && !review) {
      setReview(true);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await api.respondTeamOffer({ dispatchId: offer.dispatch_id, action: accept ? "accept_all" : "decline" });
      // The answer has been given. A list that cannot refresh yet does not undo it.
      await refresh().catch(() => setAnswered(true));
    } catch (reason) {
      setError(describeError(reason).message);
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="setting-row" style={{ gap: 8 }}>
      <div className="setting-label" style={{ minWidth: 0 }}>
        <strong className="trunc">{offer.sender_display_name} · {offer.sender_device_name}</strong>
        <small>{offer.items.length} {offer.items.length === 1 ? "item" : "items"} for {offer.team_circle_name}
          {offer.has_sensitive_items ? " · May contain private information" : ""}</small>
        <small className="trunc">{offerContents(offer)}</small>
        {error && <small role="alert" className="inline-alert">Couldn’t respond. {error}</small>}
      </div>
      <button className="btn xs" disabled={busy || answered} onClick={() => void respond(false)}>Decline</button>
      <button className="btn xs pri" disabled={busy || answered} onClick={() => void respond(true)}>
        {review ? "Accept anyway" : "Accept"}
      </button>
    </div>
  );
}
