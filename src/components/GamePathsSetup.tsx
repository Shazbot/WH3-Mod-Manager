import { Modal } from "../flowbite/components/Modal/index";
import React, { memo, useContext } from "react";
import { useAppDispatch, useAppSelector } from "../hooks";
import localizationContext from "../localizationContext";
import { SupportedGames, gameToGameName } from "../supportedGames";
import { requestGameFolderPaths } from "../appSlice";
import { rendererTranslator } from "../rendererLocalization";
import { areGameFoldersConfigured, isEpicGame } from "../gameFolderPaths";

export interface GamePathsSetupProps {
  isOpen: boolean;
  setIsOpen: React.Dispatch<React.SetStateAction<boolean>>;
}

const onSelectContentFolder = (requestFolderPathsForGame: SupportedGames | undefined) => {
  window.api?.selectContentFolder(requestFolderPathsForGame);
};
const onSelectWarhammer3Folder = (requestFolderPathsForGame: SupportedGames | undefined) => {
  window.api?.selectWarhammer3Folder(requestFolderPathsForGame);
};

const supportedGameToMainGameFolderLocalization: Record<SupportedGames, string> = {
  wh2: "mainWH2Folder",
  wh3: "mainWH3Folder",
  threeKingdoms: "mainThreeKingdomsFolder",
  attila: "mainAttilaFolder",
  troy: "mainTroyFolder",
  pharaoh: "mainPharaohFolder",
  dynasties: "mainDynastiesFolder",
  rome2: "mainRome2Folder",
  shogun2: "mainShogun2Folder",
  thrones: "mainThronesFolder",
};
const supportedGameToGameFolderLocalization: Record<SupportedGames, string> = {
  wh2: "wh2Folder",
  wh3: "wh3Folder",
  threeKingdoms: "threeKingdomsFolder",
  attila: "attilaFolder",
  troy: "troyFolder",
  pharaoh: "pharaohFolder",
  dynasties: "dynastiesFolder",
  rome2: "rome2Folder",
  shogun2: "shogun2Folder",
  thrones: "thronesFolder",
};
const supportedGameToContentFolderLocalization: Record<SupportedGames, string> = {
  wh2: "wh2ContentFolder",
  wh3: "wh3ContentFolder",
  threeKingdoms: "threeKingdomsContentFolder",
  attila: "attilaContentFolder",
  troy: "troyContentFolder",
  pharaoh: "pharaohContentFolder",
  dynasties: "dynastiesContentFolder",
  rome2: "rome2ContentFolder",
  shogun2: "shogun2ContentFolder",
  thrones: "thronesContentFolder",
};
const supportedGameToSelectFolderLocalization: Record<SupportedGames, string> = {
  wh2: "selectWH2Folder",
  wh3: "selectWH3Folder",
  threeKingdoms: "selectThreeKingdomsFolder",
  attila: "selectAttilaFolder",
  troy: "selectTroyFolder",
  pharaoh: "selectPharaohFolder",
  dynasties: "selectDynastiesFolder",
  rome2: "selectRome2Folder",
  shogun2: "selectShogun2Folder",
  thrones: "selectThronesFolder",
};
const supportedGameToSetFolderPathsManuallyLocalization: Record<SupportedGames, string> = {
  wh2: "setFolderPathsManuallyWH2",
  wh3: "setFolderPathsManuallyWH3",
  threeKingdoms: "setFolderPathsManuallyThreeKingdoms",
  attila: "setFolderPathsManuallyAttila",
  troy: "setFolderPathsManuallyTroy",
  pharaoh: "setFolderPathsManuallyPharaoh",
  dynasties: "setFolderPathsManuallyDynasties",
  rome2: "setFolderPathsManuallyRome2",
  shogun2: "setFolderPathsManuallyShogun2",
  thrones: "setFolderPathsManuallyThrones",
};
const supportedGameToSetFolderPathsManuallyOptionallyLocalization: Record<SupportedGames, string> = {
  wh2: "setFolderPathsManuallyOptionallyWH2",
  wh3: "setFolderPathsManuallyOptionallyWH3",
  threeKingdoms: "setFolderPathsManuallyOptionallyThreeKingdoms",
  attila: "setFolderPathsManuallyOptionallyAttila",
  troy: "setFolderPathsManuallyOptionallyTroy",
  pharaoh: "setFolderPathsManuallyOptionallyPharaoh",
  dynasties: "setFolderPathsManuallyOptionallyDynasties",
  rome2: "setFolderPathsManuallyOptionallyRome2",
  shogun2: "setFolderPathsManuallyOptionallyShogun2",
  thrones: "setFolderPathsManuallyOptionallyThrones",
};

