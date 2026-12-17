import {
  forwardRef,
  useId,
  type CSSProperties,
  type ReactNode,
  type SVGProps,
} from "react";

/* =============================================================================
   UNISYNC AETHER v5.1 — SELF-CONTAINED SOLAR ICONS TWO-REGISTER KIT
   Aligned 1:1 with design/icons/manifest.json (CC-BY-4.0 Solar Icons geometry).
   Zero legacy icon packs, zero emojis, zero raw Unicode symbol icons.
   - Resting register: Linear (1.75px stroke, round caps & joins)
   - Active/Hero register: BoldDuotone (secondary layer uses CSS
     --us-solar-secondary-opacity: 0.38 Obsidian Dark / 0.30 Liquid Pearl Light)
   ============================================================================= */

export type SolarRegisterWeight = "Linear" | "BoldDuotone";

export interface SolarIconProps
  extends Omit<SVGProps<SVGSVGElement>, "color" | "ref"> {
  size?: number | string;
  color?: string;
  /** Explicit Solar Two-Register weight. Overrides `active` when provided. */
  weight?: SolarRegisterWeight;
  /** Convenience switch: `false` = Linear (1.75px), `true` = BoldDuotone. */
  active?: boolean;
  /** Stroke width for resting Linear register (defaults to 1.75). */
  strokeWidth?: number | string;
  /** Secondary tint for BoldDuotone register. */
  secondaryColor?: string;
  /** Secondary opacity for BoldDuotone register (defaults to CSS --us-solar-secondary-opacity). */
  secondaryOpacity?: number | string;
  /** Accessible `<title>` text inside the SVG. */
  alt?: string;
}

export type SolarIconComponent = React.ForwardRefExoticComponent<
  SolarIconProps & React.RefAttributes<SVGSVGElement>
>;

interface SolarGlyphDef {
  slug: string;
  linear: ReactNode;
  duotone: (secFill: string, secOpacity: number | string) => ReactNode;
}

const DEFAULT_SEC_OPACITY = "var(--us-solar-secondary-opacity, 0.38)";

function createTwoRegisterIcon(
  displayName: string,
  def: SolarGlyphDef,
): SolarIconComponent {
  const Wrapped = forwardRef<SVGSVGElement, SolarIconProps>(
    (
      {
        size = 15,
        color,
        weight,
        active = false,
        strokeWidth = 1.75,
        secondaryColor,
        secondaryOpacity,
        alt,
        className,
        style,
        ...rest
      },
      ref,
    ) => {
      const resolvedWeight: SolarRegisterWeight =
        weight ?? (active ? "BoldDuotone" : "Linear");
      const isDuotone = resolvedWeight === "BoldDuotone";
      const secFill = secondaryColor ?? "currentColor";
      const secOp = secondaryOpacity ?? DEFAULT_SEC_OPACITY;
      const mergedStyle: CSSProperties = {
        width: size,
        height: size,
        flexShrink: 0,
        display: "inline-block",
        ...(color ? { color } : {}),
        ...style,
      };
      const cls = isDuotone
        ? className
          ? `aether-icon aether-icon-duotone ${className}`
          : "aether-icon aether-icon-duotone"
        : className
          ? `aether-icon aether-icon-linear ${className}`
          : "aether-icon aether-icon-linear";

      return (
        <svg
          ref={ref}
          width={size}
          height={size}
          viewBox="0 0 24 24"
          fill="none"
          aria-hidden={alt ? undefined : true}
          role={alt ? "img" : undefined}
          data-solar-icon={def.slug}
          data-register={isDuotone ? "bold-duotone" : "linear"}
          className={cls}
          style={mergedStyle}
          {...rest}
        >
          {alt && <title>{alt}</title>}
          {isDuotone ? (
            def.duotone(secFill, secOp)
          ) : (
            <g
              stroke="currentColor"
              strokeWidth={strokeWidth}
              strokeLinecap="round"
              strokeLinejoin="round"
              fill="none"
            >
              {def.linear}
            </g>
          )}
        </svg>
      );
    },
  );
  Wrapped.displayName = displayName;
  return Wrapped;
}

/* =============================================================================
   SOLAR TWO-REGISTER NAMED ICON EXPORTS (design/icons/manifest.json v5.1)
   ============================================================================= */

export const SearchIcon = createTwoRegisterIcon("SearchIcon", {
  slug: "magnifier",
  linear: (
    <>
      <circle cx="11.25" cy="11.25" r="7.25" />
      <path d="M16.75 16.75L20.5 20.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="11.25" cy="11.25" r="7.75" fill={sec} opacity={op} />
      <path
        d="M16.5 16.5L20.5 20.5"
        stroke="currentColor"
        strokeWidth="2.4"
        strokeLinecap="round"
      />
      <circle
        cx="11.25"
        cy="11.25"
        r="5.2"
        stroke="currentColor"
        strokeWidth="2"
      />
    </>
  ),
});

export const SettingsIcon = createTwoRegisterIcon("SettingsIcon", {
  slug: "settings",
  linear: (
    <>
      <circle cx="12" cy="12" r="3" />
      <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.08a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.08a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12 2.75c.9 0 1.65.62 1.85 1.48l.17.75c.35.12.69.26 1.01.42l.66-.41a1.9 1.9 0 0 1 2.34.27l1.02 1.02a1.9 1.9 0 0 1 .27 2.34l-.41.66c.16.32.3.66.42 1.01l.75.17A1.9 1.9 0 0 1 21.25 12c0 .9-.62 1.65-1.48 1.85l-.75.17c-.12.35-.26.69-.42 1.01l.41.66a1.9 1.9 0 0 1-.27 2.34l-1.02 1.02a1.9 1.9 0 0 1-2.34.27l-.66-.41c-.32.16-.66.3-1.01.42l-.17.75A1.9 1.9 0 0 1 12 21.25c-.9 0-1.65-.62-1.85-1.48l-.17-.75c-.35-.12-.69-.26-1.01-.42l-.66.41a1.9 1.9 0 0 1-2.34-.27l-1.02-1.02a1.9 1.9 0 0 1-.27-2.34l.41-.66c-.16-.32-.3-.66-.42-1.01l-.75-.17A1.9 1.9 0 0 1 2.75 12c0-.9.62-1.65 1.48-1.85l.75-.17c.12-.35.26-.69.42-1.01l-.41-.66a1.9 1.9 0 0 1 .27-2.34l1.02-1.02a1.9 1.9 0 0 1 2.34-.27l.66.41c.32-.16.66-.3 1.01-.42l.17-.75A1.9 1.9 0 0 1 12 2.75Z"
        fill={sec}
        opacity={op}
      />
      <circle cx="12" cy="12" r="3.4" fill="currentColor" />
    </>
  ),
});

