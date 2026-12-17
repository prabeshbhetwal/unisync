import type { CSSProperties } from "react";

export type MotifShape = "solid" | "dot" | "ring" | "slash";

export interface MotifTile {
  color: string;
  ink: string;
  shape: MotifShape;
  toneIndex: number;
  deepStep: boolean;
}

/**
 * 8 high-contrast, colorblind-distinguishable tones paired with deeper
 * brightness steps (§6.3 Colorblind-Safe 4-Tile Visual Verification Motif).
 */
const MOTIF_TONES_BRIGHT: readonly string[] = [
  "#2FE39A", // 0: Signal Emerald
  "#67E3F9", // 1: Aether Cyan
  "#F5B94E", // 2: Amber Brass
  "#93A8FF", // 3: Iris Indigo
  "#F47E96", // 4: Prism Rose
  "#C49BFF", // 5: Soft Violet
  "#FB9A65", // 6: Coral Copper
  "#60A5FA", // 7: Executive Cobalt
];

const MOTIF_TONES_DEEP: readonly string[] = [
  "#0E8A58", // 0: Deep Emerald
  "#0D799E", // 1: Deep Cyan
  "#B56C0B", // 2: Deep Amber
  "#4353D8", // 3: Deep Iris
  "#BE3B58", // 4: Deep Rose
  "#6D3CC9", // 5: Deep Violet
  "#C05218", // 6: Deep Copper
  "#1D4ED8", // 7: Deep Cobalt
];

const MOTIF_SHAPES: readonly MotifShape[] = ["solid", "dot", "ring", "slash"];

