import { useEffect, useState } from "react";
import { api } from "./api";
import { formatSize, ImageViewer } from "./clips";
import { ImageIcon } from "./icons";
import { imageSource, requestInlineImage } from "./InlineImagePreview";
import type { PasteItemDto } from "./types";

const pageSize = 6;

export function imageEntries(item: PasteItemDto) {
  const entries = item.file_entries?.length ? item.file_entries :
    [{ relative_path: item.file_name ?? "", size_bytes: item.total_size_bytes, is_dir: false }];
  return entries.flatMap((entry, index) =>
    !entry.is_dir && /\.(?:png|jpe?g|webp|bmp|gif|tiff?)$/i.test(entry.relative_path) ? [{ ...entry, index }] : []);
}

export function Thumbnail({ id, index, badge = false }: { id: string; index?: number; badge?: boolean }) {
  const [src, setSrc] = useState<string | null>();
  useEffect(() => {
    if (!badge) return requestInlineImage(id, setSrc, index);
    // Don't decode every row that passes through the viewport during a fling.
    let cancel: (() => void) | undefined;
    const timer = window.setTimeout(() => { cancel = requestInlineImage(id, setSrc, index, true); }, 150);
    return () => { window.clearTimeout(timer); cancel?.(); };
  }, [id, index, badge]);
  return src ? <img alt="" src={src} onError={() => setSrc(null)} /> : <ImageIcon size={badge ? 14 : 26} aria-hidden="true" />;
}

type Props = { item: PasteItemDto; inspect?: () => void };

export function FileImageGallery(props: Props) {
  // Discard in-flight results on a selection or privacy change, even A → B → A.
  return <Gallery key={props.item.id} {...props} />;
}

function Gallery({ item, inspect }: Props) {
  const [start, setStart] = useState(0);
  const [loading, setLoading] = useState<number>();
  const [error, setError] = useState(false);
  const [viewer, setViewer] = useState<{ image: string; title: string }>();
  const [page, setPage] = useState<Awaited<ReturnType<typeof api.fileImagePage>>>();
  useEffect(() => {
    if (!item.manifest_spilled) return;
    let disposed = false;
    void api.fileImagePage(item.id, start, pageSize).then(
      result => { if (!disposed) setPage(result); },
      () => { if (!disposed) setPage(undefined); },
    );
    return () => { disposed = true; };
  }, [item.id, item.manifest_spilled, item.blob_cached_locally, start]);
  const images = item.manifest_spilled ? page?.entries ?? [] : imageEntries(item);
  const total = page?.total ?? images.length;
  if (!total) return null;
  const visible = item.manifest_spilled ? images : images.slice(start, start + pageSize);
  function changePage(offset: number) {
    setError(false);
    setPage(undefined);
    setStart(offset);
  }

  async function open(index: number, title: string) {
    if (inspect) return inspect();
    if (loading !== undefined) return;
    setLoading(index);
    setError(false);
    try {
      const image = imageSource(await api.getImage(item.id, false, index));
      if (image) setViewer({ image, title });
      else setError(true);
    } catch {
      setError(true);
    } finally {
      setLoading(undefined);
    }
  }

  return (
    <section aria-label="Images in this clip">
      <div className="file-images">
        {visible.map(({ index, relative_path: name, size_bytes }) => (
          <button type="button" key={index} title={name}
            aria-label={`${inspect ? "Inspect" : "Open"} ${name}`}
            aria-busy={loading === index} aria-disabled={loading !== undefined}
            onClick={() => void open(index, name)}>
            <span className="file-image-tile">
              <Thumbnail key={String(item.blob_cached_locally)} id={item.id} index={index} />
            </span>
            <span className="trunc">{name}</span>
            <span>{loading === index ? "Opening…" : formatSize(size_bytes)}</span>
          </button>
        ))}
      </div>
      {total > pageSize && (
        <div className="file-image-pages">
          <button type="button" className="btn xs" disabled={!start || loading !== undefined}
            onClick={() => changePage(start - pageSize)}>Previous</button>
          <span role="status">{start + 1}–{Math.min(start + pageSize, total)} of {total} images</span>
          <button type="button" className="btn xs" disabled={start + pageSize >= total || loading !== undefined}
            onClick={() => changePage(start + pageSize)}>Next</button>
        </div>
      )}
      {error && <small role="alert">Couldn’t preview this image. Try again or download the files.</small>}
      {viewer && <ImageViewer {...viewer} onClose={() => setViewer(undefined)} />}
    </section>
  );
}
