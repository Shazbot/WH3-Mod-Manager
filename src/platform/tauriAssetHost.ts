/**
 * The WH3AssetHost, model preview and Unit Painter members of `window.api` under Tauri (`asset_host.rs`); what
 * `wh3AssetHostIpcNative.ts` does in Electron.
 */
import { unitAssetUrl } from "../assetUrls";
import {
  decodeAssetHostFrame,
  decodeAssetHostValue,
  encodeAssetHostFrame,
  encodeAssetHostValue,
  fillPainterOpenKeys,
} from "../assetHostJsValue";
import type { AssetHostOperation } from "./tauriBindings";

export interface TauriAssetHostCommands {
  appAssetHostOrdinal(): Promise<number>;
  appAssetHostRequest(operation: AssetHostOperation, argsJson: string): Promise<unknown>;
  /** The body is a request frame; the ordinal travels in a header. */
  appAssetHostPainterExport(frame: Uint8Array, ordinal: number): Promise<unknown>;
  /** Resolves to a response frame. */
  appAssetHostPainterOpen(packPath: string | null): Promise<ArrayBuffer>;
}

export interface TauriAssetHostDeps {
  commands: TauriAssetHostCommands;
  /** The host's notices arrive on window listeners, which register asynchronously. */
  listenersReady?: () => Promise<void>;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

export const createTauriAssetHostMembers = ({ commands, listenersReady }: TauriAssetHostDeps) => {
  /** Tauri rejects with the error text; Electron's `invoke` rejects with an `Error`. */
  const asError = (error: unknown) => {
    throw error instanceof Error ? error : new Error(String(error));
  };
  const request = async (operation: AssetHostOperation, args: unknown) =>
    commands.appAssetHostRequest(operation, JSON.stringify(args)).catch(asError);
  /**
   * A call the manager orders: the ordinal is asked for before this returns, so ordinals follow the order of the calls.
   * The values are encoded at once too, like the copy Electron's `invoke` takes.
   */
  const ordered = (operation: AssetHostOperation, values: Record<string, unknown>) => {
    const encoded = encodeAssetHostValue(values) as Record<string, unknown>;
    return commands.appAssetHostOrdinal().then(async (ordinal) => {
      await listenersReady?.();
      return request(operation, { ...encoded, ordinal });
    });
  };
  const failed = (fallback: string) => (error: unknown) => ({ success: false, error: message(error) || fallback });

  return {
    startWh3AssetHost: () => ordered("start", {}).catch(failed("Failed to start WH3AssetHost.")),
    stopWh3AssetHost: async () => {
      // As in Electron, a stop that cannot run has nothing left to stop.
      await ordered("stop", {}).catch(() => {});
      return { success: true };
    },
    respondWh3AssetHostDecision: async (requestId: unknown, action: unknown) => {
      if (typeof requestId !== "string" || !requestId)
        return { success: false, error: "A decision request id is required." };
      if (action !== "continueWithoutSkeleton" && action !== "cancelExport")
        return { success: false, error: "Unsupported asset-host decision." };
      return request("respondDecision", { requestId, action }).catch(() => ({
        success: false,
        error: "The asset-host decision is no longer pending.",
      }));
    },
    exportVisualsModel: (
      assetPath: unknown,
      mods: unknown,
      animationPaths: unknown,
      variantSelections: unknown,
      ddsTextures: unknown,
    ) =>
      ordered("exportModel", { assetPath, mods, animationPaths, variantSelections, ddsTextures: ddsTextures === true }),
    exportVisualsModelAnimations: (
      assetPath: unknown,
      mods: unknown,
      animationSelections: unknown,
      variantSelections: unknown,
    ) => ordered("exportAnimations", { assetPath, mods, animationSelections, variantSelections }),
    exportVisualsModelBatch: (
      assetPath: unknown,
      mods: unknown,
      animationPaths: unknown,
      items: unknown,
      ddsTextures: unknown,
    ) => ordered("exportBatch", { assetPath, mods, animationPaths, items, ddsTextures: ddsTextures === true }),
    getVisualsModelAnimationCatalog: (assetPath: unknown, mods: unknown) =>
      ordered("animationCatalog", { assetPath, mods }),
    reportVisualsModelPreviewTiming: (report: unknown) => ordered("reportTiming", { report }),
    releaseVisualsModelPreview: async (previewId: unknown) => {
      await ordered("releasePreview", { previewId });
      return { success: true };
    },
    getUnitPainterFactionMaskBindings: async (sessionId: string, assetPath: string) => {
      try {
        const result = (await request("factionMaskBindings", { sessionId, assetPath: assetPath || "" })) as {
          success: boolean;
          error?: string;
          bindings?: Array<{ baseColourSourcePath: string; baseColourPreviewFileNames: string[]; maskPath: string }>;
        };
        if (!result.success) return { success: false, error: result.error || "Failed to resolve faction-colour masks" };
        return {
          success: true,
          bindings: (result.bindings ?? []).map((binding) => ({
            baseColourSourcePath: binding.baseColourSourcePath,
            baseColourPreviewFileNames: binding.baseColourPreviewFileNames,
            maskUrl: unitAssetUrl(sessionId, binding.maskPath),
          })),
        };
      } catch (error) {
        return failed("Failed to resolve faction-colour masks")(error);
      }
    },
    exportUnitPainterTextures: (
      assetPath: unknown,
      mods: unknown,
      variantSelections: unknown,
      textures: unknown,
      projectState: unknown,
      targetPackPath: unknown,
    ) => {
      const buffers: Uint8Array[] = [];
      const args = encodeAssetHostValue(
        { assetPath, mods, variantSelections, textures, projectState, targetPackPath },
        buffers,
      );
      const frame = encodeAssetHostFrame({ args }, buffers);
      return commands.appAssetHostOrdinal().then(async (ordinal) => {
        await listenersReady?.();
        return commands.appAssetHostPainterExport(frame, ordinal).catch(asError);
      });
    },
    openUnitPainterProject: async (packPath?: unknown) => {
      try {
        const { result, buffers } = decodeAssetHostFrame(
          await commands.appAssetHostPainterOpen(typeof packPath === "string" ? packPath : null),
        );
        return fillPainterOpenKeys(decodeAssetHostValue(result, buffers));
      } catch (error) {
        return failed("Failed to open the unit painter project.")(error);
      }
    },
  };
};
