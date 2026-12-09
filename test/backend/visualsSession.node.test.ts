// The Visuals session adapters (S17-2a): argument shapes, response forwarding, error forwarding, the hover buffer and
// the game-switch reset, over a mocked backend. The handlers' real wiring is covered by the S17-0 golden test.
import hash from "object-hash";
import { unitAssetUrl } from "../../src/assetUrls";
import { beforeEach, describe, expect, it, vi } from "vitest";

const backend = vi.hoisted(() => ({
  command: vi.fn<(name: string, argsJson: string, requestId: string | null) => Promise<string>>(),
  commandWithBuffers: vi.fn<
    (name: string, argsJson: string, buffers: Uint8Array[], requestId: string | null) => Promise<{
      json: string;
      buffers: Uint8Array[];
    }>
  >(),
  unavailable: undefined as Error | undefined,
}));
vi.mock("../../src/backend/main", () => ({
  getMainBackend: () => {
    if (backend.unavailable) throw backend.unavailable;
    return backend;
  },
}));

import {
  buildVisualsPackLists,
  buildVisualsSessionId,
  extractVisualsFilesToDirectory,
  getUnitPainterFactionMaskBindings,
  getUnitViewerAnimationBinClips,
  getUnitViewerSkeletonAnim,
  getUnitViewerVariantMeshCatalog,
  getVisualsDdsPreview,
  openUnitViewerHelperSession,
  getVisualsVariantMeshCatalog,
  openVisualsSession,
  readVariantMeshDefinition,
  resetVisualsSessions,
  resolveVisualsFile,
  searchVisualsFiles,
  visualsErrorMessage,
  visualsFilesCacheFileName,
} from "../../src/backend/visualsSession";

const respond = (value: unknown) => backend.command.mockResolvedValueOnce(JSON.stringify(value));
const lastCall = () => {
  const [name, argsJson, requestId] = backend.command.mock.calls.at(-1)!;
  return { name, args: JSON.parse(argsJson), requestId };
};
const addonError = new Error(
  "The Visuals session needs the WHMM native addon, which is unavailable: off. Run yarn build:native.",
);

beforeEach(() => {
  backend.command.mockReset();
  backend.commandWithBuffers.mockReset();
  backend.unavailable = undefined;
  vi.restoreAllMocks();
});

describe("session ids and pack lists", () => {
  it("hashes the game, language and the default-sorted raw mod paths", () => {
    const id = buildVisualsSessionId("wh3", "en", ["C:\\m\\b.pack", "C:\\m\\a.pack"]);
    expect(id).toBe(`visuals_${hash({ game: "wh3", language: "en", enabledModPaths: ["C:\\m\\a.pack", "C:\\m\\b.pack"] })}`);
    expect(buildVisualsSessionId("wh3", "en", ["C:\\m\\a.pack", "C:\\m\\b.pack"])).toBe(id);
    expect(buildVisualsSessionId("wh2", "en", ["C:\\m\\a.pack", "C:\\m\\b.pack"])).not.toBe(id);
    expect(buildVisualsSessionId("wh3", "fr", ["C:\\m\\a.pack", "C:\\m\\b.pack"])).not.toBe(id);
  });

  it("lists the existing variants packs in collator order, then data.pack, and keeps the mod order", () => {
    const present = new Set(["data/variants10.pack", "data/Variants2.pack", "data/variants.pack", "data/data.pack"]);
    const lists = buildVisualsPackLists({
      dataFolder: "data",
      allVanillaPackNames: ["db.pack", "variants10.pack", "Variants2.pack", "variants.pack", "variants_gone.pack", "data.pack"],
      exists: (packPath) => present.has(packPath.replaceAll("\\", "/")),
      sortedModPaths: ["m/!!a.pack", "m/!a.pack", "m/b.pack"],
    });
    expect(lists.vanillaPackPaths.map((p) => p.replaceAll("\\", "/"))).toEqual([
      "data/variants.pack",
      "data/variants10.pack",
      "data/Variants2.pack",
      "data/data.pack",
    ]);
    expect(lists.modPackPaths).toEqual(["m/!!a.pack", "m/!a.pack", "m/b.pack"]);
    const noData = buildVisualsPackLists({
      dataFolder: "data",
      allVanillaPackNames: ["variants.pack"],
      exists: (packPath) => packPath.includes("variants"),
      sortedModPaths: [],
    });
    expect(noData.vanillaPackPaths).toHaveLength(1);
    expect(visualsFilesCacheFileName("wh3")).toBe("files-cache-wh3.bin");
  });
});

