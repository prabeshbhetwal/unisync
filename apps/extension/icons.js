// UniSync Aether v5.1 — Solar Icons Two-Register SVG Sprite & Custom Marks
// Aligned 1:1 with design/icons/manifest.json (CC-BY-4.0 Solar Icons geometry).
// Zero Unicode symbols or emojis anywhere in product chrome.

const SVG_NS = "http://www.w3.org/2000/svg";

/**
 * Solar Icons Two-Register definitions matching design/icons/manifest.json.
 * - linear: 1.75px stroke, round linecap/linejoin for resting controls, rows, and metadata.
 * - duotone: BoldDuotone with secondary layer bound to CSS --solar-secondary-opacity (0.38 dark / 0.30 light).
 */
export const SOLAR_SYMBOLS = Object.freeze({
  bolt: {
    linear:
      '<path d="M13.5 3L5.5 13.5H12L10.5 21L18.5 10.5H12L13.5 3Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M13.5 2.5L5 13.5H11.5L13.5 2.5Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M12.5 10.5H19L10.5 21.5L12.5 10.5Z" fill="currentColor"/>',
  },
  palette: {
    linear:
      '<path d="M12 3C7.03 3 3 7.03 3 12C3 16.97 7.03 21 12 21C13.66 21 14.5 20.1 14.5 19C14.5 18.42 14.28 17.9 13.94 17.5C13.62 17.12 13.45 16.65 13.45 16.12C13.45 15.1 14.28 14.25 15.3 14.25H17.25C19.32 14.25 21 12.57 21 10.5C21 6.36 16.97 3 12 3Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><circle cx="7.75" cy="11.5" r="1.15" fill="currentColor"/><circle cx="10.25" cy="7.75" r="1.15" fill="currentColor"/><circle cx="14.75" cy="7.75" r="1.15" fill="currentColor"/>',
    duotone:
      '<path d="M12 2.5C6.75 2.5 2.5 6.75 2.5 12C2.5 17.25 6.75 21.5 12 21.5C13.8 21.5 14.75 20.5 14.75 19.2C14.75 18.55 14.5 17.98 14.12 17.55C13.78 17.16 13.62 16.68 13.62 16.15C13.62 15.12 14.46 14.3 15.5 14.3H17.4C19.65 14.3 21.5 12.55 21.5 10.45C21.5 6.06 17.25 2.5 12 2.5Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><circle cx="7.75" cy="11.5" r="1.5" fill="currentColor"/><circle cx="10.5" cy="7.5" r="1.5" fill="currentColor"/><circle cx="15" cy="7.5" r="1.5" fill="currentColor"/><circle cx="17.25" cy="10.75" r="1.35" fill="currentColor"/>',
  },
  settings: {
    linear:
      '<circle cx="12" cy="12" r="3" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M19.4 15A1.65 1.65 0 0 0 19.73 16.82L19.79 16.88A2 2 0 1 1 16.96 19.71L16.9 19.65A1.65 1.65 0 0 0 15.08 19.32A1.65 1.65 0 0 0 14.08 20.83V21A2 2 0 1 1 10.08 21V20.91A1.65 1.65 0 0 0 9 19.4A1.65 1.65 0 0 0 7.18 19.73L7.12 19.79A2 2 0 1 1 4.29 16.96L4.35 16.9A1.65 1.65 0 0 0 4.68 15.08A1.65 1.65 0 0 0 3.17 14.08H3A2 2 0 1 1 3 10.08H3.09A1.65 1.65 0 0 0 4.6 9A1.65 1.65 0 0 0 4.27 7.18L4.21 7.12A2 2 0 1 1 7.04 4.29L7.1 4.35A1.65 1.65 0 0 0 8.92 4.68H9A1.65 1.65 0 0 0 10 3.17V3A2 2 0 1 1 14 3V3.09A1.65 1.65 0 0 0 15 4.6A1.65 1.65 0 0 0 16.82 4.27L16.88 4.21A2 2 0 1 1 19.71 7.04L19.65 7.1A1.65 1.65 0 0 0 19.32 8.92V9A1.65 1.65 0 0 0 20.83 10H21A2 2 0 1 1 21 14H20.91A1.65 1.65 0 0 0 19.4 15Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M12 2.5C13.1 2.5 14 3.4 14 4.5C14.7 4.7 15.3 5 15.9 5.3L16.8 4.4C17.6 3.6 18.8 3.6 19.6 4.4C20.4 5.2 20.4 6.4 19.6 7.2L18.7 8.1C19 8.7 19.3 9.3 19.5 10C20.6 10 21.5 10.9 21.5 12C21.5 13.1 20.6 14 19.5 14C19.3 14.7 19 15.3 18.7 15.9L19.6 16.8C20.4 17.6 20.4 18.8 19.6 19.6C18.8 20.4 17.6 20.4 16.8 19.6L15.9 18.7C15.3 19 14.7 19.3 14 19.5C14 20.6 13.1 21.5 12 21.5C10.9 21.5 10 20.6 10 19.5C9.3 19.3 8.7 19 8.1 18.7L7.2 19.6C6.4 20.4 5.2 20.4 4.4 19.6C3.6 18.8 3.6 17.6 4.4 16.8L5.3 15.9C5 15.3 4.7 14.7 4.5 14C3.4 14 2.5 13.1 2.5 12C2.5 10.9 3.4 10 4.5 10C4.7 9.3 5 8.7 5.3 8.1L4.4 7.2C3.6 6.4 3.6 5.2 4.4 4.4C5.2 3.6 6.4 3.6 7.2 4.4L8.1 5.3C8.7 5 9.3 4.7 10 4.5C10 3.4 10.9 2.5 12 2.5Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><circle cx="12" cy="12" r="3.4" fill="currentColor"/>',
  },
  magnifier: {
    linear:
      '<circle cx="11.2" cy="11.2" r="7.2" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M16.8 16.8L20.5 20.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<circle cx="11.2" cy="11.2" r="7.5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M16.8 16.8L20.5 20.5" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"/><circle cx="11.2" cy="11.2" r="3.2" fill="currentColor"/>',
  },
  close: {
    linear:
      '<path d="M6.5 6.5L17.5 17.5M17.5 6.5L6.5 17.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<circle cx="12" cy="12" r="9.5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M8.5 8.5L15.5 15.5M15.5 8.5L8.5 15.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>',
  },
  check: {
    linear:
      '<path d="M4.5 12.5L9.5 17.5L19.5 6.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<circle cx="12" cy="12" r="9.5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M7.5 12.5L10.5 15.5L16.8 8.8" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>',
  },
  "check-read": {
    linear:
      '<path d="M2.5 12.6L6.4 16.5L14.5 7.5M8.5 12.8L12.1 16.5L21 7.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M2.5 12.6L6.4 16.5L14.5 7.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M8.5 12.8L12.1 16.5L21 7.2" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>',
  },
  "download-minimalistic": {
    linear:
      '<path d="M12 4V15.5M12 15.5L7.8 11.3M12 15.5L16.2 11.3M4.5 17.5V18.2C4.5 19.3 5.4 20.2 6.5 20.2H17.5C18.6 20.2 19.5 19.3 19.5 18.2V17.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<rect x="3.5" y="15.5" width="17" height="5.5" rx="2.5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M12 4V14.8M12 14.8L8 10.8M12 14.8L16 10.8" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>',
  },
  "shield-keyhole": {
    linear:
      '<path d="M12 2.8L4.5 5.8V11.3C4.5 16.1 7.7 20.2 12 21.5C16.3 20.2 19.5 16.1 19.5 11.3V5.8L12 2.8Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><circle cx="12" cy="10.6" r="1.7" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M12 12.3V15.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<path d="M12 2.4L4.2 5.5V11.3C4.2 16.3 7.5 20.5 12 21.8C16.5 20.5 19.8 16.3 19.8 11.3V5.5L12 2.4Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><circle cx="12" cy="10.5" r="2" fill="currentColor"/><path d="M12 12.2V15.6" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/>',
  },
  "document-text": {
    linear:
      '<path d="M7 3.2H13.8L18.5 7.9V18.8C18.5 19.9 17.6 20.8 16.5 20.8H7C5.9 20.8 5 19.9 5 18.8V5.2C5 4.1 5.9 3.2 7 3.2Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><path d="M8.5 11.5H15M8.5 15.2H13.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<path d="M7 2.8H14L19 7.8V18.8C19 20.1 17.9 21.2 16.6 21.2H7C5.7 21.2 4.6 20.1 4.6 18.8V5.2C4.6 3.9 5.7 2.8 7 2.8Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M8.5 11.5H15.2M8.5 15.2H13.2" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>',
  },
  "link-minimalistic": {
    linear:
      '<path d="M9.8 14.2L14.2 9.8M10.8 7.4L12.6 5.6C14.2 4 16.8 4 18.4 5.6C20 7.2 20 9.8 18.4 11.4L16.6 13.2M13.2 16.6L11.4 18.4C9.8 20 7.2 20 5.6 18.4C4 16.8 4 14.2 5.6 12.6L7.4 10.8" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M10.5 7.6L12.6 5.5C14.3 3.8 17 3.8 18.6 5.5C20.2 7.1 20.2 9.8 18.6 11.4L16.5 13.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M13.5 16.4L11.4 18.5C9.8 20.2 7.1 20.2 5.5 18.5C3.8 16.9 3.8 14.2 5.5 12.6L7.6 10.5M9.5 14.5L14.5 9.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/>',
  },
  "code-square": {
    linear:
      '<rect x="3.2" y="3.2" width="17.6" height="17.6" rx="4.5" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M9.6 9.2L6.8 12L9.6 14.8M14.4 9.2L17.2 12L14.4 14.8M12.8 8.4L11.2 15.6" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<rect x="2.8" y="2.8" width="18.4" height="18.4" rx="5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M9.6 9.2L6.8 12L9.6 14.8M14.4 9.2L17.2 12L14.4 14.8M12.8 8.4L11.2 15.6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>',
  },
  gallery: {
    linear:
      '<rect x="3.2" y="3.8" width="17.6" height="16.4" rx="4" fill="none" stroke="currentColor" stroke-width="1.75"/><circle cx="8.6" cy="9" r="1.5" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M4.2 17.5L9.2 13L12.6 16.1L15.4 13.5L19.8 17.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<rect x="2.8" y="3.5" width="18.4" height="17" rx="4.5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><circle cx="8.5" cy="8.8" r="1.8" fill="currentColor"/><path d="M4.2 18.2L9.3 13.1L12.8 16.4L15.6 13.7L19.8 18.2H4.2Z" fill="currentColor"/>',
  },
  "file-text": {
    linear:
      '<path d="M6.8 3.2H13.5L18.5 8.2V18.8C18.5 19.9 17.6 20.8 16.5 20.8H6.8C5.7 20.8 4.8 19.9 4.8 18.8V5.2C4.8 4.1 5.7 3.2 6.8 3.2Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/><path d="M13.5 3.2V8.2H18.5M8.5 13H15M8.5 16.5H12.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M6.8 2.8H13.5L18.8 8.1V18.8C18.8 20.1 17.7 21.2 16.4 21.2H6.8C5.5 21.2 4.4 20.1 4.4 18.8V5.2C4.4 3.9 5.5 2.8 6.8 2.8Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M13.5 2.8V8.1H18.8L13.5 2.8Z" fill="currentColor"/><path d="M8.5 13.2H15M8.5 16.6H12.5" fill="none" stroke="currentColor" stroke-width="1.95" stroke-linecap="round"/>',
  },
  pin: {
    linear:
      '<path d="M9.2 4.2H14.8L14 9.2L17.4 12.2V14H6.6V12.2L10 9.2L9.2 4.2ZM12 14V20.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M9 3.8H15L14.2 9.2L17.8 12.3V14.3H6.2V12.3L9.8 9.2L9 3.8Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M12 14.2V20.8M7.5 14.2H16.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/>',
  },
  "alt-arrow-down": {
    linear:
      '<path d="M6.5 9.2L12 14.8L17.5 9.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<circle cx="12" cy="12" r="9.5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M7.5 10L12 14.5L16.5 10" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>',
  },
  "arrow-right-up": {
    linear:
      '<path d="M7.5 16.5L16.5 7.5M16.5 7.5H9.5M16.5 7.5V14.5" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M7.5 16.5L16.5 7.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M9.5 7.5H16.5V14.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>',
  },
  "case-minimalistic": {
    linear:
      '<rect x="3.2" y="7.2" width="17.6" height="13.2" rx="3.5" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M8.8 7.2V5.4C8.8 4.3 9.7 3.4 10.8 3.4H13.2C14.3 3.4 15.2 4.3 15.2 5.4V7.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<rect x="2.8" y="7" width="18.4" height="13.8" rx="3.8" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M8.8 7V5.4C8.8 4.2 9.7 3.2 10.9 3.2H13.1C14.3 3.2 15.2 4.2 15.2 5.4V7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><rect x="8.5" y="12.2" width="7" height="2.4" rx="1.2" fill="currentColor"/>',
  },
  user: {
    linear:
      '<circle cx="12" cy="8.2" r="3.6" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M5.2 19.6C5.6 16.4 8.4 14.4 12 14.4C15.6 14.4 18.4 16.4 18.8 19.6" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<circle cx="12" cy="8" r="4" fill="currentColor"/><path d="M4.8 19.6C5.3 16.1 8.2 14 12 14C15.8 14 18.7 16.1 19.2 19.6C19.3 20.3 18.7 20.8 18 20.8H6C5.3 20.8 4.7 20.3 4.8 19.6Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/>',
  },
  "users-group-rounded": {
    linear:
      '<circle cx="9.2" cy="8.5" r="3" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M3.8 18.8C4.3 16.1 6.5 14.5 9.2 14.5C11.9 14.5 14.1 16.1 14.6 18.8" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/><circle cx="16.2" cy="9.5" r="2.2" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M15.8 14.8C17.8 15 19.4 16.3 19.8 18.4" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<circle cx="16.2" cy="9.5" r="2.6" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M15.6 14.6C18 14.8 19.8 16.3 20.3 18.8H14.8" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><circle cx="9.2" cy="8.4" r="3.4" fill="currentColor"/><path d="M3.5 19.2C4 16.1 6.3 14.2 9.2 14.2C12.1 14.2 14.4 16.1 14.9 19.2H3.5Z" fill="currentColor"/>',
  },
  global: {
    linear:
      '<circle cx="12" cy="12" r="8.6" fill="none" stroke="currentColor" stroke-width="1.75"/><ellipse cx="12" cy="12" rx="3.8" ry="8.6" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M3.8 12H20.2" fill="none" stroke="currentColor" stroke-width="1.75"/>',
    duotone:
      '<circle cx="12" cy="12" r="9" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><ellipse cx="12" cy="12" rx="3.8" ry="8.8" fill="none" stroke="currentColor" stroke-width="1.8"/><path d="M3.4 12H20.6" fill="none" stroke="currentColor" stroke-width="1.8"/>',
  },
  copy: {
    linear:
      '<rect x="8.2" y="8.2" width="11.6" height="11.6" rx="2.8" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M15.8 8.2V6.4C15.8 5.1 14.7 4 13.4 4H6.4C5.1 4 4 5.1 4 6.4V13.4C4 14.7 5.1 15.8 6.4 15.8H8.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<rect x="4" y="4" width="11.8" height="11.8" rx="3" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><rect x="8.2" y="8.2" width="11.8" height="11.8" rx="3" fill="currentColor"/>',
  },
  "trash-bin-trash": {
    linear:
      '<path d="M4.5 7H19.5M9.5 4H14.5M6.8 7L7.6 18.4C7.7 19.6 8.7 20.5 9.9 20.5H14.1C15.3 20.5 16.3 19.6 16.4 18.4L17.2 7M10.2 11.2V16.2M13.8 11.2V16.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M6.4 7L7.3 18.5C7.4 19.8 8.5 20.8 9.8 20.8H14.2C15.5 20.8 16.6 19.8 16.7 18.5L17.6 7H6.4Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M4.5 7H19.5M9.5 4H14.5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>',
  },
  add: {
    linear:
      '<path d="M12 5.2V18.8M5.2 12H18.8" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<circle cx="12" cy="12" r="9.5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M12 7.5V16.5M7.5 12H16.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/>',
  },
  refresh: {
    linear:
      '<path d="M19.2 10.5A7.5 7.5 0 0 0 6.2 7.2M4.8 13.5A7.5 7.5 0 0 0 17.8 16.8M6.2 4.2V7.6H9.6M17.8 19.8V16.4H14.4" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<circle cx="12" cy="12" r="9" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M17.5 10.8A5.8 5.8 0 0 0 7.4 8.2M6.5 13.2A5.8 5.8 0 0 0 16.6 15.8M7.4 5.8V8.6H10.2M16.6 18.2V15.4H13.8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>',
  },
  "lock-keyhole": {
    linear:
      '<rect x="4.5" y="10.2" width="15" height="10.4" rx="3.2" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M8.2 10.2V7.5C8.2 5.4 9.9 3.7 12 3.7C14.1 3.7 15.8 5.4 15.8 7.5V10.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/><circle cx="12" cy="15.2" r="1.4" fill="currentColor"/>',
    duotone:
      '<rect x="4.2" y="10" width="15.6" height="11" rx="3.5" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M8.2 10V7.5C8.2 5.4 9.9 3.7 12 3.7C14.1 3.7 15.8 5.4 15.8 7.5V10" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><circle cx="12" cy="15.3" r="1.8" fill="currentColor"/>',
  },
  "danger-triangle": {
    linear:
      '<path d="M10.4 4.8L3.4 17.2C2.7 18.4 3.6 19.8 5 19.8H19C20.4 19.8 21.3 18.4 20.6 17.2L13.6 4.8C12.9 3.6 11.1 3.6 10.4 4.8Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round"/><path d="M12 9.5V13.6" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/><circle cx="12" cy="16.5" r="1" fill="currentColor"/>',
    duotone:
      '<path d="M10.4 4.6L3.2 17.2C2.5 18.5 3.4 20 4.9 20H19.1C20.6 20 21.5 18.5 20.8 17.2L13.6 4.6C12.9 3.3 11.1 3.3 10.4 4.6Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M12 9.4V13.8" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/><circle cx="12" cy="16.8" r="1.2" fill="currentColor"/>',
  },
  "undo-left": {
    linear:
      '<path d="M5.5 9.2H14.2C16.9 9.2 19 11.3 19 14C19 16.7 16.9 18.8 14.2 18.8H10.5M5.5 9.2L9.2 5.5M5.5 9.2L9.2 12.9" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M5.5 9.2H14.2C16.9 9.2 19 11.3 19 14C19 16.7 16.9 18.8 14.2 18.8H10.5" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M9.2 5.5L5.5 9.2L9.2 12.9" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>',
  },
  layers: {
    linear:
      '<path d="M12 4L3.5 8.5L12 13L20.5 8.5L12 4ZM3.5 12.5L12 17L20.5 12.5M3.5 16.2L12 20.5L20.5 16.2" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M12 3.8L3.5 8.4L12 13L20.5 8.4L12 3.8Z" fill="currentColor"/><path d="M3.5 12.6L12 17.2L20.5 12.6M3.5 16.4L12 20.8L20.5 16.4" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" style="opacity:var(--solar-secondary-opacity,0.38)"/>',
  },
  eye: {
    linear:
      '<path d="M2.8 12C4.6 8.3 8 6.2 12 6.2C16 6.2 19.4 8.3 21.2 12C19.4 15.7 16 17.8 12 17.8C8 17.8 4.6 15.7 2.8 12Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linejoin="round"/><circle cx="12" cy="12" r="2.7" fill="none" stroke="currentColor" stroke-width="1.75"/>',
    duotone:
      '<path d="M2.5 12C4.4 8.1 7.9 6 12 6C16.1 6 19.6 8.1 21.5 12C19.6 15.9 16.1 18 12 18C7.9 18 4.4 15.9 2.5 12Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><circle cx="12" cy="12" r="3" fill="currentColor"/>',
  },
  "eye-closed": {
    linear:
      '<path d="M3 10C5.2 13.3 8.4 15 12 15C15.6 15 18.8 13.3 21 10M6.2 13.3L4.4 16M12 15V18.2M17.8 13.3L19.6 16" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M3 10C5.2 13.3 8.4 15 12 15C15.6 15 18.8 13.3 21 10" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/><path d="M6.2 13.3L4.4 16M12 15V18.2M17.8 13.3L19.6 16" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" style="opacity:var(--solar-secondary-opacity,0.38)"/>',
  },
  "sun-2": {
    linear:
      '<circle cx="12" cy="12" r="4.2" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M12 3V5M12 19V21M3 12H5M19 12H21M5.6 5.6L7.1 7.1M16.9 16.9L18.4 18.4M18.4 5.6L16.9 7.1M7.1 16.9L5.6 18.4" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<circle cx="12" cy="12" r="4.6" fill="currentColor"/><path d="M12 3V5.2M12 18.8V21M3 12H5.2M18.8 12H21M5.6 5.6L7.2 7.2M16.8 16.8L18.4 18.4M18.4 5.6L16.8 7.2M7.2 16.8L5.6 18.4" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" style="opacity:var(--solar-secondary-opacity,0.38)"/>',
  },
  moon: {
    linear:
      '<path d="M19.8 14.2A7.8 7.8 0 0 1 9.8 4.2A8.2 8.2 0 1 0 19.8 14.2Z" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>',
    duotone:
      '<path d="M19.8 14.2A7.8 7.8 0 0 1 9.8 4.2A8.2 8.2 0 1 0 19.8 14.2Z" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><circle cx="16.8" cy="7.2" r="1.4" fill="currentColor"/>',
  },
  monitor: {
    linear:
      '<rect x="3.2" y="4.2" width="17.6" height="12.2" rx="2.8" fill="none" stroke="currentColor" stroke-width="1.75"/><path d="M8.5 20H15.5M12 16.4V20" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round"/>',
    duotone:
      '<rect x="2.8" y="3.8" width="18.4" height="12.8" rx="3" fill="currentColor" style="opacity:var(--solar-secondary-opacity,0.38)"/><path d="M8.2 20H15.8M12 16.6V20" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round"/>',
  },
});

