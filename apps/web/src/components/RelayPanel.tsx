import { useState } from "react";
import {
  KeyIcon,
  PlugIcon,
  RefreshIcon,
  ShieldCheckIcon,
} from "../icons";
import { connect, endpoint, health, type Session } from "../relay";

type RelaySetup = { base: string; token: string; tag: string; secret: string; epoch: string };
const hexKey = /^[a-fA-F0-9]{64}$/;

function validEndpoint(base: string): boolean {
  try { return Boolean(endpoint(base)); } catch { return false; }
}

function parseRelayLink(value: string): RelaySetup | undefined {
  const prefix = "#unisync-relay=";
  try {
    const link = new URL(value.trim());
    if (!["http:", "https:"].includes(link.protocol) || !link.hash.startsWith(prefix)) return;
    const fields = new URLSearchParams(decodeURIComponent(link.hash.slice(prefix.length)));
    const base = fields.get("base") ?? "";
    const token = fields.get("token") ?? "";
    const tag = fields.get("tag") ?? "";
    const secret = fields.get("secret") ?? "";
    const epoch = fields.get("epoch") ?? "";
    if (!validEndpoint(base) || !hexKey.test(tag) || !hexKey.test(secret)
      || !/^\d+$/.test(epoch) || !Number.isSafeInteger(Number(epoch))) return;
    return { base, token, tag, secret, epoch };
  } catch {
    return;
  }
}

function makeRelayLink(setup: RelaySetup): string {
  const link = new URL(location.pathname, location.origin);
  link.hash = "unisync-relay=" + encodeURIComponent(new URLSearchParams(setup).toString());
  return link.href;
}

function randomKey(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(32)), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

