import { describeError } from "./errors";
import { resolveDeviceTintColor } from "./ShelfPopover";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, getDeviceTintSlot } from "./api";
import { timeAgo } from "./clips";
import {
  LockIcon,
  PlatformIcon,
  RefreshIcon,
  ShieldCheckIcon,
  ShieldKeyholeIcon,
  ShieldWarningIcon,
  SmartphoneIcon,
} from "./icons";
import type {
  EligibleRemoteControllerDto,
  PeerDto,
  RemoteControlGrantDto,
  RemoteControlScope,
} from "./types";

export const REMOTE_CONTROLS_SECURITY_NOTICE =
  "Pairing a phone does not let it control this computer. You choose what each phone may change. People you only share a team with are never listed. System permissions, the MCP server, plugins and save folders can only be changed here.";

export const REMOTE_CONTROL_SCOPE_OPTIONS: readonly {
  scope: RemoteControlScope;
  label: string;
  description: string;
}[] = [
  {
    scope: "startup",
    label: "Open at login",
    description: "Choose if UniSync opens at login on this computer",
  },
  {
    scope: "hotkeys",
    label: "Shortcut sets",
    description: "Switch to another set of shortcuts",
  },
  {
    scope: "work_safe",
    label: "Work Safe",
    description: "Turn Work Safe on or off",
  },
  {
    scope: "sync_policy",
    label: "Sync settings",
    description: "Change clipboard sync and what downloads automatically",
  },
  {
    scope: "diagnostics_read",
    label: "See status",
    description: "See if this computer is online and how it syncs",
  },
] as const;

const VALID_SCOPES = new Set<RemoteControlScope>(
  REMOTE_CONTROL_SCOPE_OPTIONS.map((option) => option.scope),
);

const SCOPE_LABELS_BY_ID: Record<RemoteControlScope, string> = {
  startup: "Open at login",
  hotkeys: "Shortcut sets",
  work_safe: "Work Safe",
  sync_policy: "Sync settings",
  diagnostics_read: "See status",
};

const MAX_LABEL_UTF8_BYTES = 128;

export function isEligibleMobilePlatform(platform: string): boolean {
  return /^(android|ios)$/i.test((platform || "").trim());
}

export function formatMobilePlatformLabel(platform: string): string {
  const norm = (platform || "").trim().toLowerCase();
  if (norm === "ios") return "iOS";
  if (norm === "android") return "Android";
  return platform;
}

export function normalizeRemoteControlScopes(
  scopes: readonly string[] | null | undefined,
): RemoteControlScope[] {
  if (!scopes || scopes.length === 0) return [];
  const selected = new Set<RemoteControlScope>();
  for (const scope of scopes) {
    if (VALID_SCOPES.has(scope as RemoteControlScope)) {
      selected.add(scope as RemoteControlScope);
    }
  }
  return REMOTE_CONTROL_SCOPE_OPTIONS.filter((opt) => selected.has(opt.scope)).map(
    (opt) => opt.scope,
  );
}

/**
 * Trims, strips ASCII/C1 control characters, and caps to <= 128 UTF-8 bytes
 * without splitting multi-byte characters.
 */
export function sanitizeRemoteControlLabel(raw: string, fallback = "Phone"): string {
  const cleaned = (raw || "").replace(/[\u0000-\u001F\u007F-\u009F]/g, "").trim();
  const candidate = cleaned || fallback;
  const encoder = new TextEncoder();
  if (encoder.encode(candidate).length <= MAX_LABEL_UTF8_BYTES) {
    return candidate;
  }
  let out = "";
  let byteLen = 0;
  for (const ch of candidate) {
    const chBytes = encoder.encode(ch).length;
    if (byteLen + chBytes > MAX_LABEL_UTF8_BYTES) break;
    out += ch;
    byteLen += chBytes;
  }
  return out.trim() || fallback;
}

/**
 * Defensively restricts eligible remote controllers to paired Personal Circle
 * iOS/Android phones, strictly excluding Team-only peers, self, and desktops.
 */
