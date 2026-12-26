import React, { memo, useContext, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useAppSelector } from "../hooks";
import localizationContext from "../localizationContext";
import { supportedGames, gameToGameName, SupportedGames } from "../supportedGames";
import { selectConfigSavePayload } from "../config/configSavePayload";
import store from "../store";

const gameIcon = (game: SupportedGames): string => require(`../assets/game_icons/${game}.png`);

const POPOVER_WIDTH = 592;
const VIEWPORT_MARGIN = 8;
const TITLE_BAR_HEIGHT = 28;

/** Right-aligned under the button, kept inside the window and below the title bar. */
const popoverPosition = (button: HTMLElement) => {
  const rect = button.getBoundingClientRect();
  const width = Math.min(POPOVER_WIDTH, window.innerWidth - 2 * VIEWPORT_MARGIN);
  const left = Math.max(VIEWPORT_MARGIN, Math.min(rect.right - width, window.innerWidth - width - VIEWPORT_MARGIN));
  const top = Math.max(TITLE_BAR_HEIGHT + VIEWPORT_MARGIN, rect.bottom + 6);
  return { left, top, width, maxHeight: window.innerHeight - top - VIEWPORT_MARGIN };
};

const GameSwitcher = memo(() => {
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const currentTab = useAppSelector((state) => state.app.currentTab);
  const localized: Record<string, string> = useContext(localizationContext);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const popoverRef = useRef<HTMLDivElement>(null);
  // Open while there is a position.
  const [position, setPosition] = useState<ReturnType<typeof popoverPosition> | null>(null);
  // The last answer is kept, so reopening shows it while the games are looked up again.
  const [installed, setInstalled] = useState<SupportedGames[] | null>(null);
  const [hasLookupFailed, setHasLookupFailed] = useState(false);
  const [shownTab, setShownTab] = useState(currentTab);
  const isOpen = position !== null;

  // The popover is outside the sidebar's panel, so a tab switch would leave it on screen.
  if (shownTab !== currentTab) {
    setShownTab(currentTab);
    setPosition(null);
  }

  useEffect(() => {
    if (!isOpen) return;
    popoverRef.current?.querySelector<HTMLButtonElement>('[aria-pressed="true"]')?.focus();

    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (popoverRef.current?.contains(target) || buttonRef.current?.contains(target)) return;
      setPosition(null);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      setPosition(null);
      buttonRef.current?.focus();
    };
    const reposition = () => {
      if (buttonRef.current) setPosition(popoverPosition(buttonRef.current));
    };

    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    window.addEventListener("resize", reposition);
    document.addEventListener("scroll", reposition, true);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("resize", reposition);
      document.removeEventListener("scroll", reposition, true);
    };
  }, [isOpen]);

  const close = () => {
    setPosition(null);
    buttonRef.current?.focus();
  };

  const toggle = () => {
    if (isOpen || !buttonRef.current) {
      setPosition(null);
      return;
    }
    setPosition(popoverPosition(buttonRef.current));
    setHasLookupFailed(false);
    window.api?.getInstalledGames().then(setInstalled, (error) => {
      console.error("getInstalledGames failed", error);
      setHasLookupFailed(true);
    });
  };

  const switchTo = (game: SupportedGames) => {
    close();
    if (game === currentGame) return;
    // Without the game's folders the backend asks for them instead of switching.
    window.api?.requestGameChange(game, selectConfigSavePayload(store.getState().app));
  };

  // The popover is at the end of the body, so tabbing past either end goes back to the button.
  const onTab = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key !== "Tab") return;
    const buttons = event.currentTarget.querySelectorAll("button");
    if (document.activeElement !== buttons[event.shiftKey ? 0 : buttons.length - 1]) return;
    event.preventDefault();
    close();
  };

  const name = (game: SupportedGames) => localized[game] || gameToGameName[game];
  // With no answer at all, every game stays selectable: the backend asks for the folders it can't find.
  const found = installed ?? (hasLookupFailed ? supportedGames : []);
  const tiles = supportedGames.filter((game) => game === currentGame || found.includes(game));
  const missing = installed ? supportedGames.filter((game) => !tiles.includes(game)) : [];
  const title = localized.switchGame || "Switch game";

  return (
    <>
      <button
        ref={buttonRef}
        id="gameSwitcher"
        type="button"
        className="mb-3 flex h-10 w-0 min-w-full shrink-0 items-center gap-2 rounded-lg border border-gray-600 bg-gray-700 pl-1.5 pr-2.5 text-left text-sm text-slate-100 hover:border-slate-400 focus:outline-hidden focus-visible:ring-2 focus-visible:ring-blue-500"
        aria-haspopup="dialog"
        aria-expanded={isOpen}
        aria-label={`${title}: ${name(currentGame)}`}
        onClick={toggle}
      >
        <img className="h-7 w-7 shrink-0 object-contain" src={gameIcon(currentGame)} alt="" />
        <span className="flex-1 truncate">{name(currentGame)}</span>
        <svg width="14" height="14" viewBox="0 0 14 14" fill="none" stroke="currentColor" strokeWidth="2" aria-hidden>
          <path d="M2 5l5 5 5-5" />
        </svg>
      </button>
      {position &&
        createPortal(
          <div
            ref={popoverRef}
            role="dialog"
            aria-label={title}
            className="fixed z-45 overflow-y-auto rounded-xl border border-gray-600 bg-gray-800 p-3.5 text-slate-100 shadow-2xl scrollbar scrollbar-track-gray-700 scrollbar-thumb-blue-700"
            style={position}
            onKeyDown={onTab}
          >
            <h2 className="mb-2.5 text-sm font-semibold text-slate-300">{title}</h2>
            <div className="grid grid-cols-5 gap-2">
              {tiles.map((game) => (
                <button
                  key={game}
                  type="button"
                  aria-pressed={game === currentGame}
                  className={
                    "flex min-w-0 flex-col items-center gap-2 rounded-lg border-2 px-1.5 pb-2.5 pt-3 text-[13px] font-medium leading-tight focus:outline-hidden focus-visible:ring-2 focus-visible:ring-blue-300 " +
                    (game === currentGame
                      ? "border-blue-500 bg-[#1e3a5f]"
                      : "border-transparent bg-gray-700 hover:bg-gray-600")
                  }
                  onClick={() => switchTo(game)}
                >
                  <img
                    className="aspect-square w-18 max-w-full rounded-md object-contain"
                    src={gameIcon(game)}
                    alt=""
                  />
                  <span className="flex min-h-8 items-center text-center">{name(game)}</span>
                </button>
              ))}
            </div>
            <div role="status" className="text-sm text-gray-400">
              {!installed && (
                <p className="mt-3">
                  {hasLookupFailed
                    ? localized.gameLookupFailed || "Could not check which games are installed."
                    : localized.lookingForGames || "Looking for games..."}
                </p>
              )}
            </div>
            {missing.length > 0 && (
              <div className="mt-3.5 border-t border-gray-700 pt-3">
                <h2 className="mb-2.5 text-sm font-semibold text-slate-300">
                  {localized.gamesNotFound || "Not found: click to locate"}
                </h2>
                <div className="flex flex-wrap gap-1.5">
                  {missing.map((game) => (
                    <button
                      key={game}
                      type="button"
                      className="flex items-center gap-2 rounded-md border border-dashed border-gray-600 py-1 pl-1.5 pr-2.5 text-[13px] text-gray-400 hover:border-slate-400 hover:text-white focus:outline-hidden focus-visible:ring-2 focus-visible:ring-blue-500"
                      onClick={() => switchTo(game)}
                    >
                      <img className="h-6 w-6 object-contain opacity-60 grayscale" src={gameIcon(game)} alt="" />
                      {name(game)}
                    </button>
                  ))}
                </div>
              </div>
            )}
          </div>,
          document.body,
        )}
    </>
  );
});

export default GameSwitcher;
