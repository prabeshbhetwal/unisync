import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "./api";
import { Brand } from "./brand";
import { platformName } from "./clips";
import { describeError } from "./errors";
import { ArrowRightIcon, LockIcon, RadarIcon, RefreshIcon, TeamDiamondMark } from "./icons";
import { VerificationMotif } from "./motif";
import { PastePermissionRow } from "./PastePermission";
import { JoinReview, sortNearbyPeers } from "./SettingsModal";
import { TEAM_JOINED_EVENT } from "./TeamPopover";
import type { DiscoveredPeerDto, PairingJoinDetails, StatusDto } from "./types";

/** First run: find the person's other devices, then confirm how this one behaves. */
export function OnboardingFlow({ status, nearby, onRefreshNearby, onComplete, onOpenTeamJoin, onPaired, teamReady, spacesEnabled }: {
  status: StatusDto;
  nearby: DiscoveredPeerDto[];
  onRefreshNearby: () => Promise<void>;
  /** Resolves to false when setup could not be saved. */
  /** `spaces` is null when the person left that switch alone. */
  onComplete: (name: string, enableCapture: boolean, autostart: boolean, spaces: boolean | null) => Promise<boolean>;
  onOpenTeamJoin: () => void;
  onPaired: () => void;
  teamReady: boolean;
  /** The saved setting, shown until the person chooses. */
  spacesEnabled: boolean;
}) {
  const [step, setStep] = useState<"welcome" | "pair" | "device">("welcome");
  const [cameFromPairing, setCameFromPairing] = useState(false);
  const [pairError, setPairError] = useState("");
  const [pinError, setPinError] = useState("");
  const [pairedName, setPairedName] = useState("");
  const [deviceName, setDeviceName] = useState(status.device_name);
  const [enableCapture, setEnableCapture] = useState(true);
  const [autostart, setAutostart] = useState(false);
  const [spacesChoice, setSpacesChoice] = useState<boolean | null>(null);
  const enableSpaces = spacesChoice ?? spacesEnabled;
  const [busy, setBusy] = useState(false);
  const [pastePermissionError, setPastePermissionError] = useState("");
  const [scanning, setScanning] = useState(false);
  const [requestingId, setRequestingId] = useState<string | null>(null);
  const [showAddress, setShowAddress] = useState(false);
  const [address, setAddress] = useState("");
  const [pin, setPin] = useState("");
  // What was typed is kept with the answer about it, so only what was reviewed can be joined.
  const [review, setReview] = useState<{ details: PairingJoinDetails; address: string; pin: string } | null>(null);
  const reviewRequest = useRef(0);
  const stepRef = useRef(step);
  stepRef.current = step;
  const knownCircleIdsRef = useRef<Set<string> | null>(null);
  const prevTeamReady = useRef(teamReady);

  const advanceFromTeamJoin = useCallback(() => {
    if (stepRef.current === "welcome" || stepRef.current === "pair") {
      setCameFromPairing(stepRef.current === "pair");
      setStep("device");
    }
  }, []);

  useEffect(() => {
    const justJoinedTeam = !prevTeamReady.current && teamReady;
    prevTeamReady.current = teamReady;
    if (justJoinedTeam) advanceFromTeamJoin();
  }, [teamReady, advanceFromTeamJoin]);

  useEffect(() => {
    let active = true;
    const syncCircles = async (advanceOnNew: boolean) => {
      try {
        const list = await api.listTeamCircles();
        if (!active || !Array.isArray(list)) return;
        const known = knownCircleIdsRef.current;
        if (!known) {
          knownCircleIdsRef.current = new Set(list.map(c => c.team_circle_id));
          return;
        }
        let added = false;
        for (const circle of list) {
          if (!known.has(circle.team_circle_id)) {
            known.add(circle.team_circle_id);
            added = true;
          }
        }
        if (advanceOnNew && added) advanceFromTeamJoin();
      } catch {
        /* non-Tauri / offline fallback handled by event + teamReady */
      }
    };
    void syncCircles(false);

    const onJoined = (event: Event) => {
      const circleId = (event as CustomEvent<{ circleId?: string }>).detail?.circleId;
      if (circleId) {
        if (!knownCircleIdsRef.current) knownCircleIdsRef.current = new Set();
        knownCircleIdsRef.current.add(circleId);
      }
      advanceFromTeamJoin();
    };
    window.addEventListener(TEAM_JOINED_EVENT, onJoined);

    const unlisten = listen("unisync://teams-changed", () => {
      void syncCircles(true);
    });
    return () => {
      active = false;
      window.removeEventListener(TEAM_JOINED_EVENT, onJoined);
      void unlisten.then(stop => stop(), () => {});
    };
  }, [advanceFromTeamJoin]);
  useLayoutEffect(() => {
    reviewRequest.current += 1;
    setReview(null);
  }, [step, showAddress, address, pin]);

  const pairedIds = useMemo(() => new Set(status.peers.map(peer => peer.device_id)), [status.peers]);
  const unpaired = useMemo(() => sortNearbyPeers(nearby, pairedIds), [nearby, pairedIds]);
  const connectedName = pairedName || status.peers.find(peer => !peer.is_self)?.device_name || "";

  async function scan() {
    setScanning(true);
    await onRefreshNearby();
    setScanning(false);
  }

  function paired(name: string) {
    setPairedName(name);
    setStep("device");
    onPaired();
  }

  async function pairNearby(peer: DiscoveredPeerDto) {
    setRequestingId(peer.device_id);
    setPairError("");
    try {
      await api.requestNearbyPairing(peer.device_id);
      paired(peer.device_name);
    } catch (error) {
      setPairError(`Couldn't connect to ${peer.device_name}. ${describeError(error).message}`);
    } finally {
      setRequestingId(null);
    }
  }

  // Nothing is sent to the other device before the person has read what joining changes.
  async function reviewJoin() {
    if (busy || !address.trim() || pin.length !== 6) return;
    const request = ++reviewRequest.current;
    const input = { address: address.trim(), pin };
    setBusy(true);
    setPinError("");
    try {
      const details = await api.pairingJoinDetails();
      if (request === reviewRequest.current) setReview({ details, ...input });
    } catch (error) {
      if (request === reviewRequest.current) setPinError(describeError(error).message);
    } finally {
      setBusy(false);
    }
  }

  async function pairWithPin(agreed: { details: PairingJoinDetails; address: string; pin: string }) {
    setBusy(true);
    try {
      const name = await api.pairWithPin(agreed.address, agreed.pin, agreed.details);
      setAddress("");
      setPin("");
      paired(name);
    } catch (error) {
      setPinError(describeError(error).message);
    } finally {
      setReview(null);
      setBusy(false);
    }
  }

  async function finish() {
    setBusy(true);
    await onComplete(deviceName.trim() || status.device_name, enableCapture, autostart, spacesChoice);
    setBusy(false);
  }

  return (
    <div className="aether-app">
      <div className="aether-shell" style={{ maxWidth: "100%", height: "100vh", borderRadius: 0, border: "none" }}>
        <header className="top-bar">
          <div className="brand"><Brand size={20} /><span>UniSync</span></div>
        </header>

        {step === "welcome" && (
          <main className="welcome-stage">
            <div className="prism-monolith" aria-hidden="true"><Brand size={52} /></div>
            <h1 className="prism-title">Copy on one device.<br />Paste on any other.</h1>
            <p className="prism-subtitle">
              Your clipboard history stays in sync across the devices you own.
            </p>
            <div className="setup-choices">
              <button type="button" className="btn pri setup-primary" onClick={() => { setCameFromPairing(true); setStep("pair"); void scan(); }}>
                <span>Set up my devices</span>
                <ArrowRightIcon size={13} aria-hidden="true" />
              </button>
              <button type="button" className="setup-link" onClick={onOpenTeamJoin}>
                Join someone else’s team
              </button>
              <button type="button" className="setup-link" onClick={() => { setCameFromPairing(false); setStep("device"); }}>
                Just this device
              </button>
            </div>
          </main>
        )}

        {step === "pair" && (
          <main className="welcome-stage">
            <h1 className="prism-title" style={{ fontSize: 22 }}>Connect a device you own</h1>
            <p className="prism-subtitle">Connected devices share clipboard history, including past clips.</p>
            <div className="radar-card">
              <div className="setup-between">
                <span style={{ display: "flex", alignItems: "center", gap: 6 }}>
                  <RadarIcon size={15} active color="var(--sig-em)" aria-hidden="true" />
                  <strong style={{ fontSize: 13 }}>Nearby devices</strong>
                </span>
                <button type="button" className="btn xs" disabled={scanning} onClick={() => void scan()}>
                  <RefreshIcon size={12} aria-hidden="true" /> {scanning ? "Looking…" : "Look again"}
                </button>
              </div>

              {unpaired.length === 0 ? (
                <p className="radar-peer" role="status">
                  {scanning ? "Looking for devices on this network…" : "No devices found yet. Open UniSync on your other device, on the same network."}
                </p>
              ) : unpaired.map(peer => (
                <div className="radar-peer" key={peer.device_id}>
                  <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
                    <VerificationMotif seed={peer.device_id} compact />
                    <div style={{ minWidth: 0 }}>
                      <div className="trunc" style={{ fontSize: 13, fontWeight: 600 }}>{peer.device_name}</div>
                      <div style={{ fontSize: 12, color: "var(--ink-3)" }}>{platformName(peer.platform)}</div>
                    </div>
                  </div>
                  <button type="button" className="btn sm pri" disabled={Boolean(requestingId)} onClick={() => void pairNearby(peer)}>
                    {requestingId === peer.device_id ? "Waiting…" : "Connect"}
                  </button>
                </div>
              ))}

              {pairError && <p role="alert" className="setup-error">{pairError}</p>}

              <button type="button" className="setup-link" aria-expanded={showAddress} onClick={() => setShowAddress(value => !value)}>
                Can&apos;t find it? Use a PIN
              </button>
              {showAddress && review && (
                <JoinReview details={review.details} address={review.address} joining={busy}
                  onBack={() => setReview(null)} onJoin={() => void pairWithPin(review)} />
              )}
              {showAddress && !review && (
                <form className="setup-pin" onSubmit={event => { event.preventDefault(); void reviewJoin(); }}>
                  <p>On the other device, click Devices → Pair a device → Show PIN / QR, then enter the address and 6-digit PIN here.</p>
                  <label>
                    <span>Address</span>
                    <input className="focusable-input" value={address} autoComplete="off" spellCheck={false}
                      placeholder="192.168.1.20:4433" onChange={event => { setAddress(event.target.value); setPinError(""); }} />
                  </label>
                  <label className="setup-pin-code">
                    <span>PIN</span>
                    <input className="mono focusable-input" value={pin} inputMode="numeric" autoComplete="off" maxLength={6}
                      placeholder="6 digits" aria-invalid={Boolean(pinError)} aria-describedby={pinError ? "setup-pin-error" : undefined}
                      onChange={event => { setPin(event.target.value.replace(/\D/g, "").slice(0, 6)); setPinError(""); }} />
                  </label>
                  <button type="submit" className="btn sm pri" disabled={busy || !address.trim() || pin.length !== 6}>
                    Continue
                  </button>
                  {pinError && <p id="setup-pin-error" role="alert" className="setup-error">{pinError}</p>}
                </form>
              )}

              <div className="ws-settings-divider" />
              <div className="setup-between">
                <button type="button" className="btn sm" onClick={onOpenTeamJoin}>
                  <TeamDiamondMark size={9} /> Sharing with someone else? Use Teams
                </button>
                <div style={{ display: "flex", gap: 6 }}>
                  <button type="button" className="btn sm" onClick={() => setStep("welcome")}>Back</button>
                  <button type="button" className={`btn sm${connectedName ? " pri" : ""}`} onClick={() => setStep("device")}>
                    {connectedName ? "Continue" : "Skip for now"} <ArrowRightIcon size={12} aria-hidden="true" />
                  </button>
                </div>
              </div>
            </div>
          </main>
        )}

        {step === "device" && (
          <main className="welcome-stage">
            <h1 className="prism-title" style={{ fontSize: 22 }}>
              {connectedName ? `${connectedName} is connected` : "This device"}
            </h1>
            {connectedName && <p className="prism-subtitle" role="status">Copy something there to try it.</p>}
            <form className="radar-card" onSubmit={event => { event.preventDefault(); void finish(); }}>
              <label className="setting-row">
                <span className="setting-label"><span>Device name</span></span>
                <input className="focusable-input setup-name" value={deviceName} maxLength={64} onChange={event => setDeviceName(event.target.value)} />
              </label>
              <label className="setting-row">
                <span className="setting-label"><span>Save what I copy</span></span>
                <input className="switch" type="checkbox" role="switch" checked={enableCapture} onChange={event => setEnableCapture(event.target.checked)} />
              </label>
              <label className="setting-row">
                <span className="setting-label">
                  <span>Keep Personal and Work apart</span>
                  <small>Two histories, so work clips stay out of personal ones. You can turn this on later.</small>
                </span>
                <input className="switch" type="checkbox" role="switch" checked={enableSpaces} onChange={event => setSpacesChoice(event.target.checked)} />
              </label>
              {status.native_clipboard && (
                <label className="setting-row">
                  <span className="setting-label"><span>Open at login</span></span>
                  <input className="switch" type="checkbox" role="switch" checked={autostart} onChange={event => setAutostart(event.target.checked)} />
                </label>
              )}
              <PastePermissionRow
                platform={status.platform}
                initialGranted={status.paste_permission_granted}
                onProblem={error => setPastePermissionError(describeError(error).message)}
              />
              {pastePermissionError && <p role="alert" className="setup-error">{pastePermissionError}</p>}
              <div className="setup-between" style={{ paddingTop: 4 }}>
                <button type="button" className="btn sm" onClick={() => setStep(cameFromPairing ? "pair" : "welcome")}>Back</button>
                <button type="submit" className="btn sm pri" disabled={busy}>
                  {!teamReady && <LockIcon size={12} aria-hidden="true" />}
                  {busy ? "Opening…" : teamReady ? "Open Teams" : "Start using UniSync"}
                </button>
              </div>
            </form>
          </main>
        )}
      </div>
    </div>
  );
}
