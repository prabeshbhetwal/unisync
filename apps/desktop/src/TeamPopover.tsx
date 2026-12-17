import { useEffect, useState } from "react";
import QRCode from "qrcode";
import { api, computeInitials, getDeviceTint } from "./api";
import {
  CheckIcon,
  CloseIcon,
  CopyIcon,
  LockIcon,
  LogoutIcon,
  PlusIcon,
  QrCodeIcon,
  ShieldCheckIcon,
  TeamDiamondMark,
  TrashIcon,
  UnlockIcon,
  UsersGroupIcon,
  WifiIcon,
} from "./icons";
import { VerificationMotif } from "./motif";
import type { TeamCircleDto, TeamJoinPolicy, TeamTtlMode } from "./types";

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

export interface TeamPopoverProps {
  open: boolean;
  onClose: () => void;
  circles: TeamCircleDto[];
  activeCircleId: string | null;
  onSelectCircle: (circleId: string) => void;
  onOpenCircleModal: (tab: "create" | "invite" | "join") => void;
  onOpenDispatchStudio: () => void;
  onRefreshCircles: () => Promise<void>;
  notify: Notify;
}

export function TeamPopover({
  open,
  onClose,
  circles,
  activeCircleId,
  onSelectCircle,
  onOpenCircleModal,
  onOpenDispatchStudio,
  onRefreshCircles,
  notify,
}: TeamPopoverProps) {
  const [busyId, setBusyId] = useState<string | null>(null);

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

  if (!open) return null;

  const activeCircle =
    circles.find(c => c.team_circle_id === activeCircleId) ?? circles[0] ?? null;

  async function handleRespondJoin(requestId: string, approve: boolean) {
    setBusyId(requestId);
    try {
      await api.respondTeamNearbyJoin(requestId, approve);
      notify(approve ? "Teammate approved & added" : "Join request declined");
      await onRefreshCircles();
    } catch (err) {
      notify("Couldn't respond to join request", String(err));
    } finally {
      setBusyId(null);
    }
  }

  async function handleRevoke(circleId: string, userId: string, displayName: string) {
    setBusyId(userId);
    try {
      await api.revokeTeamMember(circleId, userId);
      notify(`Revoked ${displayName}`, "Team epoch key rotated immediately");
      await onRefreshCircles();
    } catch (err) {
      notify("Couldn't revoke member", String(err));
    } finally {
      setBusyId(null);
    }
  }

  async function handleLeave(circle: TeamCircleDto) {
    const dissolve = circle.local_role === "host";
    setBusyId(circle.team_circle_id);
    try {
      await api.leaveTeamCircle(circle.team_circle_id, dissolve);
      notify(
        dissolve ? `Dissolved ${circle.name}` : `Left ${circle.name}`,
        "Team credentials purged locally",
      );
      await onRefreshCircles();
    } catch (err) {
      notify("Couldn't leave Team Circle", String(err));
    } finally {
      setBusyId(null);
    }
  }

  return (
    <div
      className="team-popover"
      style={{ borderColor: "var(--sig-cyan-bdr)", width: 344 }}
      role="dialog"
      aria-label="LAN Team Circles"
      onClick={e => e.stopPropagation()}
    >
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
        <span
          className="caps"
          style={{ color: "var(--sig-cyan)", display: "inline-flex", alignItems: "center", gap: 5 }}
        >
          <TeamDiamondMark size={10} />
          <UsersGroupIcon size={12} active color="var(--sig-cyan)" />
          LAN Team Circles · Push-Only
        </span>
        <button type="button" className="btn xs icon-only" aria-label="Close Team popover" onClick={onClose}>
          <CloseIcon size={12} />
        </button>
      </div>

      {circles.length === 0 ? (
        <div
          style={{
            padding: "12px 11px",
            borderRadius: 12,
            background: "var(--surface-well)",
            border: "1px solid var(--sig-cyan-bdr)",
            display: "flex",
            flexDirection: "column",
            gap: 7,
          }}
        >
          <div style={{ fontSize: 12, fontWeight: 620, color: "var(--ink-1)" }}>
            Push-Only LAN Collaboration
          </div>
          <div style={{ fontSize: 11, color: "var(--ink-2)", lineHeight: 1.48 }}>
            Share selected clips and files with teammates on the same Wi-Fi without ever exposing your Personal clipboard history.
          </div>
          <div style={{ display: "flex", gap: 6, marginTop: 2 }}>
            <button
              type="button"
              className="btn sm cyan-pri"
              style={{ flex: 1, justifyContent: "center" }}
              onClick={() => {
                onClose();
                onOpenCircleModal("create");
              }}
            >
              <PlusIcon size={12} /> Create LAN Team
            </button>
            <button
              type="button"
              className="btn sm"
              style={{ flex: 1, justifyContent: "center" }}
              onClick={() => {
                onClose();
                onOpenCircleModal("join");
              }}
            >
              <QrCodeIcon size={12} /> Join Code / QR
            </button>
          </div>
        </div>
      ) : (
        <>
          <div className="dev-list" style={{ maxHeight: 152 }}>
            {circles.map(tc => {
              const isActive = activeCircle?.team_circle_id === tc.team_circle_id;
              return (
                <div
                  key={tc.team_circle_id}
                  className="dev-row"
                  style={{
                    borderColor: isActive ? "var(--sig-cyan-bdr)" : "var(--rim-lo)",
                    background: isActive ? "var(--sig-cyan-sub)" : "var(--surface-well)",
                    cursor: "pointer",
                  }}
                  onClick={() => onSelectCircle(tc.team_circle_id)}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                    <span
                      className="avatar-2"
                      style={{
                        width: 26,
                        height: 26,
                        fontSize: 10,
                        background: "var(--sig-cyan-sub)",
                        color: "var(--sig-cyan)",
                        border: "1px solid var(--sig-cyan-bdr)",
                      }}
                    >
                      {tc.monogram}
                    </span>
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12, fontWeight: 620, display: "flex", alignItems: "center", gap: 5 }}>
                        <span className="trunc">{tc.name}</span>
                        {tc.join_policy === "locked" && (
                          <LockIcon size={11} color="var(--sig-amber)" aria-label="Room locked" />
                        )}
                      </div>
                      <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                        {tc.room_code ? `Room ${tc.room_code} · ` : ""}
                        {tc.online_member_count} online · {formatTtlRemaining(tc.expires_at_ms, tc.ttl_mode)}
                      </div>
                    </div>
                  </div>
                  <span className={`btn xs ${isActive ? "cyan" : ""}`} style={{ cursor: "default" }}>
                    {isActive ? "Active" : "Switch"}
                  </span>
                </div>
              );
            })}
          </div>

          {activeCircle && (
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {activeCircle.pending_join_requests.length > 0 && (
                <div
                  style={{
                    padding: 8,
                    borderRadius: 10,
                    background: "var(--sig-amber-sub)",
                    border: "1px solid var(--sig-amber-bdr)",
                    display: "flex",
                    flexDirection: "column",
                    gap: 6,
                  }}
                >
                  <span className="caps" style={{ color: "var(--sig-amber)" }}>
                    Pending Nearby Approvals ({activeCircle.pending_join_requests.length})
                  </span>
                  {activeCircle.pending_join_requests.map(req => (
                    <div
                      key={req.request_id}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        justifyContent: "space-between",
                        gap: 8,
                      }}
                    >
                      <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
                        <VerificationMotif seed={req.motif_seed} compact />
                        <div style={{ minWidth: 0 }}>
                          <div style={{ fontSize: 11, fontWeight: 600 }} className="trunc">
                            {req.display_name}
                          </div>
                          <div className="mono trunc" style={{ fontSize: 9.5, color: "var(--ink-2)" }}>
                            {req.device_name} · {req.verification_code}
                          </div>
                        </div>
                      </div>
                      <div style={{ display: "flex", gap: 4 }}>
                        <button
                          type="button"
                          className="btn xs em"
                          disabled={busyId === req.request_id}
                          onClick={() => void handleRespondJoin(req.request_id, true)}
                        >
                          Approve
                        </button>
                        <button
                          type="button"
                          className="btn xs rose"
                          disabled={busyId === req.request_id}
                          onClick={() => void handleRespondJoin(req.request_id, false)}
                        >
                          Deny
                        </button>
                      </div>
                    </div>
                  ))}
                </div>
              )}

              {activeCircle.members.length > 0 && (
                <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                    <span className="caps">Members ({activeCircle.members.length})</span>
                    <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                      Epoch {activeCircle.epoch} · {activeCircle.lan_only ? "LAN Only" : "LAN + VPN"}
                    </span>
                  </div>
                  <div className="dev-list" style={{ maxHeight: 112 }}>
                    {activeCircle.members.map(member => {
                      const tint = getDeviceTint(member.color_slot);
                      const onlineDevs = member.devices.filter(d => d.online).length;
                      return (
                        <div className="dev-row" key={member.user_id} style={{ padding: "5px 8px" }}>
                          <div style={{ display: "flex", alignItems: "center", gap: 7, minWidth: 0 }}>
                            <span
                              className="avatar-2"
                              style={{
                                width: 22,
                                height: 22,
                                fontSize: 9.5,
                                borderRadius: 6,
                                background: `${tint.dark}22`,
                                color: tint.dark,
                                border: `1px solid ${tint.dark}55`,
                              }}
                            >
                              {member.initials}
                            </span>
                            <div style={{ minWidth: 0 }}>
                              <div style={{ fontSize: 11, fontWeight: 590, display: "flex", alignItems: "center", gap: 5 }}>
                                <span className="trunc">{member.display_name}</span>
                                {member.role !== "member" && (
                                  <span className="mono" style={{ fontSize: 8.5, color: "var(--sig-cyan)" }}>
                                    {member.role === "host" ? "Host" : "Co-Host"}
                                  </span>
                                )}
                              </div>
                              <div className="mono" style={{ fontSize: 9, color: "var(--ink-3)" }}>
                                {onlineDevs}/{member.devices.length} dev · {member.fingerprint_short}
                              </div>
                            </div>
                          </div>
                          {!member.is_self && activeCircle.local_role === "host" && (
                            <button
                              type="button"
                              className="btn xs rose icon-only"
                              title={`Revoke ${member.display_name}`}
                              aria-label={`Revoke ${member.display_name}`}
                              disabled={busyId === member.user_id}
                              onClick={() => void handleRevoke(activeCircle.team_circle_id, member.user_id, member.display_name)}
                            >
                              <TrashIcon size={11} />
                            </button>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </div>
              )}

              <div style={{ display: "flex", gap: 5, flexWrap: "wrap" }}>
                <button
                  type="button"
                  className="btn sm"
                  style={{ flex: 1, justifyContent: "center" }}
                  onClick={() => {
                    onClose();
                    onOpenCircleModal("invite");
                  }}
                >
                  <QrCodeIcon size={12} /> Code / Join
                </button>
                <button
                  type="button"
                  className="btn sm cyan-pri"
                  style={{ flex: 1, justifyContent: "center" }}
                  onClick={() => {
                    onClose();
                    onOpenDispatchStudio();
                  }}
                >
                  <TeamDiamondMark size={9} /> Dispatch Studio
                </button>
              </div>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <button
                  type="button"
                  className="btn xs"
                  onClick={() => {
                    onClose();
                    onOpenCircleModal("create");
                  }}
                >
                  <PlusIcon size={11} /> New Circle
                </button>
                <button
                  type="button"
                  className="btn xs rose"
                  disabled={busyId === activeCircle.team_circle_id}
                  onClick={() => void handleLeave(activeCircle)}
                >
                  <LogoutIcon size={11} />
                  {activeCircle.local_role === "host" ? "Dissolve Circle" : "Leave Circle"}
                </button>
              </div>
            </div>
          )}
        </>
      )}
    </div>
  );
}

export interface TeamCircleModalProps {
  open: boolean;
  initialTab: "create" | "invite" | "join";
  circles: TeamCircleDto[];
  activeCircleId: string | null;
  onClose: () => void;
  onCircleCreatedOrJoined: (circle: TeamCircleDto) => void;
  notify: Notify;
}

export function TeamCircleModal({
  open,
  initialTab,
  circles,
  activeCircleId,
  onClose,
  onCircleCreatedOrJoined,
  notify,
}: TeamCircleModalProps) {
  const [tab, setTab] = useState<"create" | "invite" | "join">(initialTab);
  const [name, setName] = useState("");
  const [monogram, setMonogram] = useState("");
  const [ttlMode, setTtlMode] = useState<TeamTtlMode>("ephemeral_4h");
  const [joinPolicy, setJoinPolicy] = useState<TeamJoinPolicy>("code_and_nearby");
  const [allowMeshVpn, setAllowMeshVpn] = useState(false);
  const [stealthMdns, setStealthMdns] = useState(false);
  const [joinCode, setJoinCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [qrDataUrl, setQrDataUrl] = useState("");
  const [copiedCode, setCopiedCode] = useState(false);

  const activeCircle =
    circles.find(c => c.team_circle_id === activeCircleId) ?? circles[0] ?? null;

  useEffect(() => {
    if (open) {
      setTab(initialTab === "invite" && !activeCircle ? "create" : initialTab);
    }
  }, [open, initialTab, activeCircle]);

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
    const payload = activeCircle?.qr_uri || (activeCircle?.room_code ? `unisync://team/v1/${activeCircle.team_circle_id}?code=${activeCircle.room_code.replace(/\s+/g, "")}` : "");
    if (open && tab === "invite" && payload) {
      void QRCode.toDataURL(payload, {
        width: 148,
        margin: 2,
        errorCorrectionLevel: "M",
        color: { dark: "#07090C", light: "#F3F5FA" },
      }).then(
        url => { if (active) setQrDataUrl(url); },
        () => { if (active) setQrDataUrl(""); },
      );
    } else {
      setQrDataUrl("");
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
        monogram: (monogram.trim() || computeInitials(name)).slice(0, 2).toUpperCase(),
        ttlMode,
        joinPolicy,
        lanOnly: !allowMeshVpn,
        allowMeshVpn,
        stealthMdns,
      });
      notify(`Created LAN Team "${circle.name}"`, `Room ${circle.room_code ?? "ready"} · Push-Only Isolation`);
      onCircleCreatedOrJoined(circle);
      setName("");
      setMonogram("");
      setTab("invite");
    } catch (err) {
      notify("Couldn't create Team Circle", String(err));
    } finally {
      setBusy(false);
    }
  }

  async function handleJoin() {
    if (!joinCode.trim() || busy) return;
    setBusy(true);
    try {
      const circle = await api.joinTeamCircleCode(joinCode.trim());
      notify(`Joined LAN Team "${circle.name}"`, "Arrivals stay quarantined in Team Inbox");
      onCircleCreatedOrJoined(circle);
      setJoinCode("");
      onClose();
    } catch (err) {
      notify("Couldn't join Team Circle", String(err));
    } finally {
      setBusy(false);
    }
  }

  function handleCopyCode(value: string) {
    void api.copyValue(value).catch(() => navigator.clipboard?.writeText(value));
    setCopiedCode(true);
    notify("Room code copied");
    window.setTimeout(() => setCopiedCode(false), 1500);
  }

  return (
    <div className="modal-scrim" role="dialog" aria-modal="true" aria-label="LAN Team Circle setup" onClick={onClose}>
      <div
        className="modal-glass"
        style={{ borderColor: "var(--sig-cyan-bdr)", maxWidth: 486 }}
        onClick={e => e.stopPropagation()}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
          <div style={{ display: "flex", alignItems: "center", gap: 7, color: "var(--sig-cyan)", fontWeight: 650, fontSize: 13.5 }}>
            <TeamDiamondMark size={11} />
            <UsersGroupIcon size={15} active color="var(--sig-cyan)" />
            <span>LAN Team Circle · SPAKE2 E2EE</span>
          </div>
          <button type="button" className="btn xs icon-only" aria-label="Close modal" onClick={onClose}>
            <CloseIcon size={13} />
          </button>
        </div>

        <div className="seg" style={{ alignSelf: "flex-start" }} role="tablist">
          <button type="button" role="tab" className={tab === "create" ? "on-cyan" : ""} onClick={() => setTab("create")}>
            Create Room
          </button>
          {activeCircle && (
            <button type="button" role="tab" className={tab === "invite" ? "on-cyan" : ""} onClick={() => setTab("invite")}>
              Invite Code &amp; QR
            </button>
          )}
          <button type="button" role="tab" className={tab === "join" ? "on-cyan" : ""} onClick={() => setTab("join")}>
            Join LAN Room
          </button>
        </div>

        {tab === "create" && (
          <form
            style={{ display: "flex", flexDirection: "column", gap: 9 }}
            onSubmit={e => {
              e.preventDefault();
              void handleCreate();
            }}
          >
            <div className="ws-field-grid">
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
              <label style={{ display: "flex", flexDirection: "column", gap: 4, fontSize: 11, color: "var(--ink-2)" }}>
                <span>2-Letter Monogram (Aether Cyan)</span>
                <input
                  className="mono" style={{ flex: 1, minWidth: 0 }}
                  maxLength={2}
                  value={monogram}
                  onChange={e => setMonogram(e.target.value.toUpperCase().slice(0, 2))}
                  placeholder={name.trim() ? computeInitials(name) : "DS"}
                />
              </label>
            </div>

            <div className="setting-row">
              <span className="setting-label">
                <strong>Session lifetime (TTL)</strong>
                <small>Unpromoted inbox arrivals auto-purge when session expires.</small>
              </span>
              <div className="seg">
                {(
                  [
                    ["ephemeral_4h", "4h"],
                    ["today", "Today"],
                    ["persistent", "Persistent"],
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

            <div className="setting-row">
              <span className="setting-label">
                <strong>Join gate</strong>
                <small>Controls how teammates on LAN can request entry.</small>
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
                <strong>Allow Mesh VPN (Tailscale / WireGuard)</strong>
                <small>Default is strictly local LAN only. Never uses Tier-4 Cloud Relay.</small>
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
                <strong>Stealth mDNS presence</strong>
                <small>Hides room discovery beacon; teammates join via 6-digit code or QR only.</small>
              </span>
              <input
                className="switch"
                type="checkbox"
                role="switch"
                checked={stealthMdns}
                onChange={e => setStealthMdns(e.target.checked)}
              />
            </label>

            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginTop: 4 }}>
              <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                Invariant Aether Cyan Firewall · /unisync/team/1
              </span>
              <button type="submit" className="btn sm cyan-pri" disabled={busy || !name.trim()}>
                <TeamDiamondMark size={9} />
                {busy ? "Creating…" : "Create LAN Team"}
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
                  {activeCircle.name} ({activeCircle.monogram}) · 6-Digit SPAKE2 Code
                </span>
                <div className="mono" style={{ fontSize: 25, fontWeight: 720, letterSpacing: "0.10em", color: "var(--ink-1)" }}>
                  {activeCircle.room_code || "Locked"}
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                  <VerificationMotif seed={activeCircle.team_circle_id} size={36} />
                  <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)", lineHeight: 1.4 }}>
                    Colorblind-safe 4-Tile Motif
                    <br />
                    Confirm visually with teammates nearby
                  </span>
                </div>
              </div>
              {qrDataUrl && (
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
                  <img src={qrDataUrl} alt="Team Circle QR code" style={{ width: "100%", height: "100%", display: "block" }} />
                </div>
              )}
            </div>

            <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
              <span className="mono" style={{ fontSize: 9.5, color: "var(--ink-3)" }}>
                {activeCircle.lan_only ? "LAN-Only" : "LAN + Mesh VPN"} · {formatTtlRemaining(activeCircle.expires_at_ms, activeCircle.ttl_mode)}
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
                  {activeCircle.join_policy === "locked" ? "Locked" : "Open on LAN"}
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
                Listening for <code className="mono">_unisync-team._tcp.local.</code> beacons. Enter a teammate&apos;s 6-digit SPAKE2 Room Code or paste a <code className="mono">unisync://team/v1/</code> link below.
              </div>
            </div>
            <div style={{ display: "flex", gap: 6 }}>
              <input
                className="mono" style={{ flex: 1, minWidth: 0 }}
                autoFocus
                value={joinCode}
                onChange={e => setJoinCode(e.target.value)}
                placeholder="6-digit Room Code or unisync://team/v1/…"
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