export const PinIcon = createTwoRegisterIcon("PinIcon", {
  slug: "pin",
  linear: (
    <>
      <path d="M15.2 4.3L19.7 8.8L17.4 11.1L16.3 14.5L9.5 7.7L12.9 6.6L15.2 4.3Z" />
      <path d="M12.9 11.1L4.5 19.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12.9 11.1L4.5 19.5"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
      <path
        d="M15.2 3.8L20.2 8.8L17.6 11.4L16.4 15.1L8.9 7.6L12.6 6.4L15.2 3.8Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M15.2 3.8L20.2 8.8L17.7 11.3L12.7 6.3L15.2 3.8Z"
        fill="currentColor"
      />
    </>
  ),
});

export const TrashIcon = createTwoRegisterIcon("TrashIcon", {
  slug: "trash-bin-trash",
  linear: (
    <>
      <path d="M4 7h16" />
      <path d="M9.5 4h5a1 1 0 0 1 1 1v2h-7V5a1 1 0 0 1 1-1Z" />
      <path d="M6.5 7l1 12a2 2 0 0 0 2 1.8h5a2 2 0 0 0 2-1.8l1-12" />
      <path d="M10 11v5M14 11v5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M6.3 7.5h11.4l-.9 11.7a2 2 0 0 1-2 1.8H9.2a2 2 0 0 1-2-1.8L6.3 7.5Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M4 6.75a.75.75 0 0 1 .75-.75h3.5V4.8c0-.99.81-1.8 1.8-1.8h3.9c.99 0 1.8.81 1.8 1.8V6h3.5a.75.75 0 0 1 0 1.5H4.75A.75.75 0 0 1 4 6.75Z"
        fill="currentColor"
      />
      <path
        d="M10 11v5M14 11v5"
        stroke="currentColor"
        strokeWidth="1.9"
        strokeLinecap="round"
      />
    </>
  ),
});

export const CopyIcon = createTwoRegisterIcon("CopyIcon", {
  slug: "copy",
  linear: (
    <>
      <rect x="8.5" y="8.5" width="11" height="11" rx="2.5" />
      <path d="M5.5 15.5H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h8.5a2 2 0 0 1 2 2v.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3" y="3" width="12.5" height="12.5" rx="3" fill={sec} opacity={op} />
      <rect x="8.5" y="8.5" width="12.5" height="12.5" rx="3" fill="currentColor" />
    </>
  ),
});

