import { useEffect, useRef, useState, type ComponentProps, type ReactNode } from "react";
import { api } from "./api";
import { imageDetails, ImageViewer } from "./clips";
import { HardDriveIcon, MaximizeIcon } from "./icons";
import type { PasteItemDto } from "./types";

// Only accept embedded raster data from the desktop command or sync metadata.
export function imageSource(value: string | null) {
  if (!value) return null;
  const comma = value.indexOf(",");
  const payloadLen = value.length - comma - 1;
  if (comma < 0 || payloadLen === 0 || payloadLen % 4 !== 0) return null;
  return /^data:image\/(?:png|jpeg|webp|gif|bmp|tiff);base64,[A-Za-z0-9+/]+={0,2}$/i.test(value) ? value : null;
}

// Tauri invokes cannot be aborted. Allow a new selection to overtake a slow read,
// but drop superseded queued work and never keep a cache of resolved images.
let activeReads = 0;
const waiting = new Set<() => void>();

export function requestInlineImage(id: string, deliver: (source: string | null) => void, fileIndex?: number, badge = false) {
  let cancelled = false;
  async function read() {
    waiting.delete(read);
    activeReads++;
    let source: string | null = null;
    try {
      const image = badge ? api.getImage(id, true, fileIndex, true)
        : fileIndex === undefined ? api.getImage(id, true) : api.getImage(id, true, fileIndex);
      source = imageSource(await image);
    } catch {
      // Missing or oversized images can still be opened explicitly or retried.
    } finally {
      activeReads--;
      waiting.values().next().value?.();
    }
    if (!cancelled) deliver(source);
  }

  // Skip the discarded mount in React StrictMode before invoking native code.
  queueMicrotask(() => {
    if (cancelled) return;
    if (activeReads < 2) void read();
    else waiting.add(read);
  });
  return () => {
    cancelled = true;
    waiting.delete(read);
  };
}

function useInlineImagePreview(item: PasteItemDto) {
  const [brokenThumbnail, setBrokenThumbnail] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<string | null>();
  const thumbnail = imageSource(item.thumbnail_data_url);
  const showThumbnail = thumbnail !== null && thumbnail !== brokenThumbnail;
  const readLocal = !showThumbnail && (item.blob_cached_locally || attempt > 0);

  useEffect(() => {
    if (readLocal) return requestInlineImage(item.id, setResult);
  }, [item.id, readLocal, attempt]);

  return {
    source: showThumbnail ? thumbnail : result,
    loading: readLocal && result === undefined,
    onError: () => {
      if (showThumbnail) setBrokenThumbnail(thumbnail);
      else setResult(null);
    },
    retry: () => {
      setResult(undefined);
      setAttempt(n => n + 1);
    },
  };
}

const imageStyle = { width: "100%", height: "100%", objectFit: "contain", display: "block" } as const;

function CachedImage({ item, open }: { item: PasteItemDto; open: () => void }) {
  const preview = useInlineImagePreview(item);
  if (preview.source) {
    return (
      <button type="button" className="open-inline-image" onClick={open} aria-label={`Open ${item.file_name || "image"} at full size`}>
        <img src={preview.source} alt={item.file_name || "Captured image"} style={imageStyle} onError={preview.onError} />
      </button>
    );
  }
  return (
    <div style={{ display: "grid", justifyItems: "center", gap: 8, fontSize: 12, color: "var(--ink-2)" }}>
      <span role="status">
        {preview.loading ? "Loading preview…" : item.blob_cached_locally
          ? "Preview unavailable. Try Full Size."
          : "Image not downloaded. Choose Full Size to fetch it."}
      </span>
      {!preview.loading && (
        <button type="button" className="btn xs" onClick={preview.retry} title="Check this device for the image again">
          Retry preview
        </button>
      )}
    </div>
  );
}

interface PreviewProps {
  item: PasteItemDto;
  openRequested?: boolean;
  onKeepOffline: () => void;
  onNotify?: ComponentProps<typeof ImageViewer>["onNotify"];
  children?: ReactNode;
}

export function InlineImagePreview(props: PreviewProps) {
  // Remount synchronously on selection, including A → B → A. A late manual
  // download cannot update the next card or reopen a viewer after Privacy Veil.
  return <SelectedImage key={props.item.id} {...props} />;
}

type ViewerState = "idle" | "loading" | "failed" | { image: string; open: boolean };

function SelectedImage({ item, openRequested, onKeepOffline, onNotify, children }: PreviewProps) {
  const [viewer, setViewer] = useState<ViewerState>("idle");
  const viewerLoading = useRef(false);

  useEffect(() => {
    if (item.blob_cached_locally) {
      setViewer((current) => (current === "failed" ? "idle" : current));
    }
  }, [item.blob_cached_locally]);

  useEffect(() => {
    if (openRequested) void openViewer();
  }, [openRequested]);

  async function openViewer() {
    if (viewer === "loading") return;
    if (typeof viewer === "object") {
      setViewer({ ...viewer, open: true });
      return;
    }
    if (viewerLoading.current) return;
    viewerLoading.current = true;
    setViewer("loading");
    try {
      // The inline read can be downscaled. Ask for the original only on demand.
      const image = imageSource(await api.getImage(item.id, false));
      setViewer(image ? { image, open: true } : "failed");
    } catch (error) {
      onNotify?.("Couldn't load full-size image", String(error), "error");
      setViewer("failed");
    } finally {
      viewerLoading.current = false;
    }
  }

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <div className="detail-image-frame">
        {typeof viewer === "object" ? (
          <button type="button" className="open-inline-image" onClick={openViewer} aria-label={`Open ${item.file_name || "image"} at full size`}>
            <img src={viewer.image} alt={item.file_name || "Captured image"} style={imageStyle} onError={() => setViewer("failed")} />
          </button>
        ) : (
          <CachedImage key={String(item.blob_cached_locally)} item={item} open={openViewer} />
        )}
        {children}
      </div>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8, flexWrap: "wrap" }}>
        <span style={{ fontSize: 13, fontWeight: 600 }} className="trunc">
          {item.file_name || "Clipboard Image"}
        </span>
        <div style={{ display: "flex", gap: 5, alignItems: "center", flexWrap: "wrap" }}>
          <span style={{ fontSize: 12, color: "var(--ink-3)" }}>{imageDetails(item)}</span>
          <button type="button" className="btn xs" disabled={viewer === "loading"} onClick={openViewer}>
            <MaximizeIcon size={11} /> {viewer === "loading" ? "Loading…" : "Full size"}
          </button>
          {!item.kept_offline && (
            <button type="button" className="btn xs" onClick={onKeepOffline}>
              <HardDriveIcon size={11} /> Keep offline
            </button>
          )}
        </div>
      </div>
      {viewer === "failed" && <small role="status">Couldn’t load the full-size image. Try again.</small>}
      {typeof viewer === "object" && viewer.open && (
        <ImageViewer
          image={viewer.image}
          itemId={item.id}
          title={item.file_name || undefined}
          onNotify={onNotify}
          onClose={() => setViewer({ ...viewer, open: false })}
        />
      )}
    </div>
  );
}
