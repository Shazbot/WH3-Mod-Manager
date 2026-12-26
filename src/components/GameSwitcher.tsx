import React, { memo, useContext, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useAppDispatch, useAppSelector } from "../hooks";
import { addToast } from "../appSlice";
import localizationContext from "../localizationContext";
import { supportedGames, gameToGameName, SupportedGames } from "../supportedGames";
import { selectConfigSavePayload } from "../config/configSavePayload";
import store from "../store";

const gameIcon = (game: SupportedGames): string => require(`../assets/game_icons/${game}.png`);

const POPOVER_WIDTH = 592;
const VIEWPORT_MARGIN = 8;
const TITLE_BAR_HEIGHT = 28;
const MENU_WIDTH = 224;
const MENU_HEIGHT = 80;
const SHORTCUT_TOAST_DURATION = 10000;

/** Right-aligned under the button, kept inside the window and below the title bar. */
const popoverPosition = (button: HTMLElement) => {
  const rect = button.getBoundingClientRect();
  const width = Math.min(POPOVER_WIDTH, window.innerWidth - 2 * VIEWPORT_MARGIN);
  const left = Math.max(VIEWPORT_MARGIN, Math.min(rect.right - width, window.innerWidth - width - VIEWPORT_MARGIN));
  const top = Math.max(TITLE_BAR_HEIGHT + VIEWPORT_MARGIN, rect.bottom + 6);
  return { left, top, width, maxHeight: window.innerHeight - top - VIEWPORT_MARGIN };
};

/** Below the shortcut button, or above it near the bottom edge. Fixed, so the popover does not clip it. */
const menuPosition = (button: HTMLElement) => {
  const rect = button.getBoundingClientRect();
  const left = Math.max(VIEWPORT_MARGIN, Math.min(rect.left, window.innerWidth - MENU_WIDTH - VIEWPORT_MARGIN));
  const below = rect.bottom + 4;
  const top = below + MENU_HEIGHT > window.innerHeight - VIEWPORT_MARGIN ? rect.top - MENU_HEIGHT - 4 : below;
  return { left, top, width: MENU_WIDTH };
};

