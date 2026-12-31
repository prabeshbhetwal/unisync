import {
  createElement,
  memo,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import {
  ArchiveIcon,
  ClockIcon,
  CloudIcon,
  CodeIcon,
  CopyIcon,
  DocumentTextIcon,
  ExternalLinkIcon,
  EyeIcon,
  EyeOffIcon,
  FileIcon,
  ForbiddenIcon,
  GlobeIcon,
  HardDriveIcon,
  ImageIcon,
  KeyIcon,
  LinkIcon,
  MailIcon,
  PaletteIcon,
  ShieldCheckIcon,
  ShieldKeyholeIcon,
  ShieldWarningIcon,
  SmartphoneIcon,
  SparklesIcon,
  TerminalIcon,
  type SolarIconComponent,
} from "../icons";
import {
  bytes,
  colorContrast,
  decodeJwtPreview,
  detectEntities,
  formatOtpCode,
  formatOtpCountdown,
  formats,
  httpUrl,
  language,
  maskOtpCode,
  middleTruncate,
  plain,
  prettifyJson,
  stripTrackingParams,
  type Clip,
  type DetectedEntity,
  type Kind,
  type SmartLens,
} from "../clips";

export const glyphs: Record<Kind, SolarIconComponent> = {
  text: DocumentTextIcon,
  url: LinkIcon,
  code: CodeIcon,
  color: PaletteIcon,
  image: ImageIcon,
  file: FileIcon,
  html: SparklesIcon,
};

export const smartLensGlyphs: Record<SmartLens, SolarIconComponent> = {
  codes: ShieldKeyholeIcon,
  notes: DocumentTextIcon,
  web_contacts: LinkIcon,
  dev_design: CodeIcon,
  media: ImageIcon,
  files: FileIcon,
};

const Rich = memo(function Rich({ html }: { html: string }) {
  const nodes = useMemo<ReactNode[]>(() => {
    if (typeof document === "undefined") return [html];
    const template = document.createElement("template");
    template.innerHTML = html;
    function render(node: Node, i: number): ReactNode {
      if (node.nodeType === Node.TEXT_NODE) return node.textContent;
      if (
        !(node instanceof Element) ||
        /^(SCRIPT|STYLE|IFRAME|OBJECT|EMBED|VIDEO|AUDIO|IMG|SVG|MATH|TEMPLATE|NOSCRIPT)$/.test(
          node.tagName,
        )
      )
        return null;
      const tag = node.tagName.toLowerCase();
      // Preserve link emphasis safely as underlined text (never executing or navigating).
      const safe =
        tag === "a"
          ? "u"
          : [
                "p",
                "strong",
                "b",
                "em",
                "i",
                "u",
                "br",
                "ul",
                "ol",
                "li",
                "blockquote",
                "code",
              ].includes(tag)
            ? tag
            : "span";
      return createElement(
        safe,
        { key: i },
        ...(safe === "br" ? [] : Array.from(node.childNodes, render)),
      );
    }
    return Array.from(template.content.childNodes, render);
  }, [html]);
  return <div className="rich">{nodes}</div>;
});

const Code = memo(function Code({
  text,
  langOverride,
}: {
  text: string;
  langOverride?: string;
}) {
  const parts = useMemo(
    () =>
      text.split(
        /(\/\/[^\n]*|"(?:[^"\\]|\\.)*"|'[^'\n]*'|\b(?:const|let|await|if|return|from|import|function|async|fn|def|pub|true|false|export|null)\b|\b\d+\b)/g,
      ),
    [text],
  );
  return (
    <div className="codeblock">
      <small>{langOverride || language(text)}</small>
      <pre>
        {parts.map((s, i) => {
          const role = s.startsWith("//")
            ? "comment"
            : /^["']/.test(s)
              ? "string"
              : /^\d+$/.test(s)
                ? "number"
                : i % 2
                  ? "keyword"
                  : "fg";
          return (
            <span key={i} style={{ color: `var(--us-code-${role})` }}>
              {s}
            </span>
          );
        })}
      </pre>
    </div>
  );
});

const Picture = memo(function Picture({ item }: { item: Clip }) {
  const [url, set] = useState(""),
    [size, setSize] = useState("");
  useEffect(() => {
    if (!item.blob) {
      set("");
      return;
    }
    const src = URL.createObjectURL(item.blob);
    set(src);
    return () => URL.revokeObjectURL(src);
  }, [item.blob]);
  const dims =
    item.imageWidth && item.imageHeight
      ? `${item.imageWidth} × ${item.imageHeight}`
      : size;
  const totalBytes = item.sizeBytes ?? item.blob?.size ?? 0;
  return (
    <div className="picture">
      {url ? (
        <img
          src={url}
          alt={item.name || "Clipboard image"}
          onLoad={(e) =>
            setSize(
              e.currentTarget.naturalWidth +
                " × " +
                e.currentTarget.naturalHeight,
            )
          }
        />
      ) : (
        <div className="picture-placeholder" aria-hidden="true">
          <ImageIcon size={22} active color="var(--us-sig-iris)" />
        </div>
      )}
      <span>
        {middleTruncate(item.name || "Image", 44)}
        <small>
          {dims && dims + " · "}
          {totalBytes > 0 ? bytes(totalBytes) : ""}
          {item.blob?.type ? ` · ${item.blob.type}` : ""}
        </small>
      </span>
      <span className={"pill " + (item.lazy ? "lazy" : "cached")}>
        {item.lazy ? <CloudIcon size={12} /> : <HardDriveIcon size={12} />}
        {!item.blob ? "Name only" : item.lazy ? "Preview" : "Cached"}
      </span>
    </div>
  );
});

/** Isolated 1s countdown badge so OTP ticking never re-renders the entire feed. */
export function OtpCountdown({
  expiresAtMs,
  compact = false,
}: {
  expiresAtMs?: number;
  compact?: boolean;
}) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!expiresAtMs) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [expiresAtMs]);

  if (!expiresAtMs) return null;
  const remaining = expiresAtMs - now;
  const urgent = remaining < 60_000;
  if (compact) {
    return (
      <span
        className={"row-t live-otp" + (urgent ? " urgent" : "")}
        title={`Expires in ${formatOtpCountdown(expiresAtMs, now)}`}
      >
        {formatOtpCountdown(expiresAtMs, now)}
      </span>
    );
  }
  return (
    <span className={"pill otp-countdown" + (urgent ? " urgent" : "")}>
      <ClockIcon size={12} />
      {formatOtpCountdown(expiresAtMs, now)}
    </span>
  );
}

