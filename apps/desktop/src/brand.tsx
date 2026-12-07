import { useId } from "react";

export function Brand({ size = 28 }: { size?: number }) {
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  return <svg width={size} height={size} viewBox="0 0 512 512" aria-hidden="true">
    <defs>
      <linearGradient id={id + "-bg"} x1="56" y1="40" x2="456" y2="472" gradientUnits="userSpaceOnUse">
        <stop offset="0" stopColor="var(--us-brand-from)" />
        <stop offset=".5" stopColor="var(--us-brand-via)" />
        <stop offset="1" stopColor="var(--us-brand-to)" />
      </linearGradient>
      <clipPath id={id + "-upper"}><circle cx="304" cy="186" r="50" /></clipPath>
      <clipPath id={id + "-lower"}><circle cx="208" cy="330" r="50" /></clipPath>
      <mask id={id + "-a"} maskUnits="userSpaceOnUse" x="0" y="0" width="512" height="512">
        <rect width="512" height="512" fill="white" />
        <rect x="208" y="186" width="176" height="208" rx="44" fill="none" stroke="black" strokeWidth="64" clipPath={"url(#" + id + "-lower)"} />
      </mask>
      <mask id={id + "-b"} maskUnits="userSpaceOnUse" x="0" y="0" width="512" height="512">
        <rect width="512" height="512" fill="white" />
        <rect x="128" y="122" width="176" height="208" rx="44" fill="none" stroke="black" strokeWidth="64" clipPath={"url(#" + id + "-upper)"} />
      </mask>
    </defs>
    <path d="M256 0C437 0 512 75 512 256S437 512 256 512 0 437 0 256 75 0 256 0Z" fill={"url(#" + id + "-bg)"} />
    <g fill="none" stroke="white" strokeWidth="40">
      <rect x="128" y="122" width="176" height="208" rx="44" mask={"url(#" + id + "-a)"} />
      <rect x="208" y="186" width="176" height="208" rx="44" mask={"url(#" + id + "-b)"} />
    </g>
    <rect x="172" y="94" width="88" height="52" rx="26" fill="white" />
    <path d="M256 232a16 16 0 0 1 7 30.4l3 21.6h-20l3-21.6A16 16 0 0 1 256 232Z" fill="white" />
  </svg>;
}