describe("handlers use the backend", () => {
  it("opens a session with exactly the arguments given", async () => {
    respond({ success: true, prefilled: true });
    const args = {
      sessionId: "visuals_x",
      game: "wh3",
      vanillaPackPaths: ["v1", "v2"],
      modPackPaths: ["m1", "m2"],
      cachePath: "c.bin",
      appVersion: "1.0.0",
      prefill: true,
    };
    await expect(openVisualsSession(args)).resolves.toEqual({ success: true, prefilled: true });
    expect(lastCall()).toEqual({ name: "visuals_session_open", args, requestId: null });
  });

  it("forwards a successful search as the backend's text and a failure as an error object", async () => {
    const text = '{"success":true,"total":2,"results":[{"path":"a","ext":"dds"}]}';
    backend.command.mockResolvedValueOnce(text);
    backend.command.mockResolvedValueOnce('{"success":true,"diagnostics":[]}');
    await expect(searchVisualsFiles("s1", "a", 5, 10)).resolves.toBe(text);
    expect(backend.command.mock.calls[0][0]).toBe("visuals_search");
    expect(JSON.parse(backend.command.mock.calls[0][1])).toEqual({ sessionId: "s1", query: "a", offset: 5, limit: 10 });
    backend.command.mockResolvedValueOnce('{"success":false,"error":"Visuals session expired or missing","total":null,"results":[]}');
    await expect(searchVisualsFiles("gone", "a")).resolves.toEqual({
      success: false,
      error: "Visuals session expired or missing",
    });
  });

  it("logs the packs a session skipped once, after its first successful search", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const ok = '{"success":true,"total":0,"results":[]}';
    backend.command.mockImplementation(async (name) =>
      name === "visuals_session_diagnostics"
        ? JSON.stringify({ success: true, diagnostics: ["Skipped unreadable pack C:\\m\\z.pack"] })
        : ok,
    );
    await searchVisualsFiles("s-diag", "");
    await searchVisualsFiles("s-diag", "x");
    expect(warn).toHaveBeenCalledTimes(1);
    expect(String(warn.mock.calls[0][0])).toMatch(/^\[Visuals session\] Skipped unreadable pack/);
    expect(backend.command.mock.calls.filter(([name]) => name === "visuals_session_diagnostics")).toHaveLength(1);
  });

  it("reads a variant mesh definition", async () => {
    respond({ success: true, text: "<x/>", resolved: { packPath: "p", fileName: "f" } });
    await expect(readVariantMeshDefinition("s1", "wm_all")).resolves.toEqual({
      success: true,
      text: "<x/>",
      resolved: { packPath: "p", fileName: "f" },
    });
    expect(lastCall()).toMatchObject({ name: "visuals_read_vmd", args: { sessionId: "s1", fileName: "wm_all" } });
    respond({ success: false, error: "Missing variantmeshdefinition path" });
    await expect(readVariantMeshDefinition("s1", "")).resolves.toEqual({
      success: false,
      error: "Missing variantmeshdefinition path",
    });
  });

  it("forwards a catalog as text and a missing path as the error", async () => {
    const text = '{"success":true,"catalog":{"slots":[]}}';
    backend.command.mockResolvedValueOnce(text);
    await expect(getVisualsVariantMeshCatalog("s1", "wm_all")).resolves.toBe(text);
    expect(lastCall()).toMatchObject({ name: "visuals_vmd_catalog", args: { sessionId: "s1", assetPath: "wm_all" } });
    respond({ success: false, error: "Missing variantmeshdefinition path" });
    await expect(getVisualsVariantMeshCatalog("s1", "")).resolves.toEqual({
      success: false,
      error: "Missing variantmeshdefinition path",
    });
  });

  it("extracts through the backend and keeps the PackExportResult shape", async () => {
    respond({ success: true, writtenCount: 3, skipped: [{ name: "a", reason: "r" }] });
    const inputs = {
      sessionId: "s1",
      outputDirectory: "out",
      filePaths: ["a.dds"],
      preserveFolders: false,
      preferredPackPath: "p",
      excludeCommonTextures: true,
      recursive: false,
    };
    await expect(extractVisualsFilesToDirectory(inputs)).resolves.toEqual({
      success: true,
      writtenCount: 3,
      skipped: [{ name: "a", reason: "r" }],
    });
    expect(lastCall()).toEqual({ name: "visuals_extract", args: inputs, requestId: null });
    respond({ success: false, writtenCount: null, skipped: [], error: "No files to extract" });
    await expect(extractVisualsFilesToDirectory({ ...inputs, filePaths: [] })).resolves.toEqual({
      success: false,
      writtenCount: 0,
      skipped: [],
      error: "No files to extract",
    });
  });

  it("resolves for the asset editor with the extension completion and the preferred pack", async () => {
    respond({ success: true, requestedPath: "r", packPath: "p", fileName: "f" });
    await expect(resolveVisualsFile("s1", "wm_all", "pp")).resolves.toMatchObject({ packPath: "p", fileName: "f" });
    expect(lastCall()).toMatchObject({
      name: "visuals_resolve",
      args: { sessionId: "s1", fileName: "wm_all", variantMeshDefinitionFallback: true, preferredPackPath: "pp" },
    });
  });

  it("resets through visuals_reset and ignores a missing addon", async () => {
    respond({ success: true });
    await resetVisualsSessions();
    expect(lastCall().name).toBe("visuals_reset");
    vi.spyOn(console, "log").mockImplementation(() => undefined);
    backend.unavailable = addonError;
    await expect(resetVisualsSessions()).resolves.toBeUndefined();
  });
});

