import React, { memo, useEffect, useMemo, useRef, useState } from "react";
import * as THREE from "three";
import { clone as cloneSkinned } from "three/examples/jsm/utils/SkeletonUtils.js";
import { GLTFLoader } from "three/examples/jsm/loaders/GLTFLoader.js";
import { Wh3Ktx2Loader } from "../visuals/Wh3Ktx2Loader";
import { Wh3DdsLoader, registerWh3DdsPlugin } from "../visuals/Wh3DdsLoader";
import { installWh3TextureEncodingPatches } from "../visuals/wh3TextureEncodingShader";
import { OrbitControls } from "three/examples/jsm/controls/OrbitControls.js";
import { IoPause, IoPlay, IoRefresh } from "react-icons/io5";
import { useAppSelector } from "../hooks";
import { useLocalizations } from "../localizationContext";
import {
  exportUnitPainterTextures,
  getUnitPainterFactionMaskBindings,
  openUnitPainterProject,
  exportVisualsModel,
  exportVisualsModelAnimations,
  exportVisualsModelBatch,
  getVisualsModelAnimationCatalog,
  releaseVisualsModelPreview,
  type VisualsModelPreviewMod,
  reportVisualsModelPreviewTiming,
  type UnitPainterFactionColourSet,
  type UnitPainterFactionMaskBinding,
  type UnitPainterFactionScopeTransfer,
  type UnitPainterProjectOpenResult,
  type UnitPainterUnitVariantContext,
} from "../visuals/modelPreviewApi";
import type { VisualsModelPreviewAnimationReference } from "../visuals/modelPreviewApi";
import { AnimationClipCache } from "../visuals/animationClipCache";
import { createTimeSlicer, hashGeometry } from "../visuals/previewScheduling";
import { filterVisualsModelPreviewWarnings } from "../visuals/modelPreviewWarnings";
import UnitPainterTextureEditor from "./UnitPainterTextureEditor";
import { selectDefaultAnimation, type AnimationSelectionProfile } from "../visuals/animationSelection";
import {
  findMatchingAnimation,
  formatAnimationSlot,
  getAnimationClipKey,
  getAnimationPrefetchOrder,
  LISTED_ANIMATION_CATEGORIES,
  listBinAnimations,
  type BinAnimationEntry,
  type ListedAnimationCategory,
} from "../visuals/animationCategories";
import { pickStandingClip } from "../visuals/twAnimBin";
import { addTechAttachmentNodes, attachModelToSeat, attachRiderToSaddle } from "../visuals/modelAttachments";
import {
  getActiveVariantMeshSlots,
  getVariantMeshTechAnimationPaths,
  type VariantMeshCatalog,
  type VariantMeshSelection,
} from "../visuals/variantMesh";
import { isBindingHidden } from "../visuals/variantMeshTree";
import {
  createUnitPainterSession,
  getUnitPainterBrushSpacing,
  mirrorRayAcrossObjectLocalX,
  sampleUnitPainterStrokeSegment,
  type UnitPainterBrushMode,
  type UnitPainterDecalPatch,
  type UnitPainterDecalSource,
  type UnitPainterLayerInfo,
  type UnitPainterSelectionInfo,
  type UnitPainterSelectionScope,
  type UnitPainterSelectionSplitKind,
  type UnitPainterSurfaceHighlight,
  type UnitPainterTextureHover,
} from "../visuals/unitPainter";
import type { PreviewSync, PreviewSyncPlayback, PreviewSyncSide } from "../visuals/previewSync";

type PainterStrokeRuntimeProfile = {
  startedAt: number;
  pointerEvents: number;
  normalRaycasts: number;
  normalRaycastMs: number;
  symmetryRaycasts: number;
  symmetryRaycastMs: number;
  paintBatches: number;
  primaryStamps: number;
  mirroredStamps: number;
  paintCpuMs: number;
  renderFrames: number;
  renderCpuMs: number;
  maxRenderCpuMs: number;
  bvhRefitPasses: number;
  bvhRefits: number;
  bvhRefitMs: number;
  maxBvhRefitMs: number;
};

export type VisualsCompanionModel = {
  assetPath: string;
  role: string;
  offset?: [number, number, number];
  scale?: number;
  animationProfile?: AnimationSelectionProfile;
  /** How many copies to place when the model is attached to engine attachment points. */
  count?: number;
  /** Engine only: skeleton node names crew and draught models attach to. */
  riderAttachmentPoint?: string;
  draughtAttachmentPoint?: string;
  /** Engine only: per-seat crew models and the attachment point each one stands on. */
  engineRiders?: Array<{ attachmentPoint: string; assetPath: string; animationTable?: string }>;
  /** Animation bin table whose standing idle this part should play. */
  animationTable?: string;
  /** Engine or mount: candidate pack paths of the tech animation that defines the `ap_*` attachment bones, tried in order. */
  techAnimPaths?: string[];
  /** The part whose attachment points seat the crew (an engine, or a ridden monster mount). */
  seatHost?: boolean;
};

type TechSkeletonBone = {
  name: string;
  parent: number;
  translation: [number, number, number];
  rotation: [number, number, number, number];
};

type PreviewPlaceable = {
  assetPath: string;
  animationTable?: string;
  scene: THREE.Object3D;
  clip?: THREE.AnimationClip;
  kind: "crew" | "mount" | "engine";
  count: number;
};

/** Finds skeleton nodes by name: exact, then `<name>_<n>` / `<name><n>` sorted by index; optional prefix fallback. */
const findAttachmentNodes = (root: THREE.Object3D, name: string | undefined, fallbackPrefix?: string) => {
  const base = name?.trim().toLowerCase() ?? "";
  const found: Array<{ node: THREE.Object3D; index: number }> = [];
  root.traverse((node) => {
    const nodeName = node.name.toLowerCase();
    if (!nodeName) return;
    if (base) {
      if (nodeName === base) found.push({ node, index: -1 });
      else if (nodeName.startsWith(base)) {
        const match = /^_?(\d+)$/.exec(nodeName.slice(base.length));
        if (match) found.push({ node, index: Number(match[1]) });
      }
    } else if (fallbackPrefix && nodeName.startsWith(fallbackPrefix)) {
      const match = /(\d+)$/.exec(nodeName);
      found.push({ node, index: match ? Number(match[1]) : -1 });
    }
  });
  return found.sort((first, second) => first.index - second.index).map((entry) => entry.node);
};

/**
 * Standing idle of an animation bin as an export reference (undefined when the bin is missing or has
 * none), with the bin's clips by slot. Uses the bin's standing slots for the requested movement family and keeps its
 * fragment + metadata, which the host needs to dock weapons (a shared clip alone gets metadata from whichever bin the
 * host guesses). The clip-name heuristic is only a fallback for unparsable bins.
 */
const resolveBinAnimations = async (
  sessionId: string,
  table: string,
  profile: AnimationSelectionProfile,
): Promise<{
  standing?: VisualsModelPreviewAnimationReference;
  entries?: BinAnimationEntry[];
  fragmentPath?: string;
}> => {
  try {
    const result = await window.api?.getUnitViewerAnimationBinClips(sessionId, table, profile);
    if (!result?.success) return {};
    const { entries, fragmentPath } = result;
    if (result.standingClip) {
      const standing = { path: result.standingClip, fragmentPath, metadataPath: result.standingClipMetadataPath };
      return { standing, entries, fragmentPath };
    }
    const fallback = result.clips ? pickStandingClip(result.clips) : undefined;
    return { standing: fallback ? { path: fallback } : undefined, entries, fragmentPath };
  } catch {
    return {};
  }
};

const findNodeByName = (root: THREE.Object3D, name: string) => {
  const wanted = name.trim().toLowerCase();
  let found: THREE.Object3D | undefined;
  root.traverse((node) => {
    if (!found && node.name.toLowerCase() === wanted) found = node;
  });
  return found;
};

/** Parents crew/mount models to the engine's attachment nodes; returns true when anything was attached. */
/** Gap kept between the engine and its crew when there are no attachment points to seat them. */
const ENGINE_CREW_GAP = 0.3;

/**
 * Fallback for engines without attachment points: moves the engine along -X so its posed mesh bounds
 * clear the crew's (plus a gap) instead of using a fixed offset that can clip larger engines.
 */
const placeEngineBesideCrew = (
  engine: THREE.Object3D,
  crewScenes: readonly THREE.Object3D[],
  mixers: readonly THREE.AnimationMixer[],
) => {
  if (crewScenes.length === 0) return;
  // Apply the first animation frame so skinned bounds reflect the posed crew, not the bind pose.
  for (const mixer of mixers) mixer.update(0);
  engine.position.set(0, 0, 0);
  engine.parent?.updateMatrixWorld(true);
  const engineBox = new THREE.Box3().setFromObject(engine, true);
  const crewBox = new THREE.Box3();
  for (const scene of crewScenes) {
    scene.updateMatrixWorld(true);
    crewBox.union(new THREE.Box3().setFromObject(scene, true));
  }
  if (engineBox.isEmpty() || crewBox.isEmpty()) return;
  engine.position.x = crewBox.min.x - ENGINE_CREW_GAP - engineBox.max.x;
  engine.position.z = (crewBox.min.z + crewBox.max.z) / 2 - (engineBox.min.z + engineBox.max.z) / 2;
  engine.updateMatrixWorld(true);
};

const attachToEngine = (
  engine: THREE.Object3D,
  engineLabel: Pick<VisualsCompanionModel, "role" | "riderAttachmentPoint" | "draughtAttachmentPoint" | "engineRiders">,
  placeables: readonly PreviewPlaceable[],
  addAction: (scene: THREE.Object3D, clip: THREE.AnimationClip) => void,
) => {
  engine.updateWorldMatrix(true, true);
  let attached = false;
  const mountOn = (node: THREE.Object3D, scene: THREE.Object3D, clip?: THREE.AnimationClip) => {
    attachModelToSeat(node, scene, engineLabel.role === "mount" ? engine : undefined, clip);
  };
  /** Draught animals take only the node's position and stand upright like the engine root. */
  const mountUpright = (node: THREE.Object3D, scene: THREE.Object3D, clip?: THREE.AnimationClip) => {
    mountOn(node, scene, clip);
    const nodeRotation = node.getWorldQuaternion(new THREE.Quaternion());
    const engineRotation = engine.getWorldQuaternion(new THREE.Quaternion());
    scene.quaternion.copy(nodeRotation.invert().multiply(engineRotation));
  };
  const cloneOf = (source: PreviewPlaceable) => {
    const scene = cloneSkinned(source.scene);
    if (source.clip) addAction(scene, source.clip);
    return scene;
  };
  const placeRiders = () => {
    const riders = engineLabel.engineRiders ?? [];
    const crew = placeables.filter((placeable) => placeable.kind === "crew");
    if (riders.length === 0 || crew.length === 0) return false;
    const used = new Set<THREE.Object3D>();
    const found: string[] = [];
    const missing: string[] = [];
    for (const rider of riders) {
      const node = findNodeByName(engine, rider.attachmentPoint);
      if (!node) {
        missing.push(rider.attachmentPoint);
        continue;
      }
      const source =
        crew.find(
          (placeable) => placeable.assetPath === rider.assetPath && placeable.animationTable === rider.animationTable,
        ) ??
        crew.find((placeable) => placeable.assetPath === rider.assetPath) ??
        crew[0];
      mountOn(node, used.has(source.scene) ? cloneOf(source) : source.scene, source.clip);
      used.add(source.scene);
      found.push(rider.attachmentPoint);
    }
    console.log("[unit viewer] engine rider attachment nodes", { found, missing });
    return found.length > 0;
  };
  const place = (kind: "crew" | "mount", nodes: THREE.Object3D[]) => {
    const attach = kind === "mount" ? mountUpright : mountOn;
    const models = placeables.filter((placeable) => placeable.kind === kind);
    console.log(
      `[unit viewer] engine ${kind} attachment nodes`,
      nodes.length ? nodes.map((node) => node.name) : "none found (fixed-offset fallback)",
    );
    if (models.length === 0 || nodes.length === 0) return;
    const source = models[0];
    const total = Math.max(1, Math.min(source.count, nodes.length));
    for (let index = 0; index < total; index++) {
      attach(nodes[index], index > 0 ? cloneOf(source) : source.scene, source.clip);
    }
    attached = true;
  };
  if (placeRiders()) attached = true;
  else place("crew", findAttachmentNodes(engine, engineLabel.riderAttachmentPoint, "ap_crew"));
  if (placeables.some((placeable) => placeable.kind === "mount")) {
    place("mount", findAttachmentNodes(engine, engineLabel.draughtAttachmentPoint));
  }
  return attached;
};

type VisualsModelPreviewProps = {
  assetPath: string;
  /** Semantic animation family used to resolve the metadata-selected standing idle. */
  animationProfile?: AnimationSelectionProfile;
  /** False while the owning main-window tab is kept mounted but hidden. */
  isActive?: boolean;
  /** Whether to show the ground wireframe beneath the model. */
  showWireframe?: boolean;
  /** Whether comparison models should start at independent points in the selected animation cycle. */
  unsyncedAnimations?: boolean;
  /** Session used to inspect VMD slots and select appearances. */
  variantMeshSessionId?: string;
  variantMeshSessionType?: "unitViewer" | "visuals";
  /** Extra models shown beside the primary one (single-variant view only); painting stays on the primary. */
  companionModels?: VisualsCompanionModel[];
  /** Role and copy count of the primary model, used for engine attachment placement. */
  primaryModelRole?: string;
  /** Unit part's animation table: its standing idle takes precedence over the shared model catalog. */
  primaryAnimationTable?: string;
  primaryModelCount?: number;
  /** DB row context used to optionally save the painted VMD for one faction instead of overriding the source VMD. */
  unitVariantContext?: UnitPainterUnitVariantContext;
  /** Enables the experimental direct-on-model base-colour painter. */
  enablePainting?: boolean;
  /** Structural component paths to hide; a mesh hides when its wh3ComponentBinding is one of them or sits below one. */
  hiddenComponentBindings?: readonly string[];
  /** Reports the VMD catalog, current selections and the choices the preview currently renders. */
  onVariantStateChange?: (state: VisualsVariantState) => void;
  /** Applies these selections when `id` changes, through the same path as the Appearance dropdowns. */
  variantSelectionRequest?: { id: number; selections: readonly VariantMeshSelection[] };
  /** The packs the model is read from, instead of the enabled mods; empty for vanilla alone. */
  mods?: readonly VisualsModelPreviewMod[];
  /** Shares camera, framing and playback with the preview of the other `syncSide`. */
  sync?: PreviewSync;
  syncSide?: PreviewSyncSide;
  /** Called when a load ends, whether the model is shown or it failed. */
  onSettled?: () => void;
};

export type VisualsVariantState = {
  catalog?: VariantMeshCatalog;
  /** False while the catalog is still loading; true with no catalog means the file has none or it failed. */
  isCatalogReady: boolean;
  selections: Record<string, number>;
  renderedChoiceKeys: string[];
};

/** Shows or hides every object carrying a wh3ComponentBinding according to the hidden prefixes. */
const applyComponentVisibility = (models: readonly THREE.Object3D[], hiddenBindings: readonly string[]) => {
  for (const model of models) {
    model.traverse((object) => {
      const binding = object.userData?.wh3ComponentBinding;
      if (typeof binding === "string") object.visible = !isBindingHidden(binding, hiddenBindings);
    });
  }
};

type ThreePreviewContext = {
  scene: THREE.Scene;
  camera: THREE.PerspectiveCamera;
  renderer: THREE.WebGLRenderer;
  ktx2Loader: Wh3Ktx2Loader;
  ddsLoader: Wh3DdsLoader;
  controls: OrbitControls;
  grid: THREE.GridHelper;
  mixers: THREE.AnimationMixer[];
  actions: THREE.AnimationAction[];
  isPlaying: boolean;
  afterNextRender: ((timing: { renderMs: number; completedAt: number }) => void) | null;
};

type CameraView = {
  position: THREE.Vector3;
  target: THREE.Vector3;
};

type PreviewAnimation = {
  key: string;
  path: string;
  label: string;
  reference?: VisualsModelPreviewAnimationReference;
  /** What the clip cache fetches by: options naming the same clip share it. */
  clipKey: string;
  /** Set for the clips listed by category. */
  category?: ListedAnimationCategory;
};

/** `all` is every clip that fits the skeleton; `listed` the battle table's, by category (empty without a table). */
type PreviewAnimationLists = {
  all: PreviewAnimation[];
  listed: PreviewAnimation[];
  allDefaultKey?: string;
  listedDefaultKey?: string;
};

const ANIMATION_CATEGORY_LABELS: Record<
  ListedAnimationCategory,
  [key: keyof ReturnType<typeof useLocalizations>, fallback: string]
> = {
  idle: ["unitViewerAnimationsIdle", "Idle"],
  movement: ["unitViewerAnimationsMovement", "Movement"],
  melee: ["unitViewerAnimationsMelee", "Melee attacks"],
  ranged: ["unitViewerAnimationsRanged", "Ranged attacks"],
  spells: ["unitViewerAnimationsSpells", "Spells and abilities"],
  defence: ["unitViewerAnimationsDefence", "Defence"],
  duels: ["unitViewerAnimationsDuels", "Duels"],
  hitReactions: ["unitViewerAnimationsHitReactions", "Hit reactions"],
  deaths: ["unitViewerAnimationsDeaths", "Deaths"],
  artillery: ["unitViewerAnimationsArtillery", "Artillery"],
  other: ["unitViewerAnimationsOther", "Other"],
};

type UnitPainterSelectMode = "material" | "island" | "similar";
type UnitPainterIsolationMode = "off" | "ghost" | "hide";

const NONE_ANIMATION: PreviewAnimation = { key: "", path: "", label: "None", clipKey: "" };
const NO_ANIMATIONS: PreviewAnimationLists = { all: [], listed: [] };
const ALL_VARIANTS = -1;
const MAX_COMPARISON_MODELS = 100;
const ALT_ORBIT_DRAG_THRESHOLD_PX = 4;
const PAINT_COLOR_HISTORY_LIMIT = 64;
const DEFAULT_PAINT_COLOR = "#c43030";
const DEFAULT_PAINT_TEXTURE_PADDING = 2;
const PREVIEW_GEOMETRY_KEY = "__wh3PreviewGeometryKey";

const hashPainterGeneratedName = (value: string) => {
  let hash = 0x811c9dc5;
  for (let index = 0; index < value.length; index += 1) {
    hash ^= value.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(36).padStart(7, "0").slice(-7);
};

const fitPainterGeneratedName = (value: string, maxLength: number, sanitize: (value: string) => string) => {
  const sanitized = sanitize(value) || "whmm_painted";
  if (sanitized.length <= maxLength) return sanitized;
  const suffix = `_${hashPainterGeneratedName(sanitized)}`;
  return `${sanitized.slice(0, Math.max(1, maxLength - suffix.length))}${suffix}`;
};

const sanitizePainterVariantKey = (value: string) => value.replace(/[^a-zA-Z0-9_.-]+/g, "_").replace(/^_+|_+$/g, "");

const sanitizePainterVmdStem = (value: string) =>
  value
    .replace(/\.variantmeshdefinition$/i, "")
    .replace(/[^a-zA-Z0-9_-]+/g, "_")
    .replace(/^_+|_+$/g, "");

const getPainterFactionScopeDefaults = (
  context: UnitPainterUnitVariantContext | undefined,
  assetPath: string,
  factionOverride?: string,
) => {
  const assetStem = sanitizePainterVmdStem(assetPath.split(/[\\/]/).pop() || "painted_unit");
  const unitKey = sanitizePainterVariantKey(context?.unitKey || context?.variantName || assetStem) || "unit";
  const faction = sanitizePainterVariantKey(factionOverride ?? context?.faction ?? "") || "faction";
  const generatedBase = `whmm_${unitKey}_${faction}`;
  return {
    variantName: fitPainterGeneratedName(generatedBase, 160, sanitizePainterVariantKey),
    vmdFilename: fitPainterGeneratedName(generatedBase, 120, sanitizePainterVmdStem),
  };
};

const unitVariantContextFromFactionScope = (scope: UnitPainterFactionScopeTransfer): UnitPainterUnitVariantContext => ({
  unitKey: scope.unitKey,
  faction: scope.faction,
  variantName: scope.sourceVariantName,
  unitVariantName: scope.unitVariantName,
  unitCard: scope.unitCard,
  variantDetails: { ...scope.sourceVariantDetails },
  availableFactions: [scope.faction],
});

const adjustRangeFromWheel = (event: React.WheelEvent<HTMLInputElement>, setValue: (value: number) => void) => {
  if (event.currentTarget.disabled || event.deltaY === 0) return;
  // React/Chromium may attach wheel listeners as passive, so preventDefault()
  // emits a console warning. Stopping propagation is enough to keep the wheel
  // from reaching the model/texture zoom handlers.
  event.stopPropagation();

  const input = event.currentTarget;
  const min = input.min === "" ? Number.NEGATIVE_INFINITY : Number(input.min);
  const max = input.max === "" ? Number.POSITIVE_INFINITY : Number(input.max);
  const step = input.step === "" || input.step === "any" ? 1 : Number(input.step);
  if (!Number.isFinite(step) || step <= 0) return;

  const current = Number(input.value);
  if (!Number.isFinite(current)) return;
  const direction = event.deltaY < 0 ? 1 : -1;
  const decimals = input.step.includes(".") ? input.step.split(".")[1].length : 0;
  const next = Math.max(min, Math.min(max, current + direction * step));
  setValue(Number(next.toFixed(decimals)));
};

const decodeUnitPainterDecalFile = async (file: File): Promise<UnitPainterDecalSource> => {
  const supportedType = ["image/png", "image/jpeg", "image/webp"].includes(file.type);
  const supportedName = /\.(png|jpe?g|webp)$/i.test(file.name);
  if (!supportedType && !supportedName) {
    throw new Error("Decals must be PNG, JPEG, or WebP images.");
  }

  const objectUrl = URL.createObjectURL(file);
  try {
    const image = await new Promise<HTMLImageElement>((resolve, reject) => {
      const element = new Image();
      element.onload = () => resolve(element);
      element.onerror = () => reject(new Error("The decal image could not be decoded."));
      element.src = objectUrl;
    });
    const width = image.naturalWidth;
    const height = image.naturalHeight;
    const byteLength = width * height * 4;
    if (
      !Number.isInteger(width) ||
      !Number.isInteger(height) ||
      width <= 0 ||
      height <= 0 ||
      width > 8192 ||
      height > 8192 ||
      !Number.isSafeInteger(byteLength) ||
      byteLength > 64 * 1024 * 1024
    ) {
      throw new Error("Decal images must be at most 8192×8192 and 64 MiB decoded.");
    }

    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) throw new Error("The decal image could not be decoded.");
    context.drawImage(image, 0, 0);
    const imageData = context.getImageData(0, 0, width, height);
    return {
      name: file.name.slice(0, 160),
      width,
      height,
      rgbaBytes: new Uint8Array(imageData.data),
    };
  } finally {
    URL.revokeObjectURL(objectUrl);
  }
};

type PreviewResourcePool = {
  geometries: Map<string, THREE.BufferGeometry>;
  textures: Map<string, THREE.Texture>;
  preloadedTextures: Set<THREE.Texture>;
};

type PreviewResourceSession = {
  key: string;
  pool: PreviewResourcePool;
};

const createPreviewResourcePool = (): PreviewResourcePool => ({
  geometries: new Map(),
  textures: new Map(),
  preloadedTextures: new Set(),
});

const disposePreviewResourcePool = (pool: PreviewResourcePool) => {
  for (const geometry of new Set(pool.geometries.values())) geometry.dispose();
  for (const texture of new Set(pool.textures.values())) texture.dispose();
  pool.geometries.clear();
  pool.textures.clear();
  pool.preloadedTextures.clear();
};

type ComparisonVariant = {
  rowIndex: number;
  columnIndex: number;
  layerIndex: number;
  selections: VariantMeshSelection[];
};

const disposeMaterial = (material: THREE.Material) => {
  for (const value of Object.values(material)) {
    if (value instanceof THREE.Texture) value.dispose();
  }
  material.dispose();
};

type PrimaryAnimationState = {
  models: THREE.Object3D[];
  mixers: THREE.AnimationMixer[];
  actions: THREE.AnimationAction[];
  mixerByModel: Map<THREE.Object3D, THREE.AnimationMixer>;
  bakedAnimationPath: string;
  /** Engine attachments clone the primary clip, so those previews reload instead of swapping. */
  needsReload: boolean;
};

type PreviewClipCache = { key: string; cache: AnimationClipCache<THREE.AnimationClip> };
type ClipFetchContext = {
  assetPath: string;
  mods: Parameters<typeof exportVisualsModel>[1];
  variantSelections: readonly VariantMeshSelection[];
};

/** Clips per background host request. */
// Each chunk is parsed in one go on the UI thread: about 100 ms for 20 clips, which stopped scrolling.
const CLIP_PREFETCH_CHUNK_SIZE = 6;

const createPreviewClipCache = (
  contextRef: { current: ClipFetchContext | null },
  optionsRef: { current: readonly PreviewAnimation[] },
) =>
  new AnimationClipCache<THREE.AnimationClip>({
    chunkSize: CLIP_PREFETCH_CHUNK_SIZE,
    fetchChunk: async (keys) => {
      const fetchContext = contextRef.current;
      if (!fetchContext) throw new Error("No model is loaded.");
      const requested: Array<{ key: string; reference: VisualsModelPreviewAnimationReference }> = [];
      for (const key of keys) {
        const reference = optionsRef.current.find((option) => option.clipKey === key)?.reference;
        if (reference) requested.push({ key, reference });
      }
      const clips = new Map<string, THREE.AnimationClip>();
      const failures = new Map<string, string>();
      if (requested.length === 0) return { clips, failures };
      const startedAt = performance.now();
      const result = await exportVisualsModelAnimations(
        fetchContext.assetPath,
        fetchContext.mods,
        requested.map((entry) => entry.reference),
        fetchContext.variantSelections,
      );
      try {
        if (!result.success || !result.previewId || !result.url) {
          throw new Error(result.error || "Failed to export the animations.");
        }
        const byName = await loadAnimationClipsFromGlb(result.url);
        requested.forEach((entry, index) => {
          const clip = byName.get(`clip${index}`);
          if (clip) clips.set(entry.key, clip);
        });
        for (const warning of result.warnings ?? []) {
          const [clipName, , reason] = warning.split("|");
          const index = Number(clipName?.replace("clip", ""));
          const entry = Number.isInteger(index) ? requested[index] : undefined;
          if (entry && reason) failures.set(entry.key, reason);
        }
        console.log("[clip cache] chunk", {
          requested: requested.length,
          loaded: clips.size,
          failed: failures.size,
          totalMs: Math.round(performance.now() - startedAt),
          hostExportMs: Math.round(result.timings?.hostExportMs ?? 0),
        });
        return { clips, failures };
      } finally {
        if (result.previewId) void releaseVisualsModelPreview(result.previewId).catch(() => undefined);
      }
    },
  });

