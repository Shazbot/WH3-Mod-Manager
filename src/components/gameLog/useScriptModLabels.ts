import { useEffect, useMemo, useState } from "react";
import { useAppSelector } from "../../hooks";
import { getEnabledMods } from "../../modsHelpers";
import { sortByNameAndLoadOrder } from "../../modSortingHelpers";
import { scriptModLabels } from "../../gameLog/scriptModLabels";

/** Labels for the script error header lines: which installed mod each failing script comes from. */
export const useScriptModLabels = (scriptErrors: ReadonlyMap<number, string>, isActive: boolean) => {
  const allMods = useAppSelector((state) => state.app.allMods);
  const presetMods = useAppSelector((state) => state.app.currentPreset.mods);
  const alwaysEnabledModNames = useAppSelector((state) => state.app.alwaysEnabledModNames);
  const canDisableAlwaysEnabledMods = useAppSelector((state) => state.app.canDisableAlwaysEnabledMods);
  const [providers, setProviders] = useState<Record<string, string[]>>({});

  // A string, so that appended lines naming no new script don't ask again.
  const scriptsKey = useMemo(() => [...new Set(scriptErrors.values())].sort().join("\n"), [scriptErrors]);

  useEffect(() => {
    if (!isActive || !scriptsKey) return;
    let isCancelled = false;
    void window.api?.gameLogScriptMods(scriptsKey.split("\n")).then((result) => {
      if (!isCancelled) setProviders(result ?? {});
    });
    return () => {
      isCancelled = true;
    };
  }, [isActive, scriptsKey, allMods]);

  const enabledMods = useMemo(
    () => sortByNameAndLoadOrder(getEnabledMods(presetMods, alwaysEnabledModNames, canDisableAlwaysEnabledMods)),
    [presetMods, alwaysEnabledModNames, canDisableAlwaysEnabledMods],
  );
  return useMemo(
    () => scriptModLabels(scriptErrors, providers, allMods, enabledMods),
    [scriptErrors, providers, allMods, enabledMods],
  );
};