const GamePathsSetup = memo(({ isOpen, setIsOpen }: GamePathsSetupProps) => {
  const dispatch = useAppDispatch();
  const isSetAppFolderPathsDone = useAppSelector((state) => state.app.isSetAppFolderPathsDone);
  const appFolderPaths = useAppSelector((state) => state.app.appFolderPaths);
  const isAnyPathEmpty = !areGameFoldersConfigured(appFolderPaths);
  const appStateCurrentGame = useAppSelector((state) => state.app.currentGame);
  const requestFolderPathsForGame = useAppSelector((state) => state.app.requestFolderPathsForGame);
  const requestedGameFolderPaths = useAppSelector((state) => state.app.requestedGameFolderPaths);
  // Another game's folders are its own. Once it is the current one, appFolderPaths holds them.
  const shownPaths =
    requestFolderPathsForGame && requestFolderPathsForGame !== appStateCurrentGame
      ? requestedGameFolderPaths
      : appFolderPaths;
  const isEpic = isEpicGame(shownPaths ?? {});

  const currentGame = requestFolderPathsForGame ? requestFolderPathsForGame : appStateCurrentGame;

  const localized: Record<string, string> = useContext(localizationContext);

  console.log("requestFolderPathsForGame:", requestFolderPathsForGame);

  const currentLanguage = useAppSelector((state) => state.app.currentLanguage);
  // Linux has no Windows Registry: the folders are searched for in the Steam libraries.
  const isLinux = navigator.userAgent.includes("Linux");
  const introText = (linuxKey: string, keys: Record<SupportedGames, string>) =>
    isLinux
      ? rendererTranslator(currentLanguage)(linuxKey, { game: gameToGameName[currentGame] })
      : localized[keys[currentGame]];

  return (
    <>
      {(isOpen || (isSetAppFolderPathsDone && isAnyPathEmpty) || requestFolderPathsForGame) && (
        <Modal
          dismissible
          onClose={() => {
            dispatch(requestGameFolderPaths(undefined));
            setIsOpen(false);
          }}
          show={true}
          size="2xl"
          position="center"
          explicitClasses={["max-w-7xl!"]}
        >
          <Modal.Header>{localized.configureFolderLocations}</Modal.Header>
          <Modal.Body>
            <div className="flex flex-col gap-y-8 gap-x-4 z-10 leading-relaxed dark:text-gray-300 relative font-normal items-center">
              <div>
                {((isAnyPathEmpty || requestFolderPathsForGame) && (
                  <p className="m-auto text-center">
                    {introText("setFolderPathsManuallyLinux", supportedGameToSetFolderPathsManuallyLocalization)}
                  </p>
                )) || (
                  <p className="m-auto text-center">
                    {introText(
                      "setFolderPathsManuallyOptionallyLinux",
                      supportedGameToSetFolderPathsManuallyOptionallyLocalization,
                    )}
                  </p>
                )}
              </div>
              <div className="border w-full border-gray-600"></div>
              <div>
                <p className="m-auto text-center">
                  {localized[supportedGameToMainGameFolderLocalization[currentGame]]}
                </p>
                <div className="flex gap-x-4 items-center w-full mt-4">
                  <span className="whitespace-nowrap">
                    {localized[supportedGameToGameFolderLocalization[currentGame]]}
                  </span>
                  <span className="w-full">
                    <input
                      type="text"
                      disabled
                      value={shownPaths?.gamePath ?? ""}
                      className="cursor-not-allowed bg-gray-50 border border-gray-300 text-gray-900 text-sm rounded-lg focus:ring-blue-500 focus:border-blue-500 block w-full p-2.5 dark:bg-gray-700 dark:border-gray-600 dark:placeholder-gray-400 dark:text-white dark:focus:ring-blue-500 dark:focus:border-blue-500"
                    ></input>
                  </span>
                  <button
                    className="inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-64"
                    onClick={() => {
                      onSelectWarhammer3Folder(requestFolderPathsForGame);
                    }}
                  >
                    <span className="uppercase">{localized[supportedGameToSelectFolderLocalization[currentGame]]}</span>
                  </button>
                </div>
                {shownPaths?.gamePath && (
                  <p className="mt-2 text-center text-sm text-gray-400">
                    {localized.gameStore}: {isEpic ? "Epic Games Store" : "Steam"}
                  </p>
                )}
              </div>
              <div className="border w-full border-gray-600"></div>
              {isEpic ? (
                <p className="m-auto max-w-[90%] text-center">{localized.epicNoContentFolder}</p>
              ) : (
                <div className="max-w-[90%]">
                  <p className="m-auto max-w-[95%] text-center">
                    {localized[supportedGameToContentFolderLocalization[currentGame]]}
                  </p>
                  <div className="flex gap-x-4 items-center w-full mt-4">
                    <span className="whitespace-nowrap">{localized.contentFolder}</span>
                    <span className="w-full">
                      <input
                        type="text"
                        disabled
                        value={shownPaths?.contentFolder ?? ""}
                        className="cursor-not-allowed bg-gray-50 border border-gray-300 text-gray-900 text-sm rounded-lg focus:ring-blue-500 focus:border-blue-500 block w-full p-2.5 dark:bg-gray-700 dark:border-gray-600 dark:placeholder-gray-400 dark:text-white dark:focus:ring-blue-500 dark:focus:border-blue-500"
                      ></input>
                    </span>
                    <button
                      className="inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-64"
                      onClick={() => {
                        onSelectContentFolder(requestFolderPathsForGame);
                      }}
                    >
                      <span className="uppercase">{localized.selectContentFolder}</span>
                    </button>
                  </div>
                </div>
              )}
            </div>
          </Modal.Body>
        </Modal>
      )}
    </>
  );
});
export default GamePathsSetup;
