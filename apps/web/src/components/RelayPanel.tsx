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
}: {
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
    [epoch, setEpoch] = useState("1");
  const [status, setStatus] = useState(""),
    [busy, setBusy] = useState(false);

  async function test(link: boolean) {
    setBusy(true);
    try {
      if (link) {
        const s = await connect(base, token, tag, secret, Number(epoch));
        localStorage.setItem("unisync.relay.url", s.base);
        localStorage.setItem("unisync.relay.tag", s.tag);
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
        Connect to your self-hosted mailbox. Clip contents are encrypted in this
        browser before upload.
      </p>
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
              <dt>Sync state</dt>
              <dd>{session.afterSeq > 0 ? `Synced · seq ${session.afterSeq}` : "Ready"}</dd>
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
              Circle ID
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
              End-to-end encrypted in your browser before upload. Session
              credentials stay in memory for this tab only.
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
            {session ? "Connected to your Circle mailbox." : status}
          </p>
        )}
      </div>
    </section>
  );
}