const OtpCardBody = memo(function OtpCardBody({
  item,
  detail,
  inline,
  onCopyOtp,
  onBurnOtp,
  onDismissOtp,
}: {
  item: Clip;
  detail: boolean;
  inline: boolean;
  onCopyOtp?: (item: Clip) => void;
  onBurnOtp?: (item: Clip) => void;
  onDismissOtp?: (item: Clip) => void;
}) {
  const [masked, setMasked] = useState(false);
  const otp = item.otpInfo!;
  const rawCode = otp.normalizedCode || otp.code;
  const displayCode = masked ? maskOtpCode(rawCode) : formatOtpCode(rawCode);
  const channelLabel = otp.channel.toUpperCase();
  const flapGroups = displayCode.split(" ");

  return (
    <div className="otp-smart-card">
      <div className="otp-header">
        <span className="pill otp-service">
          <ShieldKeyholeIcon size={12} active />
          {otp.serviceName || "Verification code"} · {channelLabel}
        </span>
        {otp.domainHint && <span className="domain">{otp.domainHint}</span>}
        <OtpCountdown expiresAtMs={item.expiresAtMs} />
      </div>
      <div className="otp-code-row">
        {detail ? (
          <div className="split-flap-row" aria-label={displayCode}>
            {flapGroups.map((group, gIdx) => (
              <div className="flap-grp" key={gIdx}>
                {Array.from(group).map((ch, cIdx) => (
                  <span className="flap-digit" key={`${gIdx}-${cIdx}`}>
                    {ch}
                  </span>
                ))}
              </div>
            ))}
          </div>
        ) : (
          <code className={"otp-code-value" + (masked ? " masked" : "")}>
            {displayCode}
          </code>
        )}
        <div
          className="smart-inline-actions"
          onClick={(e) => e.stopPropagation()}
        >
          {!inline && onCopyOtp && (
            <button
              type="button"
              className="btn pri sm"
              onClick={() => onCopyOtp(item)}
            >
              <CopyIcon size={12} />
              Copy
            </button>
          )}
          <button
            type="button"
            className="btn sm"
            aria-label={masked ? "Show code" : "Mask code"}
            onClick={() => setMasked((m) => !m)}
          >
            {masked ? <EyeIcon size={12} /> : <EyeOffIcon size={12} />}
            {masked ? "Show" : "Hide"}
          </button>
          {!inline && onBurnOtp && (
            <button
              type="button"
              className="btn rose sm"
              onClick={() => onBurnOtp(item)}
            >
              <ShieldWarningIcon size={12} />
              Delete code
            </button>
          )}
          {!inline && onDismissOtp && (
            <button
              type="button"
              className="btn sm"
              onClick={() => onDismissOtp(item)}
            >
              <ForbiddenIcon size={12} />
              Not a code
            </button>
          )}
        </div>
      </div>
      {(detail || inline) && otp.senderLabel && (
        <small className="muted">Sender: {otp.senderLabel}</small>
      )}
    </div>
  );
});

