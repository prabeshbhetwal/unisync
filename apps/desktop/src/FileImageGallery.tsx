import { useEffect, useLayoutEffect, useRef, useState } from "react";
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
  const gallery = useRef<HTMLElement>(null);
  const focusAfterPage = useRef(false);
  const [request, setRequest] = useState({ offset: 0 });
  const [loading, setLoading] = useState<number>();
  const [error, setError] = useState(false);
  const [viewer, setViewer] = useState<{ image: string; title: string }>();
  const [page, setPage] = useState<Awaited<ReturnType<typeof api.fileImagePage>> & { request: typeof request }>();
  const [failedRequest, setFailedRequest] = useState<typeof request>();
  const [downloaded, setDownloaded] = useState<number[]>([]);
  useEffect(() => {
    if (!item.manifest_spilled) return;
    let disposed = false;
    setFailedRequest(undefined);
    void api.fileImagePage(item.id, request.offset, pageSize).then(
      result => { if (!disposed) setPage({ ...result, request }); },
      () => { if (!disposed) setFailedRequest(request); },
    );
    return () => { disposed = true; };
  }, [item.id, item.manifest_spilled, item.blob_cached_locally, request]);
  const start = item.manifest_spilled ? page?.request.offset ?? 0 : request.offset;
  const pageFailed = failedRequest === request;
  const changingPage = item.manifest_spilled && !pageFailed && page?.request !== request;
  useLayoutEffect(() => {
    if (!focusAfterPage.current || changingPage) return;
    focusAfterPage.current = false;
    if (document.activeElement === document.body || document.activeElement === gallery.current) {
      gallery.current?.querySelector<HTMLButtonElement>(pageFailed ? "[role=alert] button" : ".file-images button")?.focus();
    }
  }, [request, changingPage, pageFailed]);
  const images = item.manifest_spilled ? page?.entries ?? [] : imageEntries(item);
  const total = page?.total ?? images.length;
  if (!total && !(pageFailed && item.blob_cached_locally)) return null;
  const visible = item.manifest_spilled ? images : images.slice(start, start + pageSize);
  function changePage(offset: number) {
    if (gallery.current?.contains(document.activeElement)) {
      focusAfterPage.current = true;
      gallery.current.focus({ preventScroll: true });
    }
    setError(false);
    setDownloaded([]);
    setRequest({ offset });
  }

  async function open(index: number, title: string) {
    if (inspect) return inspect();
    if (loading !== undefined || changingPage) return;
    setLoading(index);
    setError(false);
    try {
      const image = imageSource(await api.getImage(item.id, false, index));
      if (image) {
        setViewer({ image, title });
        if (!item.blob_cached_locally && !downloaded.includes(index)) setDownloaded([...downloaded, index]);
      } else setError(true);
    } catch {
      setError(true);
    } finally {
      setLoading(undefined);
    }
  }

  return (
    <section ref={gallery} tabIndex={-1} aria-label="Images in this clip" aria-busy={changingPage}>
      <div className="file-images">
        {visible.map(({ index, relative_path: name, size_bytes }) => (
          <button type="button" key={index} title={name}
            aria-label={`${inspect ? "Inspect" : "Open"} ${name}`}
            aria-busy={loading === index} aria-disabled={loading !== undefined || changingPage}
            onClick={() => void open(index, name)}>
            <span className="file-image-tile">
              <Thumbnail key={String(item.blob_cached_locally || downloaded.includes(index))} id={item.id} index={index} />
            </span>
            <span className="trunc">{name}</span>
            <span>{loading === index ? "Opening…" : formatSize(size_bytes)}</span>
          </button>
        ))}
      </div>
      {total > pageSize && (
        <div className="file-image-pages">
          <button type="button" className="btn xs" disabled={!start || loading !== undefined || changingPage}
            onClick={() => changePage(start - pageSize)}>Previous</button>
          <span role="status">{changingPage ? "Loading images…" : `${start + 1}–${Math.min(start + pageSize, total)} of ${total} images`}</span>
          <button type="button" className="btn xs" disabled={start + pageSize >= total || loading !== undefined || changingPage}
            onClick={() => changePage(start + pageSize)}>Next</button>
        </div>
      )}
      {pageFailed && <small role="alert">Couldn’t load this page.{" "}
        <button type="button" className="btn xs" onClick={() => changePage(request.offset)}>Retry</button>
      </small>}
      {error && <small role="alert">Couldn’t preview this image. Try again or download the files.</small>}
      {viewer && <ImageViewer {...viewer} onClose={() => setViewer(undefined)} />}
    </section>
  );
}
