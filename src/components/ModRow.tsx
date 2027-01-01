import { faCamera, faEraser } from "@fortawesome/free-solid-svg-icons";
import { FontAwesomeIcon } from "@fortawesome/react-fontawesome";
import React, { CSSProperties, memo, useContext, useMemo } from "react";
import { Tooltip } from "flowbite-react";
import classNames from "classnames";
import { formatDistance } from "date-fns";
import { isSubbedTimeSort, SortingType } from "../utility/modRowSorting";
import localizationContext from "../localizationContext";
import { Icons } from "./icons";
import CustomModFolderIcon from "./CustomModFolderIcon";
import PortalTooltip from "./SidebarTooltip";
import { BsArrowDownUp } from "react-icons/bs";
import { GoX } from "react-icons/go";
import { ModListLayout } from "../utility/frontend/modListLayout";
import { getModLastChanged, type ModFilterMatcher } from "../modSortingHelpers";
import HighlightedText from "./HighlightedText";
import { useMinuteClock } from "./useMinuteClock";

const FontAwesomeIconMemo = memo(FontAwesomeIcon);

type ModRowProps = {
  mod: Mod;
  loadOrderIndex: number;
  onRowHoverStart: (e: React.MouseEvent<HTMLDivElement, MouseEvent>) => void;
  onRowHoverEnd: (e: React.MouseEvent<HTMLDivElement, MouseEvent>) => void;
  onSetLoadOrderMode: (mod: Mod) => void;
  onSelectLoadOrderPosition: (position: number) => void;
  onModToggled: (mod: Mod) => void;
  onModOpenInViewer: (mod: Mod) => void;
  onModRightClick: (e: React.MouseEvent<HTMLDivElement, MouseEvent>, mod: Mod) => void;
  onCustomizeModClicked: (e: React.MouseEvent<HTMLOrSVGElement, MouseEvent>, mod: Mod) => void;
  onCustomizeModRightClick: (e: React.MouseEvent<HTMLOrSVGElement, MouseEvent>, mod: Mod) => void;
  onFlowOptionsClicked: (e: React.MouseEvent<HTMLOrSVGElement, MouseEvent>, mod: Mod) => void;
  onRemoveModOrder: (mod: Mod) => void;
  isAlwaysEnabled: boolean;
  areThumbnailsEnabled: boolean;
  isAuthorEnabled: boolean;
  /** Whether the row shows the Last Subscribed column, which then no longer takes over the Last Updated column. */
  hasSubbedTimeColumn: boolean;
  ghostClass: string;
  thumbnailSrc: string;
  decodedHumanName: string;
  decodedAuthor: string;
  highlightMatcher?: ModFilterMatcher;
  customFolderPath?: string;
  hasDbCustomization: boolean;
  hasFlowCustomization: boolean;
  hasPackDataOverwrite: boolean;
  sortingType: SortingType;
  /** Whether this list lets the user pick a new load order position for the row. */
  canReorder: boolean;
  /** False where the row's position in the list says nothing about the order the game will load in. */
  showPositionIndex: boolean;
  layout: ModListLayout;
  /** The compact layout only shows the configuration column on the enabled-mods pane. */
  showConfigColumn: boolean;
  /**
   * Set on the compact enabled pane when a single click must not disable a mod: its cells stop being labels
   * for the checkbox, and the row gets a remove button and a double-click instead.
   */
  isSingleClickDisablePrevented?: boolean;
  canDisableAlwaysEnabledMods?: boolean;
  isLast: boolean;
  rowIndex: number;
  /** Suffix for DOM ids when a category view renders the same mod more than once. */
  domIdSuffix?: string;
  activeLoadOrderPosition: number;
  isLoadOrderPlacementMode: boolean;
  isLoadOrderPlacementSource: boolean;
  /** The row's context menu is open. */
  isContextMenuTarget: boolean;
  isRecentlyReordered: boolean;
  style: CSSProperties;
  gridClass: string;
};

const formatLastChanged = (lastChanged: number, now: number) => {
  try {
    return formatDistance(lastChanged, now).replace("about ", "~") + " ago";
  } catch (e) {
    console.error(e);
  }
  return "";
};

type PackNameProps = Pick<ModRowProps, "mod" | "customFolderPath" | "highlightMatcher">;

/**
 * The pack name plus the badges that qualify it. Shared because the compact layout stacks this under the
 * human name instead of giving it a column of its own.
 */
