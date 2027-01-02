import { useCallback, useEffect, useRef, useState } from "react";
import QRCode from "qrcode";
import { api } from "./api";
import { platformName } from "./clips";
import { useDialog } from "./dialog";
import { IncomingShare, askToJoinTeam } from "./TeamRequests";
import {
  CheckIcon,
  CloseIcon,
  CopyIcon,
  PlusIcon,
  TeamDiamondMark,
  UsersGroupIcon,
  WifiIcon,
} from "./icons";
import { VerificationMotif } from "./motif";
import type { DiscoveredPeerDto, TeamArrivalOfferDto, TeamCircleDto, TeamJoinPolicy, TeamTtlMode } from "./types";

type Notify = (title: string, detail?: string) => void;

export const TEAM_JOINED_EVENT = "unisync:team-joined";

function formatTtlRemaining(expiresAtMs: number | null, ttlMode: TeamTtlMode): string {
  if (ttlMode === "persistent" || !expiresAtMs) return "Open until you close it";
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
      notify("Couldn’t change this team", "Refresh the member list and try again.");
    } finally {
      setBusy(false);
    }
  }
  useEffect(() => { setConfirm(null); }, [activeCircleId, people]);
  return (
    <>
      {active && <div className="dash-toolbar is-flexible">
        <select aria-label="Active team" value={activeCircleId ?? ""} className="btn sm"
          onChange={e => { onSelectCircle(e.target.value); setPeople(false); }}>
          {circles.map(c => {
            const count = offers.filter(o => o.team_circle_id === c.team_circle_id).length;
            return <option key={c.team_circle_id} value={c.team_circle_id}>{c.name}{count ? " (" + count + " waiting)" : ""}</option>;
          })}
        </select>
        <div className="seg">
          <button type="button" aria-pressed={!people} className={people ? "" : "on"} onClick={() => setPeople(false)}>Inbox{pending.length ? ` (${pending.length})` : ""}</button>
          <button type="button" aria-pressed={people} className={people ? "on" : ""} onClick={() => setPeople(true)}>People ({active.members.length})</button>
        </div>
        <button type="button" className="btn sm" style={{ marginLeft: "auto" }} onClick={() => onOpenCircleModal("create")}><PlusIcon size={12} /> New or join</button>
        {manage && <button type="button" className="btn sm" onClick={() => onOpenCircleModal("invite")}>Invite</button>}
        <button type="button" className="btn sm pri" onClick={onSend}>Send to team…</button>
      </div>}
      {!active ? (
        <div className="empty-state" style={{ margin: "auto" }}>
          <UsersGroupIcon size={28} aria-hidden="true" />
          <strong>Share with other people</strong>
          <p style={{ maxWidth: 370 }}>Create a team or join one nearby. Only the clips and files you choose to send are shared. Your history stays private.</p>
          <div style={{ display: "flex", gap: 8, marginTop: 4 }}>
            <button type="button" className="btn pri" onClick={() => onOpenCircleModal("create")}>Create a team</button>
            <button type="button" className="btn" onClick={() => onOpenCircleModal("join")}>Join a team</button>
          </div>
        </div>
      ) : people ? (
        <div className="team-people">
          <header>
            <strong>{active.name}</strong>
            <span>{formatTtlRemaining(active.expires_at_ms, active.ttl_mode)}</span>
          </header>
          {active.members.map(member => (
            <section key={member.user_id} className="team-member" aria-label={member.display_name}>
              <div className="team-member-row">
                <span className="setting-label">
                  <strong>{member.display_name}{member.is_self ? " (you)" : ""}</strong>
                  <small>{member.role === "host" ? "Owner" : member.role === "co_host" ? "Co-owner" : "Member"}</small>
                </span>
                {manage && !member.is_self && member.role !== "host" && (host || member.role === "member") && (
                  <button type="button" className={`btn xs ${confirm === member.user_id ? "danger" : ""}`} disabled={busy}
                    onClick={() => confirm === member.user_id ? void remove(member.user_id) : setConfirm(member.user_id)}>
                    {confirm === member.user_id ? "Confirm removal" : "Remove person"}
                  </button>
                )}
              </div>
              {member.devices.map(device => (
                <div className="team-member-row" key={device.device_id}>
                  <span className="team-member-device">
                    <span className={`dot ${device.is_self || device.online ? "em" : "off"}`} aria-hidden="true" />
                    <span className="trunc">{device.device_name}</span>
                    <small>{platformName(device.platform)} · {device.is_self ? "This device" : device.online ? "Online" : "Offline"}</small>
                  </span>
                  {!device.is_self && member.devices.length > 1 && (host || (manage && member.role === "member")) && (
                    <button type="button" className={`btn xs ${confirm === device.device_id ? "danger" : ""}`} disabled={busy}
                      onClick={() => confirm === device.device_id ? void remove(member.user_id, device.device_id) : setConfirm(device.device_id)}>
                      {confirm === device.device_id ? "Confirm removal" : "Remove device"}
                    </button>
                  )}
                </div>
              ))}
            </section>
          ))}
          <footer>
            {confirm && <button type="button" className="btn sm" onClick={() => setConfirm(null)}>Cancel</button>}
            <button type="button" className={`btn sm ${confirm === "leave" ? "danger" : "rose"}`} disabled={busy}
              onClick={() => confirm === "leave" ? void remove() : setConfirm("leave")}>
              {host ? (confirm === "leave" ? "Close for everyone" : "Close this team") :
                (confirm === "leave" ? "Confirm leaving" : "Leave team")}
            </button>
          </footer>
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
  const [scanning, setScanning] = useState(false);
  const [qr, setQr] = useState<{ payload: string; url: string } | null>(null);
  const [copiedCode, setCopiedCode] = useState(false);
  const [copiedLink, setCopiedLink] = useState(false);

  const activeCircle =
    circles.find(c => c.team_circle_id === activeCircleId) ?? circles[0] ?? null;
  const canInvite = Boolean(
    activeCircle && (activeCircle.local_role === "host" || activeCircle.local_role === "co_host"),
  );

  const refreshNearbyList = useCallback(async () => {
    setScanning(true);
    try {
      await onRefreshNearby();
    } finally {
      setScanning(false);
    }
  }, [onRefreshNearby]);

  const targetTab: "create" | "invite" | "join" =
    initialTab === "invite" && !canInvite ? "join" : initialTab;
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevInitialTab, setPrevInitialTab] = useState(initialTab);
  if (open && (!prevOpen || initialTab !== prevInitialTab)) {
    setPrevOpen(true);
    setPrevInitialTab(initialTab);
    if (tab !== targetTab) setTab(targetTab);
    if (!prevOpen) {
      setJoinCode("");
      setError("");
    }
  } else if (!open && prevOpen) {
    setPrevOpen(false);
  }

  useEffect(() => {
    if (open && tab === "invite" && !canInvite) {
      setTab("join");
    }
  }, [open, tab, canInvite]);

  useEffect(() => {
    if (open && tab === "join") {
      void refreshNearbyList();
    }
  }, [open, tab, refreshNearbyList]);

  const dialog = useRef<HTMLDivElement>(null);
  useDialog(dialog, { open, onClose: () => onClose() });

  useEffect(() => {
    let active = true;
    const payload = activeCircle?.qr_uri;
    setQr(null);
    setCopiedCode(false);
    setCopiedLink(false);
    if (open && tab === "invite" && canInvite && payload) {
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
  }, [open, tab, canInvite, activeCircle?.team_circle_id, activeCircle?.qr_uri, activeCircle?.room_code]);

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
      setError("Couldn’t create this team. Check its name and try again.");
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
      const EventCtor = window.CustomEvent ?? globalThis.CustomEvent;
      if (EventCtor) {
        window.dispatchEvent(
          new EventCtor(TEAM_JOINED_EVENT, { detail: { circleId: circle.team_circle_id } }),
        );
      }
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
    notify("Invite code copied");
    window.setTimeout(() => setCopiedCode(false), 1500);
  }

  async function handleCopyLink(value: string) {
    try {
      await api.copyValue(value);
    } catch {
      try {
        await navigator.clipboard.writeText(value);
      } catch {
        setError("Couldn’t copy the invite link.");
        return;
      }
    }
    setCopiedLink(true);
    notify("Invite link copied");
    window.setTimeout(() => setCopiedLink(false), 1500);
  }

  const joinableNearby = nearby.filter(
    peer => !circles.some(c => c.members.some(m => m.is_self && m.devices.some(d => d.device_id === peer.device_id))),
  );

  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="Team setup" ref={dialog} onClick={() => onClose()}>
      <div
        className="modal-glass"
        style={{ maxWidth: 486 }}
        onClick={e => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <TeamDiamondMark size={11} />
            <strong style={{ fontSize: 15 }}>{tab === "invite" && canInvite && activeCircle ? `Invite to ${activeCircle.name}` : tab === "join" ? "Join a team" : "Create a team"}</strong>
          </div>
          <button type="button" className="btn xs icon-only" aria-label="Close" onClick={() => onClose()}>
            <CloseIcon size={13} />
          </button>
        </div>

        <div className="seg" style={{ alignSelf: "flex-start" }} role="tablist" aria-label="Team setup">
          <button type="button" role="tab" aria-selected={tab === "create"} className={tab === "create" ? "on" : ""} onClick={() => setTab("create")}>
            Create a team
          </button>
          {canInvite && (
            <button type="button" role="tab" aria-selected={tab === "invite"} className={tab === "invite" ? "on" : ""} onClick={() => setTab("invite")}>
              Invite
            </button>
          )}
          <button type="button" role="tab" aria-selected={tab === "join"} className={tab === "join" ? "on" : ""} onClick={() => setTab("join")}>
            Join a team
          </button>
        </div>

        {error && <div role="alert" className="inline-alert">{error}</div>}
        {tab === "create" && (
          <form
            style={{ display: "flex", flexDirection: "column", gap: 9 }}
            onSubmit={e => {
              e.preventDefault();
              void handleCreate();
            }}
          >
            <div style={{ width: "100%" }}>
              <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 12, color: "var(--ink-2)" }}>
                <span>Team name</span>
                <input
                  style={{ width: "100%" }}
                  data-autofocus
                  maxLength={64}
                  value={name}
                  onChange={e => setName(e.target.value)}
                  placeholder="e.g. Design Sprint"
                />
              </label>
            </div>

            <div className="setting-row">
              <span className="setting-label">
                <strong>Keep this team for</strong>
                <small>When the team ends, items nobody saved are deleted.</small>
              </span>
              <div className="seg">
                {(
                  [
                    ["ephemeral_4h", "4 hours"],
                    ["today", "12 hours"],
                    ["persistent", "Until closed"],
                  ] as const
                ).map(([val, lbl]) => (
                  <button
                    key={val}
                    type="button"
                    className={ttlMode === val ? "on" : ""}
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
                <small>Ask from nearby, use an invite, or nobody new.</small>
              </span>
              <div className="seg">
                {(
                  [
                    ["code_and_nearby", "Invite or nearby"],
                    ["code_or_qr_only", "Invite only"],
                    ["locked", "Nobody"],
                  ] as const
                ).map(([val, lbl]) => (
                  <button
                    key={val}
                    type="button"
                    className={joinPolicy === val ? "on" : ""}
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
                <small>Also share over a VPN such as Tailscale, not only on the same network.</small>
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
                <strong>Hide this team nearby</strong>
                <small>People join a hidden team with a QR code.</small>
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
              <span style={{ fontSize: 12, color: "var(--ink-3)" }}>
                Only items you send are shared.
              </span>
              <button type="submit" className="btn pri" disabled={busy || !name.trim()}>
                {busy ? "Creating…" : "Create team"}
              </button>
            </div>
          </form>
        )}

        {tab === "invite" && canInvite && activeCircle && (
          <div style={{ display: "flex", flexDirection: "column", gap: 9 }}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
                padding: 12,
                borderRadius: 12,
                background: "var(--surface-well)",
                border: "1px solid var(--rim-lo)",
                flexWrap: "wrap",
              }}
            >
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                <span className="caps">Invite code</span>
                <div className="mono" style={{ fontSize: 28, fontWeight: 600, color: "var(--ink-1)" }}>
                  {activeCircle.room_code || "Closed"}
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <VerificationMotif seed={activeCircle.team_circle_id} size={36} />
                  <span style={{ fontSize: 12, color: "var(--ink-3)", lineHeight: 1.4 }}>
                    Only give this code to people you trust.
                    <br />
                    They can join without another approval.
                  </span>
                </div>
              </div>
              {qr && qr.payload === activeCircle.qr_uri && (
                <div
                  style={{
                    width: 128,
                    height: 128,
                    borderRadius: 12,
                    background: "#F3F5FA",
                    padding: 6,
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    flexShrink: 0,
                  }}
                >
                  <img src={qr.url} alt="Team invite QR code" style={{ width: "100%", height: "100%", display: "block" }} />
                </div>
              )}
            </div>

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
              <span style={{ fontSize: 12, color: "var(--ink-3)" }}>
                {activeCircle.lan_only ? "Same network only" : "Same network and VPN"} · {formatTtlRemaining(activeCircle.expires_at_ms, activeCircle.ttl_mode)}
              </span>
              <div style={{ display: "flex", gap: 6, flexWrap: "wrap" }}>
                {activeCircle.qr_uri && (
                  <button
                    type="button"
                    className={`btn sm${!activeCircle.room_code ? " pri" : ""}`}
                    onClick={() => handleCopyLink(activeCircle.qr_uri!)}
                  >
                    {copiedLink ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
                    {copiedLink ? "Copied link" : "Copy invite link"}
                  </button>
                )}
                {activeCircle.room_code && (
                  <button
                    type="button"
                    className="btn sm pri"
                    onClick={() => handleCopyCode(activeCircle.room_code!)}
                  >
                    {copiedCode ? <CheckIcon size={12} /> : <CopyIcon size={12} />}
                    {copiedCode ? "Copied" : "Copy code"}
                  </button>
                )}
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
              <div style={{ fontSize: 12, color: "var(--ink-2)", lineHeight: 1.45 }}>
                Choose the other person’s device. They can add you to a team without seeing your clipboard history.
              </div>
            </div>
            <div style={{ maxHeight: 160, overflowY: "auto" }}>
              {joinableNearby.length === 0 ? (
                <p className="radar-peer" role="status">
                  {scanning
                    ? "Looking for devices on this network…"
                    : "No nearby devices found yet. Make sure UniSync is open on the other device on the same network, or enter an invite code or link below."}
                </p>
              ) : joinableNearby.map(peer => (
                <div className="radar-peer" key={peer.device_id}>
                  <span className="trunc">{peer.device_name} · {platformName(peer.platform)}</span>
                  <button type="button" className="btn sm" disabled={busy} onClick={async () => {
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
              <button type="button" className="btn xs" disabled={busy || scanning} onClick={() => void refreshNearbyList()}>
                {scanning ? "Looking…" : "Look again"}
              </button>
            </div>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="mono" style={{ flex: 1, minWidth: 0 }}
                data-autofocus
                value={joinCode}
                onChange={e => setJoinCode(e.target.value)}
                placeholder="6-digit invite code or link"
                aria-label="Team invite code or link"
              />
              <button type="submit" className="btn sm pri" disabled={busy || !joinCode.trim()}>
                {busy ? "Joining…" : "Join"}
              </button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