export function RelayPanel({
  session,
  shareLink,
  setShareLink,
  syncing = false,
  onConnect,
  refresh,
  problem,
  lastOk,
}: {
  problem?: string;
  lastOk?: number;
  session?: Session;
  shareLink: string;
  setShareLink: (link: string) => void;
  syncing?: boolean;
  onConnect: (s?: Session) => void;
  refresh: () => void;
}) {
  const [base, url] = useState(
    () => localStorage.getItem("unisync.relay.url") || "",
  );
  const [tag, routing] = useState(
    () => localStorage.getItem("unisync.relay.tag") || "",
  );
  const [token, auth] = useState(""),
    [secret, key] = useState(""),
    [epoch, setEpoch] = useState(
      () => localStorage.getItem("unisync.relay.epoch") || "1",
    );
  const [status, setStatus] = useState(""),
    [busy, setBusy] = useState(false);

  const [mode, setMode] = useState<"create" | "join" | "advanced">("create");
  const [joinLink, setJoinLink] = useState("");
  const [showJoinLink, setShowJoinLink] = useState(false);
  const [setupError, setSetupError] = useState(false);
  const parsedLink = parseRelayLink(joinLink);
  const baseValid = validEndpoint(base);
  const epochValid = /^\d+$/.test(epoch) && Number.isSafeInteger(Number(epoch));
  const rawValid = baseValid && hexKey.test(tag.trim()) && hexKey.test(secret.trim()) && epochValid;
  const valid = mode === "join" ? Boolean(parsedLink) : mode === "advanced" ? rawValid : baseValid;

  async function test(link: boolean) {
    setBusy(true);
    setSetupError(false);
    setStatus("");
    try {
      if (!link) {
        await health(base);
        setStatus("Relay is reachable.");
        return;
      }
      const setup = mode === "join" ? parsedLink : mode === "advanced"
        ? { base, token, tag, secret, epoch }
        : { base, token, tag: randomKey(), secret: randomKey(), epoch: "1" };
      if (!setup) return;
      const s = await connect(setup.base, setup.token, setup.tag, setup.secret, Number(setup.epoch));
      localStorage.setItem("unisync.relay.url", s.base);
      localStorage.setItem("unisync.relay.tag", s.tag);
      localStorage.setItem("unisync.relay.epoch", String(s.epoch));
      setShareLink(
        makeRelayLink({
          ...setup,
          base: s.base,
          tag: s.tag,
          secret: setup.secret.trim(),
          epoch: String(s.epoch),
        }),
      );
      onConnect(s);
      auth("");
      key("");
      setJoinLink("");
    } catch (error) {
      setSetupError(true);
      setStatus(error instanceof TypeError
        ? "Could not reach the relay. Check its address and whether it allows this browser to connect."
        : "Could not connect. Check the relay address and access details.");
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="page">
      <div className="page-icon">
        <PlugIcon size={20} active />
      </div>
      <h1>Browser-to-browser relay</h1>
      <p>Browser-only sync: send clips between web browsers through a relay you host. Images and files may arrive as previews or details only. Desktop and phone apps can’t sync with this page yet.</p>
      <div className="panel">
        <h2>
          <ShieldCheckIcon size={16} active color="var(--us-sig-em)" />
          Relay sync
        </h2>
        {session ? (
          <>
            <dl>
              <dt>Relay address</dt>
              <dd>{session.base}</dd>
              <dt>Key fingerprint</dt>
              <dd className="mono">{session.fingerprint}</dd>
              <dt>Last item received</dt>
              <dd>{session.afterSeq > 0 ? "Received up to item " + session.afterSeq : "No clips received yet"}</dd>
              <dt>Last reached</dt>
              <dd>{lastOk ? new Date(lastOk).toLocaleTimeString() : "Not yet"}</dd>
              <dt>Session</dt>
              <dd>This tab · Locks after 15 minutes of inactivity</dd>
            </dl>
            {shareLink && (
              <p>
                Keep the setup link private. Copy it before reloading this tab (keys stay in memory only) and paste it into Relay in the other browser.
                <button
                  className="btn"
                  type="button"
                  onClick={async () => {
                    try {
                      await navigator.clipboard.writeText(shareLink);
                      setStatus("Setup link copied.");
                    } catch {
                      setStatus("Could not copy the setup link. Allow clipboard access and try again.");
                    }
                  }}
                >Copy setup link</button>
              </p>
            )}
            <div className="actions">
              <button
                type="button"
                className="btn pri"
                disabled={syncing}
                onClick={refresh}
              >
                <RefreshIcon
                  size={14}
                  className={syncing ? "spin" : undefined}
                />
                {syncing ? "Receiving…" : "Receive clips"}
              </button>
              <button
                type="button"
                className="btn"
                onClick={() => {
                  setShareLink("");
                  onConnect();
                  setStatus("Relay locked.");
                }}
              >
                Lock relay
              </button>
            </div>
          </>
        ) : (
          <form onSubmit={(e) => { e.preventDefault(); if (valid) void test(true); }}>
            <div className="seg" role="group" aria-label="Relay setup">
              <button type="button" aria-pressed={mode === "create"} onClick={() => setMode("create")}>Create a link</button>
              <button type="button" aria-pressed={mode === "join"} onClick={() => setMode("join")}>Paste a link</button>
            </div>
            {mode === "join" ? (
              <div className="relay-link-field">
                <label htmlFor="relay-setup-link">Setup link</label>
                <div className="relay-secret-row">
                  <input
                    id="relay-setup-link"
                    type={showJoinLink ? "text" : "password"}
                    autoComplete="off"
                    value={joinLink}
                    aria-invalid={Boolean(joinLink && !parsedLink)}
                    aria-describedby="relay-link-help"
                    onChange={(e) => setJoinLink(e.target.value)}
                  />
                  <button
                    type="button"
                    className="btn sm"
                    aria-pressed={showJoinLink}
                    aria-controls="relay-setup-link"
                    title={showJoinLink ? "Hide" : "Show"}
                    onClick={() => setShowJoinLink((v) => !v)}
                  >
                    {showJoinLink ? "Hide" : "Show"}
                  </button>
                </div>
                <span id="relay-link-help" className="field-help">
                  {joinLink && !parsedLink ? "Enter a complete UniSync setup link." : "Paste the setup link from your other browser."}
                </span>
              </div>
            ) : (
              <label>
                Relay address
                <input
                  value={base}
                  onChange={(e) => url(e.target.value)}
                  placeholder="https://relay.example.org"
                  type="url"
                  aria-invalid={Boolean(base && !baseValid)}
                  aria-describedby="relay-address-help"
                />
                <span id="relay-address-help" className="field-help">
                  {base && !baseValid ? "Enter an HTTPS address or a local relay address." : "Enter the address of your relay."}
                </span>
              </label>
            )}
            <details className="relay-advanced" onToggle={(e) => {
              if (!e.currentTarget.open && mode === "advanced") setMode("create");
            }}>
              <summary>Advanced</summary>
              <label>
                Access token (optional)
                <input type="password" autoComplete="off" value={token} onChange={(e) => auth(e.target.value)} />
              </label>
              <button className="btn" type="button" aria-pressed={mode === "advanced"} onClick={() => setMode("advanced")}>
                Enter connection details manually
              </button>
              {mode === "advanced" && (
                <>
                  <label>
                    Relay ID
                    <input className="mono" value={tag} aria-invalid={Boolean(tag && !hexKey.test(tag.trim()))}
                      aria-describedby="relay-key-help" onChange={(e) => routing(e.target.value)} />
                  </label>
                  <div className="form-row">
                    <label>
                      Encryption key
                      <input className="mono" type="password" autoComplete="off" value={secret}
                        aria-invalid={Boolean(secret && !hexKey.test(secret.trim()))}
                        aria-describedby="relay-key-help" onChange={(e) => key(e.target.value)} />
                    </label>
                    <label>
                      Key version
                      <input type="number" value={epoch} min="0" aria-invalid={!epochValid}
                        aria-describedby="relay-key-help" onChange={(e) => setEpoch(e.target.value)} />
                    </label>
                  </div>
                  <p id="relay-key-help" className="field-help">
                    Enter 64 hex digits each for the ID and key, and a whole number of 0 or higher for the version. Use the same values in both browsers.
                  </p>
                </>
              )}
            </details>
            <div className="actions">
              <button type="submit" disabled={busy || !valid} className="btn pri">
                <KeyIcon size={14} />
                {busy ? "Connecting…" : mode === "create" ? "Create setup link" : "Connect"}
              </button>
              {mode === "advanced" && (
                <button disabled={busy || !baseValid} type="button" className="btn" onClick={() => void test(false)}>
                  Check relay
                </button>
              )}
            </div>
          </form>
        )}
        {(session || status) && (
          <p role={setupError || problem ? "alert" : "status"} className="muted" style={{ marginTop: 10 }}>
            {problem || status || "Relay connected."}
          </p>
        )}
      </div>
    </section>
  );
}
