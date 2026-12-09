// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). The Visuals session handlers
// (S17-2a): argument builders and response forwarding over the Rust `visuals_*` commands. Free of Electron except
// `getMainBackend`, so tests mock that one import. Large results (search, catalog) are forwarded as the backend's JSON
// text and parsed in the preload; small ones are parsed here.
import hash from "object-hash";
import * as nodePath from "path";
import type {
  UnitPainterFactionMaskBindingsResult,
  UnitViewerBinClipsResult,
  UnitViewerHelperSessionOpenArgs,
  UnitViewerSkeletonAnimResult,
  VisualsDdsPreviewResult,
  VisualsExtractResult,
  VisualsReadVmdResult,
  VisualsResolveResult,
  VisualsSessionDiagnosticsResult,
  VisualsSessionOpenArgs,
  VisualsSessionOpenResult,
} from "./bindings";
import { unitAssetUrl } from "../assetUrls";
import { getMainBackend } from "./main";
import { collator } from "../utility/packFileSorting";

/** The per-game file-list cache, in the app's visuals cache folder (`userData/visuals/`). */
export const visualsFilesCacheFileName = (game: string) => `files-cache-${game}.bin`;

/** `visuals_` + the object-hash of game, language and the default-sorted enabled mod paths. */
export const buildVisualsSessionId = (game: string, language: string, enabledModPaths: readonly string[]): string =>
  `visuals_${hash({ game, language, enabledModPaths: [...enabledModPaths].sort() })}`;

/**
 * The session's pack lists: the `variants*` packs in collator order that exist, then `data.pack` if it exists (low to
 * high priority), and the mods in the order given (`sortByNameAndLoadOrder`).
 */
export const buildVisualsPackLists = (inputs: {
  dataFolder: string;
  allVanillaPackNames: Iterable<string>;
  exists: (path: string) => boolean;
  sortedModPaths: readonly string[];
}): { vanillaPackPaths: string[]; modPackPaths: string[] } => {
  const variants = [...inputs.allVanillaPackNames]
    .filter((packName) => packName.toLowerCase().startsWith("variants"))
    .map((packName) => nodePath.join(inputs.dataFolder, packName))
    .filter((packPath) => inputs.exists(packPath))
    .toSorted((first, second) => collator.compare(nodePath.basename(first), nodePath.basename(second)));
  const dataPackPath = nodePath.join(inputs.dataFolder, "data.pack");
  return {
    vanillaPackPaths: [...variants, ...(inputs.exists(dataPackPath) ? [dataPackPath] : [])],
    modPackPaths: [...inputs.sortedModPaths],
  };
};

/** The message of a failed backend call: the `CommandError` JSON a command rejects with is unwrapped. */
export const visualsErrorMessage = (error: unknown, fallback: string): string => {
  if (!(error instanceof Error)) return fallback;
  try {
    const parsed: unknown = JSON.parse(error.message);
    if (parsed && typeof parsed === "object" && typeof (parsed as { message?: unknown }).message === "string") {
      return (parsed as { message: string }).message;
    }
  } catch {
    // Not JSON: a plain error such as the missing-addon message.
  }
  return error.message;
};

const command = (name: string, args: unknown): Promise<string> =>
  getMainBackend().command(name, JSON.stringify(args), null);

/** Sessions whose skipped packs were already logged (the first search builds the file list). */
const diagnosedSessions = new Set<string>();

const logSessionDiagnostics = async (sessionId: string) => {
  if (diagnosedSessions.has(sessionId)) return;
  diagnosedSessions.add(sessionId);
  try {
    const result = JSON.parse(await command("visuals_session_diagnostics", { sessionId })) as VisualsSessionDiagnosticsResult;
    for (const line of result.diagnostics ?? []) console.warn(`[Visuals session] ${line}`);
  } catch {
    // Diagnostics are best effort.
  }
};