describe("errors", () => {
  it("keeps the console lines and default strings for a thrown backend error", async () => {
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    backend.command.mockRejectedValue(new Error(JSON.stringify({ code: "INTERNAL", message: "boom" })));
    await expect(searchVisualsFiles("s", "")).resolves.toEqual({ success: false, error: "boom" });
    await expect(readVariantMeshDefinition("s", "f")).resolves.toEqual({ success: false, error: "boom" });
    await expect(extractVisualsFilesToDirectory({ sessionId: "s", outputDirectory: "o", filePaths: ["a"] })).resolves
      .toMatchObject({ success: false, writtenCount: 0, error: "boom" });
    expect(error.mock.calls.map(([line]) => line)).toEqual([
      "Error searching visuals files:",
      "Error reading variantmeshdefinition:",
      "Error extracting Visuals files:",
    ]);
    backend.command.mockRejectedValue("not an Error");
    await expect(searchVisualsFiles("s", "")).resolves.toEqual({ success: false, error: "Failed to search visuals files" });
    await expect(getVisualsVariantMeshCatalog("s", "a")).resolves.toEqual({
      success: false,
      error: "Failed to resolve Visuals appearances",
    });
    expect(visualsErrorMessage(new Error("plain"), "x")).toBe("plain");
  });

  it("answers the native-addon error from every handler when the addon is off", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    backend.unavailable = addonError;
    const failed = { success: false, error: addonError.message };
    await expect(openVisualsSession({} as never)).rejects.toThrow(/native addon/);
    await expect(searchVisualsFiles("s", "")).resolves.toEqual(failed);
    await expect(readVariantMeshDefinition("s", "f")).resolves.toEqual(failed);
    await expect(getVisualsVariantMeshCatalog("s", "f")).resolves.toEqual(failed);
    await expect(extractVisualsFilesToDirectory({ sessionId: "s", outputDirectory: "o", filePaths: ["a"] })).resolves
      .toMatchObject(failed);
    await expect(resolveVisualsFile("s", "f")).rejects.toThrow(/native addon/);
    await expect(getVisualsDdsPreview("s", "a.dds")).resolves.toBeUndefined();
  });
});

describe("DDS hover", () => {
  it("copies the PNG out of the backend buffer and sends the URL's path and pack", async () => {
    const png = new Uint8Array([137, 80, 78, 71]);
    backend.commandWithBuffers.mockResolvedValue({ json: '{"found":true}', buffers: [png] });
    const bytes = await getVisualsDdsPreview("s1", "a\\b.dds", "pp");
    expect(bytes).toEqual(Buffer.from([137, 80, 78, 71]));
    png[0] = 0;
    expect(bytes![0]).toBe(137);
    const [name, argsJson, buffers, requestId] = backend.commandWithBuffers.mock.calls[0];
    expect([name, JSON.parse(argsJson), buffers, requestId]).toEqual([
      "visuals_dds_preview",
      { sessionId: "s1", path: "a\\b.dds", preferredPackPath: "pp" },
      [],
      null,
    ]);
  });

  it("answers nothing (a 404) when not found, without a buffer, or when the call fails", async () => {
    backend.commandWithBuffers.mockResolvedValueOnce({ json: '{"found":false}', buffers: [] });
    await expect(getVisualsDdsPreview("s1", "a.dds")).resolves.toBeUndefined();
    backend.commandWithBuffers.mockResolvedValueOnce({ json: '{"found":true}', buffers: [] });
    await expect(getVisualsDdsPreview("s1", "a.dds")).resolves.toBeUndefined();
    const error = vi.spyOn(console, "error").mockImplementation(() => undefined);
    backend.commandWithBuffers.mockRejectedValueOnce(new Error("decode failed"));
    await expect(getVisualsDdsPreview("s1", "a.dds")).resolves.toBeUndefined();
    expect(error.mock.calls[0][0]).toBe("Failed to build Visuals DDS preview:");
  });
});

