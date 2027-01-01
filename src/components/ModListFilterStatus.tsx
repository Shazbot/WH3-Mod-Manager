import React, { useContext } from "react";
import localizationContext from "../localizationContext";
import { rendererTranslator } from "../rendererLocalization";
import { ModFilterSummary } from "../utility/frontend/modListFilter";

type ModListFilterStripProps = {
  filter: string;
  /** Absent in load order placement, where the filter is paused. */
  summary: ModFilterSummary | undefined;
  language: string | undefined;
  onClear: () => void;
};

/** What the mod filter is doing, kept on screen while the list scrolls. Its height is matched in index.css. */
export const ModListFilterStrip = ({ filter, summary, language, onClear }: ModListFilterStripProps) => {
  const localized: Record<string, string> = useContext(localizationContext);
  const translate = rendererTranslator(language);

  const message = summary
    ? [
        translate("filterStatus", { shown: summary.shownMods.length, count: summary.total, filter }),
        ...(summary.enabledHidden > 0 ? [translate("filterEnabledHidden", { count: summary.enabledHidden })] : []),
      ].join(" · ")
    : localized.filterPausedWhilePlacing || "Filter paused while placing";

  return (
    <div
      className="sticky top-[-1rem] z-20 mb-1 flex h-9 items-center gap-2 rounded-lg border border-blue-600 bg-gray-800 px-2 text-sm text-slate-300"
      id="modFilterStrip"
      role="status"
    >
      <span className="min-w-0 truncate" title={message}>
        {message}
      </span>
      <span aria-hidden>·</span>
      <button type="button" className="shrink-0 cursor-pointer text-blue-400 hover:underline" onClick={onClear}>
        {localized.filterStatusClear || "Clear"}
      </button>
    </div>
  );
};

type ModListFilterEmptyProps = {
  filter: string;
  language: string | undefined;
  onClear: () => void;
  /** In the dual layout, the matches the other pane holds and that pane's name. */
  otherPane?: { count: number; name: string };
};

/** Shown in place of the rows when the filter matches none of them. */
export const ModListFilterEmpty = ({ filter, language, onClear, otherPane }: ModListFilterEmptyProps) => {
  const localized: Record<string, string> = useContext(localizationContext);
  const translate = rendererTranslator(language);

  return (
    <div className="flex flex-col items-start gap-2 px-2 py-4 text-sm text-slate-400">
      <span className="break-all">{translate("noModsMatch", { filter })}</span>
      {otherPane && otherPane.count > 0 && (
        <span>{translate("filterMatchesInOtherPane", { count: otherPane.count, pane: otherPane.name })}</span>
      )}
      <button
        type="button"
        className="cursor-pointer rounded border border-slate-500 px-2 py-1 text-slate-200 hover:border-slate-300 hover:bg-slate-700/60"
        onClick={onClear}
      >
        {localized.clearFilter || "Clear filter"}
      </button>
    </div>
  );
};