/** Opens (or replaces) the session in the backend; with `prefill` it also says whether the file list was ready. */
export const openVisualsSession = async (args: VisualsSessionOpenArgs): Promise<VisualsSessionOpenResult> => {
  diagnosedSessions.delete(args.sessionId);
  return JSON.parse(await command("visuals_session_open", args)) as VisualsSessionOpenResult;
};

/** Drops every Visuals session, the hover previews and the Unit Viewer helper sessions (a game switch). */
export const resetVisualsSessions = async (): Promise<void> => {
  diagnosedSessions.clear();
  try {
    await command("visuals_reset", {});
  } catch (error) {
    // No addon, no sessions.
    console.log("visuals_reset skipped:", error instanceof Error ? error.message : error);
  }
};

type Failure = { success: false; error: string };

/** A success is forwarded as the backend's JSON text; a failure becomes the handler's `{ success, error }` object. */
const forwardJson = (text: string, fallback: string): string | Failure => {
  if (text.startsWith('{"success":true')) return text;
  const parsed = JSON.parse(text) as { error?: string | null };
  return { success: false, error: parsed.error || fallback };
};

export const searchVisualsFiles = async (
  sessionId: string,
  query: string,
  offset?: number,
  limit?: number,
): Promise<string | Failure> => {
  try {
    const text = await command("visuals_search", { sessionId, query, offset, limit });
    const forwarded = forwardJson(text, "Failed to search visuals files");
    if (typeof forwarded === "string") await logSessionDiagnostics(sessionId);
    return forwarded;
  } catch (error) {
    console.error("Error searching visuals files:", error);
    return { success: false, error: visualsErrorMessage(error, "Failed to search visuals files") };
  }
};

export const readVariantMeshDefinition = async (sessionId: string, fileName: string) => {
  try {
    const result = JSON.parse(await command("visuals_read_vmd", { sessionId, fileName })) as VisualsReadVmdResult;
    if (!result.success || result.text == null || !result.resolved) {
      return { success: false, error: result.error || "Failed to read variantmeshdefinition" };
    }
    return { success: true, text: result.text, resolved: result.resolved };
  } catch (error) {
    console.error("Error reading variantmeshdefinition:", error);
    return { success: false, error: visualsErrorMessage(error, "Failed to read variantmeshdefinition") };
  }
};

export const getVisualsVariantMeshCatalog = async (sessionId: string, assetPath: string): Promise<string | Failure> => {
  try {
    const text = await command("visuals_vmd_catalog", { sessionId, assetPath: assetPath || "" });
    return forwardJson(text, "Failed to resolve Visuals appearances");
  } catch (error) {
    return { success: false, error: visualsErrorMessage(error, "Failed to resolve Visuals appearances") };
  }
};

export type VisualsExtractInputs = {
  sessionId: string;
  outputDirectory: string;
  filePaths: string[];
  preserveFolders?: boolean;
  preferredPackPath?: string;
  excludeCommonTextures?: boolean;
  recursive?: boolean;
};

export const extractVisualsFilesToDirectory = async (inputs: VisualsExtractInputs) => {
  try {
    const result = JSON.parse(await command("visuals_extract", inputs)) as VisualsExtractResult;
    return {
      success: result.success,
      writtenCount: result.writtenCount ?? 0,
      skipped: result.skipped ?? [],
      ...(result.error ? { error: result.error } : {}),
    };
  } catch (error) {
    console.error("Error extracting Visuals files:", error);
    return {
      success: false,
      writtenCount: 0,
      skipped: [] as Array<{ name: string; reason: string }>,
      error: visualsErrorMessage(error, "Failed to extract Visuals files"),
    };
  }
};

/** Which pack holds a file (for `openInAssetEditor`); the backend answers its own "session expired" failure. */
export const resolveVisualsFile = async (
  sessionId: string,
  fileName: string,
  preferredPackPath?: string,
): Promise<VisualsResolveResult> =>
  JSON.parse(
    await command("visuals_resolve", { sessionId, fileName, variantMeshDefinitionFallback: true, preferredPackPath }),
  ) as VisualsResolveResult;

