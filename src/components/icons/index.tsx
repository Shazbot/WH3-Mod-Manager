// Optimized icon imports with tree-shaking
// Import only the specific icons needed to reduce bundle size

// React Icons - import specific icons only
import { HiOutlineCollection } from "react-icons/hi";
import { GoGear } from "react-icons/go";
import { FaXmark } from "react-icons/fa6";
import { BsEyeFill, BsEyeSlashFill } from "react-icons/bs";
import { BiSolidRightArrow, BiSolidDownArrow } from "react-icons/bi";
import { MdDragIndicator } from "react-icons/md";
import { FiSettings } from "react-icons/fi";
import { AiOutlineQuestionCircle } from "react-icons/ai";
import { GiSettingsKnobs } from "react-icons/gi";

// Pre-define commonly used icons for better performance
export const Icons = {
  Collection: HiOutlineCollection,
  Gear: GoGear,
  Close: FaXmark,
  EyeOpen: BsEyeFill,
  EyeClosed: BsEyeSlashFill,
  ArrowRight: BiSolidRightArrow,
  ArrowDown: BiSolidDownArrow,
  Drag: MdDragIndicator,
  Settings: FiSettings,
  Help: AiOutlineQuestionCircle,
  SettingsKnobs: GiSettingsKnobs,
} as const;

export type IconName = keyof typeof Icons;