export const SOLAR_ICON_SLUGS = Object.freeze(Object.keys(SOLAR_SYMBOLS));

export const LENS_SOLAR_SLUG = Object.freeze({
  codes: "shield-keyhole",
  notes: "document-text",
  web_contacts: "link-minimalistic",
  dev_design: "code-square",
  media: "gallery",
  files: "file-text",
});

export const LENS_PLANE_COLOR = Object.freeze({
  codes: "var(--us-content-otp)",
  notes: "var(--us-content-text)",
  web_contacts: "var(--us-content-url)",
  dev_design: "var(--us-content-code)",
  media: "var(--us-content-image)",
  files: "var(--us-content-file)",
});

/**
 * Generates the complete hidden inline SVG sprite markup containing every Solar Icon
 * (Linear + BoldDuotone) and the custom Aether v5.1 marks (BrandPrismMark, TeamDiamondMark, SpaceGlyph).
 */
export function buildSolarSpriteMarkup() {
  const parts = [
    '<defs>',
    '<linearGradient id="us-prism-rim" x1="2" y1="2" x2="30" y2="30" gradientUnits="userSpaceOnUse">',
    '<stop offset="0%" stop-color="#E8EEF8"/>',
    '<stop offset="35%" stop-color="#2FE39A"/>',
    '<stop offset="70%" stop-color="#67E3F9"/>',
    '<stop offset="100%" stop-color="#F5D5A6"/>',
    '</linearGradient>',
    '<linearGradient id="us-prism-core" x1="10" y1="10" x2="22" y2="22" gradientUnits="userSpaceOnUse">',
    '<stop offset="0%" stop-color="#FFFFFF"/>',
    '<stop offset="55%" stop-color="#2FE39A"/>',
    '<stop offset="100%" stop-color="#67E3F9"/>',
    '</linearGradient>',
    '</defs>',
    '<symbol id="us-brand-prism" viewBox="0 0 32 32">',
    '<rect x="1" y="1" width="30" height="30" rx="9" fill="url(#us-prism-rim)"/>',
    '<rect x="4" y="4" width="24" height="24" rx="6.5" fill="var(--us-void, #07090C)"/>',
    '<path d="M16 9.2L22.8 16L16 22.8L9.2 16L16 9.2Z" fill="url(#us-prism-core)" fill-opacity="0.22" stroke="url(#us-prism-core)" stroke-width="1.5"/>',
    '<circle cx="16" cy="16" r="2.75" fill="url(#us-prism-core)"/>',
    '</symbol>',
    '<symbol id="us-team-diamond" viewBox="0 0 16 16">',
    '<path d="M8 1.4L14.6 8L8 14.6L1.4 8Z" fill="currentColor"/>',
    '</symbol>',
    '<symbol id="us-space-personal-pip" viewBox="0 0 12 12">',
    '<circle cx="6" cy="6" r="4.2" fill="currentColor"/>',
    '</symbol>',
    '<symbol id="us-space-work-pip" viewBox="0 0 12 12">',
    '<rect x="2" y="2" width="8" height="8" rx="2" fill="currentColor"/>',
    '</symbol>',
    '<symbol id="us-space-both-pip" viewBox="0 0 21 12">',
    '<circle cx="5.2" cy="6" r="3.8" fill="var(--us-sig-personal)"/>',
    '<rect x="11.2" y="2.2" width="7.6" height="7.6" rx="1.8" fill="var(--us-sig-work)"/>',
    '</symbol>',
  ];

  for (const [slug, variants] of Object.entries(SOLAR_SYMBOLS)) {
    parts.push(`<symbol id="solar-${slug}-linear" viewBox="0 0 24 24">${variants.linear}</symbol>`);
    parts.push(`<symbol id="solar-${slug}-duotone" viewBox="0 0 24 24">${variants.duotone}</symbol>`);
  }
  return parts.join("");
}

