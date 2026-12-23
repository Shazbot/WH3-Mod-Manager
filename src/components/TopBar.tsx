import React, { memo } from "react";
import { VscChromeClose, VscChromeMaximize, VscChromeMinimize } from "react-icons/vsc";
import { useAppSelector } from "../hooks";
import appPackage from "../../package.json";
import { gameToGameName } from "../supportedGames";
import { getEnabledMods } from "../modsHelpers";

import { rendererTranslator } from "../rendererLocalization";

const managerNameAndVersion = `WH3 Mod Manager v${appPackage.version}`;

const TopBarFrame = memo(({ title }: { title: string }) => {
  const controls = window.whmmWindowControls;
  return (
    <>
      {/* Electron drags the strip with CSS (`electron-title-drag`). Tauri drags through `data-tauri-drag-region` only:
          WebView2 takes a CSS drag area for the window caption, which would cover the buttons and their hover. */}
      <div
        id="top-bar"
        draggable="true"
        className={`h-[28px] bg-gray-700 w-full fixed top-0 flex items-center z-1000${controls ? "" : " electron-title-drag"}`}
      >
        {controls ? (
          <div className="flex min-w-0 flex-1 items-center self-stretch" data-tauri-drag-region>
            <img className="pointer-events-none ml-1 h-[24px]" src={require("../assets/modmanager.ico")} />
            <span className="pointer-events-none ml-1 truncate font-light text-sm text-slate-100">{title}</span>
          </div>
        ) : (
          <>
            <img className="ml-1 h-[24px]" src={require("../assets/modmanager.ico")} />
            <span className="ml-1 font-light text-sm text-slate-100">{title}</span>
          </>
        )}
        {controls && (
          <div className="flex h-full shrink-0 text-gray-400">
            <button
              type="button"
              aria-label="Minimize"
              onClick={controls.minimize}
              className="grid w-11 place-items-center hover:bg-gray-600"
            >
              <VscChromeMinimize />
            </button>
            <button
              type="button"
              aria-label="Maximize or restore"
              onClick={controls.toggleMaximize}
              className="grid w-11 place-items-center hover:bg-gray-600"
            >
              <VscChromeMaximize />
            </button>
            <button
              type="button"
              aria-label="Close"
              onClick={controls.close}
              className="grid w-11 place-items-center hover:bg-red-600 hover:text-white"
            >
              <VscChromeClose />
            </button>
          </div>
        )}
      </div>
      <div id="top-bar" className={`h-[28px] w-full${controls ? "" : " electron-title-drag"}`}></div>
    </>
  );
});

const TopBarMain = memo(() => {
  const mods = useAppSelector((state) => state.app.currentPreset.mods);
  const alwaysEnabledModNames = useAppSelector((state) => state.app.alwaysEnabledModNames);
  const canDisableAlwaysEnabledMods = useAppSelector((state) => state.app.canDisableAlwaysEnabledMods);
  const hiddenModNames = useAppSelector((state) => state.app.hiddenModNames);
  const startArgs = useAppSelector((state) => state.app.startArgs);
  const isAdmin = useAppSelector((state) => state.app.isAdmin);
  const currentGame = useAppSelector((state) => state.app.currentGame);

  const currentLanguage = useAppSelector((state) => state.app.currentLanguage);
  const translate = rendererTranslator(currentLanguage);

  const enabledMods = getEnabledMods(mods, alwaysEnabledModNames, canDisableAlwaysEnabledMods);
  const hiddenAndEnabledMods = enabledMods.filter((mod) => hiddenModNames.includes(mod.name));
  const isHardwareAccelerationDisabled = startArgs.some((arg) => arg == "-nogpu");

  const title =
    `${managerNameAndVersion}: ${translate("numModsEnabled", { count: enabledMods.length })}` +
    (hiddenAndEnabledMods.length > 0
      ? ` (${translate("numModsHidden", { count: hiddenAndEnabledMods.length })})`
      : "") +
    ` for ${gameToGameName[currentGame]}` +
    ((isHardwareAccelerationDisabled && " nogpu") || "") +
    ((isAdmin && " admin") || "");

  return <TopBarFrame title={title} />;
});

const TopBarViewer = memo(() => {
  const currentDBTableSelection = useAppSelector((state) => state.app.currentDBTableSelection);
  const packPath = currentDBTableSelection?.packPath;
  const title = packPath ? `${packPath.replace(/.*\/\//, "")}` : managerNameAndVersion;
  return <TopBarFrame title={title} />;
});

const TopBarSkills = memo(() => {
  return <TopBarFrame title={managerNameAndVersion} />;
});

const TopBar = memo(() => {
  const pathname = window.location.pathname;
  if (pathname.includes("/main_window")) return <TopBarMain />;
  if (pathname.includes("/viewer")) return <TopBarViewer />;
  return <TopBarSkills />;
});

export default TopBar;
