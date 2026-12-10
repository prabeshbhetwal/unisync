import {
  createElement,
  memo,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import {
  CloudDownload,
  Code2,
  File,
  Globe,
  Image,
  Palette,
  Sparkles,
  Type,
  ExternalLink,
  HardDrive,
} from "lucide-react";
import {
  bytes,
  formats,
  httpUrl,
  language,
  middleTruncate,
  type Clip,
} from "../clips";

export const glyphs = {
  text: Type,
  url: Globe,
  code: Code2,
  color: Palette,
  image: Image,
  file: File,
  html: Sparkles,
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

const Code = memo(function Code({ text }: { text: string }) {
  const parts = useMemo(
    () =>
      text.split(
        /(\/\/[^\n]*|"(?:[^"\\]|\\.)*"|'[^'\n]*'|\b(?:const|let|await|if|return|from|import|function|async|fn|def|pub|true|false|export)\b|\b\d+\b)/g,
      ),
    [text],
  );
  return (
    <div className="codeblock">
      <small>{language(text)}</small>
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
            <span key={i} style={{ color: "var(--code-" + role + ")" }}>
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
          <Image />
        </div>
      )}
      <span>
        {middleTruncate(item.name || "Image", 40)}
        <small>
          {dims && dims + " · "}
          {totalBytes > 0 ? bytes(totalBytes) : ""}
          {item.blob?.type ? ` · ${item.blob.type}` : ""}
        </small>
      </span>
      <span className={"pill " + (item.lazy ? "lazy" : "cached")}>
        {item.lazy ? <CloudDownload /> : <HardDrive />}
        {item.lazy ? "Preview" : "Cached"}
      </span>
    </div>
  );
});

export const ClipView = memo(function ClipView({
  item,
  detail = false,
}: {
  item: Clip;
  detail?: boolean;
}) {
  const text = detail ? item.text : item.text.slice(0, 1600);
  switch (item.kind) {
    case "image":
      return <Picture item={item} />;
    case "file": {
      const totalBytes = item.sizeBytes ?? item.blob?.size ?? 0;
      const entryCount = item.fileManifest?.length ?? 0;
      return (
        <div className="file-preview">
          <File aria-hidden="true" />
          <span className="file-meta">
            {middleTruncate(item.name || item.text, detail ? 64 : 38)}
            <small>
              {bytes(totalBytes)}
              {entryCount > 1 ? ` · ${entryCount} entries` : ""}
              {item.blob?.type ? ` · ${item.blob.type}` : ""}
            </small>
          </span>
          <span className={"pill " + (item.lazy ? "lazy" : "cached")}>
            {item.lazy ? <CloudDownload /> : <HardDrive />}
            {item.lazy ? "On native device" : "Cached"}
          </span>
        </div>
      );
    }
    case "color": {
      const c = formats(item.text);
      return (
        <div className="color-preview">
          <span className="swatch-wrap checker">
            <i style={{ backgroundColor: c.RGB }} />
          </span>
          <span>
            <strong>{c.HEX}</strong>
            <small>{c.RGB}</small>
          </span>
        </div>
      );
    }
    case "url": {
      const url = httpUrl(item.text);
      return (
        <div className="url-preview">
          <span className="domain">
            <Globe aria-hidden="true" />
            {url?.hostname || "Link"}
          </span>
          <small title={item.text}>
            {detail ? item.text : middleTruncate(item.text, 64)}
          </small>
          {url && (
            <a
              className="open-link"
              aria-label={"Open " + url.hostname}
              href={url.href}
              target="_blank"
              rel="noreferrer"
            >
              Open link <ExternalLink aria-hidden="true" />
            </a>
          )}
        </div>
      );
    }
    case "code":
      return <Code text={text} />;
    case "html":
      // Parse full HTML so tags are never sliced mid-element; CSS line-clamp truncates cards visually.
      return <Rich html={item.text} />;
    default:
      return <div className="plain">{text}</div>;
  }
});