/**
 * Ensures the inline Solar Icons SVG sprite is mounted once on `doc.body` (0x0px invisible,
 * preserving gradient references across Chromium and Firefox).
 */
export function ensureSolarSprite(doc = document) {
  if (!doc || !doc.body) return null;
  let sprite = doc.getElementById("us-solar-sprite");
  if (sprite) return sprite;
  sprite = doc.createElementNS(SVG_NS, "svg");
  sprite.setAttribute("id", "us-solar-sprite");
  sprite.setAttribute("class", "solar-sprite-defs");
  sprite.setAttribute("aria-hidden", "true");
  sprite.setAttribute("focusable", "false");
  sprite.innerHTML = buildSolarSpriteMarkup();
  doc.body.prepend(sprite);
  return sprite;
}

function makeUseSvg(symbolId, { size = 14, width, height, viewBox = "0 0 24 24", className = "", color } = {}, doc = document) {
  const svg = doc.createElementNS(SVG_NS, "svg");
  svg.setAttribute("width", String(width ?? size));
  svg.setAttribute("height", String(height ?? size));
  svg.setAttribute("viewBox", viewBox);
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("focusable", "false");
  svg.setAttribute("class", className ? `aether-icon ${className}` : "aether-icon");
  if (color) svg.style.color = color;
  const use = doc.createElementNS(SVG_NS, "use");
  use.setAttribute("href", `#${symbolId}`);
  svg.appendChild(use);
  return svg;
}

