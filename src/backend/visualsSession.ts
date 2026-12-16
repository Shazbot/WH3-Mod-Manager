// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). What is left of the Visuals
// session adapter after T3c moved the members into Rust (`app/feature/{unit_viewer,visuals}.rs`): the faction-colour mask
// bindings of the Unit Painter (T9). Free of Electron except `getMainBackend`, so tests mock that one import.
import type { UnitPainterFactionMaskBindingsResult } from "./bindings";
import { unitAssetUrl } from "../assetUrls";
import { getMainBackend } from "./main";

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

export const getUnitPainterFactionMaskBindings = async (sessionId: string, assetPath: string) => {
  try {
    const result = JSON.parse(
      await command("unit_painter_faction_mask_bindings", { sessionId, assetPath: assetPath || "" }),
    ) as UnitPainterFactionMaskBindingsResult;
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
    return { success: false, error: visualsErrorMessage(error, "Failed to resolve faction-colour masks") };
  }
};