describe("Unit Viewer helpers", () => {
  it("opens the helper session with the arguments given", async () => {
    backend.command.mockResolvedValueOnce('{"success":true}');
    const args = {
      sessionId: "uv1",
      game: "wh3",
      assetPackPaths: ["a", "b"],
      vanillaPackNames: ["data.pack"],
      dataFolder: "d",
      vanillaPackIndex: null,
    };
    await openUnitViewerHelperSession(args);
    expect(lastCall()).toEqual({ name: "unit_viewer_helper_session_open", args, requestId: null });
  });

  it("forwards the catalog text and shapes bin clips and skeletons like the old handlers", async () => {
    const text = '{"success":true,"catalog":{"slots":[]}}';
    backend.command.mockResolvedValueOnce(text);
    await expect(getUnitViewerVariantMeshCatalog("uv1", "wm_all")).resolves.toBe(text);
    expect(lastCall()).toMatchObject({ name: "unit_viewer_vmd_catalog", args: { sessionId: "uv1", assetPath: "wm_all" } });
    respond({ success: false, error: "Unit Viewer session expired" });
    await expect(getUnitViewerVariantMeshCatalog("gone", "x")).resolves.toEqual({
      success: false,
      error: "Unit Viewer session expired",
    });

    respond({ success: true, clips: ["a.anim"], standingClip: "s.anim", fragmentPath: "animations/database/battle/bin/t.bin" });
    await expect(getUnitViewerAnimationBinClips("uv1", "t", "rider")).resolves.toEqual({
      success: true,
      clips: ["a.anim"],
      standingClip: "s.anim",
      standingClipMetadataPath: undefined,
      fragmentPath: "animations/database/battle/bin/t.bin",
    });
    expect(lastCall()).toMatchObject({ name: "unit_viewer_bin_clips", args: { sessionId: "uv1", tableName: "t", profile: "rider" } });
    respond({ success: false, error: "Invalid animation table" });
    await expect(getUnitViewerAnimationBinClips("uv1", "../x")).resolves.toEqual({
      success: false,
      error: "Invalid animation table",
    });

    respond({ success: true, bones: [{ name: "b" }], resolvedPath: "p.anim" });
    await expect(getUnitViewerSkeletonAnim("uv1", "p.anim")).resolves.toEqual({
      success: true,
      bones: [{ name: "b" }],
      resolvedPath: "p.anim",
    });
    expect(lastCall().name).toBe("unit_viewer_skeleton_anim");
  });

  it("builds the mask URL with the Unit Viewer session id", async () => {
    respond({
      success: true,
      bindings: [{ baseColourSourcePath: "tex\\a.dds", baseColourPreviewFileNames: ["a_1.ktx2", "a.ktx2"], maskPath: "Tex\\M.dds" }],
    });
    const result = await getUnitPainterFactionMaskBindings("uv-session", "wm_all");
    expect(lastCall()).toMatchObject({ name: "unit_painter_faction_mask_bindings", args: { sessionId: "uv-session" } });
    expect(result).toEqual({
      success: true,
      bindings: [
        {
          baseColourSourcePath: "tex\\a.dds",
          baseColourPreviewFileNames: ["a_1.ktx2", "a.ktx2"],
          maskUrl: unitAssetUrl("uv-session", "Tex\\M.dds"),
        },
      ],
    });
    expect((result as { bindings: Array<{ maskUrl: string }> }).bindings[0].maskUrl).toContain(
      encodeURIComponent("uv-session"),
    );
  });

  it("keeps the default error strings and answers the native-addon error when the addon is off", async () => {
    backend.command.mockRejectedValue("not an Error");
    await expect(getUnitViewerAnimationBinClips("u", "t")).resolves.toEqual({ success: false, error: "Failed to read animation table" });
    await expect(getUnitViewerSkeletonAnim("u", "a.anim")).resolves.toEqual({ success: false, error: "Failed to read animation skeleton" });
    await expect(getUnitPainterFactionMaskBindings("u", "a")).resolves.toEqual({ success: false, error: "Failed to resolve faction-colour masks" });
    await expect(getUnitViewerVariantMeshCatalog("u", "a")).resolves.toEqual({ success: false, error: "Failed to resolve unit appearances" });
    backend.unavailable = addonError;
    const failed = { success: false, error: addonError.message };
    await expect(getUnitViewerVariantMeshCatalog("u", "a")).resolves.toEqual(failed);
    await expect(getUnitViewerAnimationBinClips("u", "t")).resolves.toEqual(failed);
    await expect(getUnitViewerSkeletonAnim("u", "a.anim")).resolves.toEqual(failed);
    await expect(getUnitPainterFactionMaskBindings("u", "a")).resolves.toEqual(failed);
    await expect(openUnitViewerHelperSession({} as never)).rejects.toThrow(/native addon/);
  });
});