/** Reads the clips of an animations-only GLB (no meshes or textures), keyed by their `clip{index}` names. */
const loadAnimationClipsFromGlb = async (url: string) => {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Failed to read the animations (${response.status}).`);
  const gltf = await new GLTFLoader().parseAsync(await response.arrayBuffer(), "");
  const clips = new Map<string, THREE.AnimationClip>();
  for (const clip of gltf.animations) clips.set(clip.name, clip);
  return clips;
};

const disposeObject = (object: THREE.Object3D, preservedPool?: PreviewResourcePool) => {
  const geometries = new Set<THREE.BufferGeometry>();
  const materials = new Set<THREE.Material>();
  const textures = new Set<THREE.Texture>();

  object.traverse((child) => {
    if (!(child instanceof THREE.Mesh)) return;
    if (child.geometry) geometries.add(child.geometry);
    const childMaterials = Array.isArray(child.material) ? child.material : [child.material];
    for (const material of childMaterials) {
      if (!material) continue;
      materials.add(material);
      for (const value of Object.values(material)) {
        if (value instanceof THREE.Texture) textures.add(value);
      }
    }
  });

  const preservedGeometries = preservedPool ? new Set(preservedPool.geometries.values()) : undefined;
  const preservedTextures = preservedPool ? new Set(preservedPool.textures.values()) : undefined;
  for (const geometry of geometries) {
    if (!preservedGeometries?.has(geometry)) geometry.dispose();
  }
  for (const material of materials) material.dispose();
  for (const texture of textures) {
    if (!preservedTextures?.has(texture)) texture.dispose();
  }
};

const disposePainterSurfaceOverlay = (overlay: THREE.Mesh | null) => {
  if (!overlay) return;
  overlay.parent?.remove(overlay);

  // The overlay intentionally shares the source mesh's vertex attributes so only
  // the selected triangle index buffer is allocated. Detach shared attributes
  // before dispose so Three does not release the source geometry's GPU buffers.
  for (const attributeName of Object.keys(overlay.geometry.attributes)) {
    overlay.geometry.deleteAttribute(attributeName);
  }
  overlay.geometry.morphAttributes = {};
  overlay.geometry.dispose();

  const materials = Array.isArray(overlay.material) ? overlay.material : [overlay.material];
  for (const material of materials) material.dispose();
};

const createPainterSurfaceMesh = (
  surface: UnitPainterSurfaceHighlight,
  material: THREE.Material,
  name: string,
  renderOrder: number,
) => {
  const source = surface.object;
  const geometry = new THREE.BufferGeometry();
  for (const [attributeName, attribute] of Object.entries(source.geometry.attributes)) {
    geometry.setAttribute(attributeName, attribute);
  }
  geometry.morphAttributes = source.geometry.morphAttributes;
  geometry.morphTargetsRelative = source.geometry.morphTargetsRelative;
  geometry.setIndex(surface.indices);

  let overlay: THREE.Mesh;
  if (source instanceof THREE.SkinnedMesh) {
    const skinned = new THREE.SkinnedMesh(geometry, material);
    skinned.skeleton = source.skeleton;
    skinned.bindMode = source.bindMode;
    skinned.bindMatrix.copy(source.bindMatrix);
    skinned.bindMatrixInverse.copy(source.bindMatrixInverse);
    skinned.morphTargetDictionary = source.morphTargetDictionary;
    skinned.morphTargetInfluences = source.morphTargetInfluences;
    overlay = skinned;
  } else {
    overlay = new THREE.Mesh(geometry, material);
    overlay.morphTargetDictionary = source.morphTargetDictionary;
    overlay.morphTargetInfluences = source.morphTargetInfluences;
  }

  overlay.name = name;
  overlay.frustumCulled = false;
  overlay.renderOrder = renderOrder;
  overlay.raycast = () => undefined;
  source.add(overlay);
  return overlay;
};

const createPainterSurfaceOverlay = (surface: UnitPainterSurfaceHighlight, opacity: number) => {
  const material = new THREE.MeshBasicMaterial({
    color: surface.scope === "island" ? 0xa78bfa : 0x22d3ee,
    transparent: true,
    opacity,
    depthTest: true,
    depthWrite: false,
    side: THREE.DoubleSide,
    polygonOffset: true,
    polygonOffsetFactor: -2,
    polygonOffsetUnits: -2,
  });
  material.toneMapped = false;
  return createPainterSurfaceMesh(surface, material, "__whmm_unit_painter_surface_highlight", 2000);
};

const createPainterIsolationSurface = (surface: UnitPainterSurfaceHighlight) => {
  const sourceMaterials = Array.isArray(surface.object.material) ? surface.object.material : [surface.object.material];
  const sourceMaterial = sourceMaterials[surface.materialIndex] ?? sourceMaterials[0];
  if (!sourceMaterial) return undefined;

  // Clone only the material shell. Texture references remain shared, so edits to the
  // painter's live DataTextures are immediately visible on the isolated surface.
  const material = sourceMaterial.clone();
  material.onBeforeCompile = sourceMaterial.onBeforeCompile;
  material.customProgramCacheKey = sourceMaterial.customProgramCacheKey;
  material.polygonOffset = true;
  material.polygonOffsetFactor = -1;
  material.polygonOffsetUnits = -1;
  material.needsUpdate = true;
  return createPainterSurfaceMesh(surface, material, "__whmm_unit_painter_isolation_surface", 2001);
};

const texturePoolKey = (texture: THREE.Texture) => {
  const rawKey = texture.userData.wh3RawKtx2CacheKey ?? texture.userData.wh3DdsCacheKey;
  if (typeof rawKey !== "string") return undefined;
  const sourceVirtualPath =
    typeof texture.userData.wh3SourceVirtualPath === "string"
      ? texture.userData.wh3SourceVirtualPath.toLowerCase()
      : "";
  return [
    rawKey,
    texture.userData.wh3TextureEncoding ?? "",
    sourceVirtualPath,
    texture.wrapS,
    texture.wrapT,
    texture.magFilter,
    texture.minFilter,
    texture.anisotropy,
    texture.mapping,
    texture.channel,
    texture.offset.x,
    texture.offset.y,
    texture.repeat.x,
    texture.repeat.y,
    texture.center.x,
    texture.center.y,
    texture.rotation,
    texture.flipY ? 1 : 0,
    texture.colorSpace,
  ].join("|");
};

const meshesOf = (object: THREE.Object3D) => {
  const meshes: THREE.Mesh[] = [];
  object.traverse((child) => {
    if (child instanceof THREE.Mesh) meshes.push(child);
  });
  return meshes;
};

/** Stops early when `isCancelled`: the pool may already belong to the next load. */
const internObjectResources = async (object: THREE.Object3D, pool: PreviewResourcePool, isCancelled: () => boolean) => {
  const nextSlice = createTimeSlicer();
  for (const child of meshesOf(object)) {
    await nextSlice();
    if (isCancelled()) return;

    if (child.geometry) {
      const key = (child.geometry.userData[PREVIEW_GEOMETRY_KEY] ??= hashGeometry(child.geometry)) as string;
      const shared = pool.geometries.get(key);
      if (shared && shared !== child.geometry) {
        child.geometry.dispose();
        child.geometry = shared;
      } else {
        pool.geometries.set(key, child.geometry);
      }
    }

    const materials = Array.isArray(child.material) ? child.material : [child.material];
    for (const material of materials) {
      if (!material) continue;
      const values = material as unknown as Record<string, unknown>;
      for (const [propertyName, value] of Object.entries(values)) {
        if (!(value instanceof THREE.Texture)) continue;
        const key = texturePoolKey(value);
        if (!key) continue;
        const shared = pool.textures.get(key);
        if (shared && shared !== value) {
          values[propertyName] = shared;
          value.dispose();
        } else {
          pool.textures.set(key, value);
        }
      }
    }
  }
};

const getComparisonActiveVariantMeshSlots = (
  catalog: VariantMeshCatalog,
  selections: Readonly<Record<string, number>>,
) => {
  const slotsByPath = new Map(catalog.slots.map((slot) => [slot.slotPath, slot]));
  const activeCache = new Map<string, boolean>();
  const isActive = (slot: VariantMeshCatalog["slots"][number]): boolean => {
    const cached = activeCache.get(slot.slotPath);
    if (cached !== undefined) return cached;
    const parent = slot.parent;
    const parentSlot = parent ? slotsByPath.get(parent.slotPath) : undefined;
    const parentSelection = parentSlot ? (selections[parentSlot.slotPath] ?? parentSlot.defaultChoiceIndex) : undefined;
    const active =
      !parent ||
      (!!parentSlot &&
        isActive(parentSlot) &&
        (parentSelection === ALL_VARIANTS || parentSelection === parent.choiceIndex));
    activeCache.set(slot.slotPath, active);
    return active;
  };
  return catalog.slots.filter(isActive);
};

const layoutComparisonModels = (
  models: readonly THREE.Object3D[],
  columnCount: number,
  rowCount: number,
  layerCount: number,
) => {
  if (models.length === 0) return;
  const bounds = models.map((model) => new THREE.Box3().setFromObject(model));
  const sizes = bounds.map((box) => box.getSize(new THREE.Vector3()));
  const maxWidth = Math.max(...sizes.map((size) => size.x), 0.25);
  const maxHeight = Math.max(...sizes.map((size) => size.y), 0.25);
  const maxDepth = Math.max(...sizes.map((size) => size.z), 0.25);
  const columnSpacing = maxWidth * 1.35;
  const rowSpacing = maxDepth * 1.75;
  const layerSpacing = maxHeight * 1.5;
  const xOrigin = ((columnCount - 1) * columnSpacing) / 2;
  const yOrigin = ((layerCount - 1) * layerSpacing) / 2;
  const zOrigin = ((rowCount - 1) * rowSpacing) / 2;
  const modelsPerLayer = columnCount * rowCount;

  models.forEach((model, index) => {
    const layerIndex = Math.floor(index / modelsPerLayer);
    const indexWithinLayer = index % modelsPerLayer;
    const rowIndex = Math.floor(indexWithinLayer / columnCount);
    const columnIndex = indexWithinLayer % columnCount;
    const box = bounds[index];
    const center = box.getCenter(new THREE.Vector3());
    model.position.x += columnIndex * columnSpacing - xOrigin - center.x;
    model.position.y += layerIndex * layerSpacing - yOrigin - center.y;
    model.position.z += rowIndex * rowSpacing - zOrigin - center.z;
  });
};

const disposeGrid = (grid: THREE.GridHelper) => {
  grid.geometry.dispose();
  if (Array.isArray(grid.material)) grid.material.forEach(disposeMaterial);
  else disposeMaterial(grid.material);
};

const preloadObjectTextures = async (
  context: ThreePreviewContext,
  object: THREE.Object3D,
  pool: PreviewResourcePool,
  isCancelled: () => boolean,
) => {
  const textures = new Set<THREE.Texture>();

  object.traverse((child) => {
    if (!(child instanceof THREE.Mesh)) return;
    const materials = Array.isArray(child.material) ? child.material : [child.material];
    for (const material of materials) {
      if (!material) continue;
      for (const value of Object.values(material)) {
        if (value instanceof THREE.Texture) textures.add(value);
      }
    }
  });

  // One upload after another, so that several large textures do not add up to one long task.
  const nextSlice = createTimeSlicer();
  for (const texture of textures) {
    await nextSlice();
    if (isCancelled()) return;
    if (pool.preloadedTextures.has(texture)) continue;
    if (!context.ddsLoader.preloadTexture(context.renderer, texture)) context.ktx2Loader.preloadTexture(texture);
    pool.preloadedTextures.add(texture);
  }
};

/** Debug switch: set localStorage `whmm:previewDdsTextures` to "0" to force the RGBA8 KTX2 texture path. */
const isDdsPreviewEnabled = () => {
  try {
    return window.localStorage.getItem("whmm:previewDdsTextures") !== "0";
  } catch {
    return true;
  }
};

const frameBox = (context: ThreePreviewContext, box: THREE.Box3) => {
  if (box.isEmpty()) return;

  const center = box.getCenter(new THREE.Vector3());
  const size = box.getSize(new THREE.Vector3());
  const maxDimension = Math.max(size.x, size.y, size.z, 0.01);
  const halfFovRadians = THREE.MathUtils.degToRad(context.camera.fov * 0.5);
  const distance = ((maxDimension * 0.5) / Math.tan(halfFovRadians)) * 1.45;
  const direction = new THREE.Vector3(1, 0.55, 1).normalize();

  context.camera.position.copy(center).addScaledVector(direction, distance);
  context.camera.near = Math.max(distance / 1000, 0.001);
  context.camera.far = Math.max(distance * 100, maxDimension * 100);
  context.camera.updateProjectionMatrix();

  context.controls.target.copy(center);
  context.controls.minDistance = Math.max(maxDimension * 0.05, 0.01);
  context.controls.maxDistance = Math.max(maxDimension * 20, distance * 5);
  context.controls.update();

  const gridBaseSize = 10;
  context.grid.scale.setScalar(Math.max(maxDimension * 2, 1) / gridBaseSize);
  context.grid.position.set(center.x, box.min.y, center.z);
};

const frameObject = (context: ThreePreviewContext, object: THREE.Object3D) =>
  frameBox(context, new THREE.Box3().setFromObject(object));

const captureCameraView = (context: ThreePreviewContext): CameraView => ({
  position: context.camera.position.clone(),
  target: context.controls.target.clone(),
});

const restoreCameraView = (context: ThreePreviewContext, view: CameraView) => {
  context.camera.position.copy(view.position);
  context.controls.target.copy(view.target);
  context.controls.update();
};

const getAnimationLabel = (path: string) => {
  const fileName = path.split(/[\\/]/).pop() || path;
  return fileName.replace(/\.anim$/i, "").replace(/[_-]+/g, " ");
};

const getAnimationSelectionKey = (reference: VisualsModelPreviewAnimationReference, index: number) =>
  [reference.path, reference.packIndex ?? "", reference.fragmentPath ?? "", reference.metadataPath ?? "", index].join(
    "\0",
  );

const formatAnimationTime = (seconds: number) => {
  const wholeSeconds = Math.max(0, Math.floor(seconds));
  return `${Math.floor(wholeSeconds / 60)}:${String(wholeSeconds % 60).padStart(2, "0")}`;
};

const ANIMATION_SPEEDS = [0.25, 0.5, 0.75, 1, 1.25, 1.5, 1.75, 2];

const getFactionPreviewTextureFileName = (texture: THREE.Texture) => {
  const previewUrl = texture.userData.wh3PreviewTextureUrl;
  if (typeof previewUrl !== "string" || !previewUrl) return "";
  const withoutQuery = previewUrl.replace(/[?#].*$/, "");
  try {
    return decodeURIComponent(withoutQuery.split(/[\\/]/).pop() || "").toLowerCase();
  } catch {
    return (withoutQuery.split(/[\\/]/).pop() || "").toLowerCase();
  }
};

const normalizeFactionSourcePath = (value: string) => value.replace(/\\/g, "/").trim().toLowerCase();

const findFactionMaskBinding = (texture: THREE.Texture, bindings: readonly UnitPainterFactionMaskBinding[]) => {
  // DDS textures carry the pack path of their source file, which identifies the binding exactly.
  const sourceVirtualPath = texture.userData.wh3SourceVirtualPath;
  if (typeof sourceVirtualPath === "string" && sourceVirtualPath) {
    const wanted = normalizeFactionSourcePath(sourceVirtualPath);
    const bySource = bindings.find((binding) => normalizeFactionSourcePath(binding.baseColourSourcePath) === wanted);
    if (bySource) return bySource;
  }
  const previewFileName = getFactionPreviewTextureFileName(texture);
  if (!previewFileName) return undefined;
  const exact = bindings.find((binding) =>
    binding.baseColourPreviewFileNames.some((name) => name.toLowerCase() === previewFileName),
  );
  if (exact) return exact;
  return bindings.find((binding) => {
    const stem = binding.baseColourSourcePath
      .split(/[\\/]/)
      .pop()
      ?.replace(/\.[^.]+$/, "")
      .toLowerCase();
    return (
      !!stem &&
      (previewFileName === `${stem}.ktx2` ||
        previewFileName === `${stem}.dds` ||
        previewFileName.startsWith(`${stem}_`))
    );
  });
};

type ResolvedFactionColourPreview = {
  colours?: UnitPainterFactionColourSet;
  source:
    | "unit_variants_colours:faction"
    | "unit_variants_colours:subculture"
    | "unit_variants_colours:generic"
    | "factions_tables"
    | "none";
};

const resolveFactionColourSet = (
  context: UnitPainterUnitVariantContext | undefined,
  faction: string,
): ResolvedFactionColourPreview => {
  if (!context || !faction.trim()) return { source: "none" };

  const targetFaction = faction.trim().toLowerCase();
  const factionDefault = (context.factionColours || []).find(
    (set) => set.faction.trim().toLowerCase() === targetFaction,
  );
  const targetSubculture = factionDefault?.subculture.trim().toLowerCase() || "";
  const overrides = context.unitVariantColours || [];
  const preferSoldier = (sets: typeof overrides) =>
    sets.find((set) => set.soldierType.trim().toLowerCase() === "soldier") ?? sets[0];

  const exactFaction = overrides.filter((set) => set.faction.trim().toLowerCase() === targetFaction);
  const exactFactionColour = preferSoldier(exactFaction);
  if (exactFactionColour) {
    return { colours: exactFactionColour, source: "unit_variants_colours:faction" };
  }

  if (targetSubculture) {
    const exactSubculture = overrides.filter(
      (set) => !set.faction.trim() && set.subculture.trim().toLowerCase() === targetSubculture,
    );
    const exactSubcultureColour = preferSoldier(exactSubculture);
    if (exactSubcultureColour) {
      return { colours: exactSubcultureColour, source: "unit_variants_colours:subculture" };
    }
  }

  const generic = overrides.filter((set) => !set.faction.trim() && !set.subculture.trim());
  const genericColour = preferSoldier(generic);
  if (genericColour) {
    return { colours: genericColour, source: "unit_variants_colours:generic" };
  }

  return factionDefault ? { colours: factionDefault, source: "factions_tables" } : { source: "none" };
};

const applyFactionColourPreview = async (
  root: THREE.Object3D,
  bindings: readonly UnitPainterFactionMaskBinding[],
  colours: UnitPainterFactionColourSet,
) => {
  const loadedMasks = new Map<string, THREE.Texture>();
  const textureLoader = new THREE.TextureLoader();
  await Promise.all(
    Array.from(new Set(bindings.map((binding) => binding.maskUrl))).map(async (url) => {
      try {
        const texture = await textureLoader.loadAsync(url);
        texture.colorSpace = THREE.NoColorSpace;
        texture.flipY = false;
        texture.generateMipmaps = false;
        texture.minFilter = THREE.LinearFilter;
        texture.magFilter = THREE.LinearFilter;
        texture.needsUpdate = true;
        loadedMasks.set(url, texture);
      } catch {
        // Missing masks are ignored so other materials can still preview.
      }
    }),
  );
  const primary = new THREE.Color(colours.primary);
  const secondary = new THREE.Color(colours.secondary);
  const tertiary = new THREE.Color(colours.tertiary);
  const restores: Array<{
    material: THREE.MeshStandardMaterial;
    onBeforeCompile: THREE.MeshStandardMaterial["onBeforeCompile"];
    customProgramCacheKey: THREE.MeshStandardMaterial["customProgramCacheKey"];
    mask: THREE.Texture;
  }> = [];
  const processed = new Set<THREE.MeshStandardMaterial>();
  root.traverse((child) => {
    if (!(child instanceof THREE.Mesh)) return;
    const materials = Array.isArray(child.material) ? child.material : [child.material];
    for (const material of materials) {
      if (!(material instanceof THREE.MeshStandardMaterial) || processed.has(material) || !material.map) continue;
      processed.add(material);
      const binding = findFactionMaskBinding(material.map, bindings);
      const sourceMask = binding ? loadedMasks.get(binding.maskUrl) : undefined;
      if (!binding || !sourceMask) continue;
      const mask = sourceMask.clone();
      mask.wrapS = material.map.wrapS;
      mask.wrapT = material.map.wrapT;
      mask.offset.copy(material.map.offset);
      mask.repeat.copy(material.map.repeat);
      mask.center.copy(material.map.center);
      mask.rotation = material.map.rotation;
      mask.matrixAutoUpdate = material.map.matrixAutoUpdate;
      mask.matrix.copy(material.map.matrix);
      mask.needsUpdate = true;
      const previousOnBeforeCompile = material.onBeforeCompile;
      const previousProgramCacheKey = material.customProgramCacheKey;
      material.onBeforeCompile = (shader, renderer) => {
        previousOnBeforeCompile.call(material, shader, renderer);
        shader.uniforms.wh3FactionMaskMap = { value: mask };
        shader.uniforms.wh3FactionPrimary = { value: primary };
        shader.uniforms.wh3FactionSecondary = { value: secondary };
        shader.uniforms.wh3FactionTertiary = { value: tertiary };
        shader.fragmentShader = shader.fragmentShader.replace(
          "#include <common>",
          `#include <common>\nuniform sampler2D wh3FactionMaskMap;\nuniform vec3 wh3FactionPrimary;\nuniform vec3 wh3FactionSecondary;\nuniform vec3 wh3FactionTertiary;`,
        );
        shader.fragmentShader = shader.fragmentShader.replace(
          "#include <map_fragment>",
          `#include <map_fragment>\nvec4 wh3FactionMaskValue = texture2D(wh3FactionMaskMap, vMapUv);\ndiffuseColor.rgb = mix(diffuseColor.rgb, diffuseColor.rgb * wh3FactionPrimary, wh3FactionMaskValue.r);\ndiffuseColor.rgb = mix(diffuseColor.rgb, diffuseColor.rgb * wh3FactionSecondary, wh3FactionMaskValue.g);\ndiffuseColor.rgb = mix(diffuseColor.rgb, diffuseColor.rgb * wh3FactionTertiary, wh3FactionMaskValue.b);`,
        );
      };
      const factionColourProgramKey = [
        colours.primary.toLowerCase(),
        colours.secondary.toLowerCase(),
        colours.tertiary.toLowerCase(),
      ].join("|");
      material.customProgramCacheKey = () =>
        `${previousProgramCacheKey.call(material)}|wh3-faction-colours|${binding.maskUrl}|${factionColourProgramKey}`;
      material.needsUpdate = true;
      restores.push({
        material,
        onBeforeCompile: previousOnBeforeCompile,
        customProgramCacheKey: previousProgramCacheKey,
        mask,
      });
    }
  });
  return () => {
    for (const restore of restores) {
      restore.material.onBeforeCompile = restore.onBeforeCompile;
      restore.material.customProgramCacheKey = restore.customProgramCacheKey;
      restore.material.needsUpdate = true;
      restore.mask.dispose();
    }
    for (const texture of loadedMasks.values()) texture.dispose();
  };
};

const getPainterFactionOptions = (...contexts: Array<UnitPainterUnitVariantContext | undefined>) =>
  Array.from(
    new Set(
      contexts
        .flatMap((context) => [
          ...(context?.availableFactions || []),
          ...(context?.factionColours || []).map((set) => set.faction),
          ...(context?.unitVariantColours || []).map((set) => set.faction),
        ])
        .map((faction) => faction.trim())
        .filter(Boolean),
    ),
  ).sort((first, second) => first.localeCompare(second));

const getDefaultFactionPreviewFaction = (context?: UnitPainterUnitVariantContext) => {
  if (!context) return "";
  if (context.faction.trim()) return context.faction;
  return (
    context.availableFactions?.find((faction) => !!faction.trim()) ??
    context.factionColours?.find((set) => !!set.faction.trim())?.faction ??
    context.unitVariantColours?.find((set) => !!set.faction.trim())?.faction ??
    ""
  );
};