function hexToBytes(raw: string): Uint8Array | null {
  const clean = raw.replace(/^0x/i, "").replace(/[\s:-]/g, "");
  if (clean.length < 8 || clean.length % 2 !== 0 || !/^[0-9a-fA-F]+$/.test(clean)) {
    return null;
  }
  const out = new Uint8Array(clean.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(clean.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function hashToFourBytes(input: Uint8Array): [number, number, number, number] {
  let h1 = 0x811c9dc5 >>> 0;
  let h2 = 0x9e3779b9 >>> 0;
  for (let i = 0; i < input.length; i++) {
    const b = input[i];
    h1 ^= b;
    h1 = Math.imul(h1, 0x01000193) >>> 0;
    h2 ^= (b + ((i * 31) & 0xff)) & 0xff;
    h2 = Math.imul(h2, 0x85ebca6b) >>> 0;
    h2 = ((h2 << 13) | (h2 >>> 19)) >>> 0;
  }
  h1 ^= h1 >>> 16;
  h1 = Math.imul(h1, 0x7feb352d) >>> 0;
  h1 ^= h1 >>> 15;
  h2 ^= h2 >>> 16;
  h2 = Math.imul(h2, 0x846ca68b) >>> 0;
  h2 ^= h2 >>> 15;
  const mixed = (h1 ^ h2) >>> 0;
  return [
    (mixed >>> 24) & 0xff,
    (mixed >>> 16) & 0xff,
    (mixed >>> 8) & 0xff,
    mixed & 0xff,
  ];
}

function extractSeedBytes(seed: string | number | Uint8Array | readonly number[]): [number, number, number, number] {
  if (seed instanceof Uint8Array) {
    // §6.3: 8-byte TLS EKM uses ekm[4..8] for the 4 visual motif tiles
    if (seed.length === 8) {
      return [seed[4], seed[5], seed[6], seed[7]];
    }
    if (seed.length === 4) {
      return [seed[0], seed[1], seed[2], seed[3]];
    }
    return hashToFourBytes(seed);
  }
  if (Array.isArray(seed)) {
    const arr = Uint8Array.from(seed.map((n) => n & 0xff));
    if (arr.length === 8) return [arr[4], arr[5], arr[6], arr[7]];
    if (arr.length === 4) return [arr[0], arr[1], arr[2], arr[3]];
    return hashToFourBytes(arr);
  }
  if (typeof seed === "number") {
    const buf = new Uint8Array(4);
    const v = seed >>> 0;
    buf[0] = (v >>> 24) & 0xff;
    buf[1] = (v >>> 16) & 0xff;
    buf[2] = (v >>> 8) & 0xff;
    buf[3] = v & 0xff;
    return hashToFourBytes(buf);
  }
  const str = String(seed ?? "").trim();
  const parsedHex = hexToBytes(str);
  if (parsedHex) {
    if (parsedHex.length === 8) {
      return [parsedHex[4], parsedHex[5], parsedHex[6], parsedHex[7]];
    }
    if (parsedHex.length === 4) {
      return [parsedHex[0], parsedHex[1], parsedHex[2], parsedHex[3]];
    }
    return hashToFourBytes(parsedHex);
  }
  const encoded = new TextEncoder().encode(str || "unisync-aether-v5");
  return hashToFourBytes(encoded);
}

/**
 * Deterministically derives 4 colorblind-safe tiles (8 tones x 4 inner shapes x 2 brightness steps)
 * from a verification seed (hex EKM, SAS string, device ID, or raw bytes).
 */
export function deriveMotifTiles(
  seed: string | number | Uint8Array | readonly number[],
): [MotifTile, MotifTile, MotifTile, MotifTile] {
  const bytes = extractSeedBytes(seed);
  const usedTones = new Set<number>();

  const tiles = bytes.map((byte, idx) => {
    let toneIndex = (byte + idx * 3) & 0x07;
    while (usedTones.has(toneIndex)) {
      toneIndex = (toneIndex + 1) & 0x07;
    }
    usedTones.add(toneIndex);

    const shape = MOTIF_SHAPES[((byte >>> 3) + idx) & 0x03];
    const deepStep = ((byte >>> 5) & 0x01) === 1;
    const color = deepStep ? MOTIF_TONES_DEEP[toneIndex] : MOTIF_TONES_BRIGHT[toneIndex];
    const ink = deepStep ? "#F3F5FA" : "#07090C";

    return { color, ink, shape, toneIndex, deepStep };
  });

  return tiles as [MotifTile, MotifTile, MotifTile, MotifTile];
}

export interface VerificationMotifProps {
  seed: string | number | Uint8Array | readonly number[];
  size?: number;
  compact?: boolean;
  className?: string;
  title?: string;
}

/**
 * Colorblind-Safe 4-Tile Visual Verification Motif (§6.3).
 * Encodes 24-bit visual verification entropy across 8 high-contrast tones,
 * 4 inner geometric shapes (solid, dot, ring, slash), and brightness steps.
 */
export function VerificationMotif({
  seed,
  size,
  compact = false,
  className = "",
  title = "Deterministic colorblind-safe 4-tile verification motif",
}: VerificationMotifProps) {
  const tiles = deriveMotifTiles(seed);
  const resolvedSize = size ?? (compact ? 26 : 36);
  const pad = compact ? 3 : 4;
  const gap = compact ? 2 : 2.5;
  const cell = Math.max(8, (resolvedSize - pad * 2 - gap) / 2);
  const rx = Math.max(2, Math.round(cell * 0.24));

  const positions: readonly [number, number][] = [
    [pad, pad],
    [pad + cell + gap, pad],
    [pad, pad + cell + gap],
    [pad + cell + gap, pad + cell + gap],
  ];

  const ariaSummary = tiles.map((t, i) => `tile ${i + 1} ${t.shape}`).join(", ");
  const style: CSSProperties = {
    width: resolvedSize,
    height: resolvedSize,
    flexShrink: 0,
  };

  return (
    <span
      className={`motif-4 ${compact ? "motif-4-compact" : ""} ${className}`.trim()}
      style={style}
      title={title}
      role="img"
      aria-label={`Verification motif: ${ariaSummary}`}
    >
      <svg
        width={resolvedSize}
        height={resolvedSize}
        viewBox={`0 0 ${resolvedSize} ${resolvedSize}`}
        fill="none"
        aria-hidden="true"
        style={{ display: "block" }}
      >
        {tiles.map((tile, idx) => {
          const [x, y] = positions[idx];
          const cx = x + cell / 2;
          const cy = y + cell / 2;
          return (
            <g key={idx}>
              <rect x={x} y={y} width={cell} height={cell} rx={rx} fill={tile.color} />
              {tile.shape === "dot" && (
                <circle cx={cx} cy={cy} r={cell * 0.21} fill={tile.ink} />
              )}
              {tile.shape === "ring" && (
                <circle
                  cx={cx}
                  cy={cy}
                  r={cell * 0.26}
                  stroke={tile.ink}
                  strokeWidth={Math.max(1.4, cell * 0.14)}
                />
              )}
              {tile.shape === "slash" && (
                <line
                  x1={x + cell * 0.24}
                  y1={y + cell * 0.76}
                  x2={x + cell * 0.76}
                  y2={y + cell * 0.24}
                  stroke={tile.ink}
                  strokeWidth={Math.max(1.5, cell * 0.14)}
                  strokeLinecap="round"
                />
              )}
            </g>
          );
        })}
      </svg>
    </span>
  );
}

export default VerificationMotif;