const HtmlSmartBody = memo(function HtmlSmartBody({
  item,
  detail,
}: {
  item: Clip;
  detail: boolean;
}) {
  const [showPlain, setShowPlain] = useState(false);
  if (detail) {
    return <Rich html={item.text} />;
  }
  return (
    <div className="rich-smart">
      <div className="rich-toggle-bar" onClick={(e) => e.stopPropagation()}>
        <div
          className="mini-segment"
          role="group"
          aria-label="Note format preview"
        >
          <button
            type="button"
            aria-pressed={!showPlain}
            onClick={() => setShowPlain(false)}
          >
            Formatted
          </button>
          <button
            type="button"
            aria-pressed={showPlain}
            onClick={() => setShowPlain(true)}
          >
            Plain
          </button>
        </div>
      </div>
      {showPlain ? (
        <div className="plain">{plain(item)}</div>
      ) : (
        <Rich html={item.text} />
      )}
    </div>
  );
});

function EntityActionPills({
  entities,
  onCopyValue,
}: {
  entities: DetectedEntity[];
  onCopyValue?: (value: string, label: string) => void;
}) {
  const actionable = entities
    .filter((e) => e.kind !== "otp" && e.kind !== "color")
    .slice(0, 4);
  if (!actionable.length) return null;

  return (
    <div className="entity-bar" onClick={(e) => e.stopPropagation()}>
      {actionable.map((ent) => {
        const key = `${ent.kind}:${ent.value}`;
        if (ent.kind === "email" && ent.actionUrl) {
          return (
            <a key={key} className="entity-pill" href={ent.actionUrl}>
              <MailIcon size={12} />
              {ent.value}
            </a>
          );
        }
        if (ent.kind === "phone" && ent.actionUrl) {
          return (
            <a key={key} className="entity-pill" href={ent.actionUrl}>
              <SmartphoneIcon size={12} />
              {ent.value}
            </a>
          );
        }
        if (ent.kind === "tracking_number" && ent.actionUrl) {
          return (
            <a
              key={key}
              className="entity-pill"
              href={ent.actionUrl}
              target="_blank"
              rel="noreferrer"
            >
              <ArchiveIcon size={12} />
              {ent.label}
              <ExternalLinkIcon size={11} />
            </a>
          );
        }
        if (ent.kind === "url" && ent.actionUrl) {
          return (
            <a
              key={key}
              className="entity-pill"
              href={ent.actionUrl}
              target="_blank"
              rel="noreferrer"
            >
              <GlobeIcon size={12} />
              {ent.label}
              <ExternalLinkIcon size={11} />
            </a>
          );
        }
        if (ent.kind === "uuid") {
          return (
            <button
              key={key}
              type="button"
              className="entity-pill"
              onClick={() => onCopyValue?.(ent.value, ent.label)}
            >
              <KeyIcon size={12} />
              {ent.label}
            </button>
          );
        }
        if (ent.kind === "json") {
          return (
            <span key={key} className="entity-pill static">
              <TerminalIcon size={12} />
              {ent.label}
            </span>
          );
        }
        if (ent.kind === "jwt") {
          return (
            <span key={key} className="entity-pill static">
              <ShieldCheckIcon size={12} />
              {ent.label}
            </span>
          );
        }
        return null;
      })}
    </div>
  );
}