const PackName = ({ mod, customFolderPath, highlightMatcher }: PackNameProps) => {
  const localization: Record<string, string> = useContext(localizationContext);

  return (
    <span
      className={classNames("break-all", "flex", "items-center", {
        ["text-orange-500"]: mod.isInData && !mod.isSymbolicLink,
        ["text-blue-400"]: mod.isSymbolicLink,
        ["text-amber-400"]: mod.isInModding,
      })}
    >
      {mod.isDeleted && (
        <PortalTooltip
          placement="bottom"
          content="Failed fetching steam workshop page, mod was deleted from the workshop or is hidden."
        >
          <span className="text-red-800">
            <FontAwesomeIconMemo fill="red" icon={faEraser} />
          </span>
        </PortalTooltip>
      )}
      {mod.isMovie && (
        <PortalTooltip
          placement="bottom"
          content={
            <>
              <p>{localization.movieModOne}</p>
              <p>{localization.movieModTwo}</p>
              {mod.isInData && <p>{localization.movieModThree}</p>}
            </>
          }
        >
          <span className="text-red-800">
            <FontAwesomeIconMemo fill="red" icon={faCamera} />
          </span>
        </PortalTooltip>
      )}
      <HighlightedText text={mod.name.replace(".pack", "")} matcher={highlightMatcher} />
      <CustomModFolderIcon folderPath={customFolderPath} />
    </span>
  );
};

type ConfigIconsProps = Pick<
  ModRowProps,
  | "mod"
  | "hasDbCustomization"
  | "hasFlowCustomization"
  | "hasPackDataOverwrite"
  | "onCustomizeModClicked"
  | "onCustomizeModRightClick"
  | "onFlowOptionsClicked"
>;

const ConfigIcons = ({
  mod,
  hasDbCustomization,
  hasFlowCustomization,
  hasPackDataOverwrite,
  onCustomizeModClicked,
  onCustomizeModRightClick,
  onFlowOptionsClicked,
}: ConfigIconsProps) => (
  <>
    {hasDbCustomization && (
      <Icons.Gear
        onClick={(e) => {
          onCustomizeModClicked(e, mod);
        }}
        onContextMenu={(e) => onCustomizeModRightClick(e, mod)}
        className="bigger-gear-icon cursor-pointer transition-all duration-200 hover:opacity-70 hover:scale-110"
        color={(hasPackDataOverwrite && "#1c64f2") || "white"}
      />
    )}
    {hasFlowCustomization && (
      <Icons.SettingsKnobs
        onClick={(e) => {
          onFlowOptionsClicked(e, mod);
        }}
        className="bigger-gear-icon cursor-pointer transition-all duration-200 hover:opacity-70 hover:scale-110"
        color={(hasPackDataOverwrite && "#1c64f2") || "white"}
      />
    )}
  </>
);

