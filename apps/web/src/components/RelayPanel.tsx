import { useState } from "react";
import {
  KeyIcon,
  PlugIcon,
  RefreshIcon,
  ShieldCheckIcon,
} from "../icons";
import { connect, health, type Session } from "../relay";

export function RelayPanel({
  session,
  syncing = false,
  onConnect,
  refresh,
  problem,
  lastOk,
}: {
  problem?: string;
  lastOk?: number;
  session?: Session;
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

  async function test(link: boolean) {
    setBusy(true);
    try {
      if (link) {
        const s = await connect(base, token, tag, secret, Number(epoch));
        localStorage.setItem("unisync.relay.url", s.base);
        localStorage.setItem("unisync.relay.tag", s.tag);
        localStorage.setItem("unisync.relay.epoch", String(s.epoch));
        onConnect(s);
        auth("");
        key("");
        setStatus("");
      } else setStatus("Healthy · " + (await health(base)));
    } catch (e) {
      setStatus(
        e instanceof TypeError
          ? "Relay unreachable. Check the URL (HTTPS or http://localhost) and allow this browser origin in your relay CORS settings."
          : String(e),
      );
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="page">
      <div className="page-icon">
        <PlugIcon size={20} active />
      </div>
      <h1>Relay &amp; Circle</h1>
      <p>
        Pass clips between web browsers through a relay you host.
      </p>
      <div className="vault-alert" role="note">
        <p>
          <strong>UniSync desktop and phone apps cannot sync with this page yet.</strong>{" "}
          No app shows these values, and no app reads what this page uploads.
        </p>
        <p>
          What works: enter the same relay, ID, key and key version in two
          browsers. You can choose any 64 hex digits for the ID and the key; keep
          the key private. Upload a clip in one and receive it in the other.
          Removing a clip in one browser does not remove it from the other.
        </p>
      </div>
      <div className="panel">
        <h2>
          <ShieldCheckIcon size={16} active color="var(--us-sig-em)" />
          Relay sync
        </h2>
        {session ? (
          <>
            <dl>
              <dt>Endpoint</dt>
              <dd>{session.base}</dd>
              <dt>Key fingerprint</dt>
              <dd className="mono">{session.fingerprint}</dd>
              <dt>State</dt>
              <dd>
                {problem ??
                  (session.afterSeq > 0
                    ? `Received up to item ${session.afterSeq}`
                    : "Ready")}
              </dd>
              <dt>Last reached</dt>
              <dd>{lastOk ? new Date(lastOk).toLocaleTimeString() : "Not yet"}</dd>
              <dt>Session</dt>
              <dd>This tab only · Auto-locks after 15 min idle</dd>
            </dl>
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
                  onConnect();
                  setStatus("Relay locked.");
                }}
              >
                Lock relay
              </button>
            </div>
          </>
        ) : (
          <form
            onSubmit={(e) => {
              e.preventDefault();
              void test(true);
            }}
          >
            <label>
              Relay endpoint
              <input
                value={base}
                onChange={(e) => url(e.target.value)}
                placeholder="https://relay.example.org or http://127.0.0.1:8787"
                type="url"
                required
              />
            </label>
            <label>
              Access token (optional)
              <input
                type="password"
                autoComplete="off"
                value={token}
                onChange={(e) => auth(e.target.value)}
              />
            </label>
            <label>
              Mailbox ID
              <input
                className="mono"
                value={tag}
                onChange={(e) => routing(e.target.value)}
                placeholder="64 hex digits"
                required
                pattern="[a-fA-F0-9]{64}"
              />
            </label>
            <div className="form-row">
              <label>
                Encryption key
                <input
                  type="password"
                  autoComplete="off"
                  value={secret}
                  onChange={(e) => key(e.target.value)}
                  placeholder="64 hex digits"
                  pattern="[a-fA-F0-9]{64}"
                  required
                />
              </label>
              <label>
                Key version
                <input
                  type="number"
                  value={epoch}
                  onChange={(e) => setEpoch(e.target.value)}
                  min="0"
                  required
                />
              </label>
            </div>
            <p className="muted">
              The token and key are kept in this tab's memory only. Clips are
              scrambled with the key before upload. A new key version also means
              a new ID and key: if nothing arrives, check all three match.
            </p>
            <div className="actions">
              <button type="submit" disabled={busy} className="btn pri">
                <KeyIcon size={14} />
                {busy ? "Connecting…" : "Connect"}
              </button>
              <button
                disabled={busy}
                type="button"
                className="btn"
                onClick={() => void test(false)}
              >
                Test health
              </button>
            </div>
          </form>
        )}
        {(session || status) && (
          <p role="status" className="muted" style={{ marginTop: 10 }}>
            {session ? (problem ?? "Connected to the relay.") : status}
          </p>
        )}
      </div>
    </section>
  );
}