const JwtPreviewCard = memo(function JwtPreviewCard({
  token,
  detail,
  inline,
}: {
  token: string;
  detail: boolean;
  inline: boolean;
}) {
  const [showHeader, setShowHeader] = useState(false);
  const decoded = useMemo(() => decodeJwtPreview(token), [token]);
  if (!decoded) return <div className="plain">{token}</div>;
  const expText =
    decoded.exp !== undefined
      ? new Date(decoded.exp * 1000).toLocaleString()
      : undefined;

  return (
    <div className="jwt-preview">
      <div className="jwt-head">
        <span className="pill jwt-pill">
          <ShieldCheckIcon size={12} active />
          JWT · {decoded.alg}
        </span>
        {decoded.expired !== undefined && (
          <span
            className={"pill " + (decoded.expired ? "jwt-expired" : "cached")}
          >
            {decoded.expired ? "Expired" : "Active"}
          </span>
        )}
        {decoded.sub && <small>sub: {decoded.sub}</small>}
        {decoded.iss && <small>iss: {decoded.iss}</small>}
        {inline && !detail && (
          <button
            type="button"
            className="chip-act sm-toggle"
            onClick={(e) => {
              e.stopPropagation();
              setShowHeader((v) => !v);
            }}
          >
            {showHeader ? "Hide header" : "Show header"}
          </button>
        )}
      </div>
      {expText && <small className="muted">Expires: {expText}</small>}
      {detail || inline ? (
        <div className="jwt-json-grid">
          {(detail || showHeader) && (
            <div className="codeblock">
              <small>Header</small>
              <pre>{JSON.stringify(decoded.header, null, 2)}</pre>
            </div>
          )}
          <div className="codeblock">
            <small>Payload (decoded locally · unverified)</small>
            <pre>{JSON.stringify(decoded.payload, null, 2)}</pre>
          </div>
        </div>
      ) : (
        <div className="jwt-claims">
          Claims: {decoded.payloadKeys.slice(0, 6).join(", ") || "none"}
        </div>
      )}
    </div>
  );
});

const JsonSmartBody = memo(function JsonSmartBody({
  text,
  label,
}: {
  text: string;
  label: string;
}) {
  const [pretty, setPretty] = useState(true);
  const formatted = useMemo(() => prettifyJson(text), [text]);
  return (
    <div className="json-smart">
      <div className="json-head">
        <span className="entity-pill static">
          <TerminalIcon size={12} />
          {label}
        </span>
        {formatted && (
          <div
            className="mini-segment"
            role="group"
            aria-label="JSON view"
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              aria-pressed={pretty}
              onClick={() => setPretty(true)}
            >
              Prettified
            </button>
            <button
              type="button"
              aria-pressed={!pretty}
              onClick={() => setPretty(false)}
            >
              Raw
            </button>
          </div>
        )}
      </div>
      <Code text={pretty && formatted ? formatted : text} langOverride="json" />
    </div>
  );
});

export interface ClipViewProps {
  item: Clip;
  detail?: boolean;
  inline?: boolean;
  onCopyOtp?: (item: Clip) => void;
  onBurnOtp?: (item: Clip) => void;
  onDismissOtp?: (item: Clip) => void;
  onCopyValue?: (value: string, label: string) => void;
}

