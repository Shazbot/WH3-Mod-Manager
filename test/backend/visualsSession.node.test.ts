// What is left of the Visuals session adapter after T3c (the Unit Painter mask bindings, T9): the mask URL is built with the
// Unit Viewer session id, and the default error string and the native-addon error are answered. The other members and their
// strings are the Rust `app/feature/uv_tests.rs` tests and `test/visuals/visualsSessionHandlers.node.test.ts`.
import { unitAssetUrl } from "../../src/assetUrls";
import { beforeEach, describe, expect, it, vi } from "vitest";

const backend = vi.hoisted(() => ({
  command: vi.fn<(name: string, argsJson: string, requestId: string | null) => Promise<string>>(),
  unavailable: undefined as Error | undefined,
}));
vi.mock("../../src/backend/main", () => ({
  getMainBackend: () => {
    if (backend.unavailable) throw backend.unavailable;
    return backend;
  },
}));

import { getUnitPainterFactionMaskBindings, visualsErrorMessage } from "../../src/backend/visualsSession";

const addonError = new Error(
  "The Visuals session needs the WHMM native addon, which is unavailable: off. Run yarn build:native.",
);

beforeEach(() => {
  backend.command.mockReset();
  backend.unavailable = undefined;
  vi.restoreAllMocks();
});

describe("Unit Painter mask bindings", () => {
  it("builds the mask URL with the Unit Viewer session id", async () => {
    backend.command.mockResolvedValueOnce(
      JSON.stringify({
        success: true,
        bindings: [{ baseColourSourcePath: "tex\\a.dds", baseColourPreviewFileNames: ["a_1.ktx2", "a.ktx2"], maskPath: "Tex\\M.dds" }],
      }),
    );
    const result = await getUnitPainterFactionMaskBindings("uv-session", "wm_all");
    const [name, argsJson] = backend.command.mock.calls.at(-1)!;
    expect(name).toBe("unit_painter_faction_mask_bindings");
    expect(JSON.parse(argsJson)).toMatchObject({ sessionId: "uv-session" });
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

  it("keeps the default error string and answers the native-addon error when the addon is off", async () => {
    backend.command.mockRejectedValue("not an Error");
    await expect(getUnitPainterFactionMaskBindings("u", "a")).resolves.toEqual({
      success: false,
      error: "Failed to resolve faction-colour masks",
    });
    backend.command.mockResolvedValue('{"success":false}');
    await expect(getUnitPainterFactionMaskBindings("u", "a")).resolves.toEqual({
      success: false,
      error: "Failed to resolve faction-colour masks",
    });
    backend.unavailable = addonError;
    await expect(getUnitPainterFactionMaskBindings("u", "a")).resolves.toEqual({ success: false, error: addonError.message });
  });

  it("unwraps the CommandError JSON a command rejects with", () => {
    expect(visualsErrorMessage(new Error(JSON.stringify({ code: "INTERNAL", message: "boom" })), "x")).toBe("boom");
    expect(visualsErrorMessage(new Error("plain"), "x")).toBe("plain");
    expect(visualsErrorMessage("nope", "fallback")).toBe("fallback");
  });
});
