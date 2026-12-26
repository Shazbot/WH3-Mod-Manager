// Optimized icon imports with tree-shaking
// Import only the specific icons needed to reduce bundle size

// React Icons - import specific icons only
import { GoGear } from "react-icons/go";
import { GiSettingsKnobs } from "react-icons/gi";

// Pre-define commonly used icons for better performance
export const Icons = {
  Gear: GoGear,
  SettingsKnobs: GiSettingsKnobs,
} as const;
