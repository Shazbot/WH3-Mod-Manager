import { useCallback, useEffect, useState } from "react";
import { setWorkshopModStagingMode } from "../../appSlice";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { runGuarded } from "../../utility/runGuarded";
import { formatWorkshopStagingError } from "./format";

/** Staged Workshop mods and the optimizer cache. Its effects run while the options window is closed too. */
export const useWorkshopStaging = () => {
  const [workshopStagingFolderInfo, setWorkshopStagingFolderInfo] = useState({
    size: 0,
    hasContents: false,
  });
  const [isLoadingWorkshopStagingFolderInfo, setIsLoadingWorkshopStagingFolderInfo] = useState(true);
  const [isClearingWorkshopStaging, setIsClearingWorkshopStaging] = useState(false);
  const [workshopOptimizerCacheInfo, setWorkshopOptimizerCacheInfo] = useState({ size: 0, hasContents: false });
  const [isClearingWorkshopOptimizerCache, setIsClearingWorkshopOptimizerCache] = useState(false);
  const [lastOptimizerRun, setLastOptimizerRun] = useState<string>();
  const [workshopStagingFolderMessage, setWorkshopStagingFolderMessage] = useState<{
    message: string;
    isError: boolean;
  }>();
  const dispatch = useAppDispatch();
  const localized = useLocalizations();
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const isWH3Running = useAppSelector((state) => state.app.isWH3Running);
  const gamePath = useAppSelector((state) => state.app.appFolderPaths.gamePath);
  const workshopModStagingMode = useAppSelector((state) => state.app.workshopModStagingMode);
  const optimizeWorkshopModsOnStart = useAppSelector((state) => state.app.optimizeWorkshopModsOnStart);

  const refreshWorkshopStagingFolderInfo = useCallback(async () => {
    const getWorkshopModStagingInfo = window.api?.getWorkshopModStagingInfo;
    if (!getWorkshopModStagingInfo) {
      setIsLoadingWorkshopStagingFolderInfo(false);
      return;
    }

    setIsLoadingWorkshopStagingFolderInfo(true);
    await runGuarded(
      async () => {
        const result = await getWorkshopModStagingInfo();
        if (!result?.success) {
          setWorkshopStagingFolderInfo({ size: 0, hasContents: false });
          setWorkshopStagingFolderMessage({
            message:
              result?.error ||
              formatWorkshopStagingError(
                localized.automaticWorkshopStagingFolderSizeFailed,
                "Could not read folder size.",
                "Unknown error",
              ),
            isError: true,
          });
          return;
        }

        setWorkshopStagingFolderInfo({
          size: Math.max(0, result.size || 0),
          hasContents: result.hasContents ?? (result.size || 0) > 0,
        });
      },
      {
        onError: (error: any) => {
          const detail = error instanceof Error ? error.message : String(error);
          setWorkshopStagingFolderMessage({
            message: formatWorkshopStagingError(
              localized.automaticWorkshopStagingFolderSizeFailed,
              "Could not read folder size.",
              detail,
            ),
            isError: true,
          });
        },
        onFinally: () => {
          setIsLoadingWorkshopStagingFolderInfo(false);
        },
      },
    );
  }, [localized.automaticWorkshopStagingFolderSizeFailed]);

  useEffect(() => {
    void refreshWorkshopStagingFolderInfo();
  }, [currentGame, gamePath, isWH3Running, refreshWorkshopStagingFolderInfo, workshopModStagingMode]);

  const refreshWorkshopOptimizerCacheInfo = useCallback(async () => {
    const getInfo = window.api?.getWorkshopOptimizerCacheInfo;
    if (!getInfo) return;
    await runGuarded(
      async () => {
        const result = await getInfo();
        if (result?.success) {
          setLastOptimizerRun(result.lastRun);
          setWorkshopOptimizerCacheInfo({
            size: Math.max(0, result.size || 0),
            hasContents: result.hasContents ?? (result.size || 0) > 0,
          });
        }
      },
      {
        onError: (_error: any) => {
          // The cache size is informational; the clear button simply stays hidden.
        },
      },
    );
  }, []);

  useEffect(() => {
    const unsubscribe = window.api?.onWorkshopOptimizerLastRun?.((_event, text) => {
      setLastOptimizerRun(text);
      void refreshWorkshopOptimizerCacheInfo();
    });
    return () => {
      unsubscribe?.();
    };
  }, [refreshWorkshopOptimizerCacheInfo]);

  useEffect(() => {
    void refreshWorkshopOptimizerCacheInfo();
  }, [
    currentGame,
    isWH3Running,
    refreshWorkshopOptimizerCacheInfo,
    workshopModStagingMode,
    optimizeWorkshopModsOnStart,
  ]);

  const clearWorkshopOptimizerCache = useCallback(
    async (options?: { stopBackground?: boolean }) => {
      const clear = window.api?.clearWorkshopOptimizerCache;
      if (!clear) return;
      setIsClearingWorkshopOptimizerCache(true);
      setWorkshopStagingFolderMessage(undefined);
      await runGuarded(
        async () => {
          const result = await clear(options);
          setWorkshopStagingFolderMessage(
            result?.success
              ? { message: localized.workshopOptimizerCacheCleared || "Cleared optimized mods cache.", isError: false }
              : {
                  message:
                    result?.error ||
                    localized.workshopOptimizerCacheBusy ||
                    "Could not clear the optimized mods cache.",
                  isError: true,
                },
          );
          await refreshWorkshopOptimizerCacheInfo();
        },
        {
          onError: (error: any) => {
            setWorkshopStagingFolderMessage({
              message: error instanceof Error ? error.message : String(error),
              isError: true,
            });
          },
          onFinally: () => {
            setIsClearingWorkshopOptimizerCache(false);
          },
        },
      );
    },
    [localized.workshopOptimizerCacheBusy, localized.workshopOptimizerCacheCleared, refreshWorkshopOptimizerCacheInfo],
  );

  // Optimized packs are only used in copy mode: leaving it clears their cache.
  const changeWorkshopModStagingMode = useCallback(
    (mode: WorkshopModStagingMode) => {
      const leavingCopy = workshopModStagingMode === "copy" && mode !== "copy";
      dispatch(setWorkshopModStagingMode(mode));
      if (leavingCopy && workshopOptimizerCacheInfo.hasContents) {
        void clearWorkshopOptimizerCache({ stopBackground: true });
      }
    },
    [clearWorkshopOptimizerCache, dispatch, workshopModStagingMode, workshopOptimizerCacheInfo.hasContents],
  );

  const clearWorkshopStagingFolder = useCallback(async () => {
    const clearWorkshopModStaging = window.api?.clearWorkshopModStaging;
    if (!clearWorkshopModStaging) {
      setWorkshopStagingFolderMessage({ message: "Workshop staging cleanup is unavailable.", isError: true });
      return;
    }

    setIsClearingWorkshopStaging(true);
    setWorkshopStagingFolderMessage(undefined);
    await runGuarded(
      async () => {
        const result = await clearWorkshopModStaging();
        if (!result?.success) {
          setWorkshopStagingFolderMessage({
            message:
              result?.code === "GAME_RUNNING"
                ? localized.automaticWorkshopStagingGameRunning ||
                  "Cannot clear copied Workshop mods while the game is running. Close the game and try again."
                : result?.error ||
                  formatWorkshopStagingError(
                    localized.automaticWorkshopStagingClearFailed,
                    "Could not clear copied Workshop mods.",
                    "Unknown error",
                  ),
            isError: true,
          });
          return;
        }

        setWorkshopStagingFolderMessage({
          message: localized.automaticWorkshopStagingCleared || "Cleared copied Workshop mods.",
          isError: false,
        });
        await refreshWorkshopStagingFolderInfo();
      },
      {
        onError: (error: any) => {
          const detail = error instanceof Error ? error.message : String(error);
          setWorkshopStagingFolderMessage({
            message: formatWorkshopStagingError(
              localized.automaticWorkshopStagingClearFailed,
              "Could not clear copied Workshop mods.",
              detail,
            ),
            isError: true,
          });
        },
        onFinally: () => {
          setIsClearingWorkshopStaging(false);
        },
      },
    );
  }, [
    localized.automaticWorkshopStagingClearFailed,
    localized.automaticWorkshopStagingCleared,
    localized.automaticWorkshopStagingGameRunning,
    refreshWorkshopStagingFolderInfo,
  ]);

  return {
    workshopStagingFolderInfo,
    isLoadingWorkshopStagingFolderInfo,
    isClearingWorkshopStaging,
    workshopOptimizerCacheInfo,
    isClearingWorkshopOptimizerCache,
    lastOptimizerRun,
    workshopStagingFolderMessage,
    changeWorkshopModStagingMode,
    clearWorkshopOptimizerCache,
    clearWorkshopStagingFolder,
  };
};