export function filterEligibleRemotePhones(
  peers: readonly EligibleRemoteControllerDto[],
  options?: {
    personalPeerIds?: ReadonlySet<string>;
    excludedPeerIds?: ReadonlySet<string>;
  },
): EligibleRemoteControllerDto[] {
  const seen = new Set<string>();
  const filtered: EligibleRemoteControllerDto[] = [];

  for (const peer of peers) {
    const id = (peer.device_id || "").trim();
    if (!id || seen.has(id)) continue;
    if (!isEligibleMobilePlatform(peer.platform)) continue;

    const raw = peer as EligibleRemoteControllerDto & {
      is_self?: boolean;
      is_team_only?: boolean;
      team_only?: boolean;
      team_circle_id?: string;
      membership?: string;
    };
    if (
      raw.is_self ||
      raw.is_team_only ||
      raw.team_only ||
      Boolean(raw.team_circle_id) ||
      raw.membership === "team"
    ) {
      continue;
    }
    if (options?.excludedPeerIds?.has(id)) continue;
    if (options?.personalPeerIds && !options.personalPeerIds.has(id)) continue;

    seen.add(id);
    filtered.push({
      ...peer,
      grant: peer.grant
        ? {
            ...peer.grant,
            granted_scopes: normalizeRemoteControlScopes(peer.grant.granted_scopes),
          }
        : null,
    });
  }

  return filtered.sort(
    (a, b) =>
      Number(Boolean(b.grant)) - Number(Boolean(a.grant)) ||
      Number(b.connected) - Number(a.connected) ||
      a.device_name.localeCompare(b.device_name, undefined, { sensitivity: "base" }),
  );
}

function grantSignature(grant: RemoteControlGrantDto | null): string {
  if (!grant) return "none";
  return `${grant.granted_at_ms}:${normalizeRemoteControlScopes(grant.granted_scopes).join(",")}`;
}

export interface RemotePhoneControlsCardProps {
  /** Personal Circle peers from status.peers; non-self IDs bound eligible controllers. */
  personalPeers?: readonly PeerDto[];
  /** Optional peer IDs to defensively exclude (e.g. Team-only peers). */
  excludedPeerIds?: ReadonlySet<string>;
  /** Incrementing signal to refresh grants on remote-settings-changed events. */
  refreshSignal?: number;
  notify?: (title: string, detail?: string) => void;
  onGrantsChanged?: () => void;
}