const VisualsModelPreview = memo((props: VisualsModelPreviewProps) => {
  // This component drives a three.js scene imperatively, changing scene objects in place through refs, which
  // React Compiler would treat as unchanged. Keep it uncompiled.
  "use no memo";
  const {
    assetPath,
    animationProfile = "ground",
    isActive = true,
    showWireframe = true,
    unsyncedAnimations = true,
    variantMeshSessionId,
    variantMeshSessionType = "unitViewer",
    companionModels,
    primaryModelRole,
    primaryModelCount,
    primaryAnimationTable,
    unitVariantContext,
    enablePainting = false,
    hiddenComponentBindings,
    onVariantStateChange,
    variantSelectionRequest,
    mods: modsOverride,
    sync,
    syncSide,
    onSettled,
  } = props;
  const localized = useLocalizations();
  const currentPresetMods = useAppSelector((state) => state.app.currentPreset.mods);
  const isFeaturesForModdersEnabled = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);
  const enabledMods = useMemo(
    () =>
      modsOverride
        ? [...modsOverride]
        : currentPresetMods
            .filter((mod) => mod.isEnabled)
            .map(({ name, path, loadOrder }) => ({ name, path, loadOrder })),
    [currentPresetMods, modsOverride],
  );
  const syncRef = useRef(sync);
  syncRef.current = sync;
  const syncSideRef = useRef(syncSide);
  syncSideRef.current = syncSide;
  const onSettledRef = useRef(onSettled);
  onSettledRef.current = onSettled;
  const loadedBoxRef = useRef<THREE.Box3 | undefined>(undefined);
  const mountRef = useRef<HTMLDivElement>(null);
  const contextRef = useRef<ThreePreviewContext | null>(null);
  const previewResourceSessionRef = useRef<PreviewResourceSession | null>(null);
  const paintRootRef = useRef<THREE.Object3D | null>(null);
  const paintSessionRef = useRef<ReturnType<typeof createUnitPainterSession> | null>(null);
  const decalFileInputRef = useRef<HTMLInputElement>(null);
  const decalReplaceFileInputRef = useRef<HTMLInputElement>(null);
  const pendingDecalRef = useRef<UnitPainterDecalSource>(undefined);
  const paintSelectionHelperRef = useRef<THREE.Mesh[]>([]);
  const paintHoverHelperRef = useRef<THREE.Mesh | null>(null);
  const paintHoverKeyRef = useRef("");
  const textureLinkedHoverSinkRef = useRef<(hover?: UnitPainterTextureHover) => void>(undefined);
  const textureToModelHoverRef = useRef<(hover?: { textureId: string; x: number; y: number }) => void>(undefined);
  const painterEnabledRef = useRef(false);
  const paintViewModeRef = useRef<"model" | "split" | "texture">("model");
  const paintIsolationModeRef = useRef<UnitPainterIsolationMode>("off");
  const eyedropperActiveRef = useRef(false);
  const selectToolModeRef = useRef<UnitPainterSelectMode>(undefined);
  const similarToleranceRef = useRef(8);
  const symmetryEnabledRef = useRef(false);
  const paintScopeRef = useRef<UnitPainterSelectionScope>("all");
  const brushSettingsRef = useRef({
    radiusPx: 24,
    opacity: 0.9,
    hardness: 0.8,
    mode: "recolor" as UnitPainterBrushMode,
    color: { r: 196, g: 48, b: 48 },
  });
  const brushCursorRef = useRef<HTMLDivElement>(null);
  const brushHardnessCursorRef = useRef<HTMLDivElement>(null);
  const altEyedropperHeldRef = useRef(false);
  const lastPaintBrushModeRef = useRef<Exclude<UnitPainterBrushMode, "restore">>("recolor");
  const showWireframeRef = useRef(showWireframe);
  showWireframeRef.current = showWireframe;
  const hiddenComponentBindingsRef = useRef<readonly string[]>([]);
  hiddenComponentBindingsRef.current = hiddenComponentBindings ?? [];
  const [status, setStatus] = useState<"exporting" | "loading" | "ready" | "error">("exporting");
  const [error, setError] = useState<string | null>(null);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [animationLists, setAnimationLists] = useState<PreviewAnimationLists>(NO_ANIMATIONS);
  const [showAllAnimations, setShowAllAnimations] = useState(false);
  const showAllAnimationsRef = useRef(showAllAnimations);
  const [selectedAnimationPath, setSelectedAnimationPath] = useState("");
  const [animationCatalogReady, setAnimationCatalogReady] = useState(false);
  const [catalogDiagnostics, setCatalogDiagnostics] = useState<string[]>([]);
  const [variantCatalog, setVariantCatalog] = useState<VariantMeshCatalog>();
  const [variantCatalogReady, setVariantCatalogReady] = useState(!variantMeshSessionId);
  const [variantCatalogDiagnostics, setVariantCatalogDiagnostics] = useState<string[]>([]);
  const [variantSelections, setVariantSelections] = useState<Record<string, number>>({});
  const [clipDuration, setClipDuration] = useState(0);
  const [currentTime, setCurrentTime] = useState(0);
  const [isPlaying, setIsPlaying] = useState(true);
  const [animationSpeed, setAnimationSpeed] = useState(1);
  const [isPainterEnabled, setIsPainterEnabled] = useState(false);
  const [paintViewMode, setPaintViewMode] = useState<"model" | "split" | "texture">("model");
  const [paintTextureViewId, setPaintTextureViewId] = useState<string>();
  const [paintTexturePadding, setPaintTexturePadding] = useState(DEFAULT_PAINT_TEXTURE_PADDING);
  const [paintColor, setPaintColor] = useState(DEFAULT_PAINT_COLOR);
  const [paintColorHistory, setPaintColorHistory] = useState<string[]>([]);
  const [isPaintColorHistoryOpen, setIsPaintColorHistoryOpen] = useState(false);
  const [paintBrushRadius, setPaintBrushRadius] = useState(24);
  const [paintBrushOpacity, setPaintBrushOpacity] = useState(0.9);
  const [paintBrushHardness, setPaintBrushHardness] = useState(0.8);
  const [paintBrushMode, setPaintBrushMode] = useState<UnitPainterBrushMode>("recolor");
  const [isPaintEyedropperActive, setIsPaintEyedropperActive] = useState(false);
  const [paintSelectMode, setPaintSelectMode] = useState<UnitPainterSelectMode>();
  const [paintSimilarTolerance, setPaintSimilarTolerance] = useState(8);
  const [pendingDecal, setPendingDecal] = useState<UnitPainterDecalSource>();
  const [isPaintSymmetryEnabled, setIsPaintSymmetryEnabled] = useState(false);
  const [paintScope, setPaintScope] = useState<UnitPainterSelectionScope>("all");
  const [paintSelection, setPaintSelection] = useState<UnitPainterSelectionInfo>();
  const [paintIsolationMode, setPaintIsolationMode] = useState<UnitPainterIsolationMode>("off");
  const [paintSelectionVisualVersion, setPaintSelectionVisualVersion] = useState(0);
  const [paintTextureCount, setPaintTextureCount] = useState(-1);
  const [paintExportStatus, setPaintExportStatus] = useState("");
  const [paintPackPath, setPaintPackPath] = useState<string>();
  const initialFactionScopeDefaults = getPainterFactionScopeDefaults(unitVariantContext, assetPath);
  const [paintFactionScopeSource, setPaintFactionScopeSource] = useState<UnitPainterUnitVariantContext | undefined>(
    unitVariantContext,
  );
  const [isPaintFactionScoped, setIsPaintFactionScoped] = useState(false);
  const [paintFaction, setPaintFaction] = useState(unitVariantContext?.faction || "");
  const [paintFactionVariantName, setPaintFactionVariantName] = useState(initialFactionScopeDefaults.variantName);
  const [paintFactionVmdFilename, setPaintFactionVmdFilename] = useState(initialFactionScopeDefaults.vmdFilename);
  const [paintFactionNamesCustomized, setPaintFactionNamesCustomized] = useState(false);
  const [isPaintFactionAdvancedOpen, setIsPaintFactionAdvancedOpen] = useState(false);
  const [paintFactionScopeDirty, setPaintFactionScopeDirty] = useState(false);
  const [isPaintFactionColourPreviewEnabled, setIsPaintFactionColourPreviewEnabled] = useState(false);
  const [paintFactionPreviewFaction, setPaintFactionPreviewFaction] = useState(
    getDefaultFactionPreviewFaction(unitVariantContext),
  );
  const [paintFactionMaskBindings, setPaintFactionMaskBindings] = useState<UnitPainterFactionMaskBinding[]>([]);
  const [paintFactionPreviewError, setPaintFactionPreviewError] = useState("");
  const [paintExcludedPackPaths, setPaintExcludedPackPaths] = useState<string[]>([]);
  const [isPaintExporting, setIsPaintExporting] = useState(false);
  const [isPaintProjectOpening, setIsPaintProjectOpening] = useState(false);
  const [paintProjectReloadVersion, setPaintProjectReloadVersion] = useState(0);
  const [paintHistoryVersion, setPaintHistoryVersion] = useState(0);
  const [isPaintLayersOpen, setIsPaintLayersOpen] = useState(false);
  const pendingPaintProjectRef = useRef<UnitPainterProjectOpenResult | null>(null);
  const effectiveEnabledMods = useMemo(() => {
    if (paintExcludedPackPaths.length === 0) return enabledMods;
    const excluded = new Set(paintExcludedPackPaths.map((path) => path.replace(/\//g, "\\").toLowerCase()));
    return enabledMods.filter((mod) => !excluded.has(mod.path.replace(/\//g, "\\").toLowerCase()));
  }, [enabledMods, paintExcludedPackPaths]);
  const catalogLoadingRef = useRef(true);
  const isPlayingRef = useRef(true);
  const animationSpeedRef = useRef(1);
  const selectedAnimationPathRef = useRef("");
  const selectedClipKeyRef = useRef("");
  const selectedAnimationReferenceRef = useRef<VisualsModelPreviewAnimationReference | undefined>(undefined);
  const primaryAnimationRef = useRef<PrimaryAnimationState | null>(null);
  const animationSwapTokenRef = useRef(0);
  const clipCacheRef = useRef<PreviewClipCache | null>(null);
  const animationOptionsRef = useRef<PreviewAnimation[]>([]);
  /** The options of both lists, for the clip cache. */
  const knownAnimationsRef = useRef<PreviewAnimation[]>([]);
  const clipFetchContextRef = useRef<ClipFetchContext | null>(null);
  const [previewLoadTick, setPreviewLoadTick] = useState(0);
  const [animationReloadTick, setAnimationReloadTick] = useState(0);
  const pendingCameraViewRef = useRef<{ assetPath: string; view: CameraView } | null>(null);
  const loadedAnimationCatalogKeyRef = useRef<string>(undefined);
  const loadedVariantCatalogKeyRef = useRef<string>(undefined);
  const animationCatalogKey = useMemo(
    () => JSON.stringify([assetPath, animationProfile, effectiveEnabledMods, primaryAnimationTable ?? ""]),
    [animationProfile, assetPath, effectiveEnabledMods, primaryAnimationTable],
  );
  const variantCatalogKey = `${variantMeshSessionType}\0${variantMeshSessionId ?? ""}\0${assetPath}`;
  const hasListedAnimations = animationLists.listed.length > 0;
  const animationOptions = useMemo(
    () => (showAllAnimations || animationLists.listed.length === 0 ? animationLists.all : animationLists.listed),
    [animationLists, showAllAnimations],
  );
  const selectedAnimation = animationOptions.find((animation) => animation.key === selectedAnimationPath);
  const selectedAnimationReference = selectedAnimation?.reference;
  selectedAnimationPathRef.current = selectedAnimationPath;
  animationOptionsRef.current = animationOptions;
  knownAnimationsRef.current = [...animationLists.all, ...animationLists.listed];
  showAllAnimationsRef.current = showAllAnimations;
  const selectedClipKey = selectedAnimation?.clipKey ?? "";
  selectedClipKeyRef.current = selectedClipKey;
  selectedAnimationReferenceRef.current = selectedAnimationReference;
  const visibleWarnings = filterVisualsModelPreviewWarnings(warnings, isFeaturesForModdersEnabled);
  const paintColorValue = Number.parseInt(paintColor.slice(1), 16);
  const paintHasUnsavedChanges = (paintSessionRef.current?.hasUnsavedChanges ?? false) || paintFactionScopeDirty;
  const paintLayers: UnitPainterLayerInfo[] = paintSessionRef.current?.layers ?? [];
  const paintActiveLayerId = paintSessionRef.current?.activeLayerId ?? "";
  const paintActiveLayer = paintLayers.find((layer) => layer.id === paintActiveLayerId);
  const paintActiveLayerIndex = paintLayers.findIndex((layer) => layer.id === paintActiveLayerId);
  const paintActiveDecal = paintSessionRef.current?.activeDecalInfo;
  const paintFactionPreviewOptions = useMemo(() => getPainterFactionOptions(unitVariantContext), [unitVariantContext]);
  const paintFactionSaveOptions = useMemo(
    () => getPainterFactionOptions(paintFactionScopeSource, unitVariantContext),
    [paintFactionScopeSource, unitVariantContext],
  );
  const paintFactionPreviewResolution = useMemo(
    () => resolveFactionColourSet(unitVariantContext, paintFactionPreviewFaction),
    [paintFactionPreviewFaction, unitVariantContext],
  );
  const paintFactionPreviewColours = paintFactionPreviewResolution.colours;
  const canPreviewFactionColours =
    variantMeshSessionType === "unitViewer" && !!variantMeshSessionId && paintFactionPreviewOptions.length > 0;
  const paintRecentColors = paintColorHistory.slice(0, 8);
  const paintActiveDecalTint = paintActiveDecal
    ? `#${[paintActiveDecal.tint.r, paintActiveDecal.tint.g, paintActiveDecal.tint.b]
        .map((value) => Math.max(0, Math.min(255, value)).toString(16).padStart(2, "0"))
        .join("")}`
    : "#ffffff";
  void paintHistoryVersion;
  if (paintBrushMode !== "restore") lastPaintBrushModeRef.current = paintBrushMode;

  const rememberUsedPaintColor = (color: string) => {
    const normalized = color.toLowerCase();
    setPaintColorHistory((current) =>
      [normalized, ...current.filter((value) => value !== normalized)].slice(0, PAINT_COLOR_HISTORY_LIMIT),
    );
  };

  const choosePaintColor = (color: string) => {
    setPaintColor(color.toLowerCase());
  };

  const choosePaintSelectMode = (next: UnitPainterSelectMode | undefined) => {
    selectToolModeRef.current = next;
    setPaintSelectMode(next);
    setIsPaintEyedropperActive(false);
    clearPaintHoverVisual();
  };

  const loadDecalFile = (file?: File) => {
    if (!file) return;
    void (async () => {
      try {
        const source = await decodeUnitPainterDecalFile(file);
        pendingDecalRef.current = source;
        setPendingDecal(source);
        selectToolModeRef.current = undefined;
        setPaintSelectMode(undefined);
        setIsPaintEyedropperActive(false);
        setPaintExportStatus(`Click the model or texture to place '${source.name}'.`);
      } catch (decalError) {
        pendingDecalRef.current = undefined;
        setPendingDecal(undefined);
        setPaintExportStatus(decalError instanceof Error ? decalError.message : "Failed to load decal image.");
      } finally {
        if (decalFileInputRef.current) decalFileInputRef.current.value = "";
      }
    })();
  };

  const replaceActiveDecalFile = (file?: File) => {
    if (!file) return;
    void (async () => {
      try {
        const source = await decodeUnitPainterDecalFile(file);
        if (paintSessionRef.current?.replaceActiveDecalSource(source)) {
          setPaintExportStatus("");
          setPaintHistoryVersion((value) => value + 1);
        }
      } catch (decalError) {
        setPaintExportStatus(decalError instanceof Error ? decalError.message : "Failed to replace decal image.");
      } finally {
        if (decalReplaceFileInputRef.current) decalReplaceFileInputRef.current.value = "";
      }
    })();
  };

  const finishDecalPlacement = () => {
    pendingDecalRef.current = undefined;
    setPendingDecal(undefined);
    setPaintExportStatus("");
    setPaintHistoryVersion((value) => value + 1);
  };

  const updateDecalAndRefresh = (patch: UnitPainterDecalPatch, recordHistory = true) => {
    if (paintSessionRef.current?.updateActiveDecal(patch, recordHistory)) {
      setPaintExportStatus("");
      setPaintHistoryVersion((value) => value + 1);
      return true;
    }
    return false;
  };

  const resizeActiveDecal = (widthU: number, recordHistory = true) => {
    const decal = paintSessionRef.current?.activeDecalInfo;
    if (!decal) return false;
    const aspect = decal.heightV / Math.max(decal.widthU, 0.001);
    return updateDecalAndRefresh({ widthU, heightV: Math.max(0.001, widthU * aspect) }, recordHistory);
  };

  const finishActiveDecalControlGesture = () => {
    if (paintSessionRef.current?.endActiveDecalTransform()) {
      setPaintExportStatus("");
      setPaintHistoryVersion((value) => value + 1);
    }
  };

  painterEnabledRef.current = enablePainting && isPainterEnabled && status === "ready";
  paintViewModeRef.current = paintViewMode;
  paintIsolationModeRef.current = paintIsolationMode;
  eyedropperActiveRef.current = isPaintEyedropperActive;
  selectToolModeRef.current = paintSelectMode;
  similarToleranceRef.current = paintSimilarTolerance;
  pendingDecalRef.current = pendingDecal;
  symmetryEnabledRef.current = paintViewMode !== "texture" && isPaintSymmetryEnabled;
  paintScopeRef.current = paintScope;
  brushSettingsRef.current = {
    radiusPx: paintBrushRadius,
    opacity: paintBrushOpacity,
    hardness: paintBrushHardness,
    mode: paintBrushMode,
    color: {
      r: (paintColorValue >> 16) & 0xff,
      g: (paintColorValue >> 8) & 0xff,
      b: paintColorValue & 0xff,
    },
  };

  const clearPaintSelectionVisual = () => {
    for (const overlay of paintSelectionHelperRef.current) disposePainterSurfaceOverlay(overlay);
    paintSelectionHelperRef.current = [];
  };

  const clearPaintHoverVisual = () => {
    disposePainterSurfaceOverlay(paintHoverHelperRef.current);
    paintHoverHelperRef.current = null;
    paintHoverKeyRef.current = "";
  };

  const showPaintHoverSurface = (surface: UnitPainterSurfaceHighlight | undefined) => {
    if (!surface) {
      clearPaintHoverVisual();
      return;
    }
    if (paintHoverKeyRef.current === surface.key && paintHoverHelperRef.current) return;
    clearPaintHoverVisual();
    paintHoverHelperRef.current = createPainterSurfaceOverlay(surface, 0.16);
    paintHoverKeyRef.current = surface.key;
  };

  const refreshPaintSelectionVisual = (scope: UnitPainterSelectionScope = paintScopeRef.current) => {
    clearPaintSelectionVisual();
    if (scope !== "all" && scope !== "similar") {
      for (const surface of paintSessionRef.current?.getSelectionSurfaceHighlights(scope) ?? []) {
        paintSelectionHelperRef.current.push(createPainterSurfaceOverlay(surface, 0.34));
      }
    }
    setPaintSelectionVisualVersion((value) => value + 1);
  };

  const updatePaintHoverVisual = (intersection?: THREE.Intersection<THREE.Object3D>) => {
    const selectMode = selectToolModeRef.current;
    if (!selectMode || selectMode === "similar" || !intersection) {
      clearPaintHoverVisual();
      return;
    }
    showPaintHoverSurface(paintSessionRef.current?.getIntersectionSurfaceHighlight(intersection, selectMode));
  };

  textureToModelHoverRef.current = (hover) => {
    if (!hover) {
      clearPaintHoverVisual();
      return;
    }
    const session = paintSessionRef.current;
    if (!session) {
      clearPaintHoverVisual();
      return;
    }
    const hoverScope =
      selectToolModeRef.current ?? (paintScopeRef.current === "all" ? "island" : paintScopeRef.current);
    if (hoverScope === "similar") {
      clearPaintHoverVisual();
      return;
    }
    showPaintHoverSurface(session.getTexturePointSurfaceHighlight(hover.textureId, hover.x, hover.y, hoverScope));
  };

  const clearPaintSelection = () => {
    paintSessionRef.current?.clearSelection();
    clearPaintSelectionVisual();
    clearPaintHoverVisual();
    setPaintSelection(undefined);
    setPaintIsolationMode("off");
    setPaintScope("all");
    paintScopeRef.current = "all";
    selectToolModeRef.current = undefined;
    setPaintSelectMode(undefined);
  };

  const selectPaintIntersection = (
    intersection: THREE.Intersection<THREE.Object3D>,
    operation: "replace" | "add" | "toggle" = "replace",
  ) => {
    const session = paintSessionRef.current;
    const selectMode = selectToolModeRef.current;
    if (!session || !selectMode) return false;

    let clicked = false;
    if (selectMode === "similar") {
      clicked = session.selectSimilarIntersection(intersection, similarToleranceRef.current, operation);
    } else {
      // Never fall back from Select Island to the whole material. If the hit has no
      // resolvable UV island, leave the current selection untouched.
      const surface = session.getIntersectionSurfaceHighlight(intersection, selectMode);
      if (!surface) return false;
      clicked = !!session.selectIntersection(intersection, selectMode, operation);
    }
    if (!clicked) return false;

    clearPaintHoverVisual();
    const selection = session.selectionInfo;
    setPaintSelection(selection);
    if (selection) {
      setPaintTextureViewId(selection.textureId);
      setPaintScope(selectMode);
      paintScopeRef.current = selectMode;
    } else {
      setPaintScope("all");
      paintScopeRef.current = "all";
    }
    refreshPaintSelectionVisual(selection ? selectMode : "all");
    setPaintHistoryVersion((value) => value + 1);
    return true;
  };

  useEffect(() => {
    const mount = mountRef.current;
    if (!mount) return;

    const scene = new THREE.Scene();
    scene.background = new THREE.Color(0x111827);

    const camera = new THREE.PerspectiveCamera(35, 1, 0.01, 1000);
    camera.position.set(2, 1.5, 2);

    const renderer = new THREE.WebGLRenderer({ antialias: true, alpha: false });
    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    renderer.outputColorSpace = THREE.SRGBColorSpace;
    renderer.toneMapping = THREE.ACESFilmicToneMapping;
    renderer.toneMappingExposure = 1;
    // Imported game meshes often contain thin/double-sided surfaces. With no ground receiver in
    // this preview, shadow maps only add self-shadow artifacts that are not present in-game.
    renderer.domElement.className = "block h-full w-full";
    mount.appendChild(renderer.domElement);

    // WH3AssetHost uses a low-latency raw RGBA + Zstd KTX2 flavor for
    // previews. The compatibility loader handles that format directly and
    // delegates standards-compliant Basis/UASTC KTX2 to Three's KTX2Loader.
    const ktx2Loader = new Wh3Ktx2Loader(renderer);
    ktx2Loader.detectSupport(renderer);
    // Passthrough block-compressed DDS textures (BC1-BC7) are uploaded as-is with their mip chain.
    const ddsLoader = Wh3DdsLoader.fromRenderer(renderer);

    const clearHostSessionCache = () => {
      const resourceSession = previewResourceSessionRef.current;
      if (resourceSession) {
        disposePreviewResourcePool(resourceSession.pool);
        previewResourceSessionRef.current = null;
      }
      ktx2Loader.clearRawTextureDataCache();
    };
    const removeHostResetListener = window.api?.onWh3AssetHostReset?.(clearHostSessionCache);

    const controls = new OrbitControls(camera, renderer.domElement);
    controls.enableDamping = true;
    controls.dampingFactor = 0.08;
    controls.screenSpacePanning = true;

    const hemisphereLight = new THREE.HemisphereLight(0xffffff, 0x334155, 2.2);
    scene.add(hemisphereLight);

    const keyLight = new THREE.DirectionalLight(0xffffff, 3.5);
    keyLight.position.set(4, 7, 5);
    scene.add(keyLight);

    const fillLight = new THREE.DirectionalLight(0xbfd7ff, 1.4);
    fillLight.position.set(-4, 3, -2);
    scene.add(fillLight);

    const grid = new THREE.GridHelper(10, 20, 0x4b5563, 0x273244);
    grid.visible = showWireframeRef.current;
    scene.add(grid);

    const context: ThreePreviewContext = {
      scene,
      camera,
      renderer,
      ktx2Loader,
      ddsLoader,
      controls,
      grid,
      mixers: [],
      actions: [],
      isPlaying: true,
      afterNextRender: null,
    };
    contextRef.current = context;

    const raycaster = new THREE.Raycaster();
    const symmetryRaycaster = new THREE.Raycaster();
    raycaster.firstHitOnly = true;
    symmetryRaycaster.firstHitOnly = true;
    const symmetryCamera = new THREE.PerspectiveCamera();
    const mirroredRay = new THREE.Ray();
    const pointer = new THREE.Vector2();
    const lastPaintPoint = new THREE.Vector2();
    const altOrbitStart = new THREE.Vector2();
    const altOrbitLast = new THREE.Vector2();
    const orbitOffset = new THREE.Vector3();
    const orbitSpherical = new THREE.Spherical();
    let hasLastPaintPoint = false;
    let lastPaintIntersection: THREE.Intersection<THREE.Object3D> | undefined;
    let lastMirroredPaintIntersection: THREE.Intersection<THREE.Object3D> | undefined;
    let distanceSinceLastPaintStamp = 0;
    let isPainting = false;
    let activePointerId: number | undefined;
    let activeStrokeColor = "";
    let activeStrokeMode: UnitPainterBrushMode | undefined;
    let activeStrokeProfile: PainterStrokeRuntimeProfile | undefined;
    let activeDecalPointerId: number | undefined;
    let altOrbitPointerId: number | undefined;
    let isAltOrbiting = false;

    const updateBrushCursor = (event: PointerEvent, visible = true) => {
      const cursor = brushCursorRef.current;
      const hardnessCursor = brushHardnessCursorRef.current;
      if (!cursor) return;
      if (!visible || !painterEnabledRef.current) {
        cursor.style.display = "none";
        return;
      }

      const rect = renderer.domElement.getBoundingClientRect();
      const eyedropperActive = event.altKey || altEyedropperHeldRef.current || eyedropperActiveRef.current;
      const selectMode = selectToolModeRef.current;
      const decalToolActive = !!pendingDecalRef.current || !!paintSessionRef.current?.activeDecalInfo;
      const precisionToolActive = eyedropperActive || !!selectMode || decalToolActive;
      const radius = precisionToolActive ? 5 : brushSettingsRef.current.radiusPx;
      const cursorColor = eyedropperActive
        ? "#67e8f9"
        : decalToolActive
          ? "#facc15"
          : selectMode === "island"
            ? "#a78bfa"
            : selectMode === "material"
              ? "#22d3ee"
              : brushSettingsRef.current.mode === "restore"
                ? "#f59e0b"
                : "rgba(255,255,255,0.9)";

      cursor.style.display = "block";
      cursor.style.width = `${radius * 2}px`;
      cursor.style.height = `${radius * 2}px`;
      cursor.style.borderColor = cursorColor;
      cursor.style.transform = `translate(${event.clientX - rect.left - radius}px, ${
        event.clientY - rect.top - radius
      }px)`;

      if (hardnessCursor) {
        const hardness = Math.max(0, Math.min(1, brushSettingsRef.current.hardness));
        if (precisionToolActive || hardness <= 0.01 || hardness >= 0.99) {
          hardnessCursor.style.display = "none";
        } else {
          hardnessCursor.style.display = "block";
          hardnessCursor.style.width = `${radius * hardness * 2}px`;
          hardnessCursor.style.height = `${radius * hardness * 2}px`;
          hardnessCursor.style.borderColor = cursorColor;
        }
      }
    };

    const profilePaintCall = (stamps: number, mirrored: boolean, paint: () => void) => {
      const startedAt = performance.now();
      paint();
      const profile = activeStrokeProfile;
      if (!profile) return;
      profile.paintCpuMs += performance.now() - startedAt;
      profile.paintBatches += 1;
      if (mirrored) profile.mirroredStamps += stamps;
      else profile.primaryStamps += stamps;
    };

    const getPaintIntersection = (clientX: number, clientY: number) => {
      const root = paintRootRef.current;
      if (!root) return undefined;

      const rect = renderer.domElement.getBoundingClientRect();
      const localX = clientX - rect.left;
      const localY = clientY - rect.top;
      if (localX < 0 || localY < 0 || localX > rect.width || localY > rect.height) return undefined;

      const viewportHeight = Math.max(rect.height, 1);
      pointer.set((localX / Math.max(rect.width, 1)) * 2 - 1, -(localY / viewportHeight) * 2 + 1);
      raycaster.setFromCamera(pointer, camera);
      const isolationScope = paintScopeRef.current;
      const shouldPierceUnselected =
        paintIsolationModeRef.current !== "off" &&
        (isolationScope === "material" || isolationScope === "island") &&
        !!paintSessionRef.current;
      raycaster.firstHitOnly = !shouldPierceUnselected;
      const hits = raycaster.intersectObject(root, true);
      raycaster.firstHitOnly = true;
      const hit = shouldPierceUnselected
        ? hits.find((candidate) => paintSessionRef.current?.matchesSelectionScope(candidate, isolationScope))
        : hits[0];
      return hit ? { hit, viewportHeight } : undefined;
    };

    const getMirroredPaintIntersection = (
      projected: { hit: THREE.Intersection<THREE.Object3D>; viewportHeight: number },
      scope: UnitPainterSelectionScope,
    ) => {
      const session = paintSessionRef.current;
      const root = paintRootRef.current;
      if (!session || !root || !symmetryEnabledRef.current || !session.matchesSelectionScope(projected.hit, scope)) {
        return undefined;
      }

      mirrorRayAcrossObjectLocalX(raycaster.ray, root, mirroredRay);
      symmetryRaycaster.ray.copy(mirroredRay);
      symmetryRaycaster.near = raycaster.near;
      symmetryRaycaster.far = raycaster.far;
      const raycastStartedAt = performance.now();
      const mirroredHit = symmetryRaycaster.intersectObject(root, true)[0];
      if (activeStrokeProfile) {
        activeStrokeProfile.symmetryRaycasts += 1;
        activeStrokeProfile.symmetryRaycastMs += performance.now() - raycastStartedAt;
      }
      if (!mirroredHit) return undefined;
      if (
        mirroredHit.object === projected.hit.object &&
        mirroredHit.faceIndex === projected.hit.faceIndex &&
        mirroredHit.point.distanceToSquared(projected.hit.point) < 1e-8
      ) {
        return undefined;
      }

      symmetryCamera.fov = camera.fov;
      symmetryCamera.position.copy(mirroredRay.origin);
      symmetryCamera.updateProjectionMatrix();
      symmetryCamera.updateMatrixWorld(true);
      return mirroredHit;
    };

    /**
     * Raycast only the current pointer position. Intermediate brush stamps are
     * interpolated in texture/UV space when both endpoint hits resolve to the
     * same texture and UV island. This removes the scene-raycast multiplier from
     * dense brush spacing while preserving a safe endpoint fallback at seams.
     */
    const paintToPointer = (event: PointerEvent, flushTail = false) => {
      const session = paintSessionRef.current;
      const nextX = event.clientX;
      const nextY = event.clientY;
      const raycastStartedAt = performance.now();
      const projected = getPaintIntersection(nextX, nextY);
      if (activeStrokeProfile) {
        activeStrokeProfile.pointerEvents += 1;
        activeStrokeProfile.normalRaycasts += 1;
        activeStrokeProfile.normalRaycastMs += performance.now() - raycastStartedAt;
      }
      const scope = paintScopeRef.current;

      if (!hasLastPaintPoint) {
        if (projected && session) {
          profilePaintCall(1, false, () => {
            session.paintIntersection(
              projected.hit,
              brushSettingsRef.current,
              camera,
              projected.viewportHeight,
              brushSettingsRef.current.radiusPx,
              scope,
            );
          });
          const mirroredHit = getMirroredPaintIntersection(projected, scope);
          if (mirroredHit) {
            profilePaintCall(1, true, () => {
              session.paintIntersection(
                mirroredHit,
                brushSettingsRef.current,
                symmetryCamera,
                projected.viewportHeight,
                brushSettingsRef.current.radiusPx,
                "all",
              );
            });
          }
          lastPaintIntersection = projected.hit;
          lastMirroredPaintIntersection = mirroredHit;
        } else {
          lastPaintIntersection = undefined;
          lastMirroredPaintIntersection = undefined;
        }
        lastPaintPoint.set(nextX, nextY);
        hasLastPaintPoint = true;
        distanceSinceLastPaintStamp = 0;
        return projected;
      }

      const sampled = sampleUnitPainterStrokeSegment(
        lastPaintPoint.x,
        lastPaintPoint.y,
        nextX,
        nextY,
        getUnitPainterBrushSpacing(brushSettingsRef.current.radiusPx),
        distanceSinceLastPaintStamp,
      );
      const sampleAmounts = sampled.samples.map((sample) => sample.amount);
      if (flushTail && sampled.distanceSinceLastStamp > 0.5) {
        if (sampleAmounts.at(-1) !== 1) sampleAmounts.push(1);
        distanceSinceLastPaintStamp = 0;
      } else {
        distanceSinceLastPaintStamp = sampled.distanceSinceLastStamp;
      }

      const mirroredHit = projected ? getMirroredPaintIntersection(projected, scope) : undefined;

      if (projected && session && sampleAmounts.length > 0) {
        if (lastPaintIntersection) {
          profilePaintCall(sampleAmounts.length, false, () => {
            session.paintIntersectionSamples(
              lastPaintIntersection!,
              projected.hit,
              sampleAmounts,
              brushSettingsRef.current,
              camera,
              projected.viewportHeight,
              brushSettingsRef.current.radiusPx,
              scope,
            );
          });
        } else {
          profilePaintCall(1, false, () => {
            session.paintIntersection(
              projected.hit,
              brushSettingsRef.current,
              camera,
              projected.viewportHeight,
              brushSettingsRef.current.radiusPx,
              scope,
            );
          });
        }

        if (mirroredHit) {
          if (lastMirroredPaintIntersection) {
            profilePaintCall(sampleAmounts.length, true, () => {
              session.paintIntersectionSamples(
                lastMirroredPaintIntersection!,
                mirroredHit,
                sampleAmounts,
                brushSettingsRef.current,
                symmetryCamera,
                projected.viewportHeight,
                brushSettingsRef.current.radiusPx,
                "all",
              );
            });
          } else {
            profilePaintCall(1, true, () => {
              session.paintIntersection(
                mirroredHit,
                brushSettingsRef.current,
                symmetryCamera,
                projected.viewportHeight,
                brushSettingsRef.current.radiusPx,
                "all",
              );
            });
          }
        }
      }

      lastMirroredPaintIntersection = mirroredHit;
      lastPaintIntersection = projected?.hit;
      lastPaintPoint.set(nextX, nextY);
      return projected;
    };

    const brushColorToHex = () => {
      const { r, g, b } = brushSettingsRef.current.color;
      const toHex = (value: number) => Math.max(0, Math.min(255, value)).toString(16).padStart(2, "0");
      return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
    };

    const samplePaintColor = (clientX: number, clientY: number) => {
      const session = paintSessionRef.current;
      if (!session) return false;
      const projected = getPaintIntersection(clientX, clientY);
      const sampled = projected ? session.sampleIntersection(projected.hit) : undefined;
      if (!sampled) return false;
      const toHex = (value: number) => Math.max(0, Math.min(255, value)).toString(16).padStart(2, "0");
      choosePaintColor(`#${toHex(sampled.r)}${toHex(sampled.g)}${toHex(sampled.b)}`);
      return true;
    };

    const orbitPaintCamera = (deltaX: number, deltaY: number) => {
      const viewportHeight = Math.max(renderer.domElement.clientHeight, 1);
      orbitOffset.copy(camera.position).sub(controls.target);
      orbitSpherical.setFromVector3(orbitOffset);
      const radiansPerPixel = (2 * Math.PI * controls.rotateSpeed) / viewportHeight;
      orbitSpherical.theta -= deltaX * radiansPerPixel;
      orbitSpherical.phi -= deltaY * radiansPerPixel;
      orbitSpherical.makeSafe();
      orbitOffset.setFromSpherical(orbitSpherical);
      camera.position.copy(controls.target).add(orbitOffset);
      camera.lookAt(controls.target);
      camera.updateMatrixWorld();
      controls.update();
    };

    const finishAltOrbitGesture = (event?: PointerEvent, canceled = false) => {
      if (altOrbitPointerId == null) return;
      if (!canceled && !isAltOrbiting && event) samplePaintColor(event.clientX, event.clientY);
      if (renderer.domElement.hasPointerCapture(altOrbitPointerId)) {
        renderer.domElement.releasePointerCapture(altOrbitPointerId);
      }
      altOrbitPointerId = undefined;
      isAltOrbiting = false;
      controls.enabled = true;
    };

    const finishPaintStroke = (event?: PointerEvent) => {
      if (!isPainting) return;
      isPainting = false;
      hasLastPaintPoint = false;
      lastPaintIntersection = undefined;
      lastMirroredPaintIntersection = undefined;
      distanceSinceLastPaintStamp = 0;
      controls.enabled = true;
      const session = paintSessionRef.current;
      const changed = session?.endStroke() ?? false;
      const profile = activeStrokeProfile;
      activeStrokeProfile = undefined;
      if (profile && session) {
        const gpu = session.lastStrokeGpuProfile;
        const durationMs = performance.now() - profile.startedAt;
        const round = (value: number) => Number(value.toFixed(2));
        console.log("[UnitPainterProfile] 3D stroke", {
          changed,
          viewMode: paintViewModeRef.current,
          symmetry: symmetryEnabledRef.current,
          durationMs: round(durationMs),
          pointerEvents: profile.pointerEvents,
          normalRaycasts: profile.normalRaycasts,
          normalRaycastMs: round(profile.normalRaycastMs),
          symmetryRaycasts: profile.symmetryRaycasts,
          symmetryRaycastMs: round(profile.symmetryRaycastMs),
          paintBatches: profile.paintBatches,
          primaryStamps: profile.primaryStamps,
          mirroredStamps: profile.mirroredStamps,
          paintCpuMs: round(profile.paintCpuMs),
          renderFrames: profile.renderFrames,
          renderCpuMs: round(profile.renderCpuMs),
          avgRenderCpuMs: round(profile.renderFrames > 0 ? profile.renderCpuMs / profile.renderFrames : 0),
          maxRenderCpuMs: round(profile.maxRenderCpuMs),
          bvhRefitPasses: profile.bvhRefitPasses,
          bvhRefits: profile.bvhRefits,
          bvhRefitMs: round(profile.bvhRefitMs),
          avgBvhRefitMs: round(profile.bvhRefitPasses > 0 ? profile.bvhRefitMs / profile.bvhRefitPasses : 0),
          maxBvhRefitMs: round(profile.maxBvhRefitMs),
          gpuUpdateRanges: gpu.updateRanges,
          gpuUpdateMiB: round(gpu.updateBytes / 1024 / 1024),
        });
      }
      if (changed) {
        setPaintHistoryVersion((value) => value + 1);
        if (activeStrokeMode !== "restore" && activeStrokeColor) {
          rememberUsedPaintColor(activeStrokeColor);
        }
      }
      activeStrokeColor = "";
      activeStrokeMode = undefined;
      if (event && activePointerId != null && renderer.domElement.hasPointerCapture(activePointerId)) {
        renderer.domElement.releasePointerCapture(activePointerId);
      }
      activePointerId = undefined;
    };

    const finishDecalTransform = (event?: PointerEvent) => {
      if (activeDecalPointerId == null) return;
      if (renderer.domElement.hasPointerCapture(activeDecalPointerId)) {
        renderer.domElement.releasePointerCapture(activeDecalPointerId);
      }
      activeDecalPointerId = undefined;
      controls.enabled = true;
      if (paintSessionRef.current?.endActiveDecalTransform()) {
        setPaintExportStatus("");
        setPaintHistoryVersion((value) => value + 1);
      }
      if (event) updateBrushCursor(event);
    };

    const onPointerDown = (event: PointerEvent) => {
      updateBrushCursor(event);
      const session = paintSessionRef.current;
      if (!painterEnabledRef.current || event.button !== 0 || !session) return;

      // Alt+click remains the temporary eyedropper, but Alt+drag crosses a small
      // threshold and becomes a camera orbit without leaving paint mode.
      if (event.altKey || altEyedropperHeldRef.current) {
        event.preventDefault();
        event.stopImmediatePropagation();
        altOrbitPointerId = event.pointerId;
        altOrbitStart.set(event.clientX, event.clientY);
        altOrbitLast.copy(altOrbitStart);
        isAltOrbiting = false;
        controls.enabled = false;
        renderer.domElement.setPointerCapture(event.pointerId);
        clearPaintHoverVisual();
        return;
      }

      if (eyedropperActiveRef.current) {
        event.preventDefault();
        event.stopImmediatePropagation();
        if (samplePaintColor(event.clientX, event.clientY)) setIsPaintEyedropperActive(false);
        return;
      }

      if (selectToolModeRef.current) {
        event.preventDefault();
        event.stopImmediatePropagation();
        const projected = getPaintIntersection(event.clientX, event.clientY);
        const operation = event.ctrlKey ? "toggle" : event.shiftKey ? "add" : "replace";
        if (projected && selectPaintIntersection(projected.hit, operation) && operation === "replace") {
          choosePaintSelectMode(undefined);
        }
        return;
      }

      const pendingDecal = pendingDecalRef.current;
      if (pendingDecal) {
        event.preventDefault();
        event.stopImmediatePropagation();
        const projected = getPaintIntersection(event.clientX, event.clientY);
        const layerId = projected ? session.addDecalLayerAtIntersection(projected.hit, pendingDecal) : undefined;
        if (layerId) {
          pendingDecalRef.current = undefined;
          setPendingDecal(undefined);
          const decal = session.activeDecalInfo;
          if (decal) setPaintTextureViewId(decal.targetTextureId);
          setPaintExportStatus("");
          setPaintHistoryVersion((value) => value + 1);
        }
        return;
      }

      if (session.activeDecalInfo) {
        event.preventDefault();
        event.stopImmediatePropagation();
        const projected = getPaintIntersection(event.clientX, event.clientY);
        if (!projected || !session.beginActiveDecalTransform()) return;
        if (!session.moveActiveDecalToIntersection(projected.hit, true)) {
          session.endActiveDecalTransform();
          return;
        }
        activeDecalPointerId = event.pointerId;
        controls.enabled = false;
        renderer.domElement.setPointerCapture(event.pointerId);
        setPaintExportStatus("");
        return;
      }

      event.preventDefault();
      event.stopImmediatePropagation();
      isPainting = true;
      hasLastPaintPoint = false;
      distanceSinceLastPaintStamp = 0;
      activePointerId = event.pointerId;
      activeStrokeColor = brushColorToHex();
      activeStrokeMode = brushSettingsRef.current.mode;
      activeStrokeProfile = {
        startedAt: performance.now(),
        pointerEvents: 0,
        normalRaycasts: 0,
        normalRaycastMs: 0,
        symmetryRaycasts: 0,
        symmetryRaycastMs: 0,
        paintBatches: 0,
        primaryStamps: 0,
        mirroredStamps: 0,
        paintCpuMs: 0,
        renderFrames: 0,
        renderCpuMs: 0,
        maxRenderCpuMs: 0,
        bvhRefitPasses: 0,
        bvhRefits: 0,
        bvhRefitMs: 0,
        maxBvhRefitMs: 0,
      };
      controls.enabled = false;
      renderer.domElement.setPointerCapture(event.pointerId);
      session.beginStroke();
      paintToPointer(event);
    };

    const onPointerMove = (event: PointerEvent) => {
      updateBrushCursor(event);

      if (event.pointerId === altOrbitPointerId) {
        event.preventDefault();
        event.stopImmediatePropagation();
        if (!isAltOrbiting) {
          const totalDistance = Math.hypot(event.clientX - altOrbitStart.x, event.clientY - altOrbitStart.y);
          if (totalDistance >= ALT_ORBIT_DRAG_THRESHOLD_PX) isAltOrbiting = true;
        }
        if (isAltOrbiting) {
          orbitPaintCamera(event.clientX - altOrbitLast.x, event.clientY - altOrbitLast.y);
        }
        altOrbitLast.set(event.clientX, event.clientY);
        textureLinkedHoverSinkRef.current?.(undefined);
        return;
      }

      if (event.pointerId === activeDecalPointerId) {
        event.preventDefault();
        event.stopImmediatePropagation();
        const projected = getPaintIntersection(event.clientX, event.clientY);
        if (projected && paintSessionRef.current?.moveActiveDecalToIntersection(projected.hit, true)) {
          setPaintExportStatus("");
        }
        return;
      }

      const needsLinkedHover = paintViewModeRef.current === "split";
      if (isPainting && event.pointerId === activePointerId) {
        event.preventDefault();
        event.stopImmediatePropagation();
        const projected = paintToPointer(event);
        if (needsLinkedHover) {
          const session = paintSessionRef.current;
          const hoverScope = paintScopeRef.current === "all" ? "island" : paintScopeRef.current;
          textureLinkedHoverSinkRef.current?.(
            projected?.hit && session ? session.getIntersectionTextureHover(projected.hit, hoverScope) : undefined,
          );
        }
        return;
      }

      const needsSelectionHover = !!selectToolModeRef.current;
      if (needsSelectionHover || needsLinkedHover) {
        const projected = getPaintIntersection(event.clientX, event.clientY);
        if (needsSelectionHover) updatePaintHoverVisual(projected?.hit);
        if (needsLinkedHover) {
          const session = paintSessionRef.current;
          const hoverScope =
            selectToolModeRef.current ?? (paintScopeRef.current === "all" ? "island" : paintScopeRef.current);
          textureLinkedHoverSinkRef.current?.(
            projected?.hit && session ? session.getIntersectionTextureHover(projected.hit, hoverScope) : undefined,
          );
        }
      }
    };

    const onPointerUp = (event: PointerEvent) => {
      if (event.pointerId === altOrbitPointerId) {
        event.preventDefault();
        event.stopImmediatePropagation();
        finishAltOrbitGesture(event);
        return;
      }
      if (event.pointerId === activeDecalPointerId) {
        event.preventDefault();
        event.stopImmediatePropagation();
        finishDecalTransform(event);
        return;
      }
      if (!isPainting || event.pointerId !== activePointerId) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      paintToPointer(event, true);
      finishPaintStroke(event);
    };

    const onPointerCancel = (event: PointerEvent) => {
      if (event.pointerId === altOrbitPointerId) {
        finishAltOrbitGesture(event, true);
        return;
      }
      if (event.pointerId === activeDecalPointerId) {
        finishDecalTransform(event);
        return;
      }
      finishPaintStroke(event);
    };
    const onPointerLeave = (event: PointerEvent) => {
      textureLinkedHoverSinkRef.current?.(undefined);
      if (!isPainting && activeDecalPointerId == null) {
        updateBrushCursor(event, false);
        clearPaintHoverVisual();
      }
    };

    renderer.domElement.addEventListener("pointerdown", onPointerDown, true);
    renderer.domElement.addEventListener("pointermove", onPointerMove, true);
    renderer.domElement.addEventListener("pointerup", onPointerUp, true);
    renderer.domElement.addEventListener("pointercancel", onPointerCancel, true);
    renderer.domElement.addEventListener("pointerleave", onPointerLeave, true);

    const resize = () => {
      const width = Math.max(mount.clientWidth, 1);
      const height = Math.max(mount.clientHeight, 1);
      renderer.setSize(width, height, false);
      camera.aspect = width / height;
      camera.updateProjectionMatrix();
    };
    resize();
    const resizeObserver = new ResizeObserver(resize);
    resizeObserver.observe(mount);

    let isVisible = true;
    const intersectionObserver = new IntersectionObserver((entries) => {
      isVisible = entries[0]?.isIntersecting ?? true;
    });
    intersectionObserver.observe(mount);

    let previousFrameTime = performance.now();
    renderer.setAnimationLoop((timestamp) => {
      const now = typeof timestamp === "number" ? timestamp : performance.now();
      const delta = Math.min(Math.max((now - previousFrameTime) / 1000, 0), 0.1);
      previousFrameTime = now;
      if (!isVisible) return;
      if (context.isPlaying) {
        for (const mixer of context.mixers) mixer.update(delta);
      }
      controls.update();
      const renderStartedAt = performance.now();
      renderer.render(scene, camera);
      const completedAt = performance.now();
      if (activeStrokeProfile) {
        const renderCpuMs = completedAt - renderStartedAt;
        activeStrokeProfile.renderFrames += 1;
        activeStrokeProfile.renderCpuMs += renderCpuMs;
        activeStrokeProfile.maxRenderCpuMs = Math.max(activeStrokeProfile.maxRenderCpuMs, renderCpuMs);
      }

      if (context.isPlaying && paintSessionRef.current) {
        const refitStartedAt = performance.now();
        const bvhRefits = paintSessionRef.current.refitRaycastAcceleration();
        if (activeStrokeProfile && bvhRefits > 0) {
          const bvhRefitMs = performance.now() - refitStartedAt;
          activeStrokeProfile.bvhRefitPasses += 1;
          activeStrokeProfile.bvhRefits += bvhRefits;
          activeStrokeProfile.bvhRefitMs += bvhRefitMs;
          activeStrokeProfile.maxBvhRefitMs = Math.max(activeStrokeProfile.maxBvhRefitMs, bvhRefitMs);
        }
      }
      const afterNextRender = context.afterNextRender;
      if (afterNextRender) {
        context.afterNextRender = null;
        afterNextRender({ renderMs: completedAt - renderStartedAt, completedAt });
      }
    });

    return () => {
      removeHostResetListener?.();
      intersectionObserver.disconnect();
      resizeObserver.disconnect();
      renderer.setAnimationLoop(null);
      for (const mixer of context.mixers) mixer.stopAllAction();
      context.mixers = [];
      context.actions = [];
      context.afterNextRender = null;
      finishPaintStroke();
      finishDecalTransform();
      finishAltOrbitGesture(undefined, true);
      paintSessionRef.current?.dispose();
      paintSessionRef.current = null;
      clearPaintSelectionVisual();
      clearPaintHoverVisual();
      textureLinkedHoverSinkRef.current?.(undefined);
      textureToModelHoverRef.current = undefined;
      paintRootRef.current = null;
      renderer.domElement.removeEventListener("pointerdown", onPointerDown, true);
      renderer.domElement.removeEventListener("pointermove", onPointerMove, true);
      renderer.domElement.removeEventListener("pointerup", onPointerUp, true);
      renderer.domElement.removeEventListener("pointercancel", onPointerCancel, true);
      renderer.domElement.removeEventListener("pointerleave", onPointerLeave, true);
      controls.dispose();
      disposeGrid(grid);
      clearHostSessionCache();
      ktx2Loader.dispose();
      renderer.dispose();
      renderer.forceContextLoss();
      if (renderer.domElement.parentElement === mount) mount.removeChild(renderer.domElement);
      contextRef.current = null;
    };
  }, []);

  useEffect(() => {
    const grid = contextRef.current?.grid;
    if (grid) grid.visible = showWireframe;
  }, [showWireframe]);

  // The animation loop renders every frame, so changing visibility needs no extra render request.
  useEffect(() => {
    applyComponentVisibility(primaryAnimationRef.current?.models ?? [], hiddenComponentBindings ?? []);
  }, [hiddenComponentBindings]);

  useEffect(() => {
    isPlayingRef.current = isPlaying;
    const context = contextRef.current;
    if (!context) return;
    context.isPlaying = isPlaying;
    for (const action of context.actions) action.paused = !isPlaying;
  }, [isPlaying]);

  useEffect(() => {
    animationSpeedRef.current = animationSpeed;
    for (const action of contextRef.current?.actions ?? []) action.timeScale = animationSpeed;
  }, [animationSpeed]);

  useEffect(() => {
    if (!isActive || loadedAnimationCatalogKeyRef.current === animationCatalogKey) return;

    let isCancelled = false;
    loadedAnimationCatalogKeyRef.current = undefined;
    catalogLoadingRef.current = true;
    setAnimationCatalogReady(false);
    setAnimationLists(NO_ANIMATIONS);
    setSelectedAnimationPath("");
    setCatalogDiagnostics([]);
    setClipDuration(0);
    setCurrentTime(0);

    const loadCatalog = async () => {
      try {
        const result = await getVisualsModelAnimationCatalog(assetPath, effectiveEnabledMods);
        if (isCancelled) return;
        const animations = (result.animations || [])
          .filter((animation) => animation.path?.trim())
          .map((reference, index) => ({
            key: getAnimationSelectionKey(reference, index),
            path: reference.path,
            label: getAnimationLabel(reference.path),
            reference,
            clipKey: getAnimationClipKey(reference),
          }))
          .sort(
            (first, second) =>
              first.label.localeCompare(second.label) ||
              first.path.localeCompare(second.path) ||
              (first.reference.fragmentPath ?? "").localeCompare(second.reference.fragmentPath ?? "") ||
              (first.reference.metadataPath ?? "").localeCompare(second.reference.metadataPath ?? "") ||
              first.key.localeCompare(second.key),
          );
        let binDefaultAnimation: (typeof animations)[number] | undefined;
        let listed: PreviewAnimation[] = [];
        let listedDefaultAnimation: PreviewAnimation | undefined;
        const preferredAnimationPath =
          result.animationDefaults?.[animationProfile]?.path ?? result.animationDefaults?.ground?.path;
        if (primaryAnimationTable && variantMeshSessionId) {
          const bin = await resolveBinAnimations(variantMeshSessionId, primaryAnimationTable, animationProfile);
          if (isCancelled) return;
          const binReference = bin.standing;
          console.log("[unit viewer] part animation", {
            role: "primary",
            table: primaryAnimationTable,
            ...binReference,
          });
          if (binReference) {
            const normalize = (value?: string | null) => (value ?? "").replaceAll("\\", "/").toLowerCase();
            // Match path AND fragment so the option carries this bin's metadata, not another bin's.
            const existing = animations.find(
              (animation) =>
                normalize(animation.path) === normalize(binReference.path) &&
                normalize(animation.reference.fragmentPath) === normalize(binReference.fragmentPath),
            );
            if (existing) binDefaultAnimation = existing;
            else {
              binDefaultAnimation = {
                key: getAnimationSelectionKey(binReference, animations.length),
                path: binReference.path,
                label: getAnimationLabel(binReference.path),
                reference: binReference,
                clipKey: getAnimationClipKey(binReference),
              };
              animations.push(binDefaultAnimation);
            }
          }
          listed = listBinAnimations(bin.entries ?? [], binReference).map((entry) => {
            const reference = { path: entry.path, fragmentPath: bin.fragmentPath, metadataPath: entry.metadataPath };
            return {
              key: ["bin", entry.category, entry.path, entry.metadataPath ?? ""].join("\0"),
              path: entry.path,
              label: `${formatAnimationSlot(entry.slot)} – ${getAnimationLabel(entry.path)}`,
              reference,
              clipKey: getAnimationClipKey(reference),
              category: entry.category,
            };
          });
          if (listed.length > 0) {
            listedDefaultAnimation =
              (binReference
                ? findMatchingAnimation(listed, binReference)
                : selectDefaultAnimation(listed, preferredAnimationPath)) ?? listed[0];
            listed = [NONE_ANIMATION, ...listed];
          }
        }
        const allDefaultAnimation = binDefaultAnimation ?? selectDefaultAnimation(animations, preferredAnimationPath);
        const defaultAnimation =
          showAllAnimationsRef.current || !listedDefaultAnimation ? allDefaultAnimation : listedDefaultAnimation;
        setAnimationLists({
          all: [NONE_ANIMATION, ...animations],
          listed,
          allDefaultKey: allDefaultAnimation?.key,
          listedDefaultKey: listedDefaultAnimation?.key,
        });
        setSelectedAnimationPath(defaultAnimation?.key || "");
        setCatalogDiagnostics(result.diagnostics || (result.error ? [result.error] : []));
        if (result.success) loadedAnimationCatalogKeyRef.current = animationCatalogKey;
      } catch (catalogError) {
        if (!isCancelled) {
          setAnimationLists({ all: [NONE_ANIMATION], listed: [] });
          setSelectedAnimationPath("");
          setCatalogDiagnostics([
            catalogError instanceof Error ? catalogError.message : "Unable to resolve model animations.",
          ]);
        }
      } finally {
        if (!isCancelled) {
          catalogLoadingRef.current = false;
          setAnimationCatalogReady(true);
        }
      }
    };

    void loadCatalog();
    return () => {
      isCancelled = true;
    };
  }, [
    animationCatalogKey,
    animationProfile,
    assetPath,
    effectiveEnabledMods,
    isActive,
    primaryAnimationTable,
    variantMeshSessionId,
  ]);

  useEffect(() => {
    if (!isActive || loadedVariantCatalogKeyRef.current === variantCatalogKey) return;

    let isCancelled = false;
    loadedVariantCatalogKeyRef.current = undefined;
    setVariantCatalog(undefined);
    setVariantCatalogDiagnostics([]);
    setVariantSelections({});
    setVariantCatalogReady(!variantMeshSessionId);
    if (!variantMeshSessionId) {
      loadedVariantCatalogKeyRef.current = variantCatalogKey;
      return;
    }

    const loadVariantCatalog = async () => {
      try {
        const result =
          variantMeshSessionType === "visuals"
            ? await window.api?.getVisualsVariantMeshCatalog(variantMeshSessionId, assetPath)
            : await window.api?.getUnitViewerVariantMeshCatalog(variantMeshSessionId, assetPath);
        if (isCancelled) return;
        if (!result?.success || !result.catalog) {
          throw new Error(result?.error || "Unable to resolve unit appearances.");
        }
        setVariantCatalog(result.catalog);
        setVariantCatalogDiagnostics(result.catalog.diagnostics);
        setVariantSelections(
          Object.fromEntries(result.catalog.slots.map((slot) => [slot.slotPath, slot.defaultChoiceIndex] as const)),
        );
        loadedVariantCatalogKeyRef.current = variantCatalogKey;
      } catch (catalogError) {
        if (!isCancelled) {
          setVariantCatalog(undefined);
          setVariantCatalogDiagnostics([
            catalogError instanceof Error ? catalogError.message : "Unable to resolve unit appearances.",
          ]);
        }
      } finally {
        if (!isCancelled) setVariantCatalogReady(true);
      }
    };

    void loadVariantCatalog();
    return () => {
      isCancelled = true;
    };
  }, [assetPath, isActive, variantCatalogKey, variantMeshSessionId, variantMeshSessionType]);

  const activeVariantSlots = useMemo(
    () =>
      variantCatalog
        ? getComparisonActiveVariantMeshSlots(variantCatalog, variantSelections).filter(
            (slot) => slot.choices.length > 1,
          )
        : [],
    [variantCatalog, variantSelections],
  );
  const allVariantSlots = useMemo(
    () => activeVariantSlots.filter((slot) => variantSelections[slot.slotPath] === ALL_VARIANTS),
    [activeVariantSlots, variantSelections],
  );
  const allVariantSlotPaths = useMemo(() => new Set(allVariantSlots.map((slot) => slot.slotPath)), [allVariantSlots]);
  const comparisonColumnSlot = allVariantSlots[0];
  const comparisonRowSlot = allVariantSlots[1];
  const comparisonLayerSlot = allVariantSlots[2];
  const comparisonColumnCount = comparisonColumnSlot?.choices.length ?? 1;
  const comparisonRowCount = comparisonRowSlot?.choices.length ?? 1;
  const comparisonLayerCount = comparisonLayerSlot?.choices.length ?? 1;
  const comparisonVariants = useMemo<ComparisonVariant[]>(() => {
    if (!variantCatalog) return [{ rowIndex: 0, columnIndex: 0, layerIndex: 0, selections: [] }];

    const columnChoices = comparisonColumnSlot?.choices ?? [undefined];
    const rowChoices = comparisonRowSlot?.choices ?? [undefined];
    const layerChoices = comparisonLayerSlot?.choices ?? [undefined];
    const variants: ComparisonVariant[] = [];

    layerChoices.forEach((layerChoice, layerIndex) => {
      rowChoices.forEach((rowChoice, rowIndex) => {
        columnChoices.forEach((columnChoice, columnIndex) => {
          const concreteSelections = Object.fromEntries(
            variantCatalog.slots.map((slot) => {
              const selected = variantSelections[slot.slotPath];
              return [
                slot.slotPath,
                selected == null || selected === ALL_VARIANTS ? slot.defaultChoiceIndex : selected,
              ];
            }),
          ) as Record<string, number>;
          if (comparisonColumnSlot && columnChoice) {
            concreteSelections[comparisonColumnSlot.slotPath] = columnChoice.index;
          }
          if (comparisonRowSlot && rowChoice) {
            concreteSelections[comparisonRowSlot.slotPath] = rowChoice.index;
          }
          if (comparisonLayerSlot && layerChoice) {
            concreteSelections[comparisonLayerSlot.slotPath] = layerChoice.index;
          }

          const selections = getActiveVariantMeshSlots(variantCatalog, concreteSelections).map((slot) => ({
            slotPath: slot.slotPath,
            choiceIndex: concreteSelections[slot.slotPath] ?? slot.defaultChoiceIndex,
          }));
          variants.push({ rowIndex, columnIndex, layerIndex, selections });
        });
      });
    });

    return variants;
  }, [comparisonColumnSlot, comparisonLayerSlot, comparisonRowSlot, variantCatalog, variantSelections]);
  const comparisonModelCount = comparisonVariants.length;

  const selectVariantChoice = (updates: readonly VariantMeshSelection[]) => {
    const context = contextRef.current;
    const involvesAll = updates.some((update) => {
      const slot = variantCatalog?.slots.find((candidate) => candidate.slotPath === update.slotPath);
      const previous = variantSelections[update.slotPath] ?? slot?.defaultChoiceIndex;
      return previous === ALL_VARIANTS || update.choiceIndex === ALL_VARIANTS;
    });
    if (status === "ready" && context && !involvesAll) {
      pendingCameraViewRef.current = { assetPath, view: captureCameraView(context) };
      if (sync && syncSide) sync.publishCamera(syncSide, captureCameraView(context));
    } else if (involvesAll) {
      pendingCameraViewRef.current = null;
    }
    setVariantSelections((current) => ({
      ...current,
      ...Object.fromEntries(updates.map((update) => [update.slotPath, update.choiceIndex])),
    }));
  };
  const selectVariantChoiceRef = useRef(selectVariantChoice);
  selectVariantChoiceRef.current = selectVariantChoice;

  const onVariantStateChangeRef = useRef(onVariantStateChange);
  onVariantStateChangeRef.current = onVariantStateChange;
  useEffect(() => {
    const rendered = new Set<string>();
    for (const variant of comparisonVariants) {
      for (const selection of variant.selections)
        rendered.add(`${selection.slotPath}/choice[${selection.choiceIndex}]`);
    }
    onVariantStateChangeRef.current?.({
      catalog: variantCatalog,
      isCatalogReady: variantCatalogReady,
      selections: variantSelections,
      renderedChoiceKeys: [...rendered],
    });
  }, [comparisonVariants, variantCatalog, variantCatalogReady, variantSelections]);

  const variantSelectionRequestId = variantSelectionRequest?.id;
  const variantSelectionRequestRef = useRef(variantSelectionRequest);
  variantSelectionRequestRef.current = variantSelectionRequest;
  useEffect(() => {
    const request = variantSelectionRequestRef.current;
    if (request && request.selections.length > 0) selectVariantChoiceRef.current(request.selections);
  }, [variantSelectionRequestId]);
  const comparisonTooLarge = comparisonModelCount > MAX_COMPARISON_MODELS;

  useEffect(() => {
    if (isActive || status !== "ready") return;
    const context = contextRef.current;
    if (!context || !assetPath) return;
    pendingCameraViewRef.current = { assetPath, view: captureCameraView(context) };
  }, [assetPath, isActive, status]);

  useEffect(() => {
    const context = contextRef.current;
    if (!sync || !syncSide || !context) return;
    const publish = () => sync.publishCamera(syncSide, captureCameraView(context));
    context.controls.addEventListener("change", publish);
    const leave = sync.join(syncSide, {
      box: () => loadedBoxRef.current,
      frame: (box) => frameBox(context, box),
      applyCamera: (view) => restoreCameraView(context, view),
      applyPlayback: ({ isPlaying, speed, animation, time }) => {
        if (isPlaying !== undefined) setIsPlaying(isPlaying);
        if (speed !== undefined) setAnimationSpeed(speed);
        if (animation) {
          let match = findMatchingAnimation(animationOptionsRef.current, animation);
          if (!match) {
            // The other side can pick a clip that only this side's other list has.
            match = findMatchingAnimation(knownAnimationsRef.current, animation);
            if (match) setShowAllAnimations(!showAllAnimationsRef.current);
          }
          if (match) setSelectedAnimationPath(match.key);
        }
        if (time !== undefined) {
          for (const action of context.actions) action.time = time;
          setCurrentTime(time);
        }
      },
    });
    return () => {
      context.controls.removeEventListener("change", publish);
      leave();
    };
  }, [sync, syncSide]);

  const toggleAllAnimations = (showAll: boolean) => {
    const next = showAll ? animationLists.all : animationLists.listed;
    // Keeps the animation (and so the loaded clip) where the other list has it, else takes that list's default.
    const defaultKey = showAll ? animationLists.allDefaultKey : animationLists.listedDefaultKey;
    const match =
      (selectedAnimation?.reference
        ? findMatchingAnimation(next, selectedAnimation.reference)
        : next.find((option) => !option.reference)) ?? next.find((option) => option.key === defaultKey);
    setShowAllAnimations(showAll);
    setSelectedAnimationPath(match?.key ?? "");
  };

  const renderAnimationOption = (animation: PreviewAnimation) => (
    <option key={animation.key} value={animation.key}>
      {animation.label}
    </option>
  );

  const publishPlayback = (change: PreviewSyncPlayback) => {
    if (sync && syncSide) sync.publishPlayback(syncSide, change);
  };

  useEffect(() => {
    if (!isActive || !animationCatalogReady || !variantCatalogReady || catalogLoadingRef.current) return;
    const context = contextRef.current;
    if (!context || !assetPath) return;
    if (pendingCameraViewRef.current?.assetPath !== assetPath) pendingCameraViewRef.current = null;

    let isCancelled = false;
    // Animation changes are swapped in by a separate effect; read the latest selection here.
    const initialAnimationPath = selectedClipKeyRef.current;
    const initialAnimationReference = selectedAnimationReferenceRef.current;
    const ownedGroup = new THREE.Group();
    const ownedModels: THREE.Object3D[] = [];
    const ownedMixers: THREE.AnimationMixer[] = [];
    const ownedActions: THREE.AnimationAction[] = [];
    const ownedPreviewIds = new Set<string>();
    const resourceSessionKey = animationCatalogKey;
    let resourceSession = previewResourceSessionRef.current;
    if (!resourceSession || resourceSession.key !== resourceSessionKey) {
      if (resourceSession) disposePreviewResourcePool(resourceSession.pool);
      context.ktx2Loader.clearRawTextureDataCache();
      resourceSession = {
        key: resourceSessionKey,
        pool: createPreviewResourcePool(),
      };
      previewResourceSessionRef.current = resourceSession;
    }
    const resourcePool = resourceSession.pool;
    clipFetchContextRef.current = {
      assetPath,
      mods: effectiveEnabledMods,
      variantSelections: comparisonVariants[0]?.selections ?? [],
    };
    let clipCache = clipCacheRef.current;
    if (!clipCache || clipCache.key !== resourceSessionKey || clipCache.cache.isDisposed) {
      clipCache?.cache.dispose();
      clipCache = {
        key: resourceSessionKey,
        cache: createPreviewClipCache(clipFetchContextRef, knownAnimationsRef),
      };
      clipCacheRef.current = clipCache;
    }
    const animationClipCache = clipCache.cache;
    const loadingPreviewIds = new Set<string>();

    const releasePreview = (previewId: string) => {
      void releaseVisualsModelPreview(previewId).catch(() => undefined);
    };

    const mixerByModel = new Map<THREE.Object3D, THREE.AnimationMixer>();
    const cleanupOwnedPreview = () => {
      if (primaryAnimationRef.current?.models === ownedModels) primaryAnimationRef.current = null;
      animationSwapTokenRef.current += 1;
      context.afterNextRender = null;
      for (const mixer of ownedMixers) mixer.stopAllAction();
      ownedMixers.forEach((mixer, index) => {
        const model = ownedModels[index];
        if (model) mixer.uncacheRoot(model);
      });
      context.mixers = [];
      context.actions = [];
      context.scene.remove(ownedGroup);
      if (paintSessionRef.current) {
        paintSessionRef.current.dispose();
        paintSessionRef.current = null;
      }
      clearPaintSelectionVisual();
      clearPaintHoverVisual();
      setPaintSelection(undefined);
      setPaintScope("all");
      setPaintSelectMode(undefined);
      paintRootRef.current = null;
      disposeObject(ownedGroup, resourcePool);
      if (loadedBoxRef.current) {
        loadedBoxRef.current = undefined;
        if (syncSideRef.current) syncRef.current?.unloaded(syncSideRef.current);
      }
      ownedModels.length = 0;
      ownedMixers.length = 0;
      ownedActions.length = 0;
      for (const previewId of [...ownedPreviewIds]) {
        if (loadingPreviewIds.has(previewId)) continue;
        releasePreview(previewId);
        ownedPreviewIds.delete(previewId);
      }
    };

    const run = async () => {
      const previewStartedAt = performance.now();
      setStatus("exporting");
      setError(null);
      setClipDuration(0);
      setCurrentTime(0);
      setPaintTextureCount(-1);
      setPaintExportStatus("");
      setWarnings([...catalogDiagnostics, ...variantCatalogDiagnostics]);
      context.ktx2Loader.resetTiming();
      context.ddsLoader.resetTiming();
      const ddsTexturesRequested = context.ddsLoader.canRequestDdsTextures && isDdsPreviewEnabled();

      if (comparisonTooLarge) {
        setStatus("error");
        setError(
          `This comparison would render ${comparisonModelCount} models. Reduce the number of All selections or choices (maximum ${MAX_COMPARISON_MODELS}).`,
        );
        onSettledRef.current?.();
        return;
      }

      try {
        const warningSet = new Set([...catalogDiagnostics, ...variantCatalogDiagnostics]);
        let singleExportResult: Awaited<ReturnType<typeof exportVisualsModel>> | undefined;
        let singleExportRoundTripMs = 0;
        let singleGltfLoadMs = 0;
        let maxClipDuration = 0;
        const companionScenes: THREE.Object3D[] = [];
        const placeables: PreviewPlaceable[] = [];
        let engineScene: THREE.Object3D | undefined;
        let engineCompanion: VisualsCompanionModel | undefined;
        const addCloneAction = (scene: THREE.Object3D, clip: THREE.AnimationClip) => {
          const mixer = new THREE.AnimationMixer(scene);
          const action = mixer.clipAction(clip);
          action.setLoop(THREE.LoopRepeat, Infinity);
          action.timeScale = animationSpeedRef.current;
          action.play();
          action.paused = !isPlayingRef.current;
          ownedMixers.push(mixer);
          ownedActions.push(action);
        };
        let exportsToLoad: Array<{
          previewId: string;
          url: string;
          warnings?: string[];
          companion?: VisualsCompanionModel;
        }>;

        if (comparisonVariants.length === 1) {
          const exportStartedAt = performance.now();
          const exportResult = await exportVisualsModel(
            assetPath,
            effectiveEnabledMods,
            initialAnimationReference ? [initialAnimationReference] : [],
            comparisonVariants[0].selections,
            { ddsTextures: ddsTexturesRequested },
          );
          singleExportRoundTripMs = performance.now() - exportStartedAt;
          if (!exportResult.success || !exportResult.previewId || !exportResult.url) {
            throw new Error(exportResult.error || "Failed to export this model.");
          }
          singleExportResult = exportResult;
          exportsToLoad = [
            {
              previewId: exportResult.previewId,
              url: exportResult.url,
              warnings: exportResult.warnings,
            },
          ];
          ownedPreviewIds.add(exportResult.previewId);
          for (const companion of companionModels ?? []) {
            if (isCancelled) break;
            let companionReference: VisualsModelPreviewAnimationReference | undefined;
            let binReference: VisualsModelPreviewAnimationReference | undefined;
            if (companion.animationTable && variantMeshSessionId) {
              const bin = await resolveBinAnimations(
                variantMeshSessionId,
                companion.animationTable,
                companion.animationProfile ?? "ground",
              );
              binReference = bin.standing;
            }
            try {
              const companionCatalog = await getVisualsModelAnimationCatalog(companion.assetPath, effectiveEnabledMods);
              const companionAnimations = (companionCatalog.animations || []).filter((animation) =>
                animation.path?.trim(),
              );
              const companionProfile = companion.animationProfile ?? "ground";
              const preferredPath =
                companionCatalog.animationDefaults?.[companionProfile]?.path ??
                companionCatalog.animationDefaults?.ground?.path;
              const companionAnimation = selectDefaultAnimation(
                companionAnimations.map((reference) => ({
                  path: reference.path,
                  label: getAnimationLabel(reference.path),
                  reference,
                })),
                preferredPath,
              );
              companionReference = binReference ?? companionAnimation?.reference;
            } catch {
              // Companions without a resolvable animation catalog render in their bind pose.
            }
            if (binReference && !companionReference) companionReference = binReference;
            console.log("[unit viewer] part animation", {
              role: companion.role,
              table: companion.animationTable,
              clip: companionReference?.path,
            });
            const companionExport = await exportVisualsModel(
              companion.assetPath,
              effectiveEnabledMods,
              companionReference ? [companionReference] : [],
              [],
              { ddsTextures: ddsTexturesRequested },
            );
            if (!companionExport.success || !companionExport.previewId || !companionExport.url) {
              warningSet.add(companionExport.error || `Failed to export ${companion.role} model.`);
              continue;
            }
            ownedPreviewIds.add(companionExport.previewId);
            exportsToLoad.push({
              previewId: companionExport.previewId,
              url: companionExport.url,
              warnings: companionExport.warnings,
              companion,
            });
          }
        } else {
          const batchResult = await exportVisualsModelBatch(
            assetPath,
            effectiveEnabledMods,
            initialAnimationReference ? [initialAnimationReference] : [],
            comparisonVariants.map((variant) => ({ variantSelections: variant.selections })),
            { ddsTextures: ddsTexturesRequested },
          );
          if (!batchResult.success || !batchResult.items) {
            throw new Error(batchResult.error || "Failed to export the slot comparison.");
          }
          if (batchResult.items.length !== comparisonVariants.length) {
            for (const item of batchResult.items) releasePreview(item.previewId);
            throw new Error(
              `WH3AssetHost returned ${batchResult.items.length} comparison models; expected ${comparisonVariants.length}.`,
            );
          }
          exportsToLoad = batchResult.items;
          for (const warning of batchResult.warnings ?? []) warningSet.add(warning);
        }

        for (const exportItem of exportsToLoad) {
          ownedPreviewIds.add(exportItem.previewId);
          for (const warning of exportItem.warnings ?? []) warningSet.add(warning);
        }

        if (isCancelled) {
          for (const previewId of ownedPreviewIds) releasePreview(previewId);
          ownedPreviewIds.clear();
          return;
        }

        setStatus("loading");
        for (const exportItem of exportsToLoad) {
          if (isCancelled) return;

          const previewId = exportItem.previewId;
          loadingPreviewIds.add(previewId);
          const gltfLoader = new GLTFLoader();
          gltfLoader.setKTX2Loader(context.ktx2Loader);
          registerWh3DdsPlugin(gltfLoader, context.ddsLoader);
          const gltfLoadStartedAt = performance.now();
          let gltf: Awaited<ReturnType<typeof gltfLoader.loadAsync>>;
          try {
            gltf = await gltfLoader.loadAsync(exportItem.url);
          } catch (loadError) {
            loadingPreviewIds.delete(previewId);
            throw loadError;
          }
          const gltfLoadMs = performance.now() - gltfLoadStartedAt;
          loadingPreviewIds.delete(previewId);
          if (comparisonVariants.length === 1) singleGltfLoadMs = gltfLoadMs;

          if (isCancelled) {
            disposeObject(gltf.scene);
            if (ownedPreviewIds.has(previewId)) {
              releasePreview(previewId);
              ownedPreviewIds.delete(previewId);
            }
            return;
          }

          installWh3TextureEncodingPatches(gltf.scene);
          await internObjectResources(gltf.scene, resourcePool, () => isCancelled);
          await preloadObjectTextures(context, gltf.scene, resourcePool, () => isCancelled);
          if (isCancelled) {
            disposeObject(gltf.scene, resourcePool);
            return;
          }
          const companion = exportItem.companion;
          if (
            companion &&
            (companion.seatHost || (primaryModelRole === "rider" && companion.role === "mount")) &&
            variantMeshSessionId
          ) {
            try {
              let techBones: TechSkeletonBone[] | undefined;
              const techAnimPaths = [...(companion.techAnimPaths ?? [])];
              try {
                const result = await window.api?.getUnitViewerVariantMeshCatalog(
                  variantMeshSessionId,
                  companion.assetPath,
                );
                if (result?.success && result.catalog)
                  techAnimPaths.push(...getVariantMeshTechAnimationPaths(result.catalog));
              } catch {
                // The DB tech-folder candidates remain usable if the appearance catalog is unavailable.
              }
              for (const techAnimPath of new Set(techAnimPaths)) {
                const tech = await window.api?.getUnitViewerSkeletonAnim(variantMeshSessionId, techAnimPath);
                if (tech?.success && tech.bones) {
                  techBones = tech.bones;
                  console.log("[unit viewer] engine tech anim", tech.resolvedPath ?? techAnimPath);
                  break;
                }
              }
              if (techBones) addTechAttachmentNodes(gltf.scene, techBones);
              else console.log("[unit viewer] engine tech anim unavailable", techAnimPaths);
            } catch (techError) {
              console.log("[unit viewer] engine tech anim failed", techError);
            }
            if (isCancelled) {
              disposeObject(gltf.scene);
              return;
            }
          }
          if (companion) {
            companionScenes.push(gltf.scene);
            if (companion.offset) gltf.scene.position.set(...companion.offset);
            if (companion.scale && companion.scale > 0) gltf.scene.scale.multiplyScalar(companion.scale);
          } else {
            ownedModels.push(gltf.scene);
          }
          ownedGroup.add(gltf.scene);
          const placeableRole = companion ? companion.role : primaryModelRole;
          const placeable: PreviewPlaceable = {
            assetPath: companion ? companion.assetPath : assetPath,
            animationTable: companion ? companion.animationTable : primaryAnimationTable,
            scene: gltf.scene,
            kind:
              placeableRole === "engine" || companion?.seatHost
                ? "engine"
                : placeableRole === "mount"
                  ? "mount"
                  : "crew",
            count: Math.max(1, (companion ? companion.count : primaryModelCount) ?? 1),
          };
          if (placeable.kind === "engine" && companion) {
            engineScene = gltf.scene;
            engineCompanion = companion;
          }
          placeables.push(placeable);

          if ((companion ? true : initialAnimationPath) && gltf.animations.length > 0) {
            const mixer = new THREE.AnimationMixer(gltf.scene);
            const animation = gltf.animations[0];
            const action = mixer.clipAction(animation);
            action.setLoop(THREE.LoopRepeat, Infinity);
            if (unsyncedAnimations && comparisonVariants.length > 1 && animation.duration > 0) {
              action.time = Math.random() * animation.duration;
            }
            action.timeScale = animationSpeedRef.current;
            action.play();
            action.paused = !isPlayingRef.current;
            ownedMixers.push(mixer);
            ownedActions.push(action);
            if (!companion) mixerByModel.set(gltf.scene, mixer);
            placeable.clip = animation;
            if (!companion && initialAnimationPath) animationClipCache.seed(initialAnimationPath, animation);
            maxClipDuration = Math.max(maxClipDuration, gltf.animations[0].duration);
          }
        }

        if (isCancelled) return;

        const sceneSetupStartedAt = performance.now();
        if (engineScene && engineCompanion) {
          const crewAndMounts = placeables.filter((placeable) => placeable.kind !== "engine");
          if (attachToEngine(engineScene, engineCompanion, crewAndMounts, addCloneAction)) {
            engineScene.position.set(0, 0, 0);
          } else {
            placeEngineBesideCrew(
              engineScene,
              crewAndMounts.map((placeable) => placeable.scene),
              ownedMixers,
            );
          }
        }
        if (!engineScene && primaryModelRole === "rider") {
          const rider = placeables.find((part) => part.kind === "crew");
          const mount = placeables.find((part) => part.kind === "mount");
          if (rider && mount) attachRiderToSaddle(mount.scene, rider.scene);
        }
        // Preserve the shared origin for parts without explicit attachment points.
        if (companionScenes.length === 0) {
          layoutComparisonModels(ownedModels, comparisonColumnCount, comparisonRowCount, comparisonLayerCount);
        }
        // The first frame with a new material waits for its shader to link. Compiled beforehand, in the driver's own
        // threads, the models join the scene without stopping the UI.
        await context.renderer.compileAsync(ownedGroup, context.camera, context.scene);
        if (isCancelled) return;
        paintRootRef.current = comparisonVariants.length === 1 ? (ownedModels[0] ?? null) : null;
        context.scene.add(ownedGroup);
        applyComponentVisibility(ownedModels, hiddenComponentBindingsRef.current);
        context.mixers = ownedMixers;
        context.actions = ownedActions;
        primaryAnimationRef.current = {
          models: ownedModels,
          mixers: ownedMixers,
          actions: ownedActions,
          mixerByModel,
          bakedAnimationPath: initialAnimationPath,
          needsReload: Boolean(engineScene && engineCompanion),
        };
        if (maxClipDuration > 0) {
          setClipDuration(maxClipDuration);
          setCurrentTime(0);
        }

        if (syncRef.current && syncSideRef.current) {
          loadedBoxRef.current = new THREE.Box3().setFromObject(ownedGroup);
          syncRef.current.loaded(syncSideRef.current, loadedBoxRef.current);
          pendingCameraViewRef.current = null;
        } else {
          frameObject(context, ownedGroup);
          const pendingCameraView = pendingCameraViewRef.current;
          if (pendingCameraView?.assetPath === assetPath) {
            restoreCameraView(context, pendingCameraView.view);
            pendingCameraViewRef.current = null;
          }
        }
        const sceneSetupMs = performance.now() - sceneSetupStartedAt;
        const sceneReadyAt = performance.now();
        setWarnings([...warningSet]);

        if (comparisonVariants.length === 1 && singleExportResult?.previewId && singleExportResult.timings) {
          const timingPreviewId = singleExportResult.previewId;
          context.afterNextRender = ({ renderMs, completedAt }) => {
            if (isCancelled || !ownedPreviewIds.has(timingPreviewId)) return;
            void reportVisualsModelPreviewTiming({
              assetPath,
              previewId: timingPreviewId,
              totalMs: completedAt - previewStartedAt,
              exportRoundTripMs: singleExportRoundTripMs,
              gltfLoadMs: singleGltfLoadMs,
              sceneSetupMs,
              firstFrameWaitMs: completedAt - sceneReadyAt,
              firstRenderMs: renderMs,
              main: singleExportResult?.timings,
              ktx2: context.ktx2Loader.getTiming(),
              dds: context.ddsLoader.getTiming(),
            }).catch(() => undefined);
          };
        }

        setStatus("ready");
        onSettledRef.current?.();
        setPreviewLoadTick((tick) => tick + 1);
        // Fetch the rest of the catalog in the background, starting after the current selection. Not in a
        // comparison: its two sides take turns on one asset host.
        if (syncRef.current) return;
        const options = animationOptionsRef.current.filter((option) => option.reference);
        const selectedKey = selectedClipKeyRef.current;
        if (options.some((option) => option.category)) {
          animationClipCache.prefetch(getAnimationPrefetchOrder(options).filter((key) => key !== selectedKey));
        } else {
          const clipKeys = options.map((option) => option.clipKey);
          const selectedIndex = clipKeys.indexOf(selectedKey);
          animationClipCache.prefetch([
            ...clipKeys.slice(selectedIndex + 1),
            ...clipKeys.slice(0, Math.max(0, selectedIndex)),
          ]);
        }
      } catch (previewError) {
        cleanupOwnedPreview();
        if (!isCancelled) {
          setStatus("error");
          setError(previewError instanceof Error ? previewError.message : "Failed to render the model comparison.");
          onSettledRef.current?.();
        }
      }
    };

    void run();

    return () => {
      isCancelled = true;
      cleanupOwnedPreview();
    };
  }, [
    animationCatalogKey,
    animationCatalogReady,
    assetPath,
    catalogDiagnostics,
    comparisonColumnCount,
    comparisonLayerCount,
    comparisonModelCount,
    comparisonRowCount,
    comparisonTooLarge,
    comparisonVariants,
    companionModels,
    primaryModelCount,
    primaryModelRole,
    effectiveEnabledMods,
    isActive,
    paintProjectReloadVersion,
    animationReloadTick,
    unsyncedAnimations,
    variantCatalogDiagnostics,
    variantCatalogReady,
  ]);

  useEffect(
    () => () => {
      clipCacheRef.current?.cache.dispose();
      clipCacheRef.current = null;
    },
    [],
  );

  // Swaps the clip on the loaded primary models without re-exporting geometry, skeleton or textures.
  useEffect(() => {
    const state = primaryAnimationRef.current;
    const context = contextRef.current;
    animationSwapTokenRef.current += 1;
    if (!state || !context || !isActive) return;
    if (state.bakedAnimationPath === selectedClipKey) return;
    if (state.needsReload) {
      setAnimationReloadTick((tick) => tick + 1);
      return;
    }

    const token = animationSwapTokenRef.current;
    const clearActions = () => {
      const primaryMixers = new Set(state.mixerByModel.values());
      for (const action of [...state.actions]) {
        if (!primaryMixers.has(action.getMixer())) continue;
        action.stop();
        action.getMixer().uncacheClip(action.getClip());
        state.actions.splice(state.actions.indexOf(action), 1);
      }
    };
    const applyClip = (clip: THREE.AnimationClip) => {
      const primaryCount = state.models.length;
      for (const model of state.models) {
        let mixer = state.mixerByModel.get(model);
        if (!mixer) {
          mixer = new THREE.AnimationMixer(model);
          state.mixerByModel.set(model, mixer);
          state.mixers.push(mixer);
        }
        const action = mixer.clipAction(clip);
        action.setLoop(THREE.LoopRepeat, Infinity);
        if (unsyncedAnimations && primaryCount > 1 && clip.duration > 0) action.time = Math.random() * clip.duration;
        action.timeScale = animationSpeedRef.current;
        action.play();
        action.paused = !isPlayingRef.current;
        state.actions.push(action);
      }
    };

    if (!selectedClipKey) {
      clearActions();
      for (const mixer of state.mixerByModel.values()) mixer.update(0);
      state.bakedAnimationPath = "";
      setClipDuration(0);
      setCurrentTime(0);
      return;
    }
    const cache = clipCacheRef.current?.cache;
    if (!cache) return;
    const cached = cache.peek(selectedClipKey);
    if (cached) {
      // Cached clips switch with no IPC or export.
      clearActions();
      applyClip(cached);
      state.bakedAnimationPath = selectedClipKey;
      setClipDuration(cached.duration);
      setCurrentTime(0);
      return;
    }
    void (async () => {
      const clip = await cache.request(selectedClipKey);
      if (token !== animationSwapTokenRef.current || primaryAnimationRef.current !== state) return;
      if (!clip) {
        // Only the animation the user picked is reported; background prefetch failures stay in the console.
        const label =
          animationOptionsRef.current.find((option) => option.clipKey === selectedClipKey)?.label ?? selectedClipKey;
        const reason = cache.failureReason(selectedClipKey);
        const message = `Animation ${label} could not be loaded${reason ? `: ${reason}` : "."}`;
        setWarnings((current) => (current.includes(message) ? current : [...current, message]));
        return;
      }
      clearActions();
      applyClip(clip);
      state.bakedAnimationPath = selectedClipKey;
      setClipDuration(clip.duration);
      setCurrentTime(0);
    })();
    // Only the selected animation (or a finished model load) should trigger a swap.
  }, [selectedClipKey, previewLoadTick]);

  useEffect(() => {
    const defaultFaction = unitVariantContext?.faction || "";
    const defaults = getPainterFactionScopeDefaults(unitVariantContext, assetPath, defaultFaction);
    setPaintPackPath(undefined);
    setPaintFactionScopeSource(unitVariantContext);
    setIsPaintFactionScoped(false);
    setPaintFaction(defaultFaction);
    setPaintFactionVariantName(defaults.variantName);
    setPaintFactionVmdFilename(defaults.vmdFilename);
    setPaintFactionNamesCustomized(false);
    setIsPaintFactionAdvancedOpen(false);
    setPaintFactionScopeDirty(false);
    setPaintIsolationMode("off");
    setIsPaintFactionColourPreviewEnabled(false);
    setPaintFactionPreviewFaction(getDefaultFactionPreviewFaction(unitVariantContext));
    setPaintFactionMaskBindings([]);
    setPaintFactionPreviewError("");
    setPaintExcludedPackPaths([]);
    setPaintColorHistory([]);
    setPaintColor(DEFAULT_PAINT_COLOR);
    setPaintViewMode("model");
    setPaintTextureViewId(undefined);
    setPaintTexturePadding(DEFAULT_PAINT_TEXTURE_PADDING);
    setIsPaintColorHistoryOpen(false);
    pendingPaintProjectRef.current = null;
  }, [assetPath, unitVariantContext]);

  useEffect(() => {
    if (paintFactionPreviewOptions.length === 0) {
      if (paintFactionPreviewFaction) setPaintFactionPreviewFaction("");
      if (isPaintFactionColourPreviewEnabled) setIsPaintFactionColourPreviewEnabled(false);
      return;
    }
    if (!paintFactionPreviewOptions.includes(paintFactionPreviewFaction)) {
      setPaintFactionPreviewFaction(
        getDefaultFactionPreviewFaction(unitVariantContext) || paintFactionPreviewOptions[0],
      );
    }
  }, [isPaintFactionColourPreviewEnabled, paintFactionPreviewFaction, paintFactionPreviewOptions, unitVariantContext]);

  useEffect(() => {
    if (!enablePainting || !unitVariantContext) return;
    console.log("[Unit Painter faction colours]", {
      assetPath,
      unit: unitVariantContext.unitKey,
      contextFaction: unitVariantContext.faction,
      selectedFaction: paintFactionPreviewFaction,
      availableFactions: unitVariantContext.availableFactions || [],
      factionDefaults: unitVariantContext.factionColours || [],
      unitVariantOverrides: unitVariantContext.unitVariantColours || [],
      resolvedSource: paintFactionPreviewResolution.source,
      resolvedColours: paintFactionPreviewColours,
      variantMeshSessionType,
      hasVariantMeshSession: !!variantMeshSessionId,
    });
  }, [
    assetPath,
    enablePainting,
    paintFactionPreviewColours,
    paintFactionPreviewFaction,
    paintFactionPreviewResolution.source,
    unitVariantContext,
    variantMeshSessionId,
    variantMeshSessionType,
  ]);

  useEffect(() => {
    if (comparisonModelCount !== 1 && isPainterEnabled) setIsPainterEnabled(false);
  }, [comparisonModelCount, isPainterEnabled]);

  useEffect(() => {
    if (!painterEnabledRef.current) {
      const cursor = brushCursorRef.current;
      if (cursor) cursor.style.display = "none";
      if (isPaintEyedropperActive) setIsPaintEyedropperActive(false);
      if (isPaintLayersOpen) setIsPaintLayersOpen(false);
      if (isPaintColorHistoryOpen) setIsPaintColorHistoryOpen(false);
      clearPaintHoverVisual();
      if (paintSelectMode || paintSelection) clearPaintSelection();
    }
  }, [
    enablePainting,
    isPainterEnabled,
    isPaintEyedropperActive,
    paintSelectMode,
    isPaintLayersOpen,
    isPaintColorHistoryOpen,
    paintSelection,
    status,
    comparisonModelCount,
  ]);

  useEffect(() => {
    if (
      !enablePainting ||
      !isPainterEnabled ||
      status !== "ready" ||
      comparisonModelCount !== 1 ||
      !paintRootRef.current ||
      paintSessionRef.current
    ) {
      return;
    }
    const session = createUnitPainterSession(paintRootRef.current);
    paintSessionRef.current = session;
    const pendingProject = pendingPaintProjectRef.current;
    if (pendingProject?.project && pendingProject.packPath) {
      pendingPaintProjectRef.current = null;
      try {
        session.loadProjectLayers({
          activeLayerId: pendingProject.project.activeLayerId,
          layers: pendingProject.project.layers,
        });
        const restoredColorHistory = pendingProject.project.usedColorHistory?.slice(0, PAINT_COLOR_HISTORY_LIMIT) ?? [];
        setPaintColorHistory(restoredColorHistory);
        setPaintColor(pendingProject.project.selectedColor ?? restoredColorHistory[0] ?? DEFAULT_PAINT_COLOR);
        setPaintPackPath(pendingProject.packPath);
        setPaintExportStatus(`Opened painted mod: ${pendingProject.packPath}`);
      } catch (projectError) {
        setPaintPackPath(undefined);
        setPaintExportStatus(
          projectError instanceof Error ? projectError.message : "Failed to restore painted project textures.",
        );
      }
    }
    setPaintTextureCount(session.textureCount);
    setPaintTextureViewId((current) =>
      session.textureViews.some((view) => view.id === current) ? current : session.textureViews[0]?.id,
    );
    setPaintHistoryVersion((value) => value + 1);
  }, [comparisonModelCount, enablePainting, isPainterEnabled, status]);

  useEffect(() => {
    if (!isPaintFactionColourPreviewEnabled || variantMeshSessionType !== "unitViewer" || !variantMeshSessionId) return;
    let canceled = false;
    setPaintFactionPreviewError("");
    void getUnitPainterFactionMaskBindings(variantMeshSessionId, assetPath)
      .then((result) => {
        if (canceled) return;
        if (!result.success) {
          setPaintFactionMaskBindings([]);
          setPaintFactionPreviewError(result.error || "Failed to resolve faction-colour masks.");
          return;
        }
        setPaintFactionMaskBindings(result.bindings || []);
        if ((result.bindings || []).length === 0)
          setPaintFactionPreviewError("No faction-colour masks were found for this model.");
      })
      .catch((error) => {
        if (!canceled)
          setPaintFactionPreviewError(
            error instanceof Error ? error.message : "Failed to resolve faction-colour masks.",
          );
      });
    return () => {
      canceled = true;
    };
  }, [assetPath, isPaintFactionColourPreviewEnabled, variantMeshSessionId, variantMeshSessionType]);

  useEffect(() => {
    if (
      !isPaintFactionColourPreviewEnabled ||
      !isPainterEnabled ||
      status !== "ready" ||
      !paintRootRef.current ||
      !paintFactionPreviewColours ||
      paintFactionMaskBindings.length === 0
    )
      return;
    let canceled = false;
    let disposePreview: (() => void) | undefined;
    void applyFactionColourPreview(paintRootRef.current, paintFactionMaskBindings, paintFactionPreviewColours).then(
      (dispose) => {
        if (canceled) dispose();
        else disposePreview = dispose;
      },
    );
    return () => {
      canceled = true;
      disposePreview?.();
    };
  }, [
    isPaintFactionColourPreviewEnabled,
    isPainterEnabled,
    paintFactionMaskBindings,
    paintFactionPreviewColours,
    status,
  ]);

  useEffect(() => {
    if (
      paintIsolationMode === "off" ||
      !isPainterEnabled ||
      status !== "ready" ||
      paintViewMode === "texture" ||
      !paintRootRef.current ||
      !paintSessionRef.current ||
      (paintScope !== "material" && paintScope !== "island") ||
      paintSessionRef.current.selectionPartitionInfo
    ) {
      return;
    }

    const surfaces = paintSessionRef.current.getSelectionSurfaceHighlights(paintScope);
    if (surfaces.length === 0) return;

    const isolatedSurfaces = surfaces
      .map((surface) => createPainterIsolationSurface(surface))
      .filter((surface): surface is THREE.Mesh => !!surface);
    if (isolatedSurfaces.length === 0) return;

    const restoredMaterials = new Map<
      THREE.Material,
      {
        transparent: boolean;
        opacity: number;
        depthWrite: boolean;
        polygonOffset: boolean;
        polygonOffsetFactor: number;
        polygonOffsetUnits: number;
      }
    >();
    paintRootRef.current.traverse((child) => {
      if (!(child instanceof THREE.Mesh) || child.name.startsWith("__whmm_unit_painter_")) return;
      const materials = Array.isArray(child.material) ? child.material : [child.material];
      for (const material of materials) {
        if (!material || restoredMaterials.has(material)) continue;
        restoredMaterials.set(material, {
          transparent: material.transparent,
          opacity: material.opacity,
          depthWrite: material.depthWrite,
          polygonOffset: material.polygonOffset,
          polygonOffsetFactor: material.polygonOffsetFactor,
          polygonOffsetUnits: material.polygonOffsetUnits,
        });
        material.transparent = true;
        material.opacity = paintIsolationMode === "hide" ? 0 : material.opacity * 0.12;
        material.depthWrite = false;
        material.polygonOffset = true;
        material.polygonOffsetFactor = 1;
        material.polygonOffsetUnits = 1;
        material.needsUpdate = true;
      }
    });

    const selectionOverlayOpacities = paintSelectionHelperRef.current.map((overlay) => {
      const material = Array.isArray(overlay.material) ? overlay.material[0] : overlay.material;
      const opacity = material?.opacity ?? 0.34;
      if (material) material.opacity = 0.12;
      return { material, opacity };
    });

    return () => {
      for (const [material, restore] of restoredMaterials) {
        material.transparent = restore.transparent;
        material.opacity = restore.opacity;
        material.depthWrite = restore.depthWrite;
        material.polygonOffset = restore.polygonOffset;
        material.polygonOffsetFactor = restore.polygonOffsetFactor;
        material.polygonOffsetUnits = restore.polygonOffsetUnits;
        material.needsUpdate = true;
      }
      for (const { material, opacity } of selectionOverlayOpacities) {
        if (material) material.opacity = opacity;
      }
      for (const surface of isolatedSurfaces) disposePainterSurfaceOverlay(surface);
    };
  }, [isPainterEnabled, paintIsolationMode, paintScope, paintSelectionVisualVersion, paintViewMode, status]);

  useEffect(() => {
    const isEditingControl = (target: EventTarget | null) =>
      target instanceof HTMLInputElement ||
      target instanceof HTMLTextAreaElement ||
      target instanceof HTMLSelectElement ||
      (target instanceof HTMLElement && target.isContentEditable);

    const onKeyDown = (event: KeyboardEvent) => {
      if (!painterEnabledRef.current || isEditingControl(event.target)) return;

      if (event.key === "Alt") {
        altEyedropperHeldRef.current = true;
        event.preventDefault();
        return;
      }

      const key = event.key.toLowerCase();
      const session = paintSessionRef.current;

      if (event.ctrlKey || event.metaKey) {
        if (!session || (key !== "z" && key !== "y")) return;
        const wantsRedo = key === "y" || (key === "z" && event.shiftKey);
        const changed = wantsRedo ? session.redo() : session.undo();
        if (!changed) return;
        event.preventDefault();
        setPaintHistoryVersion((value) => value + 1);
        return;
      }
      if (event.altKey) return;

      if (event.code === "BracketLeft" || event.code === "BracketRight") {
        const direction = event.code === "BracketRight" ? 1 : -1;
        if (event.shiftKey) {
          setPaintBrushHardness((value) => Math.max(0, Math.min(1, Math.round((value + direction * 0.05) * 20) / 20)));
        } else {
          setPaintBrushRadius((value) => Math.max(4, Math.min(64, value + direction * 2)));
        }
        event.preventDefault();
        return;
      }

      if (key === "b") {
        setPaintBrushMode(lastPaintBrushModeRef.current);
        event.preventDefault();
        return;
      }
      if (key === "e") {
        setPaintBrushMode("restore");
        event.preventDefault();
        return;
      }
      if (key === "x") {
        if (paintViewModeRef.current === "texture") return;
        setIsPaintSymmetryEnabled((enabled) => !enabled);
        event.preventDefault();
        return;
      }
      if (event.key === "Escape") {
        setIsPaintLayersOpen(false);
        setIsPaintColorHistoryOpen(false);
        setIsPaintEyedropperActive(false);
        clearPaintSelection();
        event.preventDefault();
      }
    };

    const onKeyUp = (event: KeyboardEvent) => {
      if (event.key === "Alt") altEyedropperHeldRef.current = false;
    };
    const onBlur = () => {
      altEyedropperHeldRef.current = false;
    };

    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  useEffect(() => {
    if (status !== "ready" || clipDuration <= 0) return;
    const timer = window.setInterval(() => {
      const action = contextRef.current?.actions[0];
      if (action) setCurrentTime(Math.min(action.time, clipDuration));
    }, 100);
    return () => window.clearInterval(timer);
  }, [clipDuration, status]);

  const seekAnimation = (value: number) => {
    const actions = contextRef.current?.actions ?? [];
    if (actions.length === 0) return;
    const nextTime = Math.max(0, Math.min(value, clipDuration));
    for (const action of actions) action.time = nextTime;
    setCurrentTime(nextTime);
    publishPlayback({ time: nextTime });
  };

  const openPaintedMod = () => {
    if (isPaintProjectOpening || isPaintExporting) return;
    void (async () => {
      setIsPaintProjectOpening(true);
      setPaintExportStatus("Opening painted mod…");
      try {
        const result = await openUnitPainterProject();
        if (result.canceled) {
          setPaintExportStatus("");
          return;
        }
        if (!result.success || !result.project || !result.packPath) {
          setPaintExportStatus(result.error || "Failed to open painted mod.");
          return;
        }
        const normalize = (value: string) => value.replace(/\//g, "\\").replace(/^\\+/, "").toLowerCase();
        if (normalize(result.project.sourceVariantMeshDefinition) !== normalize(assetPath)) {
          setPaintExportStatus(
            `This painted mod targets '${result.project.sourceVariantMeshDefinition}', not the currently viewed unit '${assetPath}'.`,
          );
          return;
        }

        paintSessionRef.current?.dispose();
        paintSessionRef.current = null;
        clearPaintSelection();
        const openedFactionScope = result.project.factionScope;
        if (openedFactionScope) {
          const openedSource = unitVariantContextFromFactionScope(openedFactionScope);
          const defaults = getPainterFactionScopeDefaults(openedSource, assetPath, openedFactionScope.faction);
          setPaintFactionScopeSource(openedSource);
          setIsPaintFactionScoped(true);
          setPaintFaction(openedFactionScope.faction);
          setPaintFactionVariantName(openedFactionScope.newVariantName);
          setPaintFactionVmdFilename(openedFactionScope.newVariantFilename);
          setPaintFactionNamesCustomized(
            openedFactionScope.newVariantName !== defaults.variantName ||
              openedFactionScope.newVariantFilename !== defaults.vmdFilename,
          );
        } else {
          const defaultFaction = unitVariantContext?.faction || "";
          const defaults = getPainterFactionScopeDefaults(unitVariantContext, assetPath, defaultFaction);
          setPaintFactionScopeSource(unitVariantContext);
          setIsPaintFactionScoped(false);
          setPaintFaction(defaultFaction);
          setPaintFactionVariantName(defaults.variantName);
          setPaintFactionVmdFilename(defaults.vmdFilename);
          setPaintFactionNamesCustomized(false);
        }
        setIsPaintFactionAdvancedOpen(false);
        setPaintFactionScopeDirty(false);
        pendingPaintProjectRef.current = result;
        setPaintPackPath(result.packPath);
        setPaintExcludedPackPaths((current) => {
          const key = normalize(result.packPath!);
          return current.some((path) => normalize(path) === key) ? current : [...current, result.packPath!];
        });
        setVariantSelections(
          Object.fromEntries(
            result.project.variantSelections.map((selection) => [selection.slotPath, selection.choiceIndex]),
          ),
        );
        setIsPainterEnabled(true);
        setIsPlaying(false);
        setPaintProjectReloadVersion((value) => value + 1);
      } catch (projectError) {
        setPaintExportStatus(projectError instanceof Error ? projectError.message : "Failed to open painted mod.");
      } finally {
        setIsPaintProjectOpening(false);
      }
    })();
  };

  const savePaintedMod = (mode: "create" | "save" | "saveAs") => {
    const session = paintSessionRef.current;
    if (!session || isPaintExporting) return;
    const targetPackPath = mode === "save" ? paintPackPath : undefined;
    if (mode === "save" && !targetPackPath) return;

    void (async () => {
      setIsPaintExporting(true);
      setPaintExportStatus(mode === "save" ? "Saving painted mod…" : "Preparing painted mod…");
      try {
        let factionScope: UnitPainterFactionScopeTransfer | undefined;
        if (isPaintFactionScoped) {
          const source = paintFactionScopeSource;
          if (!source) {
            throw new Error(
              "Faction-scoped saving requires unit_variants_tables context. Open the unit from Unit Viewer first.",
            );
          }
          const faction = paintFaction.trim();
          const newVariantName = paintFactionVariantName.trim();
          const newVariantFilename = paintFactionVmdFilename.trim().replace(/\.variantmeshdefinition$/i, "");
          if (!faction) throw new Error("Choose a faction for the painted unit variant.");
          if (!/^[a-zA-Z0-9_.-]{1,160}$/.test(newVariantName)) {
            throw new Error("The new variant key may contain only letters, numbers, '_', '-', and '.'.");
          }
          if (!/^[a-zA-Z0-9_-]{1,120}$/.test(newVariantFilename)) {
            throw new Error("The new VMD filename may contain only letters, numbers, '_', and '-'.");
          }
          if (newVariantName.toLowerCase() === source.variantName.toLowerCase()) {
            throw new Error(
              "Faction-scoped saving requires a new variant key instead of replacing the source variant.",
            );
          }
          if (newVariantFilename.toLowerCase() === source.variantDetails.variantFilename.toLowerCase()) {
            throw new Error("Faction-scoped saving requires a new VMD filename instead of replacing the source VMD.");
          }
          factionScope = {
            faction,
            unitKey: source.unitKey,
            sourceVariantName: source.variantName,
            unitVariantName: source.unitVariantName,
            unitCard: source.unitCard,
            sourceVariantDetails: { ...source.variantDetails },
            newVariantName,
            newVariantFilename,
          };
        }

        const textures = await session.exportModifiedTextures();
        const projectState = {
          ...session.exportProjectState(),
          usedColorHistory: paintColorHistory.slice(0, PAINT_COLOR_HISTORY_LIMIT),
          selectedColor: paintColor,
          ...(factionScope ? { factionScope } : {}),
        };
        if (textures.length === 0 && !targetPackPath && !paintPackPath && !session.hasUnsavedChanges) {
          setPaintExportStatus("Nothing has been painted yet.");
          return;
        }
        const result = await exportUnitPainterTextures(
          assetPath,
          effectiveEnabledMods,
          comparisonVariants[0]?.selections ?? [],
          textures,
          projectState,
          targetPackPath,
        );
        if (result.canceled) {
          setPaintExportStatus("");
          return;
        }
        if (!result.success) {
          setPaintExportStatus(result.error || "Painted mod save failed.");
          return;
        }

        if (result.packPath) {
          setPaintPackPath(result.packPath);
          setPaintExcludedPackPaths((current) => {
            const normalize = (value: string) => value.replace(/\//g, "\\").toLowerCase();
            const key = normalize(result.packPath!);
            return current.some((path) => normalize(path) === key) ? current : [...current, result.packPath!];
          });
        }
        session.markSaved();
        setPaintFactionScopeDirty(false);
        setPaintHistoryVersion((value) => value + 1);
        const warningSuffix = result.warnings?.length
          ? ` · ${result.warnings.length} warning${result.warnings.length === 1 ? "" : "s"}`
          : "";
        const successLabel = mode === "save" ? "Saved mod" : mode === "saveAs" ? "Saved as" : "Created mod";
        setPaintExportStatus(
          result.packPath ? `${successLabel}: ${result.packPath}${warningSuffix}` : `${successLabel}${warningSuffix}`,
        );
      } catch (exportError) {
        setPaintExportStatus(exportError instanceof Error ? exportError.message : "Painted mod save failed.");
      } finally {
        setIsPaintExporting(false);
      }
    })();
  };

  const paintSelectionPartition = paintSessionRef.current?.selectionPartitionInfo;

  return (
    <div className="flex h-full min-h-0 flex-col bg-gray-950">
      <div className="relative min-h-0 flex-1 w-full overflow-hidden">
        {/* On Linux the preview host runs under Proton. */}
        {navigator.userAgent.includes("Linux") && (
          <span className="pointer-events-none absolute bottom-2 left-2 z-10 rounded-full border border-amber-700 bg-gray-900/90 px-2 py-0.5 text-xs text-amber-300">
            {localized.linuxPreviewExperimental || "Linux preview (experimental)"}
          </span>
        )}
        <div
          ref={mountRef}
          className={
            !isPainterEnabled || status !== "ready"
              ? "absolute inset-0"
              : paintViewMode === "texture"
                ? "invisible pointer-events-none absolute inset-0"
                : paintViewMode === "split"
                  ? "absolute bottom-0 left-0 top-0 w-1/2"
                  : "absolute inset-0"
          }
        />
        {isPainterEnabled &&
          paintViewMode !== "model" &&
          status === "ready" &&
          comparisonModelCount === 1 &&
          paintSessionRef.current && (
            <div
              className={
                paintViewMode === "split"
                  ? "absolute bottom-0 right-0 top-0 w-1/2 border-l border-gray-700"
                  : "absolute inset-0"
              }
            >
              <UnitPainterTextureEditor
                session={paintSessionRef.current}
                historyVersion={paintHistoryVersion}
                selectionKey={`${paintScope}:${paintSessionRef.current?.selectionCount ?? 0}:${paintHistoryVersion}`}
                selectedTextureId={paintTextureViewId}
                onSelectedTextureIdChange={setPaintTextureViewId}
                brushSettings={brushSettingsRef.current}
                scope={paintScope}
                paddingPx={paintTexturePadding}
                onPaddingPxChange={setPaintTexturePadding}
                selectMode={paintSelectMode}
                similarTolerance={paintSimilarTolerance}
                pendingDecal={pendingDecal}
                onDecalPlaced={finishDecalPlacement}
                onDecalChanged={(committed) => {
                  setPaintExportStatus("");
                  if (committed) setPaintHistoryVersion((value) => value + 1);
                }}
                eyedropperActive={isPaintEyedropperActive}
                onEyedropperComplete={(sampled) => {
                  const toHex = (value: number) => Math.max(0, Math.min(255, value)).toString(16).padStart(2, "0");
                  choosePaintColor(`#${toHex(sampled.r)}${toHex(sampled.g)}${toHex(sampled.b)}`);
                  if (isPaintEyedropperActive) setIsPaintEyedropperActive(false);
                }}
                onSelectionComplete={(selection, mode, operation) => {
                  setPaintSelection(selection);
                  if (selection) {
                    setPaintTextureViewId(selection.textureId);
                    setPaintScope(mode);
                    paintScopeRef.current = mode;
                  } else {
                    setPaintScope("all");
                    paintScopeRef.current = "all";
                  }
                  refreshPaintSelectionVisual(selection ? mode : "all");
                  if (operation === "replace") choosePaintSelectMode(undefined);
                  setPaintHistoryVersion((value) => value + 1);
                }}
                linkedHoverSinkRef={textureLinkedHoverSinkRef}
                onTextureHover={(textureId, x, y) => {
                  textureToModelHoverRef.current?.({ textureId, x, y });
                }}
                onTextureHoverEnd={() => {
                  textureToModelHoverRef.current?.(undefined);
                }}
                onStrokeComplete={(changed) => {
                  if (!changed) return;
                  setPaintExportStatus("");
                  setPaintHistoryVersion((value) => value + 1);
                  if (brushSettingsRef.current.mode !== "restore") rememberUsedPaintColor(paintColor);
                }}
              />
            </div>
          )}
        {status !== "ready" && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center bg-gray-950/70 text-sm text-gray-200">
            {status === "exporting" &&
              (comparisonModelCount > 1
                ? `Exporting ${comparisonModelCount} slot variants with WH3AssetHost...`
                : "Exporting model with WH3AssetHost...")}
            {status === "loading" &&
              (comparisonModelCount > 1
                ? `Loading ${comparisonModelCount} slot variants...`
                : "Loading exported model...")}
            {status === "error" && <span className="max-w-2xl px-6 text-center text-red-300">{error}</span>}
          </div>
        )}
        <div
          ref={brushCursorRef}
          className="pointer-events-none absolute left-0 top-0 z-20 hidden rounded-full border border-white/90 shadow-[0_0_0_1px_rgba(0,0,0,0.75)]"
          style={paintViewMode === "texture" ? { display: "none" } : undefined}
        >
          <div
            ref={brushHardnessCursorRef}
            className="absolute left-1/2 top-1/2 hidden -translate-x-1/2 -translate-y-1/2 rounded-full border border-dashed border-white/80 shadow-[0_0_0_1px_rgba(0,0,0,0.45)]"
          />
        </div>
        {enablePainting && (
          <div className="absolute left-2 top-2 z-20 flex max-w-[calc(100%-1rem)] flex-col items-stretch gap-1 rounded border border-gray-600 bg-gray-900/95 px-2 py-1 text-xs text-gray-200 shadow-lg">
            <div className="flex w-full flex-wrap items-center gap-1.5">
              <button
                type="button"
                disabled={status !== "ready" || comparisonModelCount !== 1}
                onClick={() => {
                  setIsPainterEnabled((enabled) => {
                    if (!enabled) setIsPlaying(false);
                    else {
                      setIsPaintEyedropperActive(false);
                      clearPaintSelection();
                    }
                    return !enabled;
                  });
                }}
                className={`rounded border px-2 py-1 ${
                  isPainterEnabled
                    ? "border-blue-400 bg-blue-700/50 text-white"
                    : "border-gray-600 bg-gray-800 hover:border-blue-400"
                } disabled:cursor-not-allowed disabled:opacity-40`}
                title={
                  comparisonModelCount !== 1
                    ? "Painting is available for one model at a time."
                    : "Paint directly on the unit"
                }
              >
                Paint
              </button>
              {isPainterEnabled && status === "ready" && comparisonModelCount === 1 && (
                <div className="flex overflow-hidden rounded border border-gray-600">
                  <button
                    type="button"
                    onClick={() => setPaintViewMode("model")}
                    className={`px-2 py-1 ${
                      paintViewMode === "model"
                        ? "bg-blue-700/60 text-white"
                        : "bg-gray-800 text-gray-300 hover:bg-gray-700"
                    }`}
                    title="Paint directly on the 3D model"
                  >
                    3D
                  </button>
                  <button
                    type="button"
                    onClick={() => setPaintViewMode("split")}
                    className={`border-l border-gray-600 px-2 py-1 ${
                      paintViewMode === "split"
                        ? "bg-blue-700/60 text-white"
                        : "bg-gray-800 text-gray-300 hover:bg-gray-700"
                    }`}
                    title="Show the 3D model and BaseColour texture together"
                  >
                    Split
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      setPaintViewMode("texture");
                      setIsPaintSymmetryEnabled(false);
                    }}
                    className={`border-l border-gray-600 px-2 py-1 ${
                      paintViewMode === "texture"
                        ? "bg-blue-700/60 text-white"
                        : "bg-gray-800 text-gray-300 hover:bg-gray-700"
                    }`}
                    title="Paint directly on the BaseColour texture"
                  >
                    Texture
                  </button>
                </div>
              )}
              {isPainterEnabled &&
                status === "ready" &&
                comparisonModelCount === 1 &&
                paintFactionPreviewOptions.length > 0 && (
                  <label
                    className="flex items-center gap-1 text-gray-400"
                    title="Preview the unit with a faction's uniform colours. This never changes exported BaseColour textures."
                  >
                    Faction preview
                    <select
                      value={isPaintFactionColourPreviewEnabled ? paintFactionPreviewFaction : ""}
                      onChange={(event) => {
                        const faction = event.target.value;
                        if (!faction) {
                          setIsPaintFactionColourPreviewEnabled(false);
                          return;
                        }
                        setPaintFactionPreviewFaction(faction);
                        setIsPaintFactionColourPreviewEnabled(true);
                      }}
                      disabled={!canPreviewFactionColours}
                      className={`max-w-52 rounded border px-1.5 py-1 text-xs disabled:cursor-not-allowed disabled:opacity-50 ${
                        isPaintFactionColourPreviewEnabled
                          ? "border-emerald-500 bg-emerald-950/40 text-emerald-100"
                          : "border-gray-600 bg-gray-800 text-gray-100"
                      }`}
                      aria-label="Faction colour preview"
                    >
                      <option value="">Off</option>
                      {paintFactionPreviewOptions.map((faction) => (
                        <option key={faction} value={faction}>
                          {faction}
                        </option>
                      ))}
                    </select>
                    {isPaintFactionColourPreviewEnabled && paintFactionPreviewColours && (
                      <span
                        className="flex items-center gap-0.5"
                        title="Primary / secondary / tertiary faction colours"
                      >
                        {[
                          paintFactionPreviewColours.primary,
                          paintFactionPreviewColours.secondary,
                          paintFactionPreviewColours.tertiary,
                        ].map((colour, index) => (
                          <span
                            key={`${colour}-${index}`}
                            className="h-4 w-4 rounded-sm border border-gray-500"
                            style={{ backgroundColor: colour }}
                          />
                        ))}
                      </span>
                    )}
                    {isPaintFactionColourPreviewEnabled && paintFactionPreviewError && (
                      <span className="max-w-48 truncate text-amber-300" title={paintFactionPreviewError}>
                        {paintFactionPreviewError}
                      </span>
                    )}
                  </label>
                )}
              <button
                type="button"
                disabled={status !== "ready" || comparisonModelCount !== 1 || isPaintProjectOpening || isPaintExporting}
                onClick={openPaintedMod}
                className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-emerald-400 disabled:cursor-not-allowed disabled:opacity-40"
                title="Open a WHMM painted mod for continued editing"
              >
                {isPaintProjectOpening ? "Opening…" : "Open painted mod…"}
              </button>
              {!isPainterEnabled && paintExportStatus && (
                <span className="max-w-80 truncate text-gray-300" title={paintExportStatus}>
                  {paintExportStatus}
                </span>
              )}
            </div>
            <div className="flex w-full flex-wrap items-center gap-1.5 border-t border-gray-700/70 pt-1">
              {isPainterEnabled && status === "ready" && comparisonModelCount === 1 && (
                <>
                  <div className="relative">
                    <button
                      type="button"
                      onClick={() => setIsPaintLayersOpen((open) => !open)}
                      className={`rounded border px-2 py-1 ${
                        isPaintLayersOpen
                          ? "border-violet-400 bg-violet-900/50 text-violet-100"
                          : "border-gray-600 bg-gray-800 hover:border-violet-400"
                      }`}
                      title="Open paint layers"
                    >
                      Layers {paintLayers.length} · {paintActiveLayer?.name ?? "None"}
                    </button>
                    {isPaintLayersOpen && (
                      <div className="absolute left-0 top-full z-40 mt-1 w-80 rounded border border-gray-600 bg-gray-950/95 p-2 shadow-xl">
                        <div className="mb-1 flex items-center justify-between text-[11px]">
                          <span className="font-semibold text-gray-200">Painter layers</span>
                          <span className="text-gray-500">top → bottom</span>
                        </div>
                        <div className="max-h-64 space-y-1 overflow-y-auto pr-1">
                          {[...paintLayers].reverse().map((layer) => {
                            const index = paintLayers.findIndex((candidate) => candidate.id === layer.id);
                            const isActive = layer.id === paintActiveLayerId;
                            return (
                              <div
                                key={layer.id}
                                className={`flex items-center gap-1 rounded border px-1 py-1 ${
                                  isActive
                                    ? "border-violet-400 bg-violet-950/60"
                                    : "border-gray-700 bg-gray-900/80 hover:border-gray-500"
                                }`}
                                onClick={() => {
                                  const session = paintSessionRef.current;
                                  if (session?.setActiveLayer(layer.id)) {
                                    const decal = session.activeDecalInfo;
                                    if (decal) setPaintTextureViewId(decal.targetTextureId);
                                    setPaintHistoryVersion((value) => value + 1);
                                  }
                                }}
                              >
                                <span
                                  className={`w-4 shrink-0 text-center text-[10px] font-semibold ${
                                    layer.kind === "decal" ? "text-yellow-300" : "text-blue-300"
                                  }`}
                                  title={layer.kind === "decal" ? "Decal layer" : "Paint layer"}
                                >
                                  {layer.kind === "decal" ? "D" : "P"}
                                </span>
                                <input
                                  type="checkbox"
                                  checked={layer.visible}
                                  onClick={(event) => event.stopPropagation()}
                                  onChange={(event) => {
                                    if (paintSessionRef.current?.setLayerVisible(layer.id, event.target.checked)) {
                                      setPaintExportStatus("");
                                      setPaintHistoryVersion((value) => value + 1);
                                    }
                                  }}
                                  title="Layer visibility"
                                  aria-label={`Visibility: ${layer.name}`}
                                />
                                <input
                                  key={`${layer.id}:${layer.name}`}
                                  defaultValue={layer.name}
                                  onClick={(event) => event.stopPropagation()}
                                  onFocus={() => {
                                    if (paintSessionRef.current?.setActiveLayer(layer.id)) {
                                      setPaintHistoryVersion((value) => value + 1);
                                    }
                                  }}
                                  onBlur={(event) => {
                                    if (paintSessionRef.current?.renameLayer(layer.id, event.currentTarget.value)) {
                                      setPaintExportStatus("");
                                      setPaintHistoryVersion((value) => value + 1);
                                    } else {
                                      event.currentTarget.value = layer.name;
                                    }
                                  }}
                                  onKeyDown={(event) => {
                                    if (event.key === "Enter") event.currentTarget.blur();
                                  }}
                                  aria-label={`Layer name: ${layer.name}`}
                                  className="min-w-0 flex-1 rounded border border-gray-700 bg-gray-800 px-1 py-0.5 text-[11px] text-gray-100"
                                />
                                <input
                                  key={`${layer.id}:${layer.opacity}`}
                                  type="number"
                                  min={0}
                                  max={100}
                                  step={5}
                                  defaultValue={Math.round(layer.opacity * 100)}
                                  onClick={(event) => event.stopPropagation()}
                                  onFocus={() => {
                                    if (paintSessionRef.current?.setActiveLayer(layer.id)) {
                                      setPaintHistoryVersion((value) => value + 1);
                                    }
                                  }}
                                  onBlur={(event) => {
                                    const next = Number(event.currentTarget.value);
                                    if (
                                      Number.isFinite(next) &&
                                      paintSessionRef.current?.setLayerOpacity(layer.id, next / 100)
                                    ) {
                                      setPaintExportStatus("");
                                      setPaintHistoryVersion((value) => value + 1);
                                    } else {
                                      event.currentTarget.value = String(Math.round(layer.opacity * 100));
                                    }
                                  }}
                                  onKeyDown={(event) => {
                                    if (event.key === "Enter") event.currentTarget.blur();
                                  }}
                                  aria-label={`Layer opacity: ${layer.name}`}
                                  className="w-12 rounded border border-gray-700 bg-gray-800 px-1 py-0.5 text-right text-[11px] text-gray-100"
                                />
                                <span className="text-[10px] text-gray-500">%</span>
                                <button
                                  type="button"
                                  disabled={index >= paintLayers.length - 1}
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    if (paintSessionRef.current?.moveLayer(layer.id, 1)) {
                                      setPaintExportStatus("");
                                      setPaintHistoryVersion((value) => value + 1);
                                    }
                                  }}
                                  className="rounded px-1 text-gray-400 hover:bg-gray-700 hover:text-white disabled:opacity-25"
                                  title="Move layer up"
                                >
                                  ↑
                                </button>
                                <button
                                  type="button"
                                  disabled={index <= 0}
                                  onClick={(event) => {
                                    event.stopPropagation();
                                    if (paintSessionRef.current?.moveLayer(layer.id, -1)) {
                                      setPaintExportStatus("");
                                      setPaintHistoryVersion((value) => value + 1);
                                    }
                                  }}
                                  className="rounded px-1 text-gray-400 hover:bg-gray-700 hover:text-white disabled:opacity-25"
                                  title="Move layer down"
                                >
                                  ↓
                                </button>
                              </div>
                            );
                          })}
                          <div className="flex items-center gap-2 rounded border border-gray-800 bg-gray-900/50 px-2 py-1 text-[11px] text-gray-500">
                            <span title="Immutable source BaseColour">🔒 Base</span>
                            <span className="ml-auto">100%</span>
                          </div>
                        </div>
                        <div className="mt-2 flex flex-wrap gap-1 border-t border-gray-800 pt-2">
                          <button
                            type="button"
                            disabled={paintLayers.length >= 32}
                            onClick={() => {
                              if (paintSessionRef.current?.addLayer()) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-blue-400 disabled:opacity-40"
                            title={paintLayers.length >= 32 ? "Maximum 32 paint layers" : "Add paint layer"}
                          >
                            + Layer
                          </button>
                          <button
                            type="button"
                            disabled={!paintActiveLayer || paintLayers.length >= 32}
                            onClick={() => {
                              if (paintSessionRef.current?.duplicateActiveLayer()) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-blue-400 disabled:opacity-40"
                          >
                            Duplicate
                          </button>
                          <button
                            type="button"
                            disabled={paintLayers.length <= 1}
                            onClick={() => {
                              if (paintSessionRef.current?.deleteActiveLayer()) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-red-400 disabled:opacity-40"
                          >
                            Delete
                          </button>
                          <button
                            type="button"
                            disabled={!paintSessionRef.current}
                            onClick={() => {
                              if (paintSessionRef.current?.reset()) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-amber-400 disabled:opacity-40"
                            title="Clear all paint from the active layer"
                          >
                            Clear
                          </button>
                          <button
                            type="button"
                            disabled={
                              paintActiveLayerIndex <= 0 ||
                              paintActiveLayer?.kind !== "paint" ||
                              paintLayers[paintActiveLayerIndex - 1]?.kind !== "paint"
                            }
                            onClick={() => {
                              if (paintSessionRef.current?.mergeActiveLayerDown()) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-violet-400 disabled:opacity-40"
                            title="Merge active layer down, baking visibility and opacity"
                          >
                            Merge Down
                          </button>
                        </div>
                      </div>
                    )}
                  </div>
                  <input
                    ref={decalFileInputRef}
                    type="file"
                    accept=".png,.jpg,.jpeg,.webp,image/png,image/jpeg,image/webp"
                    className="hidden"
                    onChange={(event) => loadDecalFile(event.target.files?.[0])}
                  />
                  <input
                    ref={decalReplaceFileInputRef}
                    type="file"
                    accept=".png,.jpg,.jpeg,.webp,image/png,image/jpeg,image/webp"
                    className="hidden"
                    onChange={(event) => replaceActiveDecalFile(event.target.files?.[0])}
                  />
                  <button
                    type="button"
                    disabled={paintLayers.length >= 32}
                    onClick={() => decalFileInputRef.current?.click()}
                    className={`rounded border px-2 py-1 ${
                      pendingDecal
                        ? "border-yellow-400 bg-yellow-900/50 text-yellow-100"
                        : "border-gray-600 bg-gray-800 hover:border-yellow-400"
                    } disabled:cursor-not-allowed disabled:opacity-40`}
                    title="Choose a PNG, JPEG, or WebP image, then click the model or texture to place it"
                  >
                    {pendingDecal ? "Place Decal…" : "+ Decal"}
                  </button>
                  {pendingDecal && (
                    <button
                      type="button"
                      onClick={() => {
                        pendingDecalRef.current = undefined;
                        setPendingDecal(undefined);
                        setPaintExportStatus("");
                      }}
                      className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-gray-400"
                      title="Cancel decal placement"
                    >
                      Cancel
                    </button>
                  )}
                  {paintActiveDecal && paintActiveLayer && (
                    <div className="flex flex-wrap items-center gap-2 rounded border border-yellow-700/70 bg-yellow-950/30 px-2 py-1">
                      <span className="max-w-32 truncate text-yellow-200" title={paintActiveDecal.sourceName}>
                        Decal · {paintActiveDecal.sourceName}
                      </span>
                      <button
                        type="button"
                        onClick={() => decalReplaceFileInputRef.current?.click()}
                        className="rounded border border-gray-600 bg-gray-800 px-1.5 py-1 text-gray-300 hover:border-yellow-500"
                        title="Replace the source image while preserving this decal's placement and settings"
                      >
                        Replace Image
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          if (paintSessionRef.current?.resetActiveDecalTransform()) {
                            setPaintExportStatus("");
                            setPaintHistoryVersion((value) => value + 1);
                          }
                        }}
                        className="rounded border border-gray-600 bg-gray-800 px-1.5 py-1 text-gray-300 hover:border-yellow-500"
                        title="Reset size to 20%, restore natural image aspect, clear rotation and flips"
                      >
                        Reset Transform
                      </button>
                      <label
                        className="flex items-center gap-1 text-gray-300"
                        title="Tint the decal by its source luminance"
                      >
                        <input
                          type="checkbox"
                          checked={paintActiveDecal.tintEnabled}
                          onChange={(event) => updateDecalAndRefresh({ tintEnabled: event.target.checked })}
                        />
                        Tint
                      </label>
                      <input
                        type="color"
                        value={paintActiveDecalTint}
                        disabled={!paintActiveDecal.tintEnabled}
                        onChange={(event) => {
                          const value = Number.parseInt(event.target.value.slice(1), 16);
                          updateDecalAndRefresh({
                            tint: {
                              r: (value >> 16) & 0xff,
                              g: (value >> 8) & 0xff,
                              b: value & 0xff,
                            },
                          });
                        }}
                        className="h-6 w-8 cursor-pointer rounded border border-gray-600 bg-gray-800 p-0 disabled:cursor-not-allowed disabled:opacity-40"
                        aria-label="Decal tint color"
                      />
                      <label className="flex items-center gap-1 text-gray-400" title="Decal layer opacity">
                        Opacity
                        <input
                          type="range"
                          min={0}
                          max={1}
                          step={0.05}
                          value={paintActiveLayer.opacity}
                          onPointerDown={() => paintSessionRef.current?.beginActiveDecalTransform()}
                          onChange={(event) => {
                            if (
                              paintSessionRef.current?.setLayerOpacity(
                                paintActiveLayer.id,
                                Number(event.target.value),
                                false,
                              )
                            ) {
                              setPaintExportStatus("");
                              setPaintHistoryVersion((value) => value + 1);
                            }
                          }}
                          onPointerUp={finishActiveDecalControlGesture}
                          onPointerCancel={finishActiveDecalControlGesture}
                          onWheel={(event) =>
                            adjustRangeFromWheel(event, (value) => {
                              if (paintSessionRef.current?.setLayerOpacity(paintActiveLayer.id, value)) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((current) => current + 1);
                              }
                            })
                          }
                          className="w-16 accent-yellow-500"
                          aria-label="Decal opacity"
                        />
                      </label>
                      <label
                        className="flex items-center gap-1 text-gray-400"
                        title="Decal width as a fraction of the texture; aspect ratio is preserved"
                      >
                        Size
                        <input
                          type="range"
                          min={0.01}
                          max={1}
                          step={0.01}
                          value={paintActiveDecal.widthU}
                          onPointerDown={() => paintSessionRef.current?.beginActiveDecalTransform()}
                          onChange={(event) => resizeActiveDecal(Number(event.target.value), false)}
                          onPointerUp={finishActiveDecalControlGesture}
                          onPointerCancel={finishActiveDecalControlGesture}
                          onWheel={(event) =>
                            adjustRangeFromWheel(event, (value) => {
                              resizeActiveDecal(value);
                            })
                          }
                          className="w-20 accent-yellow-500"
                          aria-label="Decal size"
                        />
                      </label>
                      <label className="flex items-center gap-1 text-gray-400">
                        Rotate
                        <input
                          type="range"
                          min={-180}
                          max={180}
                          step={1}
                          value={paintActiveDecal.rotationDeg}
                          onPointerDown={() => paintSessionRef.current?.beginActiveDecalTransform()}
                          onChange={(event) =>
                            updateDecalAndRefresh({ rotationDeg: Number(event.target.value) }, false)
                          }
                          onPointerUp={finishActiveDecalControlGesture}
                          onPointerCancel={finishActiveDecalControlGesture}
                          onWheel={(event) =>
                            adjustRangeFromWheel(event, (value) => {
                              updateDecalAndRefresh({ rotationDeg: value });
                            })
                          }
                          className="w-20 accent-yellow-500"
                          aria-label="Decal rotation"
                        />
                        <span className="min-w-8 text-right tabular-nums text-yellow-200">
                          {Math.round(paintActiveDecal.rotationDeg)}°
                        </span>
                      </label>
                      <button
                        type="button"
                        onClick={() => updateDecalAndRefresh({ flipX: !paintActiveDecal.flipX })}
                        className={`rounded border px-1.5 py-1 ${
                          paintActiveDecal.flipX
                            ? "border-yellow-500 bg-yellow-900/50 text-yellow-100"
                            : "border-gray-600 bg-gray-800 text-gray-300 hover:border-yellow-500"
                        }`}
                        title="Flip the decal image horizontally"
                      >
                        Flip X
                      </button>
                      <button
                        type="button"
                        onClick={() => updateDecalAndRefresh({ flipY: !paintActiveDecal.flipY })}
                        className={`rounded border px-1.5 py-1 ${
                          paintActiveDecal.flipY
                            ? "border-yellow-500 bg-yellow-900/50 text-yellow-100"
                            : "border-gray-600 bg-gray-800 text-gray-300 hover:border-yellow-500"
                        }`}
                        title="Flip the decal image vertically"
                      >
                        Flip Y
                      </button>
                      <label
                        className={`flex items-center gap-1 ${
                          paintActiveDecal.hasNormalMap ? "text-gray-300" : "text-gray-600"
                        }`}
                        title={
                          paintActiveDecal.hasNormalMap
                            ? "Generate a tangent-space normal contribution from the decal"
                            : "This material has no decoded normal map"
                        }
                      >
                        <input
                          type="checkbox"
                          checked={paintActiveDecal.affectNormal && paintActiveDecal.hasNormalMap}
                          disabled={!paintActiveDecal.hasNormalMap}
                          onChange={(event) => updateDecalAndRefresh({ affectNormal: event.target.checked })}
                        />
                        Normal
                      </label>
                      {paintActiveDecal.hasNormalMap && paintActiveDecal.affectNormal && (
                        <>
                          <label className="flex items-center gap-1 text-gray-400">
                            Strength
                            <input
                              type="range"
                              min={-4}
                              max={4}
                              step={0.1}
                              value={paintActiveDecal.normalStrength}
                              onPointerDown={() => paintSessionRef.current?.beginActiveDecalTransform()}
                              onChange={(event) =>
                                updateDecalAndRefresh({ normalStrength: Number(event.target.value) }, false)
                              }
                              onPointerUp={finishActiveDecalControlGesture}
                              onPointerCancel={finishActiveDecalControlGesture}
                              onWheel={(event) =>
                                adjustRangeFromWheel(event, (value) => {
                                  updateDecalAndRefresh({ normalStrength: value });
                                })
                              }
                              className="w-20 accent-yellow-500"
                              aria-label="Decal normal strength"
                              title="Negative values engrave the decal; positive values raise it"
                            />
                            <span className="min-w-7 text-right tabular-nums text-yellow-200">
                              {paintActiveDecal.normalStrength.toFixed(1)}
                            </span>
                          </label>
                          <select
                            value={paintActiveDecal.normalHeightSource}
                            onChange={(event) =>
                              updateDecalAndRefresh({
                                normalHeightSource: event.target.value as "alpha" | "luminance" | "emboss",
                              })
                            }
                            className="rounded border border-gray-600 bg-gray-800 px-1.5 py-1 text-xs text-gray-100"
                            title="Height source used to generate the decal normal"
                          >
                            <option value="emboss">Relief: Emboss</option>
                            <option value="alpha">Height: Alpha</option>
                            <option value="luminance">Height: Luminance</option>
                          </select>
                          {paintActiveDecal.normalHeightSource === "emboss" && (
                            <>
                              <label
                                className="flex items-center gap-1 text-gray-400"
                                title="Width of the rounded emboss edge in source-image pixels"
                              >
                                Bevel
                                <input
                                  type="range"
                                  min={1}
                                  max={32}
                                  step={1}
                                  value={paintActiveDecal.normalBevelPx}
                                  onPointerDown={() => paintSessionRef.current?.beginActiveDecalTransform()}
                                  onChange={(event) =>
                                    updateDecalAndRefresh({ normalBevelPx: Number(event.target.value) }, false)
                                  }
                                  onPointerUp={finishActiveDecalControlGesture}
                                  onPointerCancel={finishActiveDecalControlGesture}
                                  onWheel={(event) =>
                                    adjustRangeFromWheel(event, (value) => {
                                      updateDecalAndRefresh({ normalBevelPx: value });
                                    })
                                  }
                                  className="w-16 accent-yellow-500"
                                  aria-label="Decal emboss bevel"
                                />
                                <span className="min-w-5 text-right tabular-nums text-yellow-200">
                                  {Math.round(paintActiveDecal.normalBevelPx)}
                                </span>
                              </label>
                              <label
                                className="flex items-center gap-1 text-gray-400"
                                title="Smooth the generated emboss height field before converting it to normals"
                              >
                                Soft
                                <input
                                  type="range"
                                  min={0}
                                  max={8}
                                  step={1}
                                  value={paintActiveDecal.normalSoftnessPx}
                                  onPointerDown={() => paintSessionRef.current?.beginActiveDecalTransform()}
                                  onChange={(event) =>
                                    updateDecalAndRefresh({ normalSoftnessPx: Number(event.target.value) }, false)
                                  }
                                  onPointerUp={finishActiveDecalControlGesture}
                                  onPointerCancel={finishActiveDecalControlGesture}
                                  onWheel={(event) =>
                                    adjustRangeFromWheel(event, (value) => {
                                      updateDecalAndRefresh({ normalSoftnessPx: value });
                                    })
                                  }
                                  className="w-14 accent-yellow-500"
                                  aria-label="Decal emboss softness"
                                />
                                <span className="min-w-4 text-right tabular-nums text-yellow-200">
                                  {Math.round(paintActiveDecal.normalSoftnessPx)}
                                </span>
                              </label>
                            </>
                          )}
                        </>
                      )}
                      <span className="text-[10px] text-gray-500">
                        Drag to move · texture corner scales · round handle rotates
                      </span>
                    </div>
                  )}
                  <label className="flex items-center gap-1 text-gray-400">
                    Color
                    <input
                      type="color"
                      value={paintColor}
                      disabled={paintBrushMode === "restore"}
                      onChange={(event) => choosePaintColor(event.target.value)}
                      className="h-6 w-8 cursor-pointer rounded border border-gray-600 bg-gray-800 p-0 disabled:cursor-not-allowed disabled:opacity-40"
                      aria-label="Paint color"
                    />
                  </label>
                  <div className="relative">
                    <div
                      className="flex min-h-5 items-center gap-1"
                      aria-label="Recently used paint colors"
                      title={
                        paintColorHistory.length > 0
                          ? "Recently used colors. Right-click to show full color history."
                          : "Colors appear here after they actually change painted pixels."
                      }
                      onContextMenu={(event) => {
                        event.preventDefault();
                        if (paintColorHistory.length > 0) setIsPaintColorHistoryOpen(true);
                      }}
                    >
                      {paintRecentColors.map((color) => (
                        <button
                          key={color}
                          type="button"
                          disabled={paintBrushMode === "restore"}
                          onClick={() => choosePaintColor(color)}
                          onContextMenu={(event) => {
                            event.preventDefault();
                            setIsPaintColorHistoryOpen(true);
                          }}
                          className={`h-5 w-5 rounded-sm border disabled:cursor-not-allowed disabled:opacity-40 ${
                            paintColor === color ? "border-white" : "border-gray-600"
                          }`}
                          style={{ backgroundColor: color }}
                          title={`Use recent color ${color}; right-click for full history`}
                          aria-label={`Use recent color ${color}`}
                        />
                      ))}
                    </div>
                    {isPaintColorHistoryOpen && paintColorHistory.length > 0 && (
                      <div
                        className="absolute left-0 top-full z-50 mt-1 w-56 rounded border border-gray-600 bg-gray-950/95 p-2 shadow-xl"
                        onContextMenu={(event) => event.preventDefault()}
                      >
                        <div className="mb-2 flex items-center justify-between">
                          <span className="text-[11px] font-semibold text-gray-200">Used color history</span>
                          <button
                            type="button"
                            onClick={() => setIsPaintColorHistoryOpen(false)}
                            className="rounded px-1 text-xs text-gray-400 hover:bg-gray-800 hover:text-white"
                            aria-label="Close color history"
                          >
                            ×
                          </button>
                        </div>
                        <div className="grid max-h-48 grid-cols-8 gap-1 overflow-y-auto">
                          {paintColorHistory.map((color) => (
                            <button
                              key={color}
                              type="button"
                              disabled={paintBrushMode === "restore"}
                              onClick={() => {
                                choosePaintColor(color);
                                setIsPaintColorHistoryOpen(false);
                              }}
                              className={`h-5 w-5 rounded-sm border disabled:cursor-not-allowed disabled:opacity-40 ${
                                paintColor === color ? "border-white" : "border-gray-600"
                              }`}
                              style={{ backgroundColor: color }}
                              title={`Use color ${color}`}
                              aria-label={`Use color ${color} from paint history`}
                            />
                          ))}
                        </div>
                      </div>
                    )}
                  </div>
                  <button
                    type="button"
                    onClick={() =>
                      setIsPaintEyedropperActive((active) => {
                        const next = !active;
                        if (next) {
                          setPaintSelectMode(undefined);
                          clearPaintHoverVisual();
                        }
                        return next;
                      })
                    }
                    className={`rounded border px-2 py-1 ${
                      isPaintEyedropperActive
                        ? "border-cyan-400 bg-cyan-900/60 text-cyan-100"
                        : "border-gray-600 bg-gray-800 hover:border-cyan-400"
                    }`}
                    title="Pick a BaseColour from the model, or hold Alt while clicking the model"
                  >
                    Pick
                  </button>
                  <label className="flex items-center gap-1 text-gray-400">
                    Select
                    <select
                      value={paintSelectMode || ""}
                      onChange={(event) => {
                        const value = event.target.value as UnitPainterSelectMode | "";
                        choosePaintSelectMode(value || undefined);
                      }}
                      className={`rounded border px-1.5 py-1 text-xs ${
                        paintSelectMode
                          ? "border-cyan-400 bg-cyan-950/50 text-cyan-100"
                          : "border-gray-600 bg-gray-800 text-gray-100"
                      }`}
                      aria-label="Selection tool"
                      title="Plain click selects once, then returns LMB to painting. Hold Shift to add or Ctrl to toggle while keeping selection mode active."
                    >
                      <option value="">Off</option>
                      <option value="material">Material</option>
                      <option value="island">UV island</option>
                      <option value="similar">Similar colors</option>
                    </select>
                  </label>
                  {paintSelectMode === "similar" && (
                    <label className="flex items-center gap-1 text-gray-400" title="Perceptual OKLab color tolerance">
                      Tol
                      <input
                        type="range"
                        min={0}
                        max={100}
                        step={1}
                        value={paintSimilarTolerance}
                        onChange={(event) => setPaintSimilarTolerance(Number(event.target.value))}
                        onWheel={(event) => adjustRangeFromWheel(event, setPaintSimilarTolerance)}
                        className="w-20 accent-yellow-500"
                        aria-label="Select Similar tolerance"
                      />
                      <span className="min-w-6 text-right tabular-nums text-yellow-200">{paintSimilarTolerance}</span>
                    </label>
                  )}
                  {!paintSelectMode && !pendingDecal && !paintActiveDecal && (
                    <>
                      <label className="flex items-center gap-1 text-gray-400">
                        Size
                        <input
                          type="range"
                          min={4}
                          max={64}
                          step={1}
                          value={paintBrushRadius}
                          onChange={(event) => setPaintBrushRadius(Number(event.target.value))}
                          onWheel={(event) => adjustRangeFromWheel(event, setPaintBrushRadius)}
                          className="w-20 accent-blue-500"
                          aria-label="Brush size"
                        />
                      </label>
                      <label className="flex items-center gap-1 text-gray-400">
                        Opacity
                        <input
                          type="range"
                          min={0.05}
                          max={1}
                          step={0.05}
                          value={paintBrushOpacity}
                          onChange={(event) => setPaintBrushOpacity(Number(event.target.value))}
                          onWheel={(event) => adjustRangeFromWheel(event, setPaintBrushOpacity)}
                          className="w-16 accent-blue-500"
                          aria-label="Brush opacity"
                        />
                      </label>
                      <label className="flex items-center gap-1 text-gray-400">
                        Hardness
                        <input
                          type="range"
                          min={0}
                          max={1}
                          step={0.05}
                          value={paintBrushHardness}
                          onChange={(event) => setPaintBrushHardness(Number(event.target.value))}
                          onWheel={(event) => adjustRangeFromWheel(event, setPaintBrushHardness)}
                          className="w-16 accent-blue-500"
                          aria-label="Brush hardness"
                        />
                      </label>
                      <select
                        value={paintBrushMode}
                        onChange={(event) => setPaintBrushMode(event.target.value as UnitPainterBrushMode)}
                        aria-label="Brush mode"
                        title={
                          paintBrushMode === "restore"
                            ? "Erase the active layer to reveal layers/Base below"
                            : "Brush mode"
                        }
                        className="rounded border border-gray-600 bg-gray-800 px-1.5 py-1 text-xs text-gray-100"
                      >
                        <option value="recolor">Recolor</option>
                        <option value="paint">Paint</option>
                        <option value="restore">Restore</option>
                      </select>
                      <button
                        type="button"
                        disabled={paintViewMode === "texture"}
                        onClick={() => setIsPaintSymmetryEnabled((enabled) => !enabled)}
                        className={`rounded border px-2 py-1 ${
                          isPaintSymmetryEnabled && paintViewMode !== "texture"
                            ? "border-fuchsia-400 bg-fuchsia-900/50 text-fuchsia-100"
                            : "border-gray-600 bg-gray-800 hover:border-fuchsia-400"
                        } disabled:cursor-not-allowed disabled:opacity-40`}
                        title={
                          paintViewMode === "texture"
                            ? "Model-space symmetry is available in the 3D or Split view."
                            : "Mirror brush strokes left/right across the model's local X=0 plane"
                        }
                      >
                        Symmetry X
                      </button>
                    </>
                  )}
                  {paintSelection && (
                    <>
                      <label className="flex items-center gap-1 text-gray-400">
                        Apply to
                        <select
                          value={paintScope}
                          onChange={(event) => {
                            const nextScope = event.target.value as UnitPainterSelectionScope;
                            if (paintSelectionPartition?.sourceScope !== nextScope) {
                              paintSessionRef.current?.clearSelectionPartitions();
                            }
                            setPaintScope(nextScope);
                            paintScopeRef.current = nextScope;
                            if (nextScope !== "material" && nextScope !== "island") {
                              setPaintIsolationMode("off");
                            }
                            refreshPaintSelectionVisual(nextScope);
                            clearPaintHoverVisual();
                          }}
                          disabled={!!paintSelectionPartition}
                          title={
                            paintSelectionPartition ? "Remove the split before changing selection scope" : "Paint scope"
                          }
                          aria-label="Apply paint to"
                          className="rounded border border-gray-600 bg-gray-800 px-1.5 py-1 text-xs text-gray-100 disabled:cursor-not-allowed disabled:opacity-60"
                        >
                          <option value="all">Whole model</option>
                          <option value="material" disabled={!paintSelection || paintScope === "similar"}>
                            Selected material
                          </option>
                          <option value="island" disabled={!paintSessionRef.current?.selectionHasUvIsland}>
                            Selected UV island
                          </option>
                          <option value="similar" disabled={!paintSessionRef.current?.hasSimilarSelection}>
                            Selected similar colors
                          </option>
                        </select>
                      </label>
                      <button
                        type="button"
                        disabled={
                          !paintSelection ||
                          (paintScope !== "material" && paintScope !== "island") ||
                          !!paintSelectionPartition ||
                          paintViewMode === "texture"
                        }
                        onClick={() => setPaintIsolationMode((mode) => (mode === "ghost" ? "off" : "ghost"))}
                        className={`rounded border px-2 py-1 ${
                          paintIsolationMode === "ghost"
                            ? "border-emerald-400 bg-emerald-900/50 text-emerald-100"
                            : "border-gray-600 bg-gray-800 hover:border-emerald-400"
                        } disabled:cursor-not-allowed disabled:opacity-40`}
                        title={
                          paintViewMode === "texture"
                            ? "Isolation is visible in the 3D or Split view."
                            : paintSelectionPartition
                              ? "Remove the split before isolating the selection."
                              : "Keep the selected material or UV island fully shaded and ghost the rest of the model."
                        }
                      >
                        Isolate
                      </button>
                      <button
                        type="button"
                        disabled={
                          !paintSelection ||
                          (paintScope !== "material" && paintScope !== "island") ||
                          !!paintSelectionPartition ||
                          paintViewMode === "texture"
                        }
                        onClick={() => setPaintIsolationMode((mode) => (mode === "hide" ? "off" : "hide"))}
                        className={`rounded border px-2 py-1 ${
                          paintIsolationMode === "hide"
                            ? "border-emerald-400 bg-emerald-900/50 text-emerald-100"
                            : "border-gray-600 bg-gray-800 hover:border-emerald-400"
                        } disabled:cursor-not-allowed disabled:opacity-40`}
                        title="Show only the selected material or UV island while keeping the hidden geometry paintable and selectable."
                      >
                        Hide others
                      </button>
                      {paintSelection && paintScope !== "similar" && !paintSelectionPartition && (
                        <label
                          className="flex items-center gap-1 text-gray-400"
                          title="Expand the selected material/UV-island mask outward by this many texture pixels. This gives fills and scoped Texture-view painting a small border beyond the exact UV footprint, which helps prevent visible seams from texture filtering and mipmaps. Pixels already occupied by other UVs are protected, so padding should not paint into unrelated mapped areas. This does not increase the normal 3D brush size."
                        >
                          Pad
                          <select
                            value={paintTexturePadding}
                            onChange={(event) => setPaintTexturePadding(Number(event.target.value))}
                            aria-label="UV padding"
                            className="rounded border border-gray-600 bg-gray-800 px-1.5 py-1 text-xs text-gray-100"
                          >
                            {[0, 2, 4, 8].map((padding) => (
                              <option key={padding} value={padding}>
                                {padding}px
                              </option>
                            ))}
                          </select>
                        </label>
                      )}
                    </>
                  )}
                  {paintSelection && (
                    <>
                      <span
                        className={`max-w-40 truncate ${
                          paintScope === "island"
                            ? "text-violet-300"
                            : paintScope === "similar"
                              ? "text-yellow-300"
                              : "text-cyan-300"
                        }`}
                        title={
                          (paintSessionRef.current?.selectionCount ?? 0) > 1
                            ? `${paintSessionRef.current?.selectionCount} selections`
                            : `${paintSelection.objectName} · ${paintSelection.materialName}`
                        }
                      >
                        {paintScope === "similar"
                          ? "Similar colors selected"
                          : (paintSessionRef.current?.selectionCount ?? 0) > 1
                            ? `${paintSessionRef.current?.selectionCount} ${
                                paintScope === "island" ? "UV islands" : "materials"
                              } selected`
                            : `${paintSelection.objectName} · ${paintSelection.materialName}`}
                      </span>
                      {paintScope !== "all" && (
                        <>
                          <span className="text-gray-500">Split</span>
                          {(
                            [
                              ["vertical", "V", "Vertical split"],
                              ["horizontal", "H", "Horizontal split"],
                              ["slash", "/", "Diagonal / split"],
                              ["backslash", "\\", "Diagonal \\ split"],
                              ["x", "X", "Both diagonals"],
                            ] as Array<[UnitPainterSelectionSplitKind, string, string]>
                          ).map(([kind, label, title]) => (
                            <button
                              key={kind}
                              type="button"
                              onClick={() => {
                                const session = paintSessionRef.current;
                                if (!session) return;
                                if (session.splitSelection(paintScope, kind)) {
                                  setPaintIsolationMode("off");
                                  clearPaintSelectionVisual();
                                  setPaintHistoryVersion((value) => value + 1);
                                }
                              }}
                              className={`rounded border px-1.5 py-1 ${
                                paintSelectionPartition?.kind === kind
                                  ? "border-yellow-400 bg-yellow-900/50 text-yellow-100"
                                  : "border-gray-600 bg-gray-800 hover:border-yellow-400"
                              }`}
                              title={paintSelectionPartition ? `${title} inside the active region` : title}
                            >
                              {label}
                            </button>
                          ))}
                        </>
                      )}
                      {paintSelectionPartition && (
                        <>
                          <span
                            className="max-w-48 truncate text-yellow-200"
                            title={paintSelectionPartition.pathLabels.join(" › ")}
                          >
                            {paintSelectionPartition.pathLabels.join(" › ")}
                          </span>
                          <span className="text-gray-500">Region</span>
                          {paintSelectionPartition.regions.map((region) => (
                            <button
                              key={region.id}
                              type="button"
                              onClick={(event) => {
                                const operation = event.ctrlKey ? "toggle" : event.shiftKey ? "add" : "replace";
                                if (paintSessionRef.current?.setSelectionPartitionRegion(region.id, operation)) {
                                  setPaintHistoryVersion((value) => value + 1);
                                }
                              }}
                              className={`rounded border px-1.5 py-1 ${
                                region.active
                                  ? "border-yellow-400 bg-yellow-900/50 text-yellow-100"
                                  : "border-gray-600 bg-gray-800 hover:border-yellow-400"
                              }`}
                              title="Click selects this region. Shift adds; Ctrl toggles."
                            >
                              {region.label}
                            </button>
                          ))}
                          <button
                            type="button"
                            onClick={() => {
                              if (paintSessionRef.current?.selectAllSelectionPartitionRegions()) {
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className={`rounded border px-1.5 py-1 ${
                              paintSelectionPartition.allActive
                                ? "border-yellow-400 bg-yellow-900/50 text-yellow-100"
                                : "border-gray-600 bg-gray-800 hover:border-yellow-400"
                            }`}
                            title="Activate the complete parent selection while keeping the split"
                          >
                            {paintSelectionPartition.regions.length === 2 ? "Both" : "All"}
                          </button>
                          <button
                            type="button"
                            onClick={() => {
                              const session = paintSessionRef.current;
                              if (session?.removeSelectionPartition()) {
                                if (session.selectionPartitionInfo) clearPaintSelectionVisual();
                                else refreshPaintSelectionVisual(paintScope);
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-1.5 py-1 hover:border-gray-400"
                            title="Remove the current split and return one split level"
                          >
                            Unsplit
                          </button>
                          {paintSelectionPartition.depth > 1 && (
                            <button
                              type="button"
                              onClick={() => {
                                if (paintSessionRef.current?.clearSelectionPartitions()) {
                                  refreshPaintSelectionVisual(paintScope);
                                  setPaintHistoryVersion((value) => value + 1);
                                }
                              }}
                              className="rounded border border-gray-600 bg-gray-800 px-1.5 py-1 hover:border-gray-400"
                              title="Remove every nested split and return to the original selection"
                            >
                              Clear splits
                            </button>
                          )}
                        </>
                      )}
                      {paintSelectionPartition ? (
                        <>
                          <button
                            type="button"
                            disabled={paintBrushMode === "restore"}
                            onClick={() => {
                              const scope = paintSelectionPartition?.sourceScope;
                              if (scope && paintSessionRef.current?.fillSelection(scope, brushSettingsRef.current)) {
                                rememberUsedPaintColor(paintColor);
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-yellow-400 disabled:cursor-not-allowed disabled:opacity-40"
                            title="Fill the currently active split region"
                          >
                            Fill region
                          </button>
                          <button
                            type="button"
                            onClick={() => {
                              const scope = paintSelectionPartition?.sourceScope;
                              if (scope && paintSessionRef.current?.resetSelection(scope)) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-amber-400"
                            title="Clear the active paint layer inside the current split region"
                          >
                            Clear region
                          </button>
                        </>
                      ) : paintScope === "similar" ? (
                        <>
                          <button
                            type="button"
                            disabled={paintBrushMode === "restore"}
                            onClick={() => {
                              if (paintSessionRef.current?.fillSelection("similar", brushSettingsRef.current)) {
                                rememberUsedPaintColor(paintColor);
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-yellow-400 disabled:cursor-not-allowed disabled:opacity-40"
                            title={
                              paintBrushMode === "restore"
                                ? "Use Clear similar to erase this area from the active layer"
                                : "Fill the frozen similar-color selection"
                            }
                          >
                            Fill similar
                          </button>
                          <button
                            type="button"
                            onClick={() => {
                              if (paintSessionRef.current?.resetSelection("similar")) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-amber-400"
                            title="Clear the active paint layer inside the similar-color selection"
                          >
                            Clear similar
                          </button>
                        </>
                      ) : (
                        <>
                          <button
                            type="button"
                            disabled={paintBrushMode === "restore"}
                            onClick={() => {
                              if (
                                paintSessionRef.current?.fillSelection(
                                  "material",
                                  brushSettingsRef.current,
                                  paintTexturePadding,
                                )
                              ) {
                                rememberUsedPaintColor(paintColor);
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-cyan-400 disabled:cursor-not-allowed disabled:opacity-40"
                            title={
                              paintBrushMode === "restore"
                                ? "Use Clear material to erase this area from the active layer"
                                : "Fill the selected material UV footprint with the current color"
                            }
                          >
                            Fill material
                          </button>
                          <button
                            type="button"
                            disabled={!paintSessionRef.current?.selectionHasUvIsland || paintBrushMode === "restore"}
                            onClick={() => {
                              if (
                                paintSessionRef.current?.fillSelection(
                                  "island",
                                  brushSettingsRef.current,
                                  paintTexturePadding,
                                )
                              ) {
                                rememberUsedPaintColor(paintColor);
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-cyan-400 disabled:cursor-not-allowed disabled:opacity-40"
                            title={
                              paintBrushMode === "restore"
                                ? "Use Clear island to erase this area from the active layer"
                                : "Fill only the selected UV island with the current color"
                            }
                          >
                            Fill island
                          </button>
                          <button
                            type="button"
                            onClick={() => {
                              if (paintSessionRef.current?.resetSelection("material")) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-amber-400"
                            title="Clear the active paint layer inside the selected material"
                          >
                            Clear material
                          </button>
                          <button
                            type="button"
                            disabled={!paintSessionRef.current?.selectionHasUvIsland}
                            onClick={() => {
                              if (paintSessionRef.current?.resetSelection("island")) {
                                setPaintExportStatus("");
                                setPaintHistoryVersion((value) => value + 1);
                              }
                            }}
                            className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-amber-400 disabled:cursor-not-allowed disabled:opacity-40"
                            title="Clear the active paint layer inside the selected UV island"
                          >
                            Clear island
                          </button>
                        </>
                      )}
                      <button
                        type="button"
                        onClick={clearPaintSelection}
                        className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-gray-400"
                        title="Clear the current painter selection"
                      >
                        Clear selection
                      </button>
                    </>
                  )}
                  <button
                    type="button"
                    disabled={!paintSessionRef.current?.canUndo}
                    onClick={() => {
                      if (paintSessionRef.current?.undo()) setPaintHistoryVersion((value) => value + 1);
                    }}
                    title="Undo (Ctrl+Z)"
                    className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-blue-400 disabled:cursor-not-allowed disabled:opacity-40"
                  >
                    Undo
                  </button>
                  <button
                    type="button"
                    disabled={!paintSessionRef.current?.canRedo}
                    onClick={() => {
                      if (paintSessionRef.current?.redo()) setPaintHistoryVersion((value) => value + 1);
                    }}
                    title="Redo (Ctrl+Y or Ctrl+Shift+Z)"
                    className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-blue-400 disabled:cursor-not-allowed disabled:opacity-40"
                  >
                    Redo
                  </button>
                  <details className="group relative">
                    <summary
                      className="cursor-pointer list-none rounded border border-gray-600 bg-gray-800 px-2 py-1 text-gray-300 hover:border-violet-400 [&::-webkit-details-marker]:hidden"
                      title="Faction-specific save and generated-name options"
                    >
                      Save options{isPaintFactionScoped ? " · faction only" : ""}
                    </summary>
                    <div className="absolute left-0 top-full z-40 mt-1 flex w-[min(36rem,calc(100vw-2rem))] max-w-[calc(100vw-2rem)] flex-wrap items-center gap-2 rounded border border-gray-600 bg-gray-950/95 p-2 shadow-xl">
                      <label
                        className={`flex items-center gap-1 rounded border px-2 py-1 ${
                          isPaintFactionScoped
                            ? "border-violet-400 bg-violet-900/40 text-violet-100"
                            : "border-gray-600 bg-gray-800 text-gray-300"
                        }`}
                        title={
                          paintFactionScopeSource
                            ? "Save a new VMD and assign it only to one faction"
                            : "Faction-scoped saving needs unit DB context; open the unit from Unit Viewer"
                        }
                      >
                        <input
                          type="checkbox"
                          checked={isPaintFactionScoped}
                          disabled={!paintFactionScopeSource || isPaintExporting}
                          onChange={(event) => {
                            const enabled = event.target.checked;
                            setIsPaintFactionScoped(enabled);
                            if (enabled && paintFactionScopeSource && !paintFactionNamesCustomized) {
                              const defaults = getPainterFactionScopeDefaults(
                                paintFactionScopeSource,
                                assetPath,
                                paintFaction,
                              );
                              setPaintFactionVariantName(defaults.variantName);
                              setPaintFactionVmdFilename(defaults.vmdFilename);
                            }
                            setPaintFactionScopeDirty(true);
                          }}
                          className="accent-violet-500"
                        />
                        Save for faction only
                      </label>
                      {isPaintFactionScoped && paintFactionScopeSource && (
                        <>
                          <input
                            list="unit-painter-faction-keys"
                            value={paintFaction}
                            onChange={(event) => {
                              const faction = event.target.value;
                              setPaintFaction(faction);
                              if (!paintFactionNamesCustomized) {
                                const defaults = getPainterFactionScopeDefaults(
                                  paintFactionScopeSource,
                                  assetPath,
                                  faction,
                                );
                                setPaintFactionVariantName(defaults.variantName);
                                setPaintFactionVmdFilename(defaults.vmdFilename);
                              }
                              setPaintFactionScopeDirty(true);
                            }}
                            placeholder="Choose faction"
                            aria-label="Faction key for painted unit variant"
                            className="w-52 rounded border border-violet-500/70 bg-gray-800 px-2 py-1 text-xs text-gray-100"
                            title="Only this faction will use the painted unit variant"
                          />
                          <datalist id="unit-painter-faction-keys">
                            {paintFactionSaveOptions.map((faction) => (
                              <option key={faction} value={faction} />
                            ))}
                          </datalist>
                          <details
                            open={isPaintFactionAdvancedOpen}
                            onToggle={(event) => setIsPaintFactionAdvancedOpen(event.currentTarget.open)}
                            className="group relative"
                          >
                            <summary
                              className="cursor-pointer list-none rounded border border-gray-600 bg-gray-800 px-2 py-1 text-gray-400 hover:border-violet-400 hover:text-gray-200 [&::-webkit-details-marker]:hidden"
                              title="Override the automatically generated variant key and VMD filename"
                            >
                              Advanced names{paintFactionNamesCustomized ? " · custom" : ""}
                            </summary>
                            <div className="absolute left-0 top-full z-30 mt-1 flex w-[min(34rem,calc(100vw-3rem))] max-w-[calc(100vw-3rem)] flex-wrap items-end gap-2 rounded border border-gray-600 bg-gray-900 p-2 shadow-xl">
                              <label className="min-w-0 flex-1 text-[10px] text-gray-400">
                                Variant key
                                <input
                                  value={paintFactionVariantName}
                                  onChange={(event) => {
                                    setPaintFactionVariantName(event.target.value);
                                    setPaintFactionNamesCustomized(true);
                                    setPaintFactionScopeDirty(true);
                                  }}
                                  placeholder="new variant key"
                                  aria-label="New variants_tables variant key"
                                  className="mt-0.5 w-full rounded border border-violet-500/70 bg-gray-800 px-2 py-1 text-xs text-gray-100"
                                  title="New variants_tables.variant_name"
                                />
                              </label>
                              <label className="min-w-0 flex-1 text-[10px] text-gray-400">
                                VMD filename
                                <input
                                  value={paintFactionVmdFilename}
                                  onChange={(event) => {
                                    setPaintFactionVmdFilename(event.target.value);
                                    setPaintFactionNamesCustomized(true);
                                    setPaintFactionScopeDirty(true);
                                  }}
                                  placeholder="new VMD filename"
                                  aria-label="New VMD filename"
                                  className="mt-0.5 w-full rounded border border-violet-500/70 bg-gray-800 px-2 py-1 text-xs text-gray-100"
                                  title="New variants_tables.variant_filename (without .variantmeshdefinition)"
                                />
                              </label>
                              <button
                                type="button"
                                disabled={!paintFactionNamesCustomized}
                                onClick={() => {
                                  const defaults = getPainterFactionScopeDefaults(
                                    paintFactionScopeSource,
                                    assetPath,
                                    paintFaction,
                                  );
                                  setPaintFactionVariantName(defaults.variantName);
                                  setPaintFactionVmdFilename(defaults.vmdFilename);
                                  setPaintFactionNamesCustomized(false);
                                  setPaintFactionScopeDirty(true);
                                }}
                                className="rounded border border-gray-600 bg-gray-800 px-2 py-1 text-xs text-gray-300 hover:border-violet-400 disabled:cursor-not-allowed disabled:opacity-40"
                                title="Use automatically generated names based on the unit and faction"
                              >
                                Reset
                              </button>
                            </div>
                          </details>
                        </>
                      )}
                    </div>
                  </details>
                  <button
                    type="button"
                    disabled={!paintSessionRef.current || isPaintExporting}
                    onClick={() => savePaintedMod(paintPackPath ? "save" : "create")}
                    className="rounded border border-blue-500 bg-blue-700/40 px-2 py-1 text-blue-100 hover:bg-blue-700/60 disabled:cursor-not-allowed disabled:opacity-40"
                    title={paintPackPath ? `Save to ${paintPackPath}` : "Create a painted mod pack"}
                  >
                    {isPaintExporting
                      ? paintPackPath
                        ? "Saving…"
                        : "Creating…"
                      : paintPackPath
                        ? "Save painted mod"
                        : "Create painted mod"}
                  </button>
                  {paintPackPath && (
                    <button
                      type="button"
                      disabled={!paintSessionRef.current || isPaintExporting}
                      onClick={() => savePaintedMod("saveAs")}
                      className="rounded border border-gray-600 bg-gray-800 px-2 py-1 hover:border-blue-400 disabled:cursor-not-allowed disabled:opacity-40"
                      title="Save the painted mod to a different pack"
                    >
                      Save As…
                    </button>
                  )}
                  {paintPackPath ? (
                    <span
                      className={paintHasUnsavedChanges ? "font-medium text-amber-300" : "font-medium text-emerald-300"}
                      title={
                        paintHasUnsavedChanges
                          ? "The painted mod has unsaved changes"
                          : "The painted mod matches the last successful save"
                      }
                    >
                      {paintHasUnsavedChanges ? "Modified" : "Saved"}
                    </span>
                  ) : paintHasUnsavedChanges ? (
                    <span className="font-medium text-amber-300" title="Paint changes have not been saved to a mod yet">
                      Modified
                    </span>
                  ) : null}
                  {paintTextureCount === 0 && <span className="text-amber-300">No editable base-colour texture</span>}
                  {paintExportStatus && (
                    <span className="max-w-56 truncate text-gray-300" title={paintExportStatus}>
                      {paintExportStatus}
                    </span>
                  )}
                </>
              )}
            </div>
          </div>
        )}
        <div className="pointer-events-none absolute bottom-2 left-3 rounded bg-black/50 px-2 py-1 text-[11px] text-gray-300">
          {painterEnabledRef.current
            ? "Left drag: paint · B: brush · E: restore · [/]: size · Shift+[/]: hardness · X: symmetry · Alt+click: pick color · Alt+drag: orbit · Select menu: material / island / similar · Esc: clear selection · Ctrl+Z/Y: undo/redo · Right drag: pan · Wheel: zoom"
            : "Left drag: orbit · Right drag: pan · Wheel: zoom"}
        </div>
      </div>
      {variantMeshSessionId && !variantCatalogReady && (
        <div className="shrink-0 border-t border-gray-700 bg-gray-900 px-3 py-2 text-xs text-gray-400">
          {localized.unitViewerLoadingAppearances || "Loading unit appearances…"}
        </div>
      )}
      {variantMeshSessionId && variantCatalog && activeVariantSlots.length > 0 && (
        <div className="shrink-0 border-t border-gray-700 bg-gray-900 px-3 py-2">
          <div className="mb-1 flex items-baseline gap-2 text-xs">
            <span className="font-semibold text-gray-200">{localized.unitViewerAppearance || "Appearance"}</span>
            <span className="text-gray-500">
              {(localized.unitViewerAppearanceCombinations || "{{count}} combinations").replace(
                "{{count}}",
                `${variantCatalog.combinationCount.toLocaleString()}${variantCatalog.combinationCountCapped ? "+" : ""}`,
              )}
            </span>
            {allVariantSlots.length > 0 && (
              <span className="text-blue-300">
                {comparisonModelCount} models
                {comparisonColumnSlot ? ` · columns: ${comparisonColumnSlot.label}` : ""}
                {comparisonRowSlot ? ` · rows: ${comparisonRowSlot.label}` : ""}
                {comparisonLayerSlot ? ` · layers: ${comparisonLayerSlot.label}` : ""}
              </span>
            )}
          </div>
          <div className="flex max-h-20 flex-wrap gap-x-3 gap-y-1 overflow-auto">
            {activeVariantSlots.map((slot) => (
              <label key={slot.slotPath} className="flex min-w-36 flex-1 items-center gap-1 text-[11px] text-gray-400">
                <span className="max-w-28 shrink-0 truncate" title={slot.slotPath}>
                  {slot.label}
                </span>
                <select
                  aria-label={`Appearance: ${slot.label}`}
                  value={variantSelections[slot.slotPath] ?? slot.defaultChoiceIndex}
                  onChange={(event) => {
                    selectVariantChoice([{ slotPath: slot.slotPath, choiceIndex: Number(event.target.value) }]);
                  }}
                  className="min-w-0 flex-1 rounded border border-gray-600 bg-gray-800 px-1.5 py-1 text-xs text-gray-100"
                >
                  <option
                    value={ALL_VARIANTS}
                    disabled={!allVariantSlotPaths.has(slot.slotPath) && allVariantSlotPaths.size >= 3}
                  >
                    All
                  </option>
                  {slot.choices.map((choice) => (
                    <option key={choice.key} value={choice.index}>
                      {choice.index + 1} · {choice.label}
                    </option>
                  ))}
                </select>
              </label>
            ))}
          </div>
          {comparisonColumnSlot && (
            <div
              className="mt-1 truncate text-[10px] text-gray-500"
              title={comparisonColumnSlot.choices.map((choice) => `${choice.index + 1}: ${choice.label}`).join(" · ")}
            >
              Columns:{" "}
              {comparisonColumnSlot.choices.map((choice) => `${choice.index + 1}: ${choice.label}`).join(" · ")}
            </div>
          )}
          {comparisonRowSlot && (
            <div
              className="truncate text-[10px] text-gray-500"
              title={comparisonRowSlot.choices.map((choice) => `${choice.index + 1}: ${choice.label}`).join(" · ")}
            >
              Rows: {comparisonRowSlot.choices.map((choice) => `${choice.index + 1}: ${choice.label}`).join(" · ")}
            </div>
          )}
          {comparisonLayerSlot && (
            <div
              className="truncate text-[10px] text-gray-500"
              title={comparisonLayerSlot.choices.map((choice) => `${choice.index + 1}: ${choice.label}`).join(" · ")}
            >
              Layers: {comparisonLayerSlot.choices.map((choice) => `${choice.index + 1}: ${choice.label}`).join(" · ")}
            </div>
          )}
        </div>
      )}
      <div className="flex min-h-9 shrink-0 items-center gap-2 border-t border-gray-700 bg-gray-900 px-2 py-1 text-xs text-gray-300">
        <button
          type="button"
          disabled={!clipDuration}
          onClick={() => {
            setIsPlaying(!isPlaying);
            publishPlayback({ isPlaying: !isPlaying, time: contextRef.current?.actions[0]?.time });
          }}
          aria-label={isPlaying ? "Pause animation" : "Play animation"}
          title={isPlaying ? "Pause animation" : "Play animation"}
          className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded border border-gray-600 bg-gray-800 text-gray-200 hover:border-blue-400 disabled:cursor-not-allowed disabled:opacity-40"
        >
          {isPlaying ? <IoPause size={14} /> : <IoPlay size={14} />}
        </button>
        <button
          type="button"
          disabled={!clipDuration}
          onClick={() => {
            seekAnimation(0);
            setIsPlaying(true);
            publishPlayback({ isPlaying: true });
          }}
          aria-label="Restart animation"
          title="Restart animation"
          className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded border border-gray-600 bg-gray-800 text-gray-200 hover:border-blue-400 disabled:cursor-not-allowed disabled:opacity-40"
        >
          <IoRefresh size={14} />
        </button>
        {animationOptions.length > 0 ? (
          <select
            value={selectedAnimationPath}
            onChange={(event) => {
              setCurrentTime(0);
              setIsPlaying(true);
              setSelectedAnimationPath(event.target.value);
              const reference = animationOptions.find((option) => option.key === event.target.value)?.reference;
              publishPlayback({
                isPlaying: true,
                animation: {
                  path: reference?.path ?? "",
                  fragmentPath: reference?.fragmentPath ?? undefined,
                  metadataPath: reference?.metadataPath ?? undefined,
                },
              });
            }}
            aria-label="Animation"
            title={selectedAnimation?.path || ""}
            className="min-w-0 max-w-[18rem] flex-1 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-xs text-gray-100"
          >
            {showAllAnimations || !hasListedAnimations ? (
              animationOptions.map(renderAnimationOption)
            ) : (
              <>
                {animationOptions.filter((animation) => !animation.category).map(renderAnimationOption)}
                {LISTED_ANIMATION_CATEGORIES.map((category) => {
                  const group = animationOptions.filter((animation) => animation.category === category);
                  const [labelKey, fallback] = ANIMATION_CATEGORY_LABELS[category];
                  return (
                    group.length > 0 && (
                      <optgroup key={category} label={localized[labelKey] || fallback}>
                        {group.map(renderAnimationOption)}
                      </optgroup>
                    )
                  );
                })}
              </>
            )}
          </select>
        ) : (
          <span className="min-w-0 flex-1 truncate text-gray-500">No animations available</span>
        )}
        {hasListedAnimations && (
          <label className="flex shrink-0 cursor-pointer items-center gap-1 whitespace-nowrap">
            <input
              type="checkbox"
              checked={showAllAnimations}
              onChange={(event) => toggleAllAnimations(event.target.checked)}
            />
            {localized.unitViewerAllAnimations || "All animations"}
          </label>
        )}
        <select
          value={animationSpeed}
          onChange={(event) => {
            setAnimationSpeed(Number(event.target.value));
            publishPlayback({ speed: Number(event.target.value) });
          }}
          aria-label="Animation speed"
          title="Animation speed"
          disabled={!clipDuration}
          className="w-18 shrink-0 rounded border border-gray-600 bg-gray-800 px-2 py-1 text-xs text-gray-100 disabled:cursor-not-allowed disabled:opacity-40"
        >
          {ANIMATION_SPEEDS.map((speed) => (
            <option key={speed} value={speed}>
              {Math.round(speed * 100)}%
            </option>
          ))}
        </select>
        <input
          type="range"
          min={0}
          max={clipDuration || 1}
          step={0.01}
          value={Math.min(currentTime, clipDuration || 1)}
          onChange={(event) => seekAnimation(Number(event.target.value))}
          onWheel={(event) => adjustRangeFromWheel(event, seekAnimation)}
          aria-label="Animation timeline"
          disabled={!clipDuration}
          className="hidden min-w-24 flex-2 accent-blue-500 sm:block"
        />
        <span className="w-16 shrink-0 text-right tabular-nums text-gray-500">
          {clipDuration ? `${formatAnimationTime(currentTime)} / ${formatAnimationTime(clipDuration)}` : "—"}
        </span>
      </div>
      {visibleWarnings.length > 0 && (
        <div className="max-h-16 shrink-0 overflow-y-auto border-t border-amber-700/50 bg-amber-950/30 px-3 py-2 text-xs text-amber-200">
          {visibleWarnings.join(" | ")}
        </div>
      )}
    </div>
  );
});

export default VisualsModelPreview;
