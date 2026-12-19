import { useEffect, useState } from "react";
import QRCode from "qrcode";
import { api } from "./api";
import { IncomingShare, askToJoinTeam } from "./TeamRequests";
import {
  CheckIcon,
  CloseIcon,
  CopyIcon,
  LockIcon,
  ShieldCheckIcon,
  TeamDiamondMark,
  UnlockIcon,
  UsersGroupIcon,
  WifiIcon,
} from "./icons";
import { VerificationMotif } from "./motif";
import type { DiscoveredPeerDto, TeamArrivalOfferDto, TeamCircleDto, TeamJoinPolicy, TeamTtlMode } from "./types";

type Notify = (title: string, detail?: string) => void;

function formatTtlRemaining(expiresAtMs: number | null, ttlMode: TeamTtlMode): string {
  if (ttlMode === "persistent" || !expiresAtMs) return "Persistent";
  const mins = Math.max(0, Math.round((expiresAtMs - Date.now()) / 60_000));
  if (mins >= 60) {
    const hrs = Math.floor(mins / 60);
    const rem = mins % 60;
    return rem > 0 ? `${hrs}h ${rem}m left` : `${hrs}h left`;
  }
  return mins > 0 ? `${mins}m left` : "Expiring";
}

export function TeamsArea({ circles, activeCircleId, offers, onSelectCircle, onOpenCircleModal,
  onSend, onRefresh, notify, children }: {
  circles: TeamCircleDto[];
  activeCircleId: string | null;
  offers: TeamArrivalOfferDto[];
  onSelectCircle: (id: string) => void;
  onOpenCircleModal: (tab: "create" | "invite" | "join") => void;
  onSend: () => void;
  onRefresh: () => Promise<void>;
  notify: Notify;
  children: React.ReactNode;
}) {
  const [people, setPeople] = useState(false);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<string | null>(null);
  const active = circles.find(c => c.team_circle_id === activeCircleId);
  const pending = offers.filter(o => o.team_circle_id === activeCircleId);
  const manage = active?.local_role === "host" || active?.local_role === "co_host";
  const host = active?.local_role === "host";
  async function remove(userId?: string, deviceId?: string) {
    if (!active || busy) return;
    setBusy(true);
    try {
      if (userId) await api.revokeTeamMember(active.team_circle_id, userId, deviceId);
      else await api.leaveTeamCircle(active.team_circle_id, host);
      await onRefresh();
      setConfirm(null);
    } catch {
      notify("Couldn’t change this circle", "Refresh the member list and try again.");
    } finally {
      setBusy(false);
    }
  }
  useEffect(() => { setConfirm(null); }, [activeCircleId, people]);
  return (
    <>
      <div className="dash-toolbar" style={{ flexWrap: "wrap", height: "auto", gap: 8 }}>
        {active && <>
          <select aria-label="Active circle" value={activeCircleId ?? ""} className="btn sm cyan"
            onChange={e => { onSelectCircle(e.target.value); setPeople(false); }}>
            {circles.map(c => {
              const count = offers.filter(o => o.team_circle_id === c.team_circle_id).length;
              return <option key={c.team_circle_id} value={c.team_circle_id}>{c.name}{count ? " (" + count + " waiting)" : ""}</option>;
            })}
          </select>
          <div className="seg">
            <button type="button" className={people ? "" : "on-cyan"} onClick={() => setPeople(false)}>Inbox {pending.length || ""}</button>
            <button type="button" className={people ? "on-cyan" : ""} onClick={() => setPeople(true)}>People ({active.members.length})</button>
          </div>
          <button type="button" className="btn sm cyan-pri" onClick={onSend}>Send…</button>
          {manage && <button type="button" className="btn sm" onClick={() => onOpenCircleModal("invite")}>Invite</button>}
        </>}
        <button type="button" className="btn sm" onClick={() => onOpenCircleModal("create")}>New circle</button>
        <button type="button" className="btn sm" onClick={() => onOpenCircleModal("join")}>Join a circle</button>
      </div>
      {!active ? (
        <div className="welcome-stage">
          <UsersGroupIcon size={28} color="var(--sig-cyan)" />
          <strong>Share with other people</strong>
          <p style={{ maxWidth: 370, textAlign: "center" }}>Create a circle or join one nearby. Only the clips and files you choose to send are shared. Your history stays private.</p>
        </div>
      ) : people ? (
        <div className="master-scroll" style={{ padding: 16, overflowY: "auto" }}>
          <strong>{active.name} · People and devices</strong>
          <p>{formatTtlRemaining(active.expires_at_ms, active.ttl_mode)}</p>
          {active.members.map(member => (
            <section key={member.user_id} className="inbox-bundle">
              <div className="setting-row">
                <strong>{member.display_name}{member.is_self ? " (you)" : ""} · {member.role === "host" ? "Owner" : member.role === "co_host" ? "Co-host" : "Member"}</strong>
                {manage && !member.is_self && member.role !== "host" && (host || member.role === "member") && (
                  <button type="button" className="btn xs rose" disabled={busy}
                    onClick={() => confirm === member.user_id ? void remove(member.user_id) : setConfirm(member.user_id)}>
                    {confirm === member.user_id ? "Confirm removal" : "Remove person"}
                  </button>
                )}
              </div>
              {member.devices.map(device => (
                <div className="setting-row" key={device.device_id}>
                  <span>{device.device_name} · {device.platform} · {device.is_self ? "This device" : device.online ? "Online" : "Offline"}</span>
                  {!device.is_self && member.devices.length > 1 && (member.is_self || (manage && member.role === "member")) && (
                    <button type="button" className="btn xs" disabled={busy}
                      onClick={() => confirm === device.device_id ? void remove(member.user_id, device.device_id) : setConfirm(device.device_id)}>
                      {confirm === device.device_id ? "Confirm removal" : "Remove device"}
                    </button>
                  )}
                </div>
              ))}
            </section>
          ))}
          <button type="button" className="btn sm rose" disabled={busy}
            onClick={() => confirm === "leave" ? void remove() : setConfirm("leave")}>
            {host ? (confirm === "leave" ? "Confirm closing for everyone" : "Close this circle") :
              (confirm === "leave" ? "Confirm leaving" : "Leave circle")}
          </button>
          {confirm && <button type="button" className="btn sm" onClick={() => setConfirm(null)}>Cancel</button>}
        </div>
      ) : <>
        {pending.length > 0 && <div style={{ padding: "8px 16px", maxHeight: "35%", overflowY: "auto" }}>
          {pending.map(offer => <IncomingShare key={offer.dispatch_id} offer={offer} refresh={onRefresh} />)}
        </div>}
        {children}
      </>}
    </>
  );
}