/**
 * The `whmm://visuals-dds` preview as PNG bytes (copied out of the backend's buffer), or undefined when the file is
 * not there or cannot be previewed. A failed call is logged and answers undefined too (a 404).
 */
export const getVisualsDdsPreview = async (
  sessionId: string,
  assetPath: string,
  preferredPackPath?: string,
): Promise<Buffer | undefined> => {
  try {
    const reply = await getMainBackend().commandWithBuffers(
      "visuals_dds_preview",
      JSON.stringify({ sessionId, path: assetPath, preferredPackPath }),
      [],
      null,
    );
    const result = JSON.parse(reply.json) as VisualsDdsPreviewResult;
    const png = reply.buffers[0];
    return result.found && png ? Buffer.from(png) : undefined;
  } catch (error) {
    console.error("Failed to build Visuals DDS preview:", assetPath, error);
    return undefined;
  }
};

// ---------------------------------------------------------------------------------------------------------------
// Unit Viewer helpers (S17-2b): the four preview helpers read through the Rust helper session opened for the Unit
// Viewer session id by `getUnitViewerCatalog`.

/** Opens the Rust helper session of a Unit Viewer session (the backend keeps the two most recent). */
export const openUnitViewerHelperSession = async (args: UnitViewerHelperSessionOpenArgs): Promise<void> => {
  await command("unit_viewer_helper_session_open", args);
};

const failure = (parsed: { error?: string | null }, fallback: string): Failure => ({
  success: false,
  error: parsed.error || fallback,
});

export const getUnitViewerVariantMeshCatalog = async (
  sessionId: string,
  assetPath: string,
): Promise<string | Failure> => {
  try {
    const text = await command("unit_viewer_vmd_catalog", { sessionId, assetPath: assetPath || "" });
    return forwardJson(text, "Failed to resolve unit appearances");
  } catch (error) {
    return { success: false, error: visualsErrorMessage(error, "Failed to resolve unit appearances") };
  }
};

export const getUnitViewerAnimationBinClips = async (sessionId: string, tableName: string, profile: unknown = "ground") => {
  try {
    const result = JSON.parse(
      await command("unit_viewer_bin_clips", { sessionId, tableName, profile }),
    ) as UnitViewerBinClipsResult;
    if (!result.success) return failure(result, "Failed to read animation table");
    return {
      success: true,
      clips: result.clips ?? [],
      standingClip: result.standingClip ?? undefined,
      standingClipMetadataPath: result.standingClipMetadataPath ?? undefined,
      fragmentPath: result.fragmentPath ?? undefined,
    };
  } catch (error) {
    return { success: false, error: visualsErrorMessage(error, "Failed to read animation table") };
  }
};

export const getUnitViewerSkeletonAnim = async (sessionId: string, assetPath: string) => {
  try {
    const result = JSON.parse(
      await command("unit_viewer_skeleton_anim", { sessionId, assetPath: assetPath || "" }),
    ) as UnitViewerSkeletonAnimResult;
    if (!result.success) return failure(result, "Failed to read animation skeleton");
    return { success: true, bones: result.bones ?? [], resolvedPath: result.resolvedPath ?? undefined };
  } catch (error) {
    return { success: false, error: visualsErrorMessage(error, "Failed to read animation skeleton") };
  }
};

export const getUnitPainterFactionMaskBindings = async (sessionId: string, assetPath: string) => {
  try {
    const result = JSON.parse(
      await command("unit_painter_faction_mask_bindings", { sessionId, assetPath: assetPath || "" }),
    ) as UnitPainterFactionMaskBindingsResult;
    if (!result.success) return failure(result, "Failed to resolve faction-colour masks");
    return {
      success: true,
      bindings: (result.bindings ?? []).map((binding) => ({
        baseColourSourcePath: binding.baseColourSourcePath,
        baseColourPreviewFileNames: binding.baseColourPreviewFileNames,
        maskUrl: unitAssetUrl(sessionId, binding.maskPath),
      })),
    };
  } catch (error) {
    return { success: false, error: visualsErrorMessage(error, "Failed to resolve faction-colour masks") };
  }
};
