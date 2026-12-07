import { createElement, useEffect, useState, type ReactNode } from "react";
import {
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
import { bytes, formats, httpUrl, language, type Clip } from "../clips";

export const glyphs = {
  text: Type,
  url: Globe,
  code: Code2,
  color: Palette,
  image: Image,
  file: File,
  html: Sparkles,
};
function Rich({ html }: { html: string }) {
  const template = document.createElement("template");
  template.innerHTML = html;
  function render(node: Node, i: number): ReactNode {
    if (node.nodeType === Node.TEXT_NODE) return node.textContent;
    if (
      !(node instanceof Element) ||
      /^(SCRIPT|STYLE|IFRAME|OBJECT|SVG|MATH|TEMPLATE)$/.test(node.tagName)
    )
      return null;
    const tag = node.tagName.toLowerCase();
    const safe = [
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
  return (
    <div className="rich">
      {Array.from(template.content.childNodes, render)}
    </div>
  );
}
function Code({ text }: { text: string }) {
  const parts = text.split(
    /(\/\/[^\n]*|"(?:[^"\\]|\\.)*"|'[^'\n]*'|\b(?:const|let|await|if|return|from|import|function|async|fn|def|pub|true|false|export)\b|\b\d+\b)/g,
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
}
function Picture({ item }: { item: Clip }) {
  const [url, set] = useState(""),
    [size, setSize] = useState("");
  useEffect(() => {
    if (!item.blob) return;
    const src = URL.createObjectURL(item.blob);
    set(src);
    return () => URL.revokeObjectURL(src);
  }, [item.blob]);
  return (
    <div className="picture">
      {url && (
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
      )}
      <span>
        {item.name}
        <small>
          {size && size + " · "}
          {item.blob && bytes(item.blob.size)} · {item.blob?.type}
        </small>
      </span>
    </div>
  );
}
export function ClipView({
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
    case "file":
      return (
        <div className="file-preview">
          <File />
          <span>
            {item.name}
            <small>
              {bytes(item.blob?.size || 0)} · {item.blob?.type || "File"}
            </small>
          </span>
          <span className="pill">
            <HardDrive />
            Cached
          </span>
        </div>
      );
    case "color": {
      const c = formats(item.text);
      return (
        <div className="color-preview">
          <i style={{ backgroundColor: c.HEX }} />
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
            <Globe />
            {url?.hostname}
          </span>
          <small>{text}</small>
          {url && (
            <a
              className="open-link"
              aria-label={"Open " + url.hostname}
              href={url.href}
              target="_blank"
              rel="noreferrer"
            >
              Open link <ExternalLink />
            </a>
          )}
        </div>
      );
    }
    case "code":
      return <Code text={text} />;
    case "html":
      return <Rich html={text} />;
    default:
      return <div className="plain">{text}</div>;
  }
}