export const CheckIcon = createTwoRegisterIcon("CheckIcon", {
  slug: "check",
  linear: <path d="M5 12.5L9.5 17L19 7.5" />,
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9.5" fill={sec} opacity={op} />
      <path
        d="M7.5 12.3L10.6 15.4L16.8 9"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const CheckDoubleIcon = createTwoRegisterIcon("CheckDoubleIcon", {
  slug: "check-read",
  linear: (
    <>
      <path d="M3.5 12.8L7.5 16.8L15.5 8" />
      <path d="M10.5 15.4L12 16.8L20.5 8" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M3.5 12.8L7.5 16.8L15.5 8"
        stroke={sec}
        opacity={op}
        strokeWidth="2.3"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path
        d="M10.2 14.8L12.2 16.8L20.5 8"
        stroke="currentColor"
        strokeWidth="2.3"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const ShieldIcon = createTwoRegisterIcon("ShieldIcon", {
  slug: "shield",
  linear: (
    <path d="M12 3L4.5 6.2V11.8C4.5 16.6 7.7 20.1 12 21.5C16.3 20.1 19.5 16.6 19.5 11.8V6.2L12 3Z" />
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12 2.5L4 5.9V11.7C4 16.8 7.4 20.5 12 22C16.6 20.5 20 16.8 20 11.7V5.9L12 2.5Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M12 2.5L20 5.9V11.7C20 16.8 16.6 20.5 12 22V2.5Z"
        fill="currentColor"
      />
    </>
  ),
});

export const ShieldCheckIcon = createTwoRegisterIcon("ShieldCheckIcon", {
  slug: "shield-check",
  linear: (
    <>
      <path d="M12 3L4.5 6.2V11.8C4.5 16.6 7.7 20.1 12 21.5C16.3 20.1 19.5 16.6 19.5 11.8V6.2L12 3Z" />
      <path d="M8.8 12.2L11 14.4L15.4 9.8" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12 2.5L4 5.9V11.7C4 16.8 7.4 20.5 12 22C16.6 20.5 20 16.8 20 11.7V5.9L12 2.5Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M8.7 12.2L11 14.5L15.6 9.6"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const ShieldWarningIcon = createTwoRegisterIcon("ShieldWarningIcon", {
  slug: "shield-warning",
  linear: (
    <>
      <path d="M12 3L4.5 6.2V11.8C4.5 16.6 7.7 20.1 12 21.5C16.3 20.1 19.5 16.6 19.5 11.8V6.2L12 3Z" />
      <path d="M12 8.5V12.8" />
      <circle cx="12" cy="15.8" r="0.6" fill="currentColor" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12 2.5L4 5.9V11.7C4 16.8 7.4 20.5 12 22C16.6 20.5 20 16.8 20 11.7V5.9L12 2.5Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M12 8.2V12.8"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
      <circle cx="12" cy="16" r="1.2" fill="currentColor" />
    </>
  ),
});

export const ShieldKeyholeIcon = createTwoRegisterIcon("ShieldKeyholeIcon", {
  slug: "shield-keyhole",
  linear: (
    <>
      <path d="M12 3L4.5 6.2V11.8C4.5 16.6 7.7 20.1 12 21.5C16.3 20.1 19.5 16.6 19.5 11.8V6.2L12 3Z" />
      <circle cx="12" cy="11" r="1.8" />
      <path d="M12 12.8V15.8" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12 2.5L4 5.9V11.7C4 16.8 7.4 20.5 12 22C16.6 20.5 20 16.8 20 11.7V5.9L12 2.5Z"
        fill={sec}
        opacity={op}
      />
      <circle cx="12" cy="10.8" r="2.2" fill="currentColor" />
      <rect x="10.9" y="12" width="2.2" height="4.2" rx="1.1" fill="currentColor" />
    </>
  ),
});

export const LockIcon = createTwoRegisterIcon("LockIcon", {
  slug: "lock-keyhole",
  linear: (
    <>
      <rect x="4.5" y="10" width="15" height="10.5" rx="3" />
      <path d="M8 10V7.5a4 4 0 0 1 8 0V10" />
      <circle cx="12" cy="15.2" r="1.3" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M7.5 10.5V7.5a4.5 4.5 0 0 1 9 0v3"
        stroke={sec}
        opacity={op}
        strokeWidth="2.4"
        strokeLinecap="round"
      />
      <rect x="4" y="9.8" width="16" height="11.2" rx="3.4" fill="currentColor" />
      <circle cx="12" cy="15.4" r="1.6" fill="var(--us-void, #07090C)" />
    </>
  ),
});

export const UnlockIcon = createTwoRegisterIcon("UnlockIcon", {
  slug: "lock-keyhole-unlocked",
  linear: (
    <>
      <rect x="4.5" y="10" width="15" height="10.5" rx="3" />
      <path d="M8 10V7.5a4 4 0 0 1 7.5-1.9" />
      <circle cx="12" cy="15.2" r="1.3" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M7.5 10.5V7.5a4.5 4.5 0 0 1 8.4-2.1"
        stroke={sec}
        opacity={op}
        strokeWidth="2.4"
        strokeLinecap="round"
      />
      <rect x="4" y="9.8" width="16" height="11.2" rx="3.4" fill="currentColor" />
      <circle cx="12" cy="15.4" r="1.6" fill="var(--us-void, #07090C)" />
    </>
  ),
});

export const EyeIcon = createTwoRegisterIcon("EyeIcon", {
  slug: "eye",
  linear: (
    <>
      <path d="M2.5 12C4.6 7.8 8 5.5 12 5.5C16 5.5 19.4 7.8 21.5 12C19.4 16.2 16 18.5 12 18.5C8 18.5 4.6 16.2 2.5 12Z" />
      <circle cx="12" cy="12" r="2.8" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M2.2 12C4.4 7.5 7.9 5.2 12 5.2C16.1 5.2 19.6 7.5 21.8 12C19.6 16.5 16.1 18.8 12 18.8C7.9 18.8 4.4 16.5 2.2 12Z"
        fill={sec}
        opacity={op}
      />
      <circle cx="12" cy="12" r="3.2" fill="currentColor" />
    </>
  ),
});

export const EyeOffIcon = createTwoRegisterIcon("EyeOffIcon", {
  slug: "eye-closed",
  linear: (
    <>
      <path d="M3 10.5C5.2 14 8.3 15.8 12 15.8C15.7 15.8 18.8 14 21 10.5" />
      <path d="M6.5 14.5L4.8 17.2M12 15.8V18.8M17.5 14.5L19.2 17.2" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M2.5 10.5C4.8 14.3 8.1 16.2 12 16.2C15.9 16.2 19.2 14.3 21.5 10.5"
        stroke={sec}
        opacity={op}
        strokeWidth="3.2"
        strokeLinecap="round"
      />
      <path
        d="M3 10.5C5.2 14 8.3 15.8 12 15.8C15.7 15.8 18.8 14 21 10.5M6.5 14.5L4.8 17.2M12 15.8V18.8M17.5 14.5L19.2 17.2"
        stroke="currentColor"
        strokeWidth="1.9"
        strokeLinecap="round"
      />
    </>
  ),
});

export const UserIcon = createTwoRegisterIcon("UserIcon", {
  slug: "user",
  linear: (
    <>
      <circle cx="12" cy="7.5" r="3.5" />
      <path d="M5 19.5c0-3.2 3.1-5.5 7-5.5s7 2.3 7 5.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <ellipse cx="12" cy="17.8" rx="7.2" ry="3.7" fill={sec} opacity={op} />
      <circle cx="12" cy="7.5" r="4" fill="currentColor" />
    </>
  ),
});

export const UsersGroupIcon = createTwoRegisterIcon("UsersGroupIcon", {
  slug: "users-group-rounded",
  linear: (
    <>
      <circle cx="9.5" cy="8" r="3" />
      <path d="M3.5 19c0-2.8 2.7-4.8 6-4.8s6 2 6 4.8" />
      <circle cx="16.8" cy="9.2" r="2.2" />
      <path d="M16.5 14.4c2.3.3 4 1.8 4 4.1" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="16.8" cy="9.2" r="2.6" fill={sec} opacity={op} />
      <ellipse cx="16.8" cy="17.5" rx="4" ry="2.5" fill={sec} opacity={op} />
      <circle cx="9.5" cy="8" r="3.5" fill="currentColor" />
      <ellipse cx="9.5" cy="17.6" rx="6" ry="3.3" fill="currentColor" />
    </>
  ),
});

export const PlusIcon = createTwoRegisterIcon("PlusIcon", {
  slug: "add",
  linear: <path d="M12 5v14M5 12h14" />,
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9.2" fill={sec} opacity={op} />
      <path
        d="M12 7.5v9M7.5 12h9"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
    </>
  ),
});

export const CloseIcon = createTwoRegisterIcon("CloseIcon", {
  slug: "close",
  linear: <path d="M6.5 6.5L17.5 17.5M17.5 6.5L6.5 17.5" />,
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9.2" fill={sec} opacity={op} />
      <path
        d="M8.5 8.5L15.5 15.5M15.5 8.5L8.5 15.5"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
    </>
  ),
});

export const ChevronDownIcon = createTwoRegisterIcon("ChevronDownIcon", {
  slug: "alt-arrow-down",
  linear: <path d="M6.5 9.5L12 15L17.5 9.5" />,
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9" fill={sec} opacity={op} />
      <path
        d="M8 10.2L12 14.4L16 10.2"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const ArrowUpRightIcon = createTwoRegisterIcon("ArrowUpRightIcon", {
  slug: "arrow-right-up",
  linear: <path d="M7 17L17 7M9.5 7H17v7.5" />,
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9.2" fill={sec} opacity={op} />
      <path
        d="M8.5 15.5L15.5 8.5M10 8.5h5.5V14"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const SendIcon = createTwoRegisterIcon("SendIcon", {
  slug: "plane",
  linear: (
    <>
      <path d="M20.5 3.5L10.5 13.5" />
      <path d="M20.5 3.5L14 20.5L10.5 13.5L3.5 10L20.5 3.5Z" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M20.8 3.2L14 20.8L10.3 13.7L3.2 10L20.8 3.2Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M20.8 3.2L10.3 13.7L14 20.8L20.8 3.2Z"
        fill="currentColor"
      />
    </>
  ),
});

export const UploadIcon = createTwoRegisterIcon("UploadIcon", {
  slug: "upload-minimalistic",
  linear: (
    <>
      <path d="M12 15.5V4.5M8 8.5L12 4.5L16 8.5" />
      <path d="M4.5 15.5v2a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-2" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3.5" y="14.5" width="17" height="6" rx="2.5" fill={sec} opacity={op} />
      <path
        d="M12 15.5V4.5M8 8.5L12 4.5L16 8.5"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const DownloadIcon = createTwoRegisterIcon("DownloadIcon", {
  slug: "download-minimalistic",
  linear: (
    <>
      <path d="M12 4.5V15.5M8 11.5L12 15.5L16 11.5" />
      <path d="M4.5 15.5v2a2 2 0 0 0 2 2h11a2 2 0 0 0 2-2v-2" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3.5" y="14.5" width="17" height="6" rx="2.5" fill={sec} opacity={op} />
      <path
        d="M12 4.5V15.5M8 11.5L12 15.5L16 11.5"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const ExternalLinkIcon = createTwoRegisterIcon("ExternalLinkIcon", {
  slug: "square-top-down",
  linear: (
    <>
      <path d="M14 4.5h5.5V10" />
      <path d="M11.5 12.5L19.5 4.5" />
      <path d="M19.5 14v3.5a2 2 0 0 1-2 2h-11a2 2 0 0 1-2-2v-11a2 2 0 0 1 2-2H10" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="4" y="4" width="16" height="16" rx="3.5" fill={sec} opacity={op} />
      <path
        d="M13.5 5.5h5v5M11.5 12.5l7-7"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const RefreshIcon = createTwoRegisterIcon("RefreshIcon", {
  slug: "refresh",
  linear: (
    <>
      <path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3L19.5 9" />
      <path d="M19.5 4.5V9H15" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9" fill={sec} opacity={op} />
      <path
        d="M17.5 12a5.5 5.5 0 1 1-1.6-3.9L17.5 9.7M17.5 6.2v3.5H14"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const ClockIcon = createTwoRegisterIcon("ClockIcon", {
  slug: "clock-circle",
  linear: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 7.5V12l3 2" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9.2" fill={sec} opacity={op} />
      <path
        d="M12 7.2V12l3.2 2"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const LayersIcon = createTwoRegisterIcon("LayersIcon", {
  slug: "layers",
  linear: (
    <>
      <path d="M12 3.5L3.5 8.5L12 13.5L20.5 8.5L12 3.5Z" />
      <path d="M3.5 13L12 18L20.5 13" />
      <path d="M3.5 16.8L12 21.5L20.5 16.8" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M3.5 13.8L12 18.8L20.5 13.8L12 9.5L3.5 13.8Z"
        fill={sec}
        opacity={op}
      />
      <path d="M12 3L3 8.3L12 13.6L21 8.3L12 3Z" fill="currentColor" />
    </>
  ),
});

export const SwapIcon = createTwoRegisterIcon("SwapIcon", {
  slug: "transfer-horizontal",
  linear: (
    <>
      <path d="M4.5 8.5h15M16 5l3.5 3.5L16 12" />
      <path d="M19.5 15.5h-15M8 12l-3.5 3.5L8 19" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M19.5 15.5h-15M8 12l-3.5 3.5L8 19"
        stroke={sec}
        opacity={op}
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <path
        d="M4.5 8.5h15M16 5l3.5 3.5L16 12"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const SparklesIcon = createTwoRegisterIcon("SparklesIcon", {
  slug: "stars-minimalistic",
  linear: (
    <>
      <path d="M12 3.5L13.9 9.1L19.5 11L13.9 12.9L12 18.5L10.1 12.9L4.5 11L10.1 9.1L12 3.5Z" />
      <path d="M18.5 16.5L19.3 18.7L21.5 19.5L19.3 20.3L18.5 22.5L17.7 20.3L15.5 19.5L17.7 18.7L18.5 16.5Z" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M18.2 14.8L19.2 17.6L22 18.6L19.2 19.6L18.2 22.4L17.2 19.6L14.4 18.6L17.2 17.6L18.2 14.8Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M11.5 2.8L13.7 8.8L19.7 11L13.7 13.2L11.5 19.2L9.3 13.2L3.3 11L9.3 8.8L11.5 2.8Z"
        fill="currentColor"
      />
    </>
  ),
});

export const SlidersIcon = createTwoRegisterIcon("SlidersIcon", {
  slug: "tuning-2",
  linear: (
    <>
      <path d="M4 7h9M17 7h3" />
      <circle cx="15" cy="7" r="2" />
      <path d="M4 17h3M11 17h9" />
      <circle cx="9" cy="17" r="2" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M4 7h16M4 17h16"
        stroke={sec}
        opacity={op}
        strokeWidth="2.4"
        strokeLinecap="round"
      />
      <circle cx="15" cy="7" r="2.8" fill="currentColor" />
      <circle cx="9" cy="17" r="2.8" fill="currentColor" />
    </>
  ),
});

export const FolderIcon = createTwoRegisterIcon("FolderIcon", {
  slug: "folder",
  linear: (
    <path d="M3.5 7.5a2 2 0 0 1 2-2h4.2l2 2.2H18.5a2 2 0 0 1 2 2v7.8a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V7.5Z" />
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M3 7.5A2.5 2.5 0 0 1 5.5 5h4.1l2.1 2.4H18.5A2.5 2.5 0 0 1 21 9.9v7.6a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17.5v-10Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M3 10.5h18v7a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17.5v-7Z"
        fill="currentColor"
      />
    </>
  ),
});

export const CodeIcon = createTwoRegisterIcon("CodeIcon", {
  slug: "code-square",
  linear: (
    <>
      <rect x="3.5" y="3.5" width="17" height="17" rx="4" />
      <path d="M10 9.2L7.2 12L10 14.8M14 9.2L16.8 12L14 14.8" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3" y="3" width="18" height="18" rx="4.5" fill={sec} opacity={op} />
      <path
        d="M9.8 9L6.8 12l3 3M14.2 9l3 3-3 3"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const ImageIcon = createTwoRegisterIcon("ImageIcon", {
  slug: "gallery",
  linear: (
    <>
      <rect x="3.5" y="4" width="17" height="16" rx="3.5" />
      <circle cx="9" cy="9.2" r="1.6" />
      <path d="M4.2 17l4.6-4.4a1.5 1.5 0 0 1 2.1 0l2.2 2.1 2.1-1.9a1.5 1.5 0 0 1 2 .1L20 15.6" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3" y="3.5" width="18" height="17" rx="4" fill={sec} opacity={op} />
      <circle cx="9" cy="9" r="2" fill="currentColor" />
      <path
        d="M3.5 17.2l5-4.7a1.6 1.6 0 0 1 2.2 0l2.3 2.2 2.2-2a1.6 1.6 0 0 1 2.1.1L21 16.5v.5a3.5 3.5 0 0 1-3.5 3.5h-11A3.5 3.5 0 0 1 3.5 17.2Z"
        fill="currentColor"
      />
    </>
  ),
});

export const LinkIcon = createTwoRegisterIcon("LinkIcon", {
  slug: "link-minimalistic",
  linear: (
    <>
      <path d="M9.5 14.5L14.5 9.5" />
      <path d="M10.5 7.5L12.5 5.5a3.5 3.5 0 1 1 5 5l-2 2" />
      <path d="M13.5 16.5L11.5 18.5a3.5 3.5 0 1 1-5-5l2-2" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M10.5 7.5L12.5 5.5a3.5 3.5 0 1 1 5 5l-2 2M13.5 16.5L11.5 18.5a3.5 3.5 0 1 1-5-5l2-2"
        stroke={sec}
        opacity={op}
        strokeWidth="2.6"
        strokeLinecap="round"
      />
      <path
        d="M9 15L15 9"
        stroke="currentColor"
        strokeWidth="2.4"
        strokeLinecap="round"
      />
    </>
  ),
});

export const FileIcon = createTwoRegisterIcon("FileIcon", {
  slug: "file-text",
  linear: (
    <>
      <path d="M6.5 3.5h7.3L18.5 8.2V18.5a2 2 0 0 1-2 2h-10a2 2 0 0 1-2-2v-13a2 2 0 0 1 2-2Z" />
      <path d="M13.5 3.5V8.5H18.5" />
      <path d="M8.5 12.5h7M8.5 16h4.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M6.5 3h7.4L19 8.1V18.5A2.5 2.5 0 0 1 16.5 21h-10A2.5 2.5 0 0 1 4 18.5v-13A2.5 2.5 0 0 1 6.5 3Z"
        fill={sec}
        opacity={op}
      />
      <path d="M13.6 3v4.4a1.2 1.2 0 0 0 1.2 1.2H19L13.6 3Z" fill="currentColor" />
      <path
        d="M8.2 13h7.6M8.2 16.5h4.8"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
      />
    </>
  ),
});

export const DocumentTextIcon = createTwoRegisterIcon("DocumentTextIcon", {
  slug: "document-text",
  linear: (
    <>
      <rect x="4.5" y="3.5" width="15" height="17" rx="3" />
      <path d="M8.5 8.5h7M8.5 12h7M8.5 15.5h4.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="4" y="3" width="16" height="18" rx="3.5" fill={sec} opacity={op} />
      <path
        d="M8 8.5h8M8 12h8M8 15.5h5"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
      />
    </>
  ),
});

export const PaletteIcon = createTwoRegisterIcon("PaletteIcon", {
  slug: "palette",
  linear: (
    <>
      <path d="M12 3.5a8.5 8.5 0 1 0 0 17h1.4a2.2 2.2 0 0 0 2.1-2.8l-.2-.6a2 2 0 0 1 1.9-2.6h1.3A2 2 0 0 0 20.5 12.5 8.5 8.5 0 0 0 12 3.5Z" />
      <circle cx="8.5" cy="10" r="1" fill="currentColor" />
      <circle cx="12" cy="7.8" r="1" fill="currentColor" />
      <circle cx="15.8" cy="10" r="1" fill="currentColor" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12 3a9 9 0 1 0 0 18h1.5a2.3 2.3 0 0 0 2.2-3l-.2-.6a2 2 0 0 1 1.9-2.6h1.3A2.2 2.2 0 0 0 21 12.6 9 9 0 0 0 12 3Z"
        fill={sec}
        opacity={op}
      />
      <circle cx="8.2" cy="10.2" r="1.4" fill="currentColor" />
      <circle cx="12" cy="7.6" r="1.4" fill="currentColor" />
      <circle cx="15.8" cy="10.2" r="1.4" fill="currentColor" />
    </>
  ),
});

export const EditIcon = createTwoRegisterIcon("EditIcon", {
  slug: "pen-2",
  linear: (
    <>
      <path d="M15.5 4.8L19.2 8.5L9.2 18.5L4.5 19.5L5.5 14.8L15.5 4.8Z" />
      <path d="M13.5 6.8L17.2 10.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M15.4 4.2L19.8 8.6L9.4 19L4.2 20L5.2 14.8L15.4 4.2Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M15.4 4.2L19.8 8.6L17.3 11.1L12.9 6.7L15.4 4.2Z"
        fill="currentColor"
      />
    </>
  ),
});

export const SunIcon = createTwoRegisterIcon("SunIcon", {
  slug: "sun-2",
  linear: (
    <>
      <circle cx="12" cy="12" r="4.2" />
      <path d="M12 3v2M12 19v2M3 12h2M19 12h2M5.6 5.6l1.4 1.4M17 17l1.4 1.4M18.4 5.6L17 7M7 17l-1.4 1.4" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12 2.8v2.2M12 19v2.2M2.8 12H5M19 12h2.2M5.5 5.5l1.6 1.6M16.9 16.9l1.6 1.6M18.5 5.5l-1.6 1.6M7.1 16.9l-1.6 1.6"
        stroke={sec}
        opacity={op}
        strokeWidth="2.2"
        strokeLinecap="round"
      />
      <circle cx="12" cy="12" r="5" fill="currentColor" />
    </>
  ),
});

export const MoonIcon = createTwoRegisterIcon("MoonIcon", {
  slug: "moon",
  linear: (
    <path d="M19.5 14.2A7.5 7.5 0 0 1 9.8 4.5a7.8 7.8 0 1 0 9.7 9.7Z" />
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="8.8" fill={sec} opacity={op} />
      <path
        d="M19.6 14.3A7.6 7.6 0 0 1 9.7 4.4a8 8 0 1 0 9.9 9.9Z"
        fill="currentColor"
      />
    </>
  ),
});

export const MonitorIcon = createTwoRegisterIcon("MonitorIcon", {
  slug: "monitor",
  linear: (
    <>
      <rect x="3" y="4.5" width="18" height="12" rx="2.5" />
      <path d="M8.5 20h7M12 16.5V20" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="2.5" y="4" width="19" height="12.5" rx="3" fill={sec} opacity={op} />
      <path
        d="M8.5 20h7M12 16.5V20"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
      />
      <rect x="5" y="6.5" width="14" height="7.5" rx="1.5" fill="currentColor" />
    </>
  ),
});

export const LaptopIcon = createTwoRegisterIcon("LaptopIcon", {
  slug: "laptop",
  linear: (
    <>
      <rect x="4.5" y="5" width="15" height="10.5" rx="2" />
      <path d="M2.5 18.5h19" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="4" y="4.5" width="16" height="11.2" rx="2.4" fill={sec} opacity={op} />
      <rect x="2" y="17" width="20" height="2.4" rx="1.2" fill="currentColor" />
    </>
  ),
});

export const SmartphoneIcon = createTwoRegisterIcon("SmartphoneIcon", {
  slug: "smartphone-2",
  linear: (
    <>
      <rect x="6.5" y="3" width="11" height="18" rx="2.5" />
      <path d="M10.5 17.5h3" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="6" y="2.5" width="12" height="19" rx="3" fill={sec} opacity={op} />
      <rect x="9.5" y="16.8" width="5" height="1.8" rx="0.9" fill="currentColor" />
      <rect x="8.2" y="5.2" width="7.6" height="9.4" rx="1.2" fill="currentColor" />
    </>
  ),
});

export const TabletIcon = createTwoRegisterIcon("TabletIcon", {
  slug: "tablet",
  linear: (
    <>
      <rect x="4.5" y="3" width="15" height="18" rx="2.5" />
      <path d="M10.5 17.5h3" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="4" y="2.5" width="16" height="19" rx="3" fill={sec} opacity={op} />
      <rect x="9.5" y="16.8" width="5" height="1.8" rx="0.9" fill="currentColor" />
    </>
  ),
});

export const GlobeIcon = createTwoRegisterIcon("GlobeIcon", {
  slug: "global",
  linear: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <ellipse cx="12" cy="12" rx="3.8" ry="8.5" />
      <path d="M3.8 12h16.4" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9" fill={sec} opacity={op} />
      <ellipse
        cx="12"
        cy="12"
        rx="3.8"
        ry="8.6"
        stroke="currentColor"
        strokeWidth="1.9"
      />
      <path
        d="M3.5 12h17"
        stroke="currentColor"
        strokeWidth="1.9"
        strokeLinecap="round"
      />
    </>
  ),
});

export const ServerIcon = createTwoRegisterIcon("ServerIcon", {
  slug: "server-minimalistic",
  linear: (
    <>
      <rect x="4" y="4.5" width="16" height="6" rx="2" />
      <rect x="4" y="13.5" width="16" height="6" rx="2" />
      <path d="M8 7.5h.01M8 16.5h.01M12 7.5h4M12 16.5h4" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3.5" y="13.2" width="17" height="6.8" rx="2.2" fill={sec} opacity={op} />
      <rect x="3.5" y="4" width="17" height="6.8" rx="2.2" fill="currentColor" />
    </>
  ),
});

export const TagIcon = createTwoRegisterIcon("TagIcon", {
  slug: "tag",
  linear: (
    <>
      <path d="M4.5 11.2V5.5a1 1 0 0 1 1-1h5.7a2 2 0 0 1 1.4.6l6.7 6.7a2 2 0 0 1 0 2.8l-4.7 4.7a2 2 0 0 1-2.8 0L5.1 12.6a2 2 0 0 1-.6-1.4Z" />
      <circle cx="8.8" cy="8.8" r="1" fill="currentColor" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M4 11.4V5.5A1.5 1.5 0 0 1 5.5 4h5.9a2 2 0 0 1 1.4.6l6.8 6.8a2 2 0 0 1 0 2.8l-5.4 5.4a2 2 0 0 1-2.8 0l-6.8-6.8A2 2 0 0 1 4 11.4Z"
        fill={sec}
        opacity={op}
      />
      <circle cx="8.8" cy="8.8" r="1.7" fill="currentColor" />
    </>
  ),
});

export const TerminalIcon = createTwoRegisterIcon("TerminalIcon", {
  slug: "programming",
  linear: (
    <>
      <rect x="3.5" y="4.5" width="17" height="15" rx="3" />
      <path d="M7.8 9.5L10.6 12L7.8 14.5M12.5 14.5h3.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3" y="4" width="18" height="16" rx="3.5" fill={sec} opacity={op} />
      <path
        d="M7.5 9.2L10.6 12l-3.1 2.8M12.5 14.8h4"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const KeyIcon = createTwoRegisterIcon("KeyIcon", {
  slug: "key-minimalistic",
  linear: (
    <>
      <circle cx="8.5" cy="12" r="4" />
      <path d="M12.5 12H20.5M17.5 12v3" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M12 12h8.5M17.5 12v3.2"
        stroke={sec}
        opacity={op}
        strokeWidth="2.4"
        strokeLinecap="round"
      />
      <circle cx="8.5" cy="12" r="4.5" fill="currentColor" />
    </>
  ),
});

export const PlugIcon = createTwoRegisterIcon("PlugIcon", {
  slug: "plug-circle",
  linear: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M10 8v2.5M14 8v2.5M9 10.5h6v1.8a3 3 0 0 1-6 0v-1.8ZM12 15.3V18" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9.2" fill={sec} opacity={op} />
      <path
        d="M9.8 7.5v2.6M14.2 7.5v2.6M12 15.2v2.8"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
      />
      <path d="M8.5 10.2h7v1.8a3.5 3.5 0 0 1-7 0v-1.8Z" fill="currentColor" />
    </>
  ),
});

export const HardDriveIcon = createTwoRegisterIcon("HardDriveIcon", {
  slug: "ssd-round",
  linear: (
    <>
      <rect x="3.5" y="5" width="17" height="14" rx="3.5" />
      <path d="M4 14.5h16M8 17h2M15.5 17h.5" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3" y="4.5" width="18" height="15" rx="4" fill={sec} opacity={op} />
      <rect x="3" y="13.5" width="18" height="6" rx="2.5" fill="currentColor" />
    </>
  ),
});

export const MailIcon = createTwoRegisterIcon("MailIcon", {
  slug: "letter",
  linear: (
    <>
      <rect x="3.5" y="5.5" width="17" height="13" rx="3" />
      <path d="M5 7.5l7 5.2 7-5.2" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="3" y="5" width="18" height="14" rx="3.5" fill={sec} opacity={op} />
      <path
        d="M5 7.5l7 5.2 7-5.2"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const BriefcaseIcon = createTwoRegisterIcon("BriefcaseIcon", {
  slug: "case-minimalistic",
  linear: (
    <>
      <rect x="3.5" y="7.5" width="17" height="12" rx="3" />
      <path d="M9 7.5V6a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v1.5" />
      <path d="M3.5 12.2h17" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M8.8 7.8V6a2.2 2.2 0 0 1 2.2-2.2h2A2.2 2.2 0 0 1 15.2 6v1.8"
        stroke={sec}
        opacity={op}
        strokeWidth="2.2"
      />
      <rect x="3" y="7.2" width="18" height="12.8" rx="3.4" fill={sec} opacity={op} />
      <path
        d="M3 10.6a3.4 3.4 0 0 1 3.4-3.4h11.2a3.4 3.4 0 0 1 3.4 3.4v2H3v-2Z"
        fill="currentColor"
      />
    </>
  ),
});

export const ArchiveIcon = createTwoRegisterIcon("ArchiveIcon", {
  slug: "archive",
  linear: (
    <>
      <rect x="3.5" y="4.5" width="17" height="4.5" rx="1.5" />
      <path d="M5 9v9a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V9" />
      <path d="M9.8 13h4.4" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M4.5 9h15v9a2.5 2.5 0 0 1-2.5 2.5H7A2.5 2.5 0 0 1 4.5 18V9Z"
        fill={sec}
        opacity={op}
      />
      <rect x="3" y="4" width="18" height="5.2" rx="1.8" fill="currentColor" />
      <path
        d="M9.5 13.5h5"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
      />
    </>
  ),
});

export const ClipboardIcon = createTwoRegisterIcon("ClipboardIcon", {
  slug: "clipboard-text",
  linear: (
    <>
      <rect x="5" y="5" width="14" height="16" rx="3" />
      <rect x="8.8" y="3" width="6.4" height="3.5" rx="1.2" />
      <path d="M8.5 11.5h7M8.5 15.2h4.8" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="4.5" y="5" width="15" height="16.5" rx="3.4" fill={sec} opacity={op} />
      <rect x="8.5" y="2.8" width="7" height="3.8" rx="1.5" fill="currentColor" />
      <path
        d="M8.5 11.8h7M8.5 15.5h4.8"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
      />
    </>
  ),
});

export const BoltIcon = createTwoRegisterIcon("BoltIcon", {
  slug: "bolt",
  linear: (
    <path d="M13.2 3.2L5.5 13.2H11.5L10.8 20.8L18.5 10.8H12.5L13.2 3.2Z" />
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9.2" fill={sec} opacity={op} />
      <path
        d="M13.3 4.2L6.6 13H11.6L10.7 19.8L17.4 11H12.4L13.3 4.2Z"
        fill="currentColor"
      />
    </>
  ),
});

export const RadarIcon = createTwoRegisterIcon("RadarIcon", {
  slug: "radar-2",
  linear: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <circle cx="12" cy="12" r="4.5" />
      <path d="M12 12L17.5 6.5" />
      <circle cx="12" cy="12" r="1.2" fill="currentColor" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9" fill={sec} opacity={op} />
      <path
        d="M12 12L18 6"
        stroke="currentColor"
        strokeWidth="2.1"
        strokeLinecap="round"
      />
      <circle cx="12" cy="12" r="2.6" fill="currentColor" />
    </>
  ),
});

export const CloudIcon = createTwoRegisterIcon("CloudIcon", {
  slug: "cloud-storage",
  linear: (
    <path d="M7.5 18.5h9.2a3.8 3.8 0 0 0 .6-7.5 5.3 5.3 0 0 0-10.3-1.2A3.9 3.9 0 0 0 7.5 18.5Z" />
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M7.3 19h9.5a4 4 0 0 0 .6-7.9 5.5 5.5 0 0 0-10.6-1.3A4.1 4.1 0 0 0 7.3 19Z"
        fill={sec}
        opacity={op}
      />
      <path
        d="M12 11v5M9.8 13.8L12 16l2.2-2.2"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </>
  ),
});

export const ScannerIcon = createTwoRegisterIcon("ScannerIcon", {
  slug: "scanner",
  linear: (
    <>
      <path d="M4.5 9V6.5a2 2 0 0 1 2-2H9M15 4.5h2.5a2 2 0 0 1 2 2V9M19.5 15v2.5a2 2 0 0 1-2 2H15M9 19.5H6.5a2 2 0 0 1-2-2V15" />
      <path d="M4 12h16" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <rect x="4" y="4" width="16" height="16" rx="3.5" fill={sec} opacity={op} />
      <path
        d="M4 12h16"
        stroke="currentColor"
        strokeWidth="2.3"
        strokeLinecap="round"
      />
    </>
  ),
});

export const ForbiddenIcon = createTwoRegisterIcon("ForbiddenIcon", {
  slug: "forbidden-circle",
  linear: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M6.3 6.3L17.7 17.7" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="12" cy="12" r="9" fill={sec} opacity={op} />
      <path
        d="M6.8 6.8L17.2 17.2"
        stroke="currentColor"
        strokeWidth="2.2"
        strokeLinecap="round"
      />
    </>
  ),
});

export const MoreHorizontalIcon = createTwoRegisterIcon("MoreHorizontalIcon", {
  slug: "menu-dots",
  linear: (
    <>
      <circle cx="6" cy="12" r="1.4" fill="currentColor" />
      <circle cx="12" cy="12" r="1.4" fill="currentColor" />
      <circle cx="18" cy="12" r="1.4" fill="currentColor" />
    </>
  ),
  duotone: (sec, op) => (
    <>
      <circle cx="6" cy="12" r="2.1" fill={sec} opacity={op} />
      <circle cx="12" cy="12" r="2.1" fill="currentColor" />
      <circle cx="18" cy="12" r="2.1" fill={sec} opacity={op} />
    </>
  ),
});

export const FilterIcon = createTwoRegisterIcon("FilterIcon", {
  slug: "filter",
  linear: (
    <path d="M4.5 5.5h15L14 12.2v5.3l-4 1.8v-7.1L4.5 5.5Z" />
  ),
  duotone: (sec, op) => (
    <>
      <path
        d="M4 5.2h16l-5.8 7.1v5.6l-4.4 2v-7.6L4 5.2Z"
        fill={sec}
        opacity={op}
      />
      <rect x="3.5" y="4.5" width="17" height="2.6" rx="1.3" fill="currentColor" />
    </>
  ),
});

/* =============================================================================
   DOMAIN-SPECIFIC WRAPPERS & CUSTOM AETHER v5.1 MARKS
   (1:1 match with apps/desktop/src/icons.tsx & design/icons/manifest.json)
   ============================================================================= */

export interface PlatformIconProps extends SolarIconProps {
  platform: string;
  chassis?: "laptop" | "desktop" | "tablet" | "phone";
}

export function PlatformIcon({
  platform,
  chassis,
  active = false,
  size = 14,
  color,
  className,
  ...rest
}: PlatformIconProps) {
  const norm = (platform || "").trim().toLowerCase();

  if (chassis === "tablet" || norm.includes("ipad") || norm.includes("tablet")) {
    return (
      <TabletIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (
    chassis === "phone" ||
    norm.includes("ios") ||
    norm.includes("iphone") ||
    norm.includes("android") ||
    norm.includes("phone") ||
    norm.includes("mobile")
  ) {
    return (
      <SmartphoneIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (
    chassis === "laptop" ||
    norm.includes("mac") ||
    norm.includes("darwin") ||
    norm.includes("osx") ||
    norm.includes("laptop") ||
    norm.includes("book")
  ) {
    return (
      <LaptopIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (
    norm.includes("browser") ||
    norm.includes("web") ||
    norm.includes("chrome") ||
    norm.includes("firefox") ||
    norm.includes("extension")
  ) {
    return (
      <GlobeIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (
    norm.includes("headless") ||
    norm.includes("server") ||
    norm.includes("cli") ||
    norm.includes("daemon")
  ) {
    return (
      <ServerIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  return (
    <MonitorIcon
      active={active}
      size={size}
      color={color}
      className={className}
      {...rest}
    />
  );
}

export interface ContentKindIconProps extends SolarIconProps {
  kind: string;
}

export function ContentKindIcon({
  kind,
  active = false,
  size = 14,
  color,
  className,
  ...rest
}: ContentKindIconProps) {
  const norm = (kind || "").trim().toLowerCase();

  if (norm === "2fa" || norm === "otp" || norm === "codes" || norm === "totp") {
    return (
      <ShieldKeyholeIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (norm === "image" || norm === "media" || norm === "screenshot") {
    return (
      <ImageIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (norm === "code" || norm === "dev_design" || norm === "jwt" || norm === "json") {
    return (
      <CodeIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (norm === "url" || norm === "link" || norm === "web_contacts") {
    return (
      <LinkIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (norm === "file" || norm === "files" || norm === "pdf") {
    return (
      <FileIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  if (norm === "color" || norm === "swatch") {
    return (
      <PaletteIcon
        active={active}
        size={size}
        color={color}
        className={className}
        {...rest}
      />
    );
  }
  return (
    <DocumentTextIcon
      active={active}
      size={size}
      color={color}
      className={className}
      {...rest}
    />
  );
}

export interface BrandPrismMarkProps
  extends Omit<SVGProps<SVGSVGElement>, "ref"> {
  size?: number;
}

/**
 * UniSync Aether v5.1 Prism Monolith Mark — Obsidian/Pearl specular bevel
 * framing the Emerald-Cyan refractive light core.
 */
export function BrandPrismMark({
  size = 20,
  className,
  style,
  ...rest
}: BrandPrismMarkProps) {
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 32 32"
      fill="none"
      aria-hidden="true"
      className={className ? `brand-prism-mark ${className}` : "brand-prism-mark"}
      style={{ width: size, height: size, flexShrink: 0, display: "block", ...style }}
      {...rest}
    >
      <defs>
        <linearGradient
          id={`${uid}-rim`}
          x1="2"
          y1="2"
          x2="30"
          y2="30"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#E8EEF8" />
          <stop offset="35%" stopColor="#2FE39A" />
          <stop offset="70%" stopColor="#67E3F9" />
          <stop offset="100%" stopColor="#F5D5A6" />
        </linearGradient>
        <linearGradient
          id={`${uid}-core`}
          x1="10"
          y1="10"
          x2="22"
          y2="22"
          gradientUnits="userSpaceOnUse"
        >
          <stop offset="0%" stopColor="#FFFFFF" />
          <stop offset="55%" stopColor="#2FE39A" />
          <stop offset="100%" stopColor="#67E3F9" />
        </linearGradient>
      </defs>
      <rect x="1" y="1" width="30" height="30" rx="9" fill={`url(#${uid}-rim)`} />
      <rect
        x="4"
        y="4"
        width="24"
        height="24"
        rx="6.5"
        fill="var(--us-void, #07090C)"
      />
      <path
        d="M16 9.2L22.8 16L16 22.8L9.2 16L16 9.2Z"
        fill={`url(#${uid}-core)`}
        fillOpacity="0.22"
        stroke={`url(#${uid}-core)`}
        strokeWidth="1.5"
      />
      <circle cx="16" cy="16" r="2.75" fill={`url(#${uid}-core)`} />
    </svg>
  );
}

export interface TeamDiamondMarkProps
  extends Omit<SVGProps<SVGSVGElement>, "color" | "ref"> {
  size?: number;
  color?: string;
}

/**
 * Invariant Aether Cyan Diamond Mark (CD-13 Plane 1 Team Circle Identity).
 */
export function TeamDiamondMark({
  size = 10,
  color,
  className,
  style,
  ...rest
}: TeamDiamondMarkProps) {
  const mergedStyle: CSSProperties = {
    width: size,
    height: size,
    flexShrink: 0,
    display: "inline-block",
    ...(color ? { color } : {}),
    ...style,
  };
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      className={className ? `team-diamond-mark ${className}` : "team-diamond-mark"}
      style={mergedStyle}
      {...rest}
    >
      <path d="M8 1.4L14.6 8L8 14.6L1.4 8Z" />
    </svg>
  );
}

export type SpaceGlyphScope = "personal" | "work" | "both";

export interface SpaceGlyphProps {
  space: SpaceGlyphScope;
  size?: number;
  variant?: "pip" | "icon";
  active?: boolean;
  className?: string;
}

/**
 * CD-16 Space Shape + Color Encoding (WCAG 1.4.1):
 * - personal: Signal Emerald circle
 * - work: Executive Cobalt square (or CaseMinimalistic briefcase in `variant="icon"`)
 * - both: Dual circle+square mark
 */
export function SpaceGlyph({
  space,
  size = 10,
  variant = "pip",
  active = false,
  className,
}: SpaceGlyphProps) {
  if (variant === "icon") {
    if (space === "work") {
      return (
        <BriefcaseIcon
          size={size}
          active={active}
          color="var(--us-sig-work)"
          className={
            className
              ? `space-glyph space-glyph-work ${className}`
              : "space-glyph space-glyph-work"
          }
        />
      );
    }
    if (space === "personal") {
      return (
        <UserIcon
          size={size}
          active={active}
          color="var(--us-sig-em)"
          className={
            className
              ? `space-glyph space-glyph-personal ${className}`
              : "space-glyph space-glyph-personal"
          }
        />
      );
    }
    return (
      <LayersIcon
        size={size}
        active={active}
        className={
          className
            ? `space-glyph space-glyph-both ${className}`
            : "space-glyph space-glyph-both"
        }
      />
    );
  }

  if (space === "personal") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 12 12"
        aria-hidden="true"
        className={
          className
            ? `space-glyph space-glyph-personal ${className}`
            : "space-glyph space-glyph-personal"
        }
        style={{ width: size, height: size, flexShrink: 0, display: "inline-block" }}
      >
        <circle cx="6" cy="6" r="4.2" fill="var(--us-sig-em)" />
      </svg>
    );
  }

  if (space === "work") {
    return (
      <svg
        width={size}
        height={size}
        viewBox="0 0 12 12"
        aria-hidden="true"
        className={
          className
            ? `space-glyph space-glyph-work ${className}`
            : "space-glyph space-glyph-work"
        }
        style={{ width: size, height: size, flexShrink: 0, display: "inline-block" }}
      >
        <rect x="2" y="2" width="8" height="8" rx="2" fill="var(--us-sig-work)" />
      </svg>
    );
  }

  const dualWidth = Math.round(size * 1.75);
  return (
    <svg
      width={dualWidth}
      height={size}
      viewBox="0 0 21 12"
      aria-hidden="true"
      className={
        className
          ? `space-glyph space-glyph-both ${className}`
          : "space-glyph space-glyph-both"
      }
      style={{
        width: dualWidth,
        height: size,
        flexShrink: 0,
        display: "inline-block",
      }}
    >
      <circle cx="5.2" cy="6" r="3.8" fill="var(--us-sig-em)" />
      <rect x="11.2" y="2.2" width="7.6" height="7.6" rx="1.8" fill="var(--us-sig-work)" />
    </svg>
  );
}