const GameSwitcher = memo(() => {
  const dispatch = useAppDispatch();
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
  const [menu, setMenu] = useState<(ReturnType<typeof menuPosition> & { game: SupportedGames }) | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const menuButtonRef = useRef<HTMLButtonElement | null>(null);
  const isOpen = position !== null;

  // The popover is outside the sidebar's panel, so a tab switch would leave it on screen.
  if (shownTab !== currentTab) {
    setShownTab(currentTab);
    setPosition(null);
    setMenu(null);
  }

  const openGame = menu?.game;
  useEffect(() => {
    menuRef.current?.querySelector("button")?.focus();
  }, [openGame]);

  useEffect(() => {
    if (!isOpen) return;
    popoverRef.current?.querySelector<HTMLButtonElement>('[aria-pressed="true"]')?.focus();

    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as Node;
      if (menuRef.current?.contains(target)) return;
      // The shortcut button toggles its menu itself.
      if (!menuButtonRef.current?.contains(target)) setMenu(null);
      if (popoverRef.current?.contains(target) || buttonRef.current?.contains(target)) return;
      setPosition(null);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      // The shortcut menu goes first.
      if (menuRef.current) {
        setMenu(null);
        menuButtonRef.current?.focus();
        return;
      }
      setPosition(null);
      buttonRef.current?.focus();
    };
    const reposition = () => {
      setMenu(null);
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
    setMenu(null);
    buttonRef.current?.focus();
  };

  const toggle = () => {
    setMenu(null);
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

  const toggleMenu = (game: SupportedGames, button: HTMLButtonElement) => {
    menuButtonRef.current = button;
    setMenu(menu?.game === game ? null : { game, ...menuPosition(button) });
  };

  const createShortcut = (game: SupportedGames, location: ShortcutLocation) => {
    setMenu(null);
    menuButtonRef.current?.focus();
    const toast = (type: ToastType, messages: string[]) =>
      dispatch(addToast({ type, messages, startTime: Date.now(), duration: SHORTCUT_TOAST_DURATION }));
    window.api?.createGameShortcut(game, location).then(
      (path) => {
        const messages = [`${localized.shortcutCreated || "Shortcut created:"} ${path}`];
        if (!isLinux) {
          messages.push(
            localized.shortcutPinHint ||
              "To pin it to the taskbar, right-click the shortcut and choose Pin to taskbar.",
          );
        }
        toast("success", messages);
      },
      (error) => toast("warning", [`${localized.shortcutFailed || "Could not create the shortcut:"} ${String(error)}`]),
    );
  };

  const onMenuKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Tab") {
      // Tabbing on continues from the shortcut button.
      setMenu(null);
      menuButtonRef.current?.focus();
      return;
    }
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const items = Array.from(event.currentTarget.querySelectorAll("button"));
    const step = event.key === "ArrowDown" ? 1 : -1;
    items[(items.indexOf(document.activeElement as HTMLButtonElement) + step + items.length) % items.length].focus();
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
  const isLinux = navigator.userAgent.includes("Linux");
  const shortcutTitle = localized.createShortcut || "Create shortcut";
  const locations: [ShortcutLocation, string][] = [
    ["desktop", localized.addShortcutToDesktop || "Add to desktop"],
    [
      "menu",
      isLinux
        ? localized.addShortcutToApplicationsMenu || "Add to applications menu"
        : localized.addShortcutToStartMenu || "Add to Start menu",
    ],
  ];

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
                <div key={game} className="group relative flex min-w-0">
                  <button
                    type="button"
                    aria-pressed={game === currentGame}
                    className={
                      "flex w-full min-w-0 flex-col items-center gap-2 rounded-lg border-2 px-1.5 pb-2.5 pt-3 text-[13px] font-medium leading-tight focus:outline-hidden focus-visible:ring-2 focus-visible:ring-blue-300 " +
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
                  <button
                    type="button"
                    className={
                      "absolute right-1 top-1 rounded-md border border-gray-500 bg-gray-800 p-1 text-slate-200 hover:border-slate-300 hover:text-white focus:outline-hidden focus-visible:ring-2 focus-visible:ring-blue-300 group-focus-within:opacity-100 group-hover:opacity-100 " +
                      (menu?.game === game ? "opacity-100" : "opacity-0")
                    }
                    aria-label={`${shortcutTitle}: ${name(game)}`}
                    title={shortcutTitle}
                    aria-haspopup="menu"
                    aria-expanded={menu?.game === game}
                    onClick={(event) => toggleMenu(game, event.currentTarget)}
                  >
                    <svg
                      width="14"
                      height="14"
                      viewBox="0 0 14 14"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="1.5"
                      aria-hidden
                    >
                      <path d="M6 3H3v8h8V8M8 2h4v4M12 2L7 7" />
                    </svg>
                  </button>
                </div>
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
      {position &&
        menu &&
        createPortal(
          <div
            ref={menuRef}
            role="menu"
            aria-label={`${shortcutTitle}: ${name(menu.game)}`}
            className="fixed z-46 rounded-lg border border-gray-600 bg-gray-700 py-1 text-sm text-slate-100 shadow-2xl"
            style={{ left: menu.left, top: menu.top, width: menu.width }}
            onKeyDown={onMenuKeyDown}
          >
            {locations.map(([location, label]) => (
              <button
                key={location}
                type="button"
                role="menuitem"
                className="block w-full px-4 py-2 text-left hover:bg-gray-600 focus:bg-gray-600 focus:outline-hidden"
                onClick={() => createShortcut(menu.game, location)}
              >
                {label}
              </button>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
});

export default GameSwitcher;
