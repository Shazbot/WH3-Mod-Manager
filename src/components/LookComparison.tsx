import React, { lazy, memo, Suspense, useEffect, useMemo, useRef, useState } from "react";
import { useEventCallback } from "../hooks";
import { useLocalizations } from "../localizationContext";
import { getPartAnimationProfile, getUnitViewerAnimationProfile } from "../unitViewer/animationProfile";
import { mirrorAppearance } from "../unitViewer/appearanceSync";
import { getPreviewCompanions, getPreviewViews, type PreviewView } from "../unitViewer/previewParts";
import type { UnitViewerLookSide, UnitViewerLookSidesResponse, UnitViewerUnitModel } from "../unitViewer/types";
import type { VisualsModelPreviewMod } from "../visuals/modelPreviewApi";
import { createPreviewSync, type PreviewSync, type PreviewSyncSide } from "../visuals/previewSync";
import type { VariantMeshSelection } from "../visuals/variantMesh";
import type { VisualsVariantState } from "./VisualsModelPreview";

const VisualsModelPreview = lazy(() => import("./VisualsModelPreview"));

const FINAL_RESULT = "final";
const VANILLA_MODS: readonly VisualsModelPreviewMod[] = [];

type SidePreviewModel = {
  side: UnitViewerLookSide;
  assetPath: string;
  primaryPart: PreviewView["parts"][number] | undefined;
  companions: ReturnType<typeof getPreviewCompanions>;
};

const getSideModel = (
  side: UnitViewerLookSide | undefined,
  viewId: string,
  unit: UnitViewerUnitModel,
): SidePreviewModel | undefined => {
  if (!side || side.missing) return undefined;
  const views = getPreviewViews(side.visualParts ?? []);
  const view = views.find((candidate) => candidate.id === viewId) ?? views[0];
  const primaryPart = view?.parts[0] ?? side.visualParts?.[0];
  const assetPath = primaryPart?.variantMeshPath ?? side.variantMeshPath;
  if (!assetPath) return undefined;
  return { side, assetPath, primaryPart, companions: getPreviewCompanions(view, primaryPart, unit) };
};

type SideRequest = { id: number; selections: readonly VariantMeshSelection[] };

type LookPaneProps = {
  syncSide: PreviewSyncSide;
  label: string;
  model: SidePreviewModel | undefined;
  unit: UnitViewerUnitModel;
  mods: readonly VisualsModelPreviewMod[];
  sync: PreviewSync;
  isActive: boolean;
  showWireframe: boolean;
  unsyncedAnimations: boolean;
  emptyNote: string;
  onSettled?: () => void;
  variantSelectionRequest?: SideRequest;
  onVariantStateChange: (state: VisualsVariantState) => void;
};

const LookPane = memo(
  ({
    syncSide,
    label,
    model,
    unit,
    mods,
    sync,
    isActive,
    showWireframe,
    unsyncedAnimations,
    emptyNote,
    onSettled,
    variantSelectionRequest,
    onVariantStateChange,
  }: LookPaneProps) => (
    <section
      aria-label={label}
      className="relative min-h-0 min-w-[300px] flex-1 overflow-hidden rounded border border-gray-600 bg-gray-950 shadow-xl"
    >
      <span className="pointer-events-none absolute left-2 top-2 z-10 rounded border border-gray-600 bg-gray-900/90 px-2 py-0.5 text-xs text-gray-200">
        {label}
      </span>
      {model ? (
        <Suspense
          fallback={
            <div className="flex h-full items-center justify-center text-sm text-gray-400">Loading preview…</div>
          }
        >
          <VisualsModelPreview
            assetPath={model.assetPath}
            animationProfile={
              model.primaryPart ? getPartAnimationProfile(model.primaryPart, unit) : getUnitViewerAnimationProfile(unit)
            }
            companionModels={model.companions}
            primaryModelRole={model.primaryPart?.role}
            primaryModelCount={model.primaryPart?.count}
            primaryAnimationTable={model.primaryPart?.animationTable}
            isActive={isActive}
            variantMeshSessionId={model.side.sessionId}
            showWireframe={showWireframe}
            unsyncedAnimations={unsyncedAnimations}
            mods={mods}
            sync={sync}
            syncSide={syncSide}
            onSettled={onSettled}
            variantSelectionRequest={variantSelectionRequest}
            onVariantStateChange={onVariantStateChange}
          />
        </Suspense>
      ) : (
        <div className="flex h-full items-center justify-center px-6 text-center text-sm text-gray-400">
          {emptyNote}
        </div>
      )}
    </section>
  ),
);