export const ClipView = memo(function ClipView({
  item,
  detail = false,
  inline = false,
  onCopyOtp,
  onBurnOtp,
  onDismissOtp,
  onCopyValue,
}: ClipViewProps) {
  const entities = useMemo(() => detectEntities(item), [item]);
  const text = detail ? item.text : item.text.slice(0, 2400);

  if (item.otpInfo && !item.otpDismissed) {
    return (
      <OtpCardBody
        item={item}
        detail={detail}
        inline={inline}
        onCopyOtp={onCopyOtp}
        onBurnOtp={onBurnOtp}
        onDismissOtp={onDismissOtp}
      />
    );
  }

  const jwtEntity = entities.find((e) => e.kind === "jwt");
  if (jwtEntity && (item.kind === "text" || item.kind === "code")) {
    return (
      <JwtPreviewCard token={jwtEntity.value} detail={detail} inline={inline} />
    );
  }

  const jsonEntity = entities.find((e) => e.kind === "json");
  if (
    jsonEntity &&
    (inline || detail) &&
    (item.kind === "code" || item.kind === "text")
  ) {
    return <JsonSmartBody text={text} label={jsonEntity.label} />;
  }

  switch (item.kind) {
    case "image":
      return <Picture item={item} />;
    case "file": {
      const totalBytes = item.sizeBytes ?? item.blob?.size ?? 0;
      const entryCount = item.fileManifest?.length ?? 0;
      return (
        <div className="file-preview pdf-folio">
          <FileIcon size={24} active color="var(--us-sig-rose)" />
          <span className="file-meta">
            {!detail && middleTruncate(item.name || item.text, 46)}
            <small>
              {bytes(totalBytes)}
              {entryCount > 1 ? ` · ${entryCount} entries` : ""}
              {item.blob?.type ? ` · ${item.blob.type}` : ""}
            </small>
          </span>
          <span className={"pill " + (item.lazy ? "lazy" : "cached")}>
            {item.lazy ? <CloudIcon size={12} /> : <HardDriveIcon size={12} />}
            {item.lazy ? "Details only" : "This browser"}
          </span>
        </div>
      );
    }
    case "color": {
      const c = formats(item.text);
      const contrast = colorContrast(item.text);
      return (
        <div className="color-preview">
          <span className="swatch-wrap checker">
            <i style={{ backgroundColor: c.RGB }} />
          </span>
          <span className="color-details">
            <strong>{c.HEX}</strong>
            <small>{c.RGB}</small>
            <small className="mono">{c.OKLCH}</small>
            {!detail && (
              <div className="color-wcag-inline">
                <span className="pill">
                  White {contrast.vsWhite}:1 ({contrast.whiteGrade})
                </span>
                <span className="pill">
                  Dark {contrast.vsDark}:1 ({contrast.darkGrade})
                </span>
              </div>
            )}
          </span>
        </div>
      );
    }
    case "url": {
      const url = httpUrl(item.text);
      const cleaned = stripTrackingParams(item.text);
      return (
        <div className="url-preview">
          <div className="url-head">
            <span className="domain">
              <LinkIcon size={12} color="var(--us-sig-em)" />
              {url?.hostname || "Link"}
            </span>
            {cleaned.cleaned && (
              <span className="pill clean-badge">
                Strips {cleaned.removedCount} tracking{" "}
                {cleaned.removedCount === 1 ? "param" : "params"}
              </span>
            )}
          </div>
          <small title={item.text}>
            {detail ? item.text : middleTruncate(item.text, 78)}
          </small>
          {cleaned.cleaned && (
            <small className="cleaned-url-preview" title={cleaned.url}>
              Clean: {middleTruncate(cleaned.url, 72)}
            </small>
          )}
          {!inline && url && (
            <div
              className="smart-inline-actions"
              onClick={(e) => e.stopPropagation()}
            >
              <a
                className="btn sm"
                aria-label={"Open " + url.hostname}
                href={url.href}
                target="_blank"
                rel="noreferrer"
              >
                Open link <ExternalLinkIcon size={12} />
              </a>
            </div>
          )}
        </div>
      );
    }
    case "code":
      return <Code text={text} />;
    case "html":
      return <HtmlSmartBody item={item} detail={detail} />;
    default:
      return (
        <>
          <div className="plain">{text}</div>
          {!detail && (
            <EntityActionPills entities={entities} onCopyValue={onCopyValue} />
          )}
        </>
      );
  }
});
