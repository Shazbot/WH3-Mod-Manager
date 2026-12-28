import { createContext, useContext, type RefObject } from "react";
import type { useDiagnosticPaths } from "./useDiagnosticPaths";
import type { useModFolders } from "./useModFolders";
import type { useWorkshopStaging } from "./useWorkshopStaging";

/** What the options get from OptionsMenu: state that outlives a category, and the dialogs they open. */
export type OptionsContextValue = {
  folders: ReturnType<typeof useModFolders>;
  staging: ReturnType<typeof useWorkshopStaging>;
  logs: ReturnType<typeof useDiagnosticPaths>;
  openForceResubscribeConfirm: (mods: Mod[]) => void;
  openShareMods: () => void;
  openFolderPaths: () => void;
  openAbout: () => void;
  openCompressionAnalysis: () => void;
  openGameOptimizations: () => void;
  openLowDetailExclusions: () => void;
  chooseGameOptimizationsRef: RefObject<HTMLButtonElement | null>;
  chooseLowDetailExclusionsRef: RefObject<HTMLButtonElement | null>;
};

export const OptionsContext = createContext<OptionsContextValue | undefined>(undefined);

export const useOptionsContext = () => {
  const context = useContext(OptionsContext);
  if (!context) throw new Error("Options are only rendered inside OptionsMenu.");
  return context;
};
