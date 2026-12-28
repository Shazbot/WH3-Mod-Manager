import type React from "react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useSelector } from "react-redux";
import { setAppFolderPaths } from "../../appSlice";
import { isEpicGame } from "../../gameFolderPaths";
import { useAppDispatch, useAppSelector } from "../../hooks";
import {
  getModSourceId,
  insertCustomSourceAfterData,
  isWorkshopMod,
  normalizeModSourceOrder,
  WORKSHOP_MOD_SOURCE_ID,
} from "../../modSources";
import { runGuarded } from "../../utility/runGuarded";
import { selectEnabledMods } from "./selectors";

/** The mod folder list and its actions, kept while the folders category is not showing. */
export const useModFolders = () => {
  const [modFolderMessage, setModFolderMessage] = useState("");
  const [customFolderStatuses, setCustomFolderStatuses] = useState<Record<string, boolean>>({});
  const [syncingCustomFolderId, setSyncingCustomFolderId] = useState<string>();
  const [pendingCustomFolderCopy, setPendingCustomFolderCopy] = useState<{
    destinationPath: string;
    modPaths: string[];
    conflicts: string[];
  } | null>(null);

  const dispatch = useAppDispatch();
  const appFolderPaths = useAppSelector((state) => state.app.appFolderPaths);
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const currentMods = useAppSelector((state) => state.app.currentPreset.mods);
  const isFeaturesForModdersEnabled = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);
  const isEpic = isEpicGame(appFolderPaths);
  const enabledMods = useSelector(selectEnabledMods);
  const customModFolders = useMemo(() => appFolderPaths.customModFolders || [], [appFolderPaths.customModFolders]);
  const modSourceOrder = useMemo(
    () => normalizeModSourceOrder(appFolderPaths, isFeaturesForModdersEnabled),
    [appFolderPaths, isFeaturesForModdersEnabled],
  );
  const listedSourceOrder = useMemo(
    () => modSourceOrder.filter((sourceId) => !(isEpic && sourceId === WORKSHOP_MOD_SOURCE_ID)),
    [isEpic, modSourceOrder],
  );
  const activeModCountBySourceId = useMemo(() => {
    const counts = new Map<string, number>();
    for (const mod of currentMods) {
      const sourceId = getModSourceId(mod);
      counts.set(sourceId, (counts.get(sourceId) || 0) + 1);
    }
    return counts;
  }, [currentMods]);

  useEffect(() => {
    window.api?.getCustomModFolderStatuses(customModFolders.map((folder) => folder.path)).then(setCustomFolderStatuses);
  }, [customModFolders]);

  const updateCustomModSources = useCallback(
    async (folders: CustomModFolder[], sourceOrder: string[]) => {
      const result = await window.api?.updateCustomModSources({
        game: currentGame,
        customModFolders: folders,
        modSourceOrder: sourceOrder,
      });
      if (!result?.success || !result.folderPaths) {
        setModFolderMessage(result?.error || "Failed to update mod folders.");
        return false;
      }
      dispatch(setAppFolderPaths(result.folderPaths));
      setModFolderMessage("");
      return true;
    },
    [currentGame, dispatch],
  );

  const addCustomModFolder = useCallback(async () => {
    const folderPath = await window.api?.selectDirectory();
    if (!folderPath) return;
    const sourceId = `custom-${Date.now()}-${Math.random().toString(36).slice(2)}`;
    const nextFolders = [...customModFolders, { id: sourceId, path: folderPath }];
    const nextOrder = insertCustomSourceAfterData(modSourceOrder, sourceId);
    await updateCustomModSources(nextFolders, nextOrder);
  }, [customModFolders, modSourceOrder, updateCustomModSources]);

  const removeCustomModFolder = useCallback(
    async (sourceId: string) => {
      await updateCustomModSources(
        customModFolders.filter((folder) => folder.id !== sourceId),
        modSourceOrder.filter((iterSourceId) => iterSourceId !== sourceId),
      );
    },
    [customModFolders, modSourceOrder, updateCustomModSources],
  );

  const moveModSource = useCallback(
    async (sourceId: string, offset: -1 | 1) => {
      // The neighbour is the next listed source: a hidden one in between stays where it is.
      const listedIndex = listedSourceOrder.indexOf(sourceId);
      const targetId = listedIndex < 0 ? undefined : listedSourceOrder[listedIndex + offset];
      if (targetId === undefined) return;
      const currentIndex = modSourceOrder.indexOf(sourceId);
      const targetIndex = modSourceOrder.indexOf(targetId);
      const nextOrder = [...modSourceOrder];
      [nextOrder[currentIndex], nextOrder[targetIndex]] = [nextOrder[targetIndex], nextOrder[currentIndex]];
      await updateCustomModSources(customModFolders, nextOrder);
    },
    [customModFolders, listedSourceOrder, modSourceOrder, updateCustomModSources],
  );

  const finishCustomFolderCopy = useCallback(
    async (destinationPath: string, modPaths: string[], overwrite: boolean) => {
      const result = await window.api?.copyModsToNewCustomFolder({ destinationPath, modPaths, overwrite });
      if (result?.requiresConfirmation && result.conflicts) {
        setPendingCustomFolderCopy({ destinationPath, modPaths, conflicts: result.conflicts });
        return;
      }
      setPendingCustomFolderCopy(null);
      if (!result?.success) {
        setModFolderMessage(result?.error || "Failed to copy mods.");
        return;
      }
      if (result.folderPaths) dispatch(setAppFolderPaths(result.folderPaths));
      const failureSuffix = result.failed?.length ? ` ${result.failed.length} file(s) failed.` : "";
      setModFolderMessage(`Copied ${result.copied?.length || 0} mod(s).${failureSuffix}`);
    },
    [dispatch],
  );

  const copyModsToNewCustomFolder = useCallback(
    async (event: React.MouseEvent<HTMLButtonElement>) => {
      const modsToCopy = event.shiftKey ? currentMods : enabledMods;
      if (modsToCopy.length === 0) {
        setModFolderMessage("No mods selected to copy.");
        return;
      }
      const destinationPath = await window.api?.selectDirectory();
      if (!destinationPath) return;
      await finishCustomFolderCopy(
        destinationPath,
        modsToCopy.map((mod) => mod.path),
        false,
      );
    },
    [currentMods, enabledMods, finishCustomFolderCopy],
  );

  const syncWorkshopModsToCustomFolder = useCallback(
    async (customSourceId: string) => {
      setSyncingCustomFolderId(customSourceId);
      setModFolderMessage("");
      await runGuarded(
        async () => {
          const result = await window.api?.syncWorkshopModsToCustomFolder({
            customSourceId,
            enabledWorkshopModNames: enabledMods.filter(isWorkshopMod).map((mod) => mod.name),
          });
          if (!result?.success) {
            setModFolderMessage(result?.error || "Failed to update the custom mod folder.");
            return;
          }

          const updatedCount = result.updated?.length || 0;
          const addedCount = result.added?.length || 0;
          const failedCount = result.failed?.length || 0;
          const failureSuffix = failedCount ? ` ${failedCount} file(s) failed.` : "";
          setModFolderMessage(
            updatedCount === 0 && addedCount === 0
              ? failedCount > 0
                ? `Failed to copy ${failedCount} Workshop file(s).`
                : "No Workshop updates or newly enabled Workshop mods were found."
              : `Updated ${updatedCount} and added ${addedCount} Workshop mod(s).${failureSuffix}`,
          );
        },
        {
          onFinally: () => {
            setSyncingCustomFolderId(undefined);
          },
        },
      );
    },
    [enabledMods],
  );

  return {
    customModFolders,
    listedSourceOrder,
    activeModCountBySourceId,
    customFolderStatuses,
    modFolderMessage,
    syncingCustomFolderId,
    pendingCustomFolderCopy,
    setPendingCustomFolderCopy,
    addCustomModFolder,
    removeCustomModFolder,
    moveModSource,
    finishCustomFolderCopy,
    copyModsToNewCustomFolder,
    syncWorkshopModsToCustomFolder,
  };
};
