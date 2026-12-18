import type { CSSProperties } from "react";
import appIconUrl from "./assets/app-icon.png";

export const APP_ICON_URL = appIconUrl;

export interface BrandProps {
  size?: number;
  className?: string;
  style?: CSSProperties;
  /**
   * When true (default), the icon sits next to visible "UniSync" text and is
   * marked decorative (`alt=""`, `aria-hidden="true"`) to prevent duplicate
   * screen-reader announcements. Set to false when rendered standalone.
   */
  decorative?: boolean;
  /**
   * Accessible label used as `alt` when `decorative={false}`.
   * Defaults to `"UniSync"`.
   */
  label?: string;
}

/**
 * Official UniSync desktop app icon ("Linked Clipboards" artwork, byte-matched
 * to the packaged desktop icon in `src-tauri/icons/128x128@2x.png`).
 */
export function Brand({
  size = 24,
  className,
  style,
  decorative = true,
  label = "UniSync",
}: BrandProps) {
  return (
    <img
      src={appIconUrl}
      width={size}
      height={size}
      alt={decorative ? "" : label}
      aria-hidden={decorative ? true : undefined}
      draggable={false}
      decoding="async"
      className={className ? `brand-mark ${className}` : "brand-mark"}
      style={{ width: size, height: size, ...style }}
    />
  );
}

export type BrandPrismMarkProps = BrandProps;

/**
 * Backward-compatible alias for the official UniSync app icon.
 * Preserves the historical `size = 20` default for any remaining callers.
 */
export function BrandPrismMark({
  size = 20,
  className,
  style,
  decorative,
  label,
}: BrandPrismMarkProps) {
  return (
    <Brand
      size={size}
      className={className}
      style={style}
      decorative={decorative}
      label={label}
    />
  );
}

export default Brand;