/**
 * Renders a Solar Icon using the Two-Register Grammar:
 * - resting (`active: false` / `weight: "Linear"`): 1.75px stroke Linear register
 * - active (`active: true` / `weight: "BoldDuotone"`): BoldDuotone register
 */
export function createSolarIcon(
  slug,
  { size = 14, weight, active = false, className = "", color } = {},
  doc = document,
) {
  const resolved = weight || (active ? "BoldDuotone" : "Linear");
  const register = resolved === "BoldDuotone" ? "duotone" : "linear";
  const safeSlug = Object.prototype.hasOwnProperty.call(SOLAR_SYMBOLS, slug)
    ? slug
    : "document-text";
  const regClass = register === "duotone" ? "aether-icon-duotone" : "aether-icon-linear";
  return makeUseSvg(
    `solar-${safeSlug}-${register}`,
    {
      size,
      viewBox: "0 0 24 24",
      className: className ? `${regClass} ${className}` : regClass,
      color,
    },
    doc,
  );
}

/** Custom Aether v5.1 Prism Monolith SVG brand mark. */
export function createBrandPrismMark({ size = 20, className = "" } = {}, doc = document) {
  return makeUseSvg(
    "us-brand-prism",
    {
      size,
      viewBox: "0 0 32 32",
      className: className ? `brand-prism-mark ${className}` : "brand-prism-mark",
    },
    doc,
  );
}