export function RemotePhoneControlsCard({
  personalPeers,
  excludedPeerIds,
  refreshSignal = 0,
  notify,
  onGrantsChanged,
}: RemotePhoneControlsCardProps) {
  const [rawPeers, setRawPeers] = useState<EligibleRemoteControllerDto[]>([]);
  const [rawGrants, setRawGrants] = useState<RemoteControlGrantDto[]>([]);
  const [draftScopes, setDraftScopes] = useState<Record<string, RemoteControlScope[]>>({});
  const [loading, setLoading] = useState(false);
  const [hasVerifiedLoad, setHasVerifiedLoad] = useState(false);
  const [loadError, setLoadError] = useState("");
  const [actionError, setActionError] = useState("");
  const [busyByDevice, setBusyByDevice] = useState<Record<string, "save" | "revoke">>({});

  // Monotonic operation clock shared across list refreshes and per-device mutations.
  // Allows per-device reconciliation so a mutation on phone A never drops an
  // in-flight authoritative refresh carrying updates for phone B.
  const opSeqRef = useRef(0);
  const latestListSeqRef = useRef(0);
  const settledListSeqRef = useRef(0);
  const actionErrorSeqRef = useRef(0);
  const deviceCommitsRef = useRef<
    Record<string, { commitSeq: number; grant: RemoteControlGrantDto | null }>
  >({});
  const busyByDeviceRef = useRef<Record<string, "save" | "revoke">>({});
  const lastGrantSigRef = useRef<Record<string, string>>({});
  const latestAuthoritativeGrantRef = useRef<Record<string, RemoteControlGrantDto | null>>({});
  const failedMutationSeqRef = useRef<Record<string, number>>({});
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const personalPeersKey = useMemo(
    () =>
      personalPeers
        ? personalPeers.map((p) => `${p.device_id}:${p.is_self ? 1 : 0}:${p.connected ? 1 : 0}`).join("|")
        : "",
    [personalPeers],
  );

  const personalFilter = useMemo(() => {
    if (!personalPeers) {
      return {
        personalPeerIds: undefined,
        excluded: excludedPeerIds,
      };
    }
    const allowed = new Set<string>();
    const excluded = new Set<string>(excludedPeerIds ?? []);
    for (const peer of personalPeers) {
      if (peer.is_self) {
        excluded.add(peer.device_id);
      } else {
        allowed.add(peer.device_id);
      }
    }
    return {
      personalPeerIds: allowed,
      excluded,
    };
  }, [personalPeers, excludedPeerIds]);

  const eligiblePhones = useMemo(
    () =>
      filterEligibleRemotePhones(rawPeers, {
        personalPeerIds: personalFilter.personalPeerIds,
        excludedPeerIds: personalFilter.excluded,
      }),
    [rawPeers, personalFilter],
  );

  const eligibleIds = useMemo(
    () => new Set(eligiblePhones.map((peer) => peer.device_id)),
    [eligiblePhones],
  );

  const orphanedGrants = useMemo(() => {
    const seen = new Set<string>();
    const out: RemoteControlGrantDto[] = [];
    for (const grant of rawGrants) {
      const id = (grant.controller_device_id || "").trim();
      if (!id || eligibleIds.has(id) || seen.has(id)) continue;
      seen.add(id);
      out.push({
        ...grant,
        granted_scopes: normalizeRemoteControlScopes(grant.granted_scopes),
      });
    }
    return out;
  }, [rawGrants, eligibleIds]);

  const loadGrants = useCallback(async () => {
    const loadStartSeq = ++opSeqRef.current;
    latestListSeqRef.current = loadStartSeq;
    setLoading(true);
    try {
      const state = await api.listRemoteControlGrants();
      if (!mountedRef.current) return;
      if (loadStartSeq < settledListSeqRef.current) return;
      settledListSeqRef.current = loadStartSeq;

      if (!Array.isArray(state?.eligible_peers) || !Array.isArray(state?.grants)) {
        throw new Error("The desktop returned an incomplete permissions list.");
      }
      const incomingPeers = state.eligible_peers;
      const incomingGrants = state.grants;

      // Reconcile per device: preserve any local save/revoke that committed after this
      // refresh started, while applying the refresh's authoritative state for all other devices.
      const commits = deviceCommitsRef.current;
      const newerCommits = new Map<string, RemoteControlGrantDto | null>();
      for (const [deviceId, entry] of Object.entries(commits)) {
        if (entry.commitSeq > loadStartSeq) {
          newerCommits.set(deviceId, entry.grant);
        } else {
          delete commits[deviceId];
        }
      }

      const reconciledPeers: EligibleRemoteControllerDto[] = incomingPeers.map((peer) => {
        const effectiveGrant = newerCommits.has(peer.device_id)
          ? (newerCommits.get(peer.device_id) ?? null)
          : peer.grant;
        return {
          ...peer,
          grant: effectiveGrant
            ? {
                ...effectiveGrant,
                granted_scopes: normalizeRemoteControlScopes(effectiveGrant.granted_scopes),
              }
            : null,
        };
      });

      const reconciledGrants: RemoteControlGrantDto[] = [];
      const seenGrantIds = new Set<string>();
      for (const grant of incomingGrants) {
        const id = (grant.controller_device_id || "").trim();
        if (!id || seenGrantIds.has(id) || newerCommits.has(id)) continue;
        seenGrantIds.add(id);
        reconciledGrants.push({
          ...grant,
          granted_scopes: normalizeRemoteControlScopes(grant.granted_scopes),
        });
      }
      for (const [deviceId, committedGrant] of newerCommits.entries()) {
        if (committedGrant && !seenGrantIds.has(deviceId)) {
          seenGrantIds.add(deviceId);
          reconciledGrants.push({
            ...committedGrant,
            granted_scopes: normalizeRemoteControlScopes(committedGrant.granted_scopes),
          });
        }
      }

      const prevSigs = lastGrantSigRef.current;
      const busyAtSettle = { ...busyByDeviceRef.current };
      const nextSigs: Record<string, string> = {};
      const nextAuthGrants: Record<string, RemoteControlGrantDto | null> = {};
      const syncDraftById = new Map<string, RemoteControlScope[]>();

      for (const peer of reconciledPeers) {
        const id = peer.device_id;
        const incomingSig = grantSignature(peer.grant);
        nextAuthGrants[id] = peer.grant;

        const prevSig = prevSigs[id];
        const hasPrevSig = id in prevSigs;
        const isBusy = Boolean(busyAtSettle[id]);
        const failedSeq = failedMutationSeqRef.current[id];
        const shouldReconcileFailed = failedSeq !== undefined && loadStartSeq > failedSeq;

        if (isBusy && hasPrevSig) {
          // Do not advance the synced grant signature while this device has an
          // in-flight mutation; if that mutation fails, preserving the prior
          // signature ensures draft scopes reconcile to authoritative backend
          // state instead of staying sticky across identical refreshes.
          nextSigs[id] = prevSig;
        } else if (!hasPrevSig || prevSig !== incomingSig || shouldReconcileFailed) {
          nextSigs[id] = incomingSig;
          syncDraftById.set(id, normalizeRemoteControlScopes(peer.grant?.granted_scopes));
          delete failedMutationSeqRef.current[id];
        } else {
          nextSigs[id] = incomingSig;
        }
      }

      for (const id of Object.keys(failedMutationSeqRef.current)) {
        if (!(id in nextAuthGrants)) {
          delete failedMutationSeqRef.current[id];
        }
      }

      lastGrantSigRef.current = nextSigs;
      latestAuthoritativeGrantRef.current = nextAuthGrants;

      setRawPeers(reconciledPeers);
      setRawGrants(reconciledGrants);
      setHasVerifiedLoad(true);
      setLoadError("");
      if (loadStartSeq > actionErrorSeqRef.current) {
        setActionError("");
      }

      setDraftScopes((prev) => {
        const next: Record<string, RemoteControlScope[]> = {};
        for (const peer of reconciledPeers) {
          const id = peer.device_id;
          if (syncDraftById.has(id)) {
            next[id] = syncDraftById.get(id)!;
          } else if (id in prev) {
            next[id] = prev[id];
          } else {
            next[id] = normalizeRemoteControlScopes(peer.grant?.granted_scopes);
          }
        }
        return next;
      });
    } catch (err) {
      if (!mountedRef.current) return;
      if (loadStartSeq !== latestListSeqRef.current) return;
      settledListSeqRef.current = Math.max(settledListSeqRef.current, loadStartSeq);
      setLoadError(describeError(err).message);
    } finally {
      if (mountedRef.current && loadStartSeq === latestListSeqRef.current) {
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    void loadGrants();
  }, [loadGrants, refreshSignal, personalPeersKey]);

  const toggleScope = useCallback((deviceId: string, scope: RemoteControlScope, checked: boolean) => {
    setActionError("");
    delete failedMutationSeqRef.current[deviceId];
    setDraftScopes((prev) => {
      const current = prev[deviceId] ?? [];
      const nextSet = new Set<RemoteControlScope>(current);
      if (checked) {
        nextSet.add(scope);
      } else {
        nextSet.delete(scope);
      }
      return {
        ...prev,
        [deviceId]: normalizeRemoteControlScopes(Array.from(nextSet)),
      };
    });
  }, []);

  const reconcileFailedMutation = useCallback((deviceId: string, failSeq: number) => {
    if (deviceId in latestAuthoritativeGrantRef.current) {
      const authoritativeGrant = latestAuthoritativeGrantRef.current[deviceId];
      const authoritativeSig = grantSignature(authoritativeGrant);
      if (authoritativeSig !== lastGrantSigRef.current[deviceId]) {
        // An authoritative refresh updated this device's backend grant while the
        // failed mutation was in flight. Reconcile the draft immediately to the
        // authoritative backend scopes so stale failed checkboxes cannot remain
        // falsely selected against the updated grant state.
        lastGrantSigRef.current = {
          ...lastGrantSigRef.current,
          [deviceId]: authoritativeSig,
        };
        delete failedMutationSeqRef.current[deviceId];
        setDraftScopes((prev) =>
          deviceId in prev
            ? {
                ...prev,
                [deviceId]: normalizeRemoteControlScopes(authoritativeGrant?.granted_scopes),
              }
            : prev,
        );
        return;
      }
    }
    failedMutationSeqRef.current[deviceId] = failSeq;
  }, []);

  const handleSaveGrant = useCallback(
    async (peer: EligibleRemoteControllerDto) => {
      if (busyByDeviceRef.current[peer.device_id]) return;
      const selected = normalizeRemoteControlScopes(draftScopes[peer.device_id]);
      if (selected.length === 0) return;

      const sanitizedLabel = sanitizeRemoteControlLabel(peer.device_name);
      setActionError("");
      busyByDeviceRef.current = { ...busyByDeviceRef.current, [peer.device_id]: "save" };
      setBusyByDevice((prev) => ({ ...prev, [peer.device_id]: "save" }));
      try {
        const saved = await api.setRemoteControlGrant(
          peer.device_id,
          selected,
          sanitizedLabel,
        );
        if (!mountedRef.current) return;
        if (saved?.controller_device_id !== peer.device_id ||
            !Array.isArray(saved.granted_scopes) ||
            saved.granted_scopes.length !== selected.length ||
            !selected.every(scope => saved.granted_scopes.includes(scope))) {
          throw new Error("The desktop did not confirm the requested permissions. Refresh to verify access.");
        }
        const normalizedGrant: RemoteControlGrantDto = {
          ...saved,
          granted_scopes: normalizeRemoteControlScopes(saved.granted_scopes),
        };
        const commitSeq = ++opSeqRef.current;
        deviceCommitsRef.current[peer.device_id] = {
          commitSeq,
          grant: normalizedGrant,
        };
        lastGrantSigRef.current = {
          ...lastGrantSigRef.current,
          [peer.device_id]: grantSignature(normalizedGrant),
        };
        latestAuthoritativeGrantRef.current = {
          ...latestAuthoritativeGrantRef.current,
          [peer.device_id]: normalizedGrant,
        };
        delete failedMutationSeqRef.current[peer.device_id];
        setRawPeers((prev) =>
          prev.map((item) =>
            item.device_id === peer.device_id ? { ...item, grant: normalizedGrant } : item,
          ),
        );
        setRawGrants((prev) => [
          ...prev.filter((grant) => grant.controller_device_id !== peer.device_id),
          normalizedGrant,
        ]);
        setDraftScopes((prev) => ({
          ...prev,
          [peer.device_id]: normalizedGrant.granted_scopes,
        }));
        const count = normalizedGrant.granted_scopes.length;
        notify?.(
          peer.grant ? "Phone permissions updated" : "Phone allowed",
          `${peer.device_name} · ${count} ${count === 1 ? "scope" : "scopes"}`,
        );
        onGrantsChanged?.();
      } catch (err) {
        if (!mountedRef.current) return;
        const failSeq = ++opSeqRef.current;
        actionErrorSeqRef.current = failSeq;
        setActionError(describeError(err).message);
        notify?.("Couldn't save phone permissions", describeError(err).message);
        reconcileFailedMutation(peer.device_id, failSeq);
      } finally {
        const nextBusy = { ...busyByDeviceRef.current };
        delete nextBusy[peer.device_id];
        busyByDeviceRef.current = nextBusy;
        if (mountedRef.current) {
          setBusyByDevice((prev) => {
            const next = { ...prev };
            delete next[peer.device_id];
            return next;
          });
        }
      }
    },
    [draftScopes, notify, onGrantsChanged, reconcileFailedMutation],
  );

  const handleRevokeGrant = useCallback(
    async (deviceId: string, displayName: string) => {
      if (busyByDeviceRef.current[deviceId]) return;
      setActionError("");
      busyByDeviceRef.current = { ...busyByDeviceRef.current, [deviceId]: "revoke" };
      setBusyByDevice((prev) => ({ ...prev, [deviceId]: "revoke" }));
      try {
        const response = await api.revokeRemoteControlGrant(deviceId);
        if (!mountedRef.current) return;
        if (typeof response?.revoked !== "boolean") {
          throw new Error("The desktop did not confirm revocation. Refresh to verify access.");
        }
        const commitSeq = ++opSeqRef.current;
        deviceCommitsRef.current[deviceId] = {
          commitSeq,
          grant: null,
        };
        lastGrantSigRef.current = {
          ...lastGrantSigRef.current,
          [deviceId]: "none",
        };
        latestAuthoritativeGrantRef.current = {
          ...latestAuthoritativeGrantRef.current,
          [deviceId]: null,
        };
        delete failedMutationSeqRef.current[deviceId];
        setRawPeers((prev) =>
          prev.map((item) =>
            item.device_id === deviceId ? { ...item, grant: null } : item,
          ),
        );
        setRawGrants((prev) =>
          prev.filter((grant) => grant.controller_device_id !== deviceId),
        );
        setDraftScopes((prev) => ({
          ...prev,
          [deviceId]: [],
        }));
        notify?.(response.revoked ? "Remote phone access revoked" : "Phone access was already off", displayName);
        onGrantsChanged?.();
      } catch (err) {
        if (!mountedRef.current) return;
        const failSeq = ++opSeqRef.current;
        actionErrorSeqRef.current = failSeq;
        setActionError(describeError(err).message);
        notify?.("Couldn't revoke phone access", describeError(err).message);
        reconcileFailedMutation(deviceId, failSeq);
      } finally {
        const nextBusy = { ...busyByDeviceRef.current };
        delete nextBusy[deviceId];
        busyByDeviceRef.current = nextBusy;
        if (mountedRef.current) {
          setBusyByDevice((prev) => {
            const next = { ...prev };
            delete next[deviceId];
            return next;
          });
        }
      }
    },
    [notify, onGrantsChanged, reconcileFailedMutation],
  );

  const authorizedCount =
    eligiblePhones.filter((p) => p.grant !== null).length + orphanedGrants.length;
  const isUnavailable = !hasVerifiedLoad && Boolean(loadError);
  const isStale = hasVerifiedLoad && Boolean(loadError);

  const statusBadgeText = !hasVerifiedLoad
    ? loadError
      ? "Status unavailable"
      : "Checking…"
    : isStale
      ? authorizedCount > 0
        ? `${authorizedCount} allowed · Unverified`
        : "Unverified · Stale"
      : authorizedCount > 0
        ? `${authorizedCount} allowed`
        : "No phones allowed";

  return (
    <section
      className="settings-card"
      aria-label="Control this computer from your phone"
      data-testid="remote-phone-controls-card"
    >
      <div className="ws-section-head">
        <div style={{ display: "flex", alignItems: "center", gap: 6, minWidth: 0 }}>
          <ShieldKeyholeIcon size={14} active color="var(--sig-em)" />
          <strong>Control this computer from your phone</strong>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <span
            className={`status-tag${isUnavailable ? " remote-status-unavailable" : isStale ? " remote-status-stale" : ""}`}
            data-testid="remote-phone-status-badge"
          >
            {statusBadgeText}
          </span>
          <button
            type="button"
            className="btn xs"
            disabled={loading}
            onClick={() => void loadGrants()}
            aria-label="Refresh trusted phones"
          >
            <RefreshIcon size={11} />
            {loading ? "Refreshing…" : "Refresh"}
          </button>
        </div>
      </div>

      <div className="remote-controls-callout" role="note">
        <LockIcon size={13} color="var(--sig-amber)" style={{ marginTop: 1 }} />
        <p>{REMOTE_CONTROLS_SECURITY_NOTICE}</p>
      </div>

      {actionError && (
        <small role="alert" style={{ color: "var(--sig-rose)", fontSize: 12 }}>
          {actionError}
        </small>
      )}

      {isStale && (
        <div
          className="remote-phone-stale-banner"
          role="alert"
          data-testid="remote-phone-stale-banner"
        >
          <ShieldWarningIcon
            size={14}
            color="var(--sig-amber)"
            style={{ marginTop: 1, flexShrink: 0 }}
          />
          <div className="remote-phone-alert-copy">
            <div className="remote-phone-alert-title">
              Showing last verified status (unverified / stale)
            </div>
            <div className="remote-phone-alert-detail">{loadError}</div>
          </div>
          <button
            type="button"
            className="btn xs"
            disabled={loading}
            onClick={() => void loadGrants()}
          >
            <RefreshIcon size={11} />
            {loading ? "Retrying…" : "Retry"}
          </button>
        </div>
      )}

      {isUnavailable ? (
        <div
          className="remote-phone-unavailable"
          role="alert"
          data-testid="remote-phone-unavailable"
        >
          <ShieldWarningIcon
            size={16}
            color="var(--sig-rose)"
            style={{ marginTop: 1, flexShrink: 0 }}
          />
          <div className="remote-phone-alert-copy">
            <div className="remote-phone-alert-title">
              Authorization status unavailable
            </div>
            <div className="remote-phone-alert-detail">
              Could not verify trusted phone permissions from the local desktop service. {loadError}
            </div>
          </div>
          <button
            type="button"
            className="btn xs"
            disabled={loading}
            onClick={() => void loadGrants()}
          >
            <RefreshIcon size={11} />
            {loading ? "Retrying…" : "Retry"}
          </button>
        </div>
      ) : !hasVerifiedLoad ? (
        <div className="remote-phone-empty" data-testid="remote-phone-loading">
          <SmartphoneIcon size={16} color="var(--ink-3)" />
          <span>Checking paired personal phones…</span>
        </div>
      ) : eligiblePhones.length === 0 && orphanedGrants.length === 0 ? (
        <div
          className={`remote-phone-empty${isStale ? " is-stale" : ""}`}
          data-testid="remote-phone-empty"
          data-stale={isStale ? "true" : undefined}
        >
          <SmartphoneIcon size={16} color="var(--ink-3)" />
          <div>
            <div style={{ fontSize: 12, fontWeight: 600, color: "var(--ink-1)" }}>
              {isStale
                ? "Last verified: no paired personal phones (unverified)"
                : "No paired personal phones yet"}
            </div>
            <div style={{ fontSize: 12, color: "var(--ink-3)", marginTop: 2 }}>
              {isStale
                ? "Refresh failed — retry to confirm whether any personal phones are paired or allowed."
                : "Pair your iPhone or Android phone under Your devices above first."}
            </div>
          </div>
        </div>
      ) : (
        <div
          className={`remote-phone-list${isStale ? " is-stale" : ""}`}
          data-stale={isStale ? "true" : undefined}
        >
          {eligiblePhones.map((peer) => {
            const selectedScopes = draftScopes[peer.device_id] ?? [];
            const selectedSet = new Set<RemoteControlScope>(selectedScopes);
            const grantedCount = peer.grant?.granted_scopes.length ?? 0;
            const isAuthorized = peer.grant !== null;
            const granted = peer.grant?.granted_scopes ?? [];
            const unsaved = selectedScopes.length !== granted.length || selectedScopes.some(scope => !granted.includes(scope));
            const busyAction = busyByDevice[peer.device_id];
            const isBusy = Boolean(busyAction);
            const slot = getDeviceTintSlot(peer.device_id);
            const tint = resolveDeviceTintColor(slot);
            const statusText = peer.connected
              ? "Online"
              : peer.last_seen_ms
                ? `Offline · Last seen ${timeAgo(peer.last_seen_ms)}`
                : "Offline";

            return (
              <article
                key={peer.device_id}
                className={`remote-phone-item${isAuthorized ? " is-authorized" : ""}`}
                data-device-id={peer.device_id}
                aria-label={`${peer.device_name} remote control permissions`}
              >
                <div className="remote-phone-header">
                  <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                    <PlatformIcon
                      platform={peer.platform}
                      size={15}
                      color={tint}
                      active={peer.connected}
                    />
                    <span
                      className={`dot ${peer.connected ? "" : "off"}`}
                      aria-hidden="true"
                    />
                    <div style={{ minWidth: 0 }}>
                      <div
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 6,
                          minWidth: 0,
                        }}
                      >
                        <strong style={{ fontSize: 12 }} className="trunc">
                          {peer.device_name}
                        </strong>
                        <span className="status-tag">{formatMobilePlatformLabel(peer.platform)}</span>
                      </div>
                      <div className="trunc" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                        {statusText}
                      </div>
                    </div>
                  </div>

                  {isAuthorized ? (
                    <span className="btn xs em" style={{ cursor: "default" }}>
                      <ShieldCheckIcon size={11} />
                      Allowed · {grantedCount} {grantedCount === 1 ? "permission" : "permissions"}
                    </span>
                  ) : (
                    <span className="status-tag">Not allowed</span>
                  )}
                </div>

                <div
                  className="remote-scope-grid"
                  role="group"
                  aria-label={`Allowed controls for ${peer.device_name}`}
                >
                  {REMOTE_CONTROL_SCOPE_OPTIONS.map((option) => {
                    const checked = selectedSet.has(option.scope);
                    return (
                      <label
                        key={option.scope}
                        className={`remote-scope-option${checked ? " is-checked" : ""}`}
                      >
                        <input
                          type="checkbox"
                          data-scope={option.scope}
                          checked={checked}
                          disabled={isBusy}
                          onChange={(e) =>
                            toggleScope(peer.device_id, option.scope, e.target.checked)
                          }
                        />
                        <span className="remote-scope-copy">
                          <span className="remote-scope-title">{option.label}</span>
                          <small>{option.description}</small>
                        </span>
                      </label>
                    );
                  })}
                </div>

                <div className="remote-phone-actions">
                  {isAuthorized && selectedScopes.length === 0 ? (
                    <small className="remote-phone-hint" role="status">
                      Nothing changes until you save. Choose at least one, or choose Revoke Access.
                    </small>
                  ) : unsaved && (
                    <small className="remote-phone-hint" role="status">
                      {isAuthorized
                        ? "Not saved yet. This phone still has its earlier permissions."
                        : "Not allowed yet. This phone can't do these until you choose Authorize Phone."}
                    </small>
                  )}
                  <button
                    type="button"
                    className="btn sm pri"
                    disabled={selectedScopes.length === 0 || isBusy}
                    onClick={() => void handleSaveGrant(peer)}
                  >
                    {busyAction === "save"
                      ? isAuthorized
                        ? "Saving…"
                        : "Authorizing…"
                      : isAuthorized
                        ? "Save Permissions"
                        : "Authorize Phone"}
                  </button>

                  {isAuthorized && (
                    <button
                      type="button"
                      className="btn sm rose"
                      disabled={isBusy}
                      onClick={() => void handleRevokeGrant(peer.device_id, peer.device_name)}
                    >
                      {busyAction === "revoke" ? "Revoking…" : "Revoke Access"}
                    </button>
                  )}
                </div>
              </article>
            );
          })}

          {orphanedGrants.length > 0 && (
            <div className="remote-orphan-section" data-testid="remote-orphaned-grants">
              <div className="ws-section-head">
                <strong style={{ fontSize: 12 }}>
                  Other active grants ({orphanedGrants.length})
                </strong>
                <span className="ws-section-meta">
                  Not currently matched to a paired personal phone
                </span>
              </div>
              {orphanedGrants.map((grant) => {
                const isBusy = Boolean(busyByDevice[grant.controller_device_id]);
                const scopeCount = grant.granted_scopes.length;
                const displayLabel = grant.label || "Unlisted device";
                return (
                  <article
                    key={grant.controller_device_id}
                    className="remote-phone-item is-orphaned"
                    data-orphan-grant-id={grant.controller_device_id}
                    aria-label={`${displayLabel} orphaned remote control grant`}
                  >
                    <div className="remote-phone-header">
                      <div style={{ minWidth: 0 }}>
                        <strong style={{ fontSize: 12 }} className="trunc">
                          {displayLabel}
                        </strong>
                        <div className="trunc" style={{ fontSize: 12, color: "var(--ink-3)" }}>
                          {grant.controller_device_id}
                        </div>
                      </div>
                      <span className="btn xs amb" style={{ cursor: "default" }}>
                        Allowed · {scopeCount} {scopeCount === 1 ? "permission" : "permissions"}
                      </span>
                    </div>

                    <div className="remote-orphan-scopes">
                      {grant.granted_scopes.map((scope) => (
                        <span key={scope} className="status-tag">
                          {SCOPE_LABELS_BY_ID[scope]}
                        </span>
                      ))}
                    </div>

                    <div className="remote-phone-actions">
                      <button
                        type="button"
                        className="btn sm rose"
                        disabled={isBusy}
                        onClick={() =>
                          void handleRevokeGrant(grant.controller_device_id, displayLabel)
                        }
                      >
                        {isBusy ? "Revoking…" : "Revoke Access"}
                      </button>
                    </div>
                  </article>
                );
              })}
            </div>
          )}
        </div>
      )}
    </section>
  );
}
