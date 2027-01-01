import { getPartAnimationProfile } from "./animationProfile";
import type { UnitViewerUnitModel, UnitViewerVisualPart } from "./types";

export type PreviewView = { id: string; label: string; parts: UnitViewerVisualPart[] };

/** Combined view first, then each single part, then pairs when there are three or more parts. */
export const getPreviewViews = (parts: readonly UnitViewerVisualPart[]): PreviewView[] => {
  if (parts.length < 2) return [];
  const view = (selected: UnitViewerVisualPart[]): PreviewView => ({
    id: selected.map((part) => part.role).join("+"),
    label: selected.map((part, index) => (index ? part.label.toLowerCase() : part.label)).join(" + "),
    parts: selected,
  });
  const views = [view([...parts])];
  if (parts.length > 2) views[0].label = "All";
  views.push(...parts.map((part) => view([part])));
  if (parts.length > 2) {
    for (let first = 0; first < parts.length; first++) {
      for (let second = first + 1; second < parts.length; second++) views.push(view([parts[first], parts[second]]));
    }
  }
  return views;
};

/** The models shown beside the view's first part. `unit` gives the animation profiles. */
export const getPreviewCompanions = (
  view: PreviewView | undefined,
  primaryPart: UnitViewerVisualPart | undefined,
  unit: UnitViewerUnitModel,
) => {
  const parts = view?.parts.slice(1) ?? [];
  if (parts.length === 0) return undefined;
  const engine = view?.parts.find((part) => part.role === "engine");
  // The part whose attachment points seat the crew: the engine, or a ridden monster mount.
  const seatHost = engine ?? view?.parts.find((part) => part.role === "mount" && part.engineRiders);
  const riders = seatHost?.engineRiders ?? [];
  const primaryPath = primaryPart?.variantMeshPath;
  // Additional crew models for seats whose personality uses a different appearance than the primary crew.
  const extraCrew =
    !seatHost || primaryPart?.role !== "crew"
      ? []
      : Array.from(
          new Map(
            riders
              .filter(
                (rider) =>
                  rider.variantMeshPath !== primaryPath || rider.animationTable !== primaryPart?.animationTable,
              )
              .map((rider) => [`${rider.variantMeshPath}|${rider.animationTable ?? ""}`, rider] as const),
          ).values(),
        ).map((rider) => ({
          assetPath: rider.variantMeshPath,
          animationTable: rider.animationTable,
          role: "crew",
          animationProfile: getPartAnimationProfile({ role: "crew" }, unit),
        }));
  return [
    ...extraCrew,
    ...parts.map((part) => ({
      assetPath: part.variantMeshPath,
      role: part.role,
      animationProfile: getPartAnimationProfile(part, unit),
      count: part.count,
      riderAttachmentPoint: part.riderAttachmentPoint,
      draughtAttachmentPoint: part.draughtAttachmentPoint,
      // Use the unit's configured bin: shared model catalogs can select a different mount's pose.
      animationTable: part.animationTable,
      seatHost: part === seatHost,
      techAnimPaths: part.techAnimPaths,
      engineRiders: part.engineRiders?.map((rider) => ({
        attachmentPoint: rider.attachmentPoint,
        assetPath: rider.variantMeshPath,
        animationTable: rider.animationTable,
      })),
    })),
  ];
};