export interface TeamCircleModalProps {
  open: boolean;
  nearby: DiscoveredPeerDto[];
  onRefreshNearby: () => Promise<void>;
  initialTab: "create" | "invite" | "join";
  circles: TeamCircleDto[];
  activeCircleId: string | null;
  onClose: (continuing?: boolean) => void;
  onCircleCreatedOrJoined: (circle: TeamCircleDto) => void;
  notify: Notify;
}

export function TeamCircleModal({
  open,
  nearby,
  onRefreshNearby,
  initialTab,
  circles,
  activeCircleId,
  onClose,
  onCircleCreatedOrJoined,
  notify,
}: TeamCircleModalProps) {
  const [tab, setTab] = useState<"create" | "invite" | "join">(initialTab);
  const [name, setName] = useState("");
  const [error, setError] = useState("");
  const [ttlMode, setTtlMode] = useState<TeamTtlMode>("persistent");
  const [joinPolicy, setJoinPolicy] = useState<TeamJoinPolicy>("code_and_nearby");
  const [allowMeshVpn, setAllowMeshVpn] = useState(false);
  const [stealthMdns, setStealthMdns] = useState(false);
  const [joinCode, setJoinCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [qr, setQr] = useState<{ payload: string; url: string } | null>(null);
  const [copiedCode, setCopiedCode] = useState(false);

  const activeCircle =
    circles.find(c => c.team_circle_id === activeCircleId) ?? circles[0] ?? null;

  useEffect(() => {
    if (open) {
      setTab(initialTab);
      setJoinCode("");
      setError("");
      if (initialTab === "join") void onRefreshNearby();
    }
  }, [open, initialTab, onRefreshNearby]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [open, onClose]);

  useEffect(() => {
    let active = true;
    const payload = activeCircle?.qr_uri;
    setQr(null);
    setCopiedCode(false);
    if (open && tab === "invite" && payload) {
      void QRCode.toDataURL(payload, {
        width: 148,
        margin: 2,
        errorCorrectionLevel: "M",
        color: { dark: "#07090C", light: "#F3F5FA" },
      }).then(
        url => { if (active) setQr({ payload, url }); },
        () => { if (active) setQr(null); },
      );
    } else {
      setQr(null);
    }
    return () => { active = false; };
  }, [open, tab, activeCircle?.team_circle_id, activeCircle?.qr_uri, activeCircle?.room_code]);

  if (!open) return null;

  async function handleCreate() {
    if (!name.trim() || busy) return;
    setBusy(true);
    try {
      const circle = await api.createTeamCircle({
        name: name.trim(),
        ttlMode,
        joinPolicy,
        lanOnly: !allowMeshVpn,
        allowMeshVpn,
        stealthMdns,
      });
      notify(`Created ${circle.name}`, "Invite someone to start sharing.");
      onCircleCreatedOrJoined(circle);
      setName("");
      setError("");
      setTab("invite");
    } catch {
      setError("Couldn’t create this circle. Check its name and try again.");
    } finally {
      setBusy(false);
    }
  }

  async function handleJoin() {
    if (!joinCode.trim() || busy) return;
    setBusy(true);
    try {
      const circle = await api.joinTeamCircleCode(joinCode.trim());
      notify(`Joined ${circle.name}`, "Shared items arrive in Teams.");
      onCircleCreatedOrJoined(circle);
      setJoinCode("");
      onClose(true);
    } catch {
      setError("Couldn’t join. Check the invite and make sure both devices are on the same network.");
    } finally {
      setBusy(false);
    }
  }

  async function handleCopyCode(value: string) {
    try {
      await api.copyValue(value);
    } catch {
      try {
        await navigator.clipboard.writeText(value);
      } catch {
        setError("Couldn’t copy the invite code. You can still read it out.");
        return;
      }
    }
    setCopiedCode(true);
    notify("Room code copied");
    window.setTimeout(() => setCopiedCode(false), 1500);
  }

  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="Team circle setup" onClick={() => onClose()}>
      <div
        className="modal-glass"
        style={{ borderColor: "var(--sig-cyan-bdr)", maxWidth: 486 }}
        onClick={e => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7, color: "var(--sig-cyan)", fontWeight: 650, fontSize: 13.5 }}>
            <TeamDiamondMark size={11} />
            <UsersGroupIcon size={15} active color="var(--sig-cyan)" />
            <span>Teams · Your clipboard history stays private</span>
          </div>
          <button type="button" className="btn xs icon-only" aria-label="Close modal" onClick={() => onClose()}>
            <CloseIcon size={13} />
          </button>
        </div>

        <div className="seg" style={{ alignSelf: "flex-start" }} role="tablist">
          <button type="button" role="tab" className={tab === "create" ? "on-cyan" : ""} onClick={() => setTab("create")}>
            Create a circle
          </button>
          {activeCircle && (
            <button type="button" role="tab" className={tab === "invite" ? "on-cyan" : ""} onClick={() => setTab("invite")}>
              Invite
            </button>
          )}
          <button type="button" role="tab" className={tab === "join" ? "on-cyan" : ""} onClick={() => setTab("join")}>
            Join a circle
          </button>
        </div>

        {error && <div role="alert">{error}</div>}
        {tab === "create" && (
          <form
            style={{ display: "flex", flexDirection: "column", gap: 9 }}
            onSubmit={e => {
              e.preventDefault();
              void handleCreate();
            }}
          >
            <div style={{ width: "100%" }}>
              <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
                <span>Circle name</span>
                <input
                  style={{ width: "100%" }}
                  autoFocus
                  maxLength={64}
                  value={name}
                  onChange={e => setName(e.target.value)}
                  placeholder="e.g. Design Sprint"
                />
              </label>
            </div>

            <div className="setting-row">
              <span className="setting-label">
                <strong>Keep this circle for</strong>
                <small>When the circle ends, unsaved items are removed.</small>
              </span>
              <div className="seg">
                {(
                  [
                    ["ephemeral_4h", "4h"],
                    ["today", "12 hours"],
                    ["persistent", "Until closed"],
                  ] as const
                ).map(([val, lbl]) => (
                  <button
                    key={val}
                    type="button"
                    className={ttlMode === val ? "on-cyan" : ""}
                    onClick={() => setTtlMode(val)}
                  >
                    {lbl}
                  </button>
                ))}
              </div>
            </div>

            <details><summary>More options</summary>
            <div className="setting-row">
              <span className="setting-label">
                <strong>Who can join</strong>
                <small>Allow requests nearby, require an invite or close joining.</small>
              </span>
              <div className="seg">
                {(
                  [
                    ["code_and_nearby", "Code + Nearby"],
                    ["code_or_qr_only", "Code/QR"],
                    ["locked", "Locked"],
                  ] as const
                ).map(([val, lbl]) => (
                  <button
                    key={val}
                    type="button"
                    className={joinPolicy === val ? "on-cyan" : ""}
                    onClick={() => setJoinPolicy(val)}
                  >
                    {lbl}
                  </button>
                ))}
              </div>
            </div>

            <label className="setting-row">
              <span className="setting-label">
                <strong>Allow a private network</strong>
                <small>Off by default. Share only on the same network.</small>
              </span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={allowMeshVpn}
                onChange={e => setAllowMeshVpn(e.target.checked)}
              />
            </label>

            <label className="setting-row">
              <span className="setting-label">
                <strong>Hide this circle nearby</strong>
                <small>Use a QR invite to join a hidden circle.</small>
              </span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={stealthMdns}
                onChange={e => setStealthMdns(e.target.checked)}
              />
            </label>

            </details>
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginTop: 4 }}>
              <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                Only items you send are shared.
              </span>
              <button type="submit" className="btn sm cyan-pri" disabled={busy || !name.trim()}>
                <TeamDiamondMark size={9} />
                {busy ? "Creating…" : "Create circle"}
              </button>
            </div>
          </form>
        )}

        {tab === "invite" && activeCircle && (
          <div style={{ display: "flex", flexDirection: "column", gap: 9 }}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
                padding: 12,
                borderRadius: 14,
                background: "var(--surface-well)",
                border: "1px solid var(--sig-cyan-bdr)",
                flexWrap: "wrap",
              }}
            >
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <span className="caps" style={{ color: "var(--sig-cyan)" }}>
                  {activeCircle.name} ({activeCircle.monogram}) · Invite code
                </span>
                <div className="mono" style={{ fontSize: 25, fontWeight: 720, letterSpacing: "0.10em", color: "var(--ink-1)" }}>
                  {activeCircle.room_code || "Locked"}
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <VerificationMotif seed={activeCircle.team_circle_id} size={36} />
                  <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)", lineHeight: 1.4 }}>
                    Only give this code to people you trust.
                    <br />
                    They can join without another approval.
                  </span>
                </div>
              </div>
              {qr && qr.payload === activeCircle.qr_uri && (
                <div
                  style={{
                    width: 96,
                    height: 96,
                    borderRadius: 12,
                    background: "#F3F5FA",
                    padding: 6,
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    flexShrink: 0,
                  }}
                >
                  <img src={qr.url} alt="Team Circle QR code" style={{ width: "100%", height: "100%", display: "block" }} />
                </div>
              )}
            </div>

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
              <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                {activeCircle.lan_only ? "Nearby only" : "Nearby and private networks"} · {formatTtlRemaining(activeCircle.expires_at_ms, activeCircle.ttl_mode)}
              </span>
              <div style={{ display: "flex", gap: 6 }}>
                {activeCircle.room_code && (
                  <button
                    type="button"
                    className="btn sm cyan"
                    onClick={() => handleCopyCode(activeCircle.room_code!)}
                  >
                    {copiedCode ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
                    {copiedCode ? "Copied" : "Copy Code"}
                  </button>
                )}
                <span className="btn sm" style={{ cursor: "default" }}>
                  {activeCircle.join_policy === "locked" ? <LockIcon size={12} /> : <UnlockIcon size={12} />}
                  {activeCircle.join_policy === "locked" ? "Locked" : "Invites enabled"}
                </span>
              </div>
            </div>
          </div>
        )}

        {tab === "join" && (
          <form
            style={{ display: "flex", flexDirection: "column", gap: 9 }}
            onSubmit={e => {
              e.preventDefault();
              void handleJoin();
            }}
          >
            <div
              style={{
                padding: 10,
                borderRadius: 12,
                background: "var(--surface-well)",
                border: "1px solid var(--rim-lo)",
                display: "flex",
                alignItems: "center",
                gap: 9,
              }}
            >
              <WifiIcon size={16} active color="var(--sig-cyan)" />
              <div style={{ fontSize: 11, color: "var(--ink-2)", lineHeight: 1.45 }}>
                Choose the other person’s device. They can add you to a circle without sharing personal history.
              </div>
            </div>
            <div style={{ maxHeight: 160, overflowY: "auto" }}>
              {nearby.filter(peer => !circles.some(c => c.members.some(m => m.is_self && m.devices.some(d => d.device_id === peer.device_id)))).map(peer => (
                <div className="radar-peer" key={peer.device_id}>
                  <span className="trunc">{peer.device_name} · {peer.platform}</span>
                  <button type="button" className="btn sm cyan" disabled={busy} onClick={async () => {
                    setBusy(true);
                    try {
                      await askToJoinTeam(peer.device_id);
                      onClose(true);
                    } catch {
                      setError("Couldn’t reach this device. Update both apps or try an invite code.");
                    } finally { setBusy(false); }
                  }}>Ask to join</button>
                </div>
              ))}
              <button type="button" className="btn xs" disabled={busy} onClick={() => void onRefreshNearby()}>Scan again</button>
            </div>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="mono" style={{ flex: 1, minWidth: 0 }}
                autoFocus
                value={joinCode}
                onChange={e => setJoinCode(e.target.value)}
                placeholder="6-digit invite code or link"
                aria-label="Team Circle code or URI"
              />
              <button type="submit" className="btn sm cyan-pri" disabled={busy || !joinCode.trim()}>
                <ShieldCheckIcon size={13} />
                {busy ? "Joining…" : "Join"}
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