const ModRow = ({
  loadOrderIndex,
  mod,
  style,
  onRowHoverStart,
  onRowHoverEnd,
  onSetLoadOrderMode,
  onSelectLoadOrderPosition,
  onModToggled,
  onModOpenInViewer,
  onModRightClick,
  onRemoveModOrder,
  isAlwaysEnabled,
  areThumbnailsEnabled,
  isAuthorEnabled,
  hasSubbedTimeColumn,
  ghostClass,
  thumbnailSrc,
  decodedHumanName,
  decodedAuthor,
  highlightMatcher,
  customFolderPath,
  hasDbCustomization,
  hasFlowCustomization,
  hasPackDataOverwrite,
  isLast,
  rowIndex,
  domIdSuffix,
  activeLoadOrderPosition,
  isLoadOrderPlacementMode,
  isLoadOrderPlacementSource,
  isContextMenuTarget,
  isRecentlyReordered,
  sortingType,
  canReorder,
  showPositionIndex,
  layout,
  showConfigColumn,
  isSingleClickDisablePrevented,
  canDisableAlwaysEnabledMods,
  onCustomizeModClicked,
  onCustomizeModRightClick,
  onFlowOptionsClicked,
  gridClass,
  ref,
}: ModRowProps & { ref?: React.Ref<HTMLDivElement> }) => {
  const localization: Record<string, string> = useContext(localizationContext);

  const now = useMinuteClock();
  const isShowingSubbedTime = hasSubbedTimeColumn || isSubbedTimeSort(sortingType);
  const subbedTimeValue = useMemo(
    () =>
      (isShowingSubbedTime &&
        mod.subbedTime != null &&
        mod.subbedTime != -1 &&
        formatLastChanged(mod.subbedTime, now)) ||
      "",
    [isShowingSubbedTime, mod.subbedTime, now],
  );
  const modLastChanged = getModLastChanged(mod);
  const timeColumnValue = useMemo(
    () =>
      (!hasSubbedTimeColumn && isSubbedTimeSort(sortingType) && subbedTimeValue) ||
      (modLastChanged && formatLastChanged(modLastChanged, now)) ||
      "",
    [hasSubbedTimeColumn, sortingType, subbedTimeValue, modLastChanged, now],
  );

  const isCompact = layout === "compact";
  const rowId = domIdSuffix ? `${mod.name}-${domIdSuffix}` : mod.name;
  const checkboxIdSuffix = domIdSuffix ? `-${domIdSuffix}` : "";
  // The checkbox ID is based on a stable fallback rather than assuming every row has a Workshop ID;
  // grouped category views add a suffix because they can render the same mod more than once.
  const checkboxIdentity = mod.workshopId || mod.path || mod.name;
  const checkboxId = `mod-enabled-${encodeURIComponent(checkboxIdentity)}${checkboxIdSuffix}`;

  /*
   * A data mod with no workshop counterpart has neither a title nor an author, so the pack name is the
   * only thing identifying it. Rather than leave it small under a blank line, it takes over the primary
   * line. Keyed on the missing metadata rather than on isInData, so any mod with a blank title reads the
   * same way.
   */
  const hasHumanName = decodedHumanName.trim() !== "";
  const hasAuthor = isAuthorEnabled && decodedAuthor.trim() !== "";

  // A pinned load order is worth showing wherever the mod appears, since it survives being disabled and
  // is honoured again on re-enable. The derived index is only meaningful in a list whose order is the
  // one the game will use, so the dual layout's disabled pane leaves the cell blank instead.
  const loadOrderNumber =
    (mod.loadOrder != undefined && <span className="text-blue-500 font-bold">{mod.loadOrder + 1}</span>) ||
    (showPositionIndex && <span>{loadOrderIndex + 1}</span>) ||
    null;

  /** A compact cell's content, which toggles the mod on click unless single-click disabling is prevented. */
  const toggleTarget = (className: string | undefined, children: React.ReactNode) =>
    isSingleClickDisablePrevented ? (
      // A span like the label it stands in for: a div would pick up the row's cell padding a second time.
      <span className={classNames("cursor-default", className)}>{children}</span>
    ) : (
      <label className={classNames("cursor-pointer", className)} htmlFor={checkboxId}>
        {children}
      </label>
    );

  const reorderButton = (
    <button
      type="button"
      className={`${isLoadOrderPlacementSource ? "" : "hidden"} absolute left-0 self-center cursor-pointer first:p-0 z-10`}
      id={`load-order-icon-${rowId}`}
      title={localization.setLoadOrderMode || "Set load order"}
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onSetLoadOrderMode(mod);
      }}
    >
      <BsArrowDownUp />
    </button>
  );

  const placementGhost = (position: number) => (
    <button
      type="button"
      id={`enabled-mod-placeholder-${position}`}
      aria-label={`${localization.selectNewLoadOrderPosition || "Select new load order / position"} ${position + 1}`}
      className={
        `drop-ghost h-10 cursor-pointer transition-colors hover:bg-blue-700/40 hover:opacity-100 ${ghostClass} ` +
        (activeLoadOrderPosition === position ? "bg-blue-700/40" : "opacity-70")
      }
      onClick={() => onSelectLoadOrderPosition(position)}
    ></button>
  );

  return (
    <div
      className={`relative grid row-div-paddings ${isCompact ? "row-div-paddings-compact" : ""} ${
        isSingleClickDisablePrevented ? "group" : ""
      } ${isLoadOrderPlacementMode ? "" : "row-hover-highlight"} ${gridClass} ${
        isLoadOrderPlacementSource || isContextMenuTarget ? "row-bg-color-manually" : ""
      } ${isRecentlyReordered ? "recently-reordered-row" : ""}`}
      key={mod.name}
      onMouseEnter={(e) => onRowHoverStart(e)}
      onMouseLeave={(e) => onRowHoverEnd(e)}
      onClickCapture={(event) => {
        if (!event.ctrlKey || event.button !== 0) return;

        // Controls inside a row keep their own Ctrl-click behaviour. The rest of the row opens the
        // viewer before a label can activate its checkbox.
        if (event.target instanceof Element && event.target.closest("button, input, .bigger-gear-icon")) return;

        event.preventDefault();
        event.stopPropagation();
        onModOpenInViewer(mod);
      }}
      onMouseDown={(event) => {
        // Keeps the second press of a double-click from selecting the row's text.
        if (isSingleClickDisablePrevented && event.detail > 1) event.preventDefault();
      }}
      onDoubleClick={(event) => {
        if (!isSingleClickDisablePrevented || isLoadOrderPlacementMode || event.ctrlKey) return;
        if (event.target instanceof Element && event.target.closest("button, input, .bigger-gear-icon")) return;
        onModToggled(mod);
      }}
      id={rowId}
      data-load-order={mod.loadOrder}
      style={style}
      ref={ref}
    >
      {isLoadOrderPlacementMode && placementGhost(rowIndex)}

      {(isCompact && (
        <>
          {/*
           * The compact layout has no enabled column, so the checkbox stays in the DOM purely as the
           * target every cell's <label htmlFor> points at - that is what makes clicking a row move the
           * mod between the two lists. Where single-click disabling is prevented the cells are plain
           * spans, and the checkbox remains for the keyboard.
           */}
          <div
            id={`load-order-row-anchor-${rowId}`}
            className="relative flex justify-center items-center"
            onContextMenu={(event) => {
              event.preventDefault();
              onRemoveModOrder(mod);
            }}
          >
            {loadOrderNumber}
            {canReorder && reorderButton}
            <input
              className="sr-only"
              type="checkbox"
              name={checkboxIdentity}
              id={checkboxId}
              checked={mod.isEnabled}
              disabled={isLoadOrderPlacementMode}
              onChange={() => onModToggled(mod)}
            ></input>
          </div>

          {areThumbnailsEnabled && (
            <div onContextMenu={(e) => onModRightClick(e, mod)} className="flex place-items-center">
              {toggleTarget(
                undefined,
                <img className="mod-row-thumb aspect-square" src={thumbnailSrc} decoding="async"></img>,
              )}
            </div>
          )}

          <div className="flex flex-col justify-center min-w-0" onContextMenu={(e) => onModRightClick(e, mod)}>
            {toggleTarget(
              "min-w-0",
              <>
                {(hasHumanName && (
                  <span
                    className={classNames("block", "truncate", "mod-row-title", {
                      ["text-violet-400"]: isAlwaysEnabled,
                    })}
                    title={decodedHumanName}
                  >
                    <HighlightedText text={decodedHumanName} matcher={highlightMatcher} />
                  </span>
                )) || (
                  // PackName colours itself by source, and those colours were picked for a small
                  // secondary line. Promoted to the primary line the data-mod orange glares, so the line
                  // is knocked back - dimming here rather than in PackName keeps the wide layout as it is.
                  <span className="block truncate mod-row-title opacity-80" title={mod.name}>
                    <PackName mod={mod} customFolderPath={customFolderPath} highlightMatcher={highlightMatcher} />
                  </span>
                )}
                {hasAuthor && (
                  <span className="block truncate mod-row-meta opacity-75" title={decodedAuthor}>
                    <HighlightedText text={decodedAuthor} matcher={highlightMatcher} />
                  </span>
                )}
                {hasHumanName && (
                  <span className="block truncate mod-row-meta opacity-90" title={mod.name}>
                    <PackName mod={mod} customFolderPath={customFolderPath} highlightMatcher={highlightMatcher} />
                  </span>
                )}
              </>,
            )}
          </div>

          <div className="flex place-items-center" onContextMenu={(e) => onModRightClick(e, mod)}>
            {toggleTarget("mod-row-meta", timeColumnValue)}
          </div>

          {showConfigColumn && (
            <div className="flex place-items-center justify-center gap-2">
              <ConfigIcons
                {...{
                  mod,
                  hasDbCustomization,
                  hasFlowCustomization,
                  hasPackDataOverwrite,
                  onCustomizeModClicked,
                  onCustomizeModRightClick,
                  onFlowOptionsClicked,
                }}
              />
            </div>
          )}

          {isSingleClickDisablePrevented && (
            <div className="flex place-items-center justify-center">
              {/* A locked mod keeps the empty cell so the columns stay aligned. */}
              {!(isAlwaysEnabled && !canDisableAlwaysEnabledMods) && (
                <button
                  type="button"
                  className="cursor-pointer rounded p-1 opacity-40 transition-opacity group-hover:opacity-100 hover:bg-slate-700 focus-visible:opacity-100 focus-visible:outline-2 focus-visible:outline-blue-500 disabled:cursor-default disabled:opacity-20"
                  title={localization.disableMod || "Disable mod"}
                  aria-label={localization.disableMod || "Disable mod"}
                  disabled={isLoadOrderPlacementMode}
                  onClick={(event) => {
                    // The first click moves the next row under the pointer, so a double-click would take that mod too.
                    if (event.detail > 1) return;
                    onModToggled(mod);
                  }}
                >
                  <GoX size="1.25rem" aria-hidden />
                </button>
              )}
            </div>
          )}
        </>
      )) || (
        <>
          <div
            id={`load-order-row-anchor-${rowId}`}
            className="flex justify-center items-center"
            onContextMenu={(event) => {
              event.preventDefault();
              onRemoveModOrder(mod);
            }}
          >
            {loadOrderNumber}
          </div>
          <div className="relative grid">
            {(!canReorder && (
              <span className="make-tooltip-inline absolute self-center tooltip-width-20">
                <Tooltip
                  placement="right"
                  style="light"
                  content={
                    <span className="text-slate-200">
                      Mod order can only be changed in the Enabled Mods tab. List of tabs is located in the top-left of
                      the window. You can also use the Ctrl+2 shortcut.
                    </span>
                  }
                >
                  <div
                    className="hidden absolute left-0 self-center cursor-not-allowed first:p-0 z-10"
                    id={`load-order-icon-${mod.name}`}
                  >
                    <BsArrowDownUp opacity={0.5} />
                  </div>
                </Tooltip>
              </span>
            )) ||
              reorderButton}
            <form className={"grid place-items-center h-full " + (areThumbnailsEnabled ? "bigger-checkbox" : "")}>
              <input
                style={
                  (isAlwaysEnabled && {
                    color: "#6D28D9",
                  }) ||
                  {}
                }
                type="checkbox"
                name={checkboxIdentity}
                id={checkboxId}
                checked={mod.isEnabled}
                disabled={isLoadOrderPlacementMode}
                onChange={() => onModToggled(mod)}
              ></input>
            </form>
          </div>
          <div
            onContextMenu={(e) => onModRightClick(e, mod)}
            className={"flex place-items-center grid-area-autohide " + (areThumbnailsEnabled ? "" : "hidden")}
          >
            <label className="cursor-pointer" htmlFor={checkboxId}>
              {areThumbnailsEnabled && (
                <img className="max-w-24 aspect-square" src={thumbnailSrc} decoding="async"></img>
              )}
            </label>
          </div>
          <div className="flex place-items-center w-min-[0px]" onContextMenu={(e) => onModRightClick(e, mod)}>
            <label className="max-w-full inline-block wrap-break-word cursor-pointer" htmlFor={checkboxId}>
              <PackName mod={mod} customFolderPath={customFolderPath} highlightMatcher={highlightMatcher} />
            </label>
          </div>
          <div className="flex place-items-center" onContextMenu={(e) => onModRightClick(e, mod)}>
            <label className="cursor-pointer" htmlFor={checkboxId}>
              <HighlightedText text={decodedHumanName} matcher={highlightMatcher} />
            </label>
          </div>
          <div
            onContextMenu={(e) => onModRightClick(e, mod)}
            className={"flex place-items-center grid-area-autohide " + (isAuthorEnabled ? "" : "hidden")}
          >
            <label className="cursor-pointer" htmlFor={checkboxId}>
              <span className="break-all">
                <HighlightedText text={decodedAuthor} matcher={isAuthorEnabled ? highlightMatcher : undefined} />
              </span>
            </label>
          </div>
          <div className="flex place-items-center grid-area-autohide" onContextMenu={(e) => onModRightClick(e, mod)}>
            <label
              style={{ height: areThumbnailsEnabled ? "28px" : "24px" }}
              className="cursor-pointer"
              htmlFor={checkboxId}
            >
              {timeColumnValue}
            </label>
          </div>
          <div
            onContextMenu={(e) => onModRightClick(e, mod)}
            className={"flex place-items-center grid-area-autohide " + (hasSubbedTimeColumn ? "" : "hidden")}
          >
            <label className="cursor-pointer" htmlFor={checkboxId}>
              {subbedTimeValue}
            </label>
          </div>
          <div className="flex place-items-center justify-center gap-2">
            <ConfigIcons
              {...{
                mod,
                hasDbCustomization,
                hasFlowCustomization,
                hasPackDataOverwrite,
                onCustomizeModClicked,
                onCustomizeModRightClick,
                onFlowOptionsClicked,
              }}
            />
          </div>
        </>
      )}

      {isLast && isLoadOrderPlacementMode && placementGhost(rowIndex + 1)}
    </div>
  );
};
export default memo(ModRow);
