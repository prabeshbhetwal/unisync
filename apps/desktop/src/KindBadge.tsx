import { CodeIcon, DocumentTextIcon, FileIcon, ImageIcon, LinkIcon, ShieldKeyholeIcon } from "./icons";
import { hasRichFormatting } from "./smart";
import type { PasteItemDto } from "./types";

/** Names shown for a detected language, and the letters that fit its badge. No letters means the code icon. */
const LANGUAGES: Record<string, readonly [name: string, letters?: string]> = {
  bash: ["Shell", "SH"], sh: ["Shell", "SH"], shell: ["Shell", "SH"],
  c: ["C", "C"], cpp: ["C++", "C++"], "c++": ["C++", "C++"], csharp: ["C#", "C#"], "c#": ["C#", "C#"],
  css: ["CSS", "CSS"], go: ["Go", "GO"], html: ["HTML"], java: ["Java"], json: ["JSON"],
  javascript: ["JavaScript", "JS"], js: ["JavaScript", "JS"], jsx: ["JavaScript", "JSX"],
  typescript: ["TypeScript", "TS"], ts: ["TypeScript", "TS"], tsx: ["TypeScript", "TSX"],
  kotlin: ["Kotlin", "KT"], markdown: ["Markdown", "MD"], php: ["PHP", "PHP"],
  python: ["Python", "PY"], py: ["Python", "PY"], ruby: ["Ruby", "RB"], rust: ["Rust", "RS"], rs: ["Rust", "RS"],
  sql: ["SQL", "SQL"], swift: ["Swift"], toml: ["TOML"], xml: ["XML", "XML"], yaml: ["YAML", "YML"], yml: ["YAML", "YML"],
};

export function languageName(language: string | null | undefined): string {
  if (!language) return "Code";
  return LANGUAGES[language.toLowerCase()]?.[0] ?? language[0].toUpperCase() + language.slice(1);
}

function languageLetters(language: string | null | undefined): string | null {
  return LANGUAGES[language?.toLowerCase() ?? ""]?.[1] ?? null;
}

const SHORT_EXTENSIONS: Record<string, string> = {
  docx: "DOC", xlsx: "XLS", pptx: "PPT", jpeg: "JPG", tiff: "TIF", mpeg: "MPG",
};

/** A file's type in the three letters a badge can hold, or null when it has none that fit. */
export function extensionLetters(name: string | null | undefined): string | null {
  const extension = name?.includes(".") ? name.split(".").pop()!.toLowerCase() : "";
  if (SHORT_EXTENSIONS[extension]) return SHORT_EXTENSIONS[extension];
  return /^[a-z0-9]{1,3}$/.test(extension) ? extension.toUpperCase() : null;
}

type BadgeItem = Pick<PasteItemDto, "primary_type" | "is_code_snippet"> &
  Partial<Pick<PasteItemDto, "otp_info" | "color_info" | "thumbnail_data_url" | "file_name" | "preview_text" | "code_language" | "html_content">>;

/** The small square that says what a clip is, the same in every list. */
export function KindBadge({ item }: { item: BadgeItem }) {
  if (item.otp_info) return <span className="kind-badge k-otp"><ShieldKeyholeIcon size={14} active /></span>;
  if (item.primary_type === "Color" && item.color_info) {
    const { r, g, b, a } = item.color_info;
    return <span className="kind-badge alpha-checker" style={{ ["--swatch" as string]: `rgba(${r}, ${g}, ${b}, ${a / 255})`, borderColor: "var(--rim-hi)" }} />;
  }
  if (item.primary_type === "Image") {
    return (
      <span className="kind-badge k-image">
        {item.thumbnail_data_url ? <img src={item.thumbnail_data_url} alt="" /> : <ImageIcon size={14} />}
      </span>
    );
  }
  if (item.primary_type === "File") {
    return <span className="kind-badge k-pdf">{extensionLetters(item.file_name || item.preview_text) ?? <FileIcon size={14} />}</span>;
  }
  if (item.is_code_snippet) return <span className="kind-badge k-code">{languageLetters(item.code_language) ?? <CodeIcon size={14} />}</span>;
  if (item.primary_type === "Url") return <span className="kind-badge k-link"><LinkIcon size={14} /></span>;
  if (hasRichFormatting(item as PasteItemDto)) return <span className="kind-badge">Aa</span>;
  return <span className="kind-badge"><DocumentTextIcon size={14} /></span>;
}
