import { BrandPrismMark } from "./icons";

export interface BrandProps {
  size?: number;
  className?: string;
}

/**
 * UniSync Aether v5.1 Brand Mark (Prism Monolith).
 * Preserves the `Brand({ size })` export while upgrading to the Aether v5.1 prism identity.
 */
export function Brand({ size = 24, className }: BrandProps) {
  return <BrandPrismMark size={size} className={className} />;
}

export { BrandPrismMark };
export default Brand;
