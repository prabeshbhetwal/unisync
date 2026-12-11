import { useState } from "react";
import { Cable, KeyRound, QrCode, RefreshCw, ShieldCheck } from "lucide-react";
import { connect, health, inspectUri, type Session } from "../relay";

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
    [busy, setBusy] = useState(false),
    [uri, setUri] = useState("");
  const [invitation, setInvitation] = useState<ReturnType<typeof inspectUri>>();
  const [uriError, setUriError] = useState("");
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
        setStatus("Connected to your Circle mailbox.");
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
        <Cable aria-hidden="true" />
      </div>
      <h1>Relay &amp; Circle</h1>
      <p>
        Connect to your self-hosted mailbox. Clip contents are encrypted in this
        browser before upload.
      </p>
      <div className="panel">
        <h2>
          <ShieldCheck aria-hidden="true" />
          Tier 4 relay
        </h2>
        {session ? (
          <>
            <dl>
              <dt>Endpoint</dt>
              <dd>{session.base}</dd>
              <dt>Key fingerprint</dt>
              <dd className="mono">{session.fingerprint}</dd>
              <dt>Cursor</dt>
              <dd className="mono">
                {session.afterSeq > 0 ? `Seq #${session.afterSeq}` : "Ready"}
              </dd>
              <dt>Session</dt>
              <dd>This tab only · Auto-locks after 15 min idle</dd>
            </dl>
            <div className="actions">
              <button
                type="button"
                className="primary"
                disabled={syncing}
                onClick={refresh}
              >
                <RefreshCw className={syncing ? "spin" : undefined} aria-hidden="true" />
                {syncing ? "Receiving…" : "Receive clips"}
              </button>
              <button
                type="button"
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
              Bearer token · optional
              <input
                type="password"
                autoComplete="off"
                value={token}
                onChange={(e) => auth(e.target.value)}
              />
            </label>
            <label>
              Circle routing tag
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
                Circle epoch key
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
                Epoch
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
              Use the current routing tag and epoch secret from your Circle.
              HKDF derives a separate XChaCha20-Poly1305 key for each envelope.
              Session credentials stay in memory only.
            </p>
            <div className="actions">
              <button type="submit" disabled={busy} className="primary">
                <KeyRound aria-hidden="true" />
                {busy ? "Connecting…" : "Connect"}
              </button>
              <button
                disabled={busy}
                type="button"
                onClick={() => void test(false)}
              >
                Test health
              </button>
            </div>
          </form>
        )}
        {status && <p role="status">{status}</p>}
      </div>
      <div className="panel">
        <h2>
          <QrCode aria-hidden="true" />
          Inspect a pairing invitation
        </h2>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            try {
              setInvitation(inspectUri(uri));
              setUriError("");
              setUri("");
            } catch (err) {
              setInvitation(undefined);
              setUriError(String(err));
            }
          }}
        >
          <label>
            Pairing URI
            <input
              type="password"
              autoComplete="off"
              value={uri}
              onChange={(e) => setUri(e.target.value)}
              placeholder="unisync://pair/v1/…"
              required
            />
          </label>
          <button type="submit">Inspect locally</button>
        </form>
        {uriError && <p role="alert">{uriError}</p>}
        {invitation && (
          <dl>
            <dt>Device</dt>
            <dd>{invitation.device}</dd>
            <dt>Device fingerprint</dt>
            <dd>{invitation.fingerprint}</dd>
            <dt>Circle fingerprint</dt>
            <dd>{invitation.circle}</dd>
            <dt>Relay hint</dt>
            <dd>{invitation.hint}</dd>
            <dt>{invitation.expired ? "Expired" : "Expires"}</dt>
            <dd>{invitation.expires}</dd>
          </dl>
        )}
      </div>
    </section>
  );
}
