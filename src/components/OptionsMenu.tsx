import React, { memo, useCallback, useRef, useState } from "react";
import { useSelector } from "react-redux";
import { setIsCreateSteamCollectionOpen, setIsRigidModelV2CompressionEnabled } from "../appSlice";
import { Modal } from "../flowbite";
import { useAppDispatch, useAppSelector } from "../hooks";
import { useLocalizations } from "../localizationContext";
import AboutScreen from "./AboutScreen";
import CompressionAnalysis from "./CompressionAnalysis";
import CreateSteamCollection from "./CreateSteamCollection";
import GameOptimizationsModal from "./GameOptimizationsModal";
import GamePathsSetup from "./GamePathsSetup";
import ImportSteamCollection from "./ImportSteamCollection";
import LowDetailExclusionsModal from "./LowDetailExclusionsModal";
import { OptionsContext } from "./options/OptionsContext";
import OptionsWindow from "./options/OptionsWindow";
import { selectEnabledMods } from "./options/selectors";
import { useDiagnosticPaths } from "./options/useDiagnosticPaths";
import { useModFolders } from "./options/useModFolders";
import { useWorkshopStaging } from "./options/useWorkshopStaging";
import PackSearcher from "./PackSearcher";
import ShareMods from "./ShareMods";

/** The Other Options button, the window it opens and the dialogs opened from the window. */
const OptionsMenu = memo(() => {
  const [isShowingShareMods, setIsShowingShareMods] = useState<boolean>(false);
  const [isShowingSetFolderPaths, setIsShowingSetFolderPaths] = useState<boolean>(false);
  const [isShowingAboutScreen, setIsShowingAboutScreen] = useState<boolean>(false);
  const [isShowingCompressionAnalysis, setIsShowingCompressionAnalysis] = useState<boolean>(false);
  const [isShowingGameOptimizations, setIsShowingGameOptimizations] = useState(false);
  const chooseGameOptimizationsRef = useRef<HTMLButtonElement>(null);
  const [isShowingLowDetailExclusions, setIsShowingLowDetailExclusions] = useState(false);
  const chooseLowDetailExclusionsRef = useRef<HTMLButtonElement>(null);
  const [isForceResubscribeConfirmOpen, setIsForceResubscribeConfirmOpen] = useState(false);
  const [modsToForceResubscribe, setModsToForceResubscribe] = useState<Mod[]>([]);
  const openButtonRef = useRef<HTMLButtonElement>(null);
  const [areOptionsOpen, setAreOptionsOpen] = useState(false);

  const dispatch = useAppDispatch();
  const localized = useLocalizations();
  const enabledMods = useSelector(selectEnabledMods);
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const isFeaturesForModdersEnabled = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);
  const isRigidModelV2CompressionEnabled = useAppSelector((state) => state.app.isRigidModelV2CompressionEnabled);

  const folders = useModFolders();
  const staging = useWorkshopStaging();
  const logs = useDiagnosticPaths();
  const { pendingCustomFolderCopy, setPendingCustomFolderCopy, finishCustomFolderCopy } = folders;

  const forceResubscribeMods = useCallback((mods: Mod[]) => {
    window.api?.forceResubscribeMods(mods);
  }, []);

  const openForceResubscribeConfirm = useCallback((mods: Mod[]) => {
    setModsToForceResubscribe(mods);
    setIsForceResubscribeConfirmOpen(true);
  }, []);

  const closeForceResubscribeConfirm = useCallback(() => {
    setIsForceResubscribeConfirmOpen(false);
    setModsToForceResubscribe([]);
  }, []);

  const confirmForceResubscribe = useCallback(() => {
    forceResubscribeMods(modsToForceResubscribe);
    closeForceResubscribeConfirm();
  }, [closeForceResubscribeConfirm, forceResubscribeMods, modsToForceResubscribe]);

  const openCreateSteamCollectionFromConfirm = useCallback(() => {
    closeForceResubscribeConfirm();
    dispatch(setIsCreateSteamCollectionOpen(true));
  }, [closeForceResubscribeConfirm, dispatch]);

  const closeOptions = useCallback(() => {
    setAreOptionsOpen(false);
    openButtonRef.current?.focus();
  }, []);

  return (
    <div>
      <GamePathsSetup isOpen={isShowingSetFolderPaths} setIsOpen={setIsShowingSetFolderPaths}></GamePathsSetup>
      <AboutScreen isOpen={isShowingAboutScreen} setIsOpen={setIsShowingAboutScreen}></AboutScreen>
      <CompressionAnalysis
        isOpen={isShowingCompressionAnalysis}
        onClose={() => setIsShowingCompressionAnalysis(false)}
        currentGame={currentGame}
        enabledModPaths={enabledMods.map((mod) => mod.path)}
        isFeaturesForModdersEnabled={isFeaturesForModdersEnabled}
        isRigidModelV2CompressionEnabled={isRigidModelV2CompressionEnabled}
        onRigidModelV2CompressionEnabledChange={(enabled) => dispatch(setIsRigidModelV2CompressionEnabled(enabled))}
      />
      <ShareMods isOpen={isShowingShareMods} setIsOpen={setIsShowingShareMods} />
      <CreateSteamCollection />
      <ImportSteamCollection />
      <PackSearcher />
      <GameOptimizationsModal
        isOpen={isShowingGameOptimizations}
        onClose={() => {
          setIsShowingGameOptimizations(false);
          chooseGameOptimizationsRef.current?.focus();
        }}
      />
      <LowDetailExclusionsModal
        isOpen={isShowingLowDetailExclusions}
        onClose={() => {
          setIsShowingLowDetailExclusions(false);
          chooseLowDetailExclusionsRef.current?.focus();
        }}
      />
      <Modal
        dismissible
        show={isForceResubscribeConfirmOpen}
        onClose={closeForceResubscribeConfirm}
        size="lg"
        position="center"
      >
        <Modal.Header>{localized.forceResubscribe}</Modal.Header>
        <Modal.Body>
          <p className="text-base leading-relaxed text-gray-500 dark:text-gray-300">
            {localized.forceResubscribeBackupRecommendation}
          </p>
        </Modal.Body>
        <Modal.Footer>
          <button
            className="px-4 py-2 bg-gray-500 text-white font-medium text-sm rounded hover:bg-gray-600 focus:outline-hidden focus:ring-2 focus:ring-gray-400"
            onClick={closeForceResubscribeConfirm}
          >
            {localized.cancel}
          </button>
          <button
            className="px-4 py-2 bg-blue-600 text-white font-medium text-sm rounded hover:bg-blue-700 focus:outline-hidden focus:ring-2 focus:ring-blue-500"
            onClick={openCreateSteamCollectionFromConfirm}
          >
            {localized.createSteamCollection}
          </button>
          <button
            className="px-4 py-2 bg-purple-600 text-white font-medium text-sm rounded hover:bg-purple-700 focus:outline-hidden focus:ring-2 focus:ring-purple-500"
            onClick={confirmForceResubscribe}
          >
            {localized.forceResubscribeContinue}
          </button>
        </Modal.Footer>
      </Modal>
      <Modal
        dismissible
        show={!!pendingCustomFolderCopy}
        onClose={() => setPendingCustomFolderCopy(null)}
        size="lg"
        position="center"
      >
        <Modal.Header>{localized.overwriteMods || "Overwrite existing mods?"}</Modal.Header>
        <Modal.Body>
          <p className="text-sm text-gray-300">
            {(
              localized.customFolderCopyConflicts || "The destination already contains {{count}} matching pack(s)."
            ).replace("{{count}}", String(pendingCustomFolderCopy?.conflicts.length || 0))}
          </p>
          <div className="mt-2 max-h-40 overflow-auto text-xs text-gray-400">
            {pendingCustomFolderCopy?.conflicts.join(", ")}
          </div>
        </Modal.Body>
        <Modal.Footer>
          <button
            className="px-4 py-2 bg-gray-600 text-white rounded hover:bg-gray-500"
            onClick={() => setPendingCustomFolderCopy(null)}
          >
            {localized.cancel || "Cancel"}
          </button>
          <button
            className="px-4 py-2 bg-red-600 text-white rounded hover:bg-red-700"
            onClick={() => {
              if (!pendingCustomFolderCopy) return;
              finishCustomFolderCopy(pendingCustomFolderCopy.destinationPath, pendingCustomFolderCopy.modPaths, true);
            }}
          >
            {localized.overwrite || "Overwrite"}
          </button>
        </Modal.Footer>
      </Modal>

      <div className="text-center">
        <button
          ref={openButtonRef}
          onClick={() => setAreOptionsOpen(true)}
          className="w-36 text-white bg-blue-700 hover:bg-blue-800 focus:ring-4 focus:ring-blue-300 font-medium rounded-lg text-sm px-5 py-2.5 mx-2 mb-2 m-auto dark:bg-transparent dark:hover:bg-gray-700 dark:border-gray-600 dark:border-2 focus:outline-hidden dark:focus:ring-gray-800"
          type="button"
          aria-haspopup="dialog"
          aria-expanded={areOptionsOpen}
        >
          {localized.otherOptions}
        </button>
      </div>

      {areOptionsOpen && (
        <OptionsContext.Provider
          value={{
            folders,
            staging,
            logs,
            openForceResubscribeConfirm,
            openShareMods: () => setIsShowingShareMods(true),
            openFolderPaths: () => setIsShowingSetFolderPaths(true),
            openAbout: () => setIsShowingAboutScreen(true),
            openCompressionAnalysis: () => setIsShowingCompressionAnalysis(true),
            openGameOptimizations: () => setIsShowingGameOptimizations(true),
            openLowDetailExclusions: () => setIsShowingLowDetailExclusions(true),
            chooseGameOptimizationsRef,
            chooseLowDetailExclusionsRef,
          }}
        >
          <OptionsWindow onClose={closeOptions} />
        </OptionsContext.Provider>
      )}
    </div>
  );
});
OptionsMenu.displayName = "OptionsMenu";

export default OptionsMenu;