type LookComparisonProps = {
  sessionId: string;
  unitKey: string;
  /** Absent while its details load. */
  unit: UnitViewerUnitModel | undefined;
  /** The mods that change the unit's look; absent while the scan runs, after it failed, or when none does. */
  changingMods: readonly string[] | undefined;
  scanDone: boolean;
  enabledMods: readonly VisualsModelPreviewMod[];
  getModName: (path: string) => string;
  isActive: boolean;
  showWireframe: boolean;
  unsyncedAnimations: boolean;
  /** Returns true when the error was a lost session and the tab is rebuilding it. */
  onError: (sessionId: string, message: string) => boolean;
};

type Shown = { unitKey: string; unit: UnitViewerUnitModel; sides: UnitViewerLookSidesResponse; sessionId: string };

const LookComparison = memo(
  ({
    sessionId,
    unitKey,
    unit,
    changingMods,
    scanDone,
    enabledMods,
    getModName,
    isActive,
    showWireframe,
    unsyncedAnimations,
    onError,
  }: LookComparisonProps) => {
    const localized = useLocalizations();
    // The last loaded unit stays on screen, and with it the WebGL contexts, while the next one loads.
    const [shown, setShown] = useState<Shown>();
    const [error, setError] = useState<{ unitKey: string; message: string }>();
    const [viewChoice, setViewChoice] = useState<{ unitKey: string; id: string }>();
    const [modChoice, setModChoice] = useState<{ unitKey: string; path: string }>();
    const modsKey = changingMods && changingMods.length > 1 ? JSON.stringify(changingMods) : "";
    const hasUnit = !!unit;
    const showSides = useEventCallback((sides: UnitViewerLookSidesResponse) => {
      if (unit) setShown({ unitKey, unit, sides, sessionId });
    });

    useEffect(() => {
      if (!hasUnit || !isActive) return;
      let cancelled = false;
      const fail = (message: string) => {
        if (cancelled || onError(sessionId, message)) return;
        setError({ unitKey, message });
        setShown(undefined);
      };
      const fallback = (localized.unitViewerDetailsLoadFailed || "Failed to load {{key}}").replace("{{key}}", unitKey);
      setError(undefined);
      window.api
        ?.getUnitViewerLookSides(sessionId, unitKey, modsKey ? JSON.parse(modsKey) : [])
        .then((sides) => {
          if (!sides?.success || !sides.vanilla || !sides.final) return fail(sides?.error || fallback);
          if (!cancelled) showSides(sides);
        })
        .catch((reason) => fail(reason instanceof Error ? reason.message : fallback));
      return () => {
        cancelled = true;
      };
      // The unit and the texts are read when the answer arrives; they are no reason to ask again.
    }, [hasUnit, isActive, modsKey, sessionId, unitKey]);

    const current = shown?.sessionId === sessionId ? shown : undefined;
    const shownKey = current?.unitKey;
    const viewId = viewChoice && viewChoice.unitKey === shownKey ? viewChoice.id : "";
    const choice =
      modChoice && modChoice.unitKey === shownKey && current?.sides.mods?.some((mod) => mod.path === modChoice.path)
        ? modChoice.path
        : FINAL_RESULT;
    const rightSide =
      choice === FINAL_RESULT ? current?.sides.final : current?.sides.mods?.find((mod) => mod.path === choice);
    const views = useMemo(() => {
      const all = [
        ...getPreviewViews(rightSide?.visualParts ?? []),
        ...getPreviewViews(current?.sides.vanilla?.visualParts ?? []),
      ];
      return Array.from(new Map(all.map((view) => [view.id, view])).values());
    }, [current, rightSide]);

    // A new unit or part view starts from its own framing.
    const sync = useMemo(() => createPreviewSync(), [shownKey, viewId]);

    const vanillaModel = useMemo(
      () => (current ? getSideModel(current.sides.vanilla, viewId, current.unit) : undefined),
      [current, viewId],
    );
    const rightModel = useMemo(
      () => (current ? getSideModel(rightSide, viewId, current.unit) : undefined),
      [current, rightSide, viewId],
    );
    const rightMods = useMemo(
      () => (choice === FINAL_RESULT ? enabledMods : enabledMods.filter((mod) => mod.path === choice)),
      [choice, enabledMods],
    );

    // The host holds one pack set at a time, so the left side loads first and then the right one.
    const vanillaLoad = vanillaModel ? JSON.stringify([vanillaModel.assetPath, vanillaModel.companions]) : "";
    const [settled, setSettled] = useState("");
    const onVanillaSettled = useEventCallback(() => setSettled(vanillaLoad));

    const states = useRef<Partial<Record<PreviewSyncSide, VisualsVariantState>>>({});
    const [requests, setRequests] = useState<Partial<Record<PreviewSyncSide, SideRequest>>>({});
    const requestId = useRef(0);
    const onVariantState = useEventCallback((side: PreviewSyncSide, state: VisualsVariantState) => {
      const otherSide: PreviewSyncSide = side === "vanilla" ? "modded" : "vanilla";
      const previous = states.current[side];
      states.current[side] = state;
      if (!state.isCatalogReady) return;
      // A side whose catalog just arrived takes over the other's choices, later changes go the other way.
      const fresh = !previous || previous.catalog !== state.catalog;
      const target = fresh ? side : otherSide;
      const selections = fresh
        ? mirrorAppearance(states.current[otherSide] ?? state, undefined, state)
        : mirrorAppearance(state, previous.selections, states.current[otherSide]);
      if (selections.length === 0) return;
      requestId.current += 1;
      const id = requestId.current;
      setRequests((all) => ({ ...all, [target]: { id, selections } }));
    });
    const onVanillaState = useEventCallback((state: VisualsVariantState) => onVariantState("vanilla", state));
    const onModdedState = useEventCallback((state: VisualsVariantState) => onVariantState("modded", state));

    if (error && error.unitKey === unitKey) return <div className="flex-1 text-sm text-red-300">{error.message}</div>;
    if (!current)
      return <div className="flex-1 text-sm text-gray-400">{localized.unitViewerLoadingUnit || "Loading unit…"}</div>;

    const modPaths = current.sides.mods?.map((mod) => mod.path) ?? [];
    const noModel = localized.unitViewerLookNoModel || "This unit has no model.";
    return (
      <div className="flex h-[calc(100vh-8rem)] min-h-[420px] min-w-0 flex-1 flex-col gap-2">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-gray-400">
          {views.length > 1 && (
            <select
              aria-label="Preview view"
              value={views.some((view) => view.id === viewId) ? viewId : views[0].id}
              onChange={(event) => setViewChoice({ unitKey: current.unitKey, id: event.target.value })}
              className="rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white"
            >
              {views.map((view) => (
                <option key={view.id} value={view.id}>
                  {view.label}
                </option>
              ))}
            </select>
          )}
          {modPaths.length > 1 && (
            <label
              title={localized.unitViewerLookModHint || "A mod shown alone can miss files if it needs another mod."}
            >
              {localized.unitViewerLookRightSide || "Right side"}{" "}
              <select
                value={choice}
                onChange={(event) => setModChoice({ unitKey: current.unitKey, path: event.target.value })}
                className="ml-1 max-w-72 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-white"
              >
                <option value={FINAL_RESULT}>{localized.unitViewerLookFinalResult || "Final result"}</option>
                {[...modPaths].reverse().map((path) => (
                  <option key={path} value={path}>
                    {getModName(path)}
                  </option>
                ))}
              </select>
            </label>
          )}
          {scanDone && !changingMods && (
            <span>{localized.unitViewerLookNoDifference || "The enabled mods don't change how this unit looks."}</span>
          )}
        </div>
        <div className="flex min-h-0 flex-1 gap-3">
          <LookPane
            syncSide="vanilla"
            label={localized.unitViewerVanilla || "Vanilla"}
            model={vanillaModel}
            unit={current.unit}
            mods={VANILLA_MODS}
            sync={sync}
            isActive={isActive}
            showWireframe={showWireframe}
            unsyncedAnimations={unsyncedAnimations}
            emptyNote={noModel}
            onSettled={onVanillaSettled}
            variantSelectionRequest={requests.vanilla}
            onVariantStateChange={onVanillaState}
          />
          <LookPane
            syncSide="modded"
            label={localized.unitViewerLookModded || "Modded"}
            model={rightModel}
            unit={current.unit}
            mods={rightMods}
            sync={sync}
            isActive={isActive && (!vanillaLoad || settled === vanillaLoad)}
            showWireframe={showWireframe}
            unsyncedAnimations={unsyncedAnimations}
            emptyNote={
              rightSide?.missing
                ? localized.unitViewerNotWithModAlone || "This unit does not exist with this mod alone."
                : noModel
            }
            variantSelectionRequest={requests.modded}
            onVariantStateChange={onModdedState}
          />
        </div>
      </div>
    );
  },
);

export default LookComparison;