/** Custom Aether v5.1 invariant Aether Cyan diamond mark for LAN Team Circle (CD-13). */
export function createTeamDiamondMark({ size = 10, color, className = "" } = {}, doc = document) {
  return makeUseSvg(
    "us-team-diamond",
    {
      size,
      viewBox: "0 0 16 16",
      className: className ? `team-diamond-mark ${className}` : "team-diamond-mark",
      color: color || "var(--us-sig-team)",
    },
    doc,
  );
}

/**
 * Custom Aether v5.1 SpaceGlyph (CD-16 Color + Shape encoding):
 * - personal: Signal Emerald circle (pip) or Solar User (icon)
 * - work: Executive Cobalt CaseMinimalistic briefcase (icon) or rounded square (pip)
 * - all / both: Dual Signal Emerald circle + Executive Cobalt square
 */
export function createSpaceGlyph(
  space = "personal",
  { size = 12, variant = "icon", active = false, className = "" } = {},
  doc = document,
) {
  const norm = String(space || "personal").toLowerCase();
  if (norm === "work") {
    if (variant === "pip") {
      return makeUseSvg(
        "us-space-work-pip",
        {
          size,
          viewBox: "0 0 12 12",
          className: className ? `space-glyph space-glyph-work ${className}` : "space-glyph space-glyph-work",
          color: "var(--us-sig-work)",
        },
        doc,
      );
    }
    return createSolarIcon(
      "case-minimalistic",
      {
        size,
        active,
        color: "var(--us-sig-work)",
        className: className ? `space-glyph space-glyph-work ${className}` : "space-glyph space-glyph-work",
      },
      doc,
    );
  }
  if (norm === "all" || norm === "both") {
    const dualWidth = Math.round(size * 1.75);
    return makeUseSvg(
      "us-space-both-pip",
      {
        width: dualWidth,
        height: size,
        viewBox: "0 0 21 12",
        className: className ? `space-glyph space-glyph-both ${className}` : "space-glyph space-glyph-both",
      },
      doc,
    );
  }
  return makeUseSvg(
    "us-space-personal-pip",
    {
      size,
      viewBox: "0 0 12 12",
      className: className ? `space-glyph space-glyph-personal ${className}` : "space-glyph space-glyph-personal",
      color: "var(--us-sig-personal)",
    },
    doc,
  );
}

/** Renders the Plane 2 Solar Icon for a clip's Smart Lens or content kind. */
export function createContentKindIcon(
  lensOrKind,
  { size = 14, active = false, className = "" } = {},
  doc = document,
) {
  const key = String(lensOrKind || "notes").toLowerCase();
  const slug =
    LENS_SOLAR_SLUG[key] ||
    (key === "otp" || key === "2fa"
      ? "shield-keyhole"
      : key === "image"
        ? "gallery"
        : key === "code"
          ? "code-square"
          : key === "url"
            ? "link-minimalistic"
            : key === "file"
              ? "file-text"
              : key === "color"
                ? "palette"
                : "document-text");
  const color = LENS_PLANE_COLOR[key] || "var(--us-content-text)";
  return createSolarIcon(slug, { size, active, color, className }, doc);
}
