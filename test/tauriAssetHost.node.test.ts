import { describe, expect, it, vi } from "vitest";

import { decodeAssetHostFrame, encodeAssetHostFrame, encodeAssetHostValue } from "../src/assetHostJsValue";
import { unitAssetUrl } from "../src/assetUrls";
import { API_MEMBER_KINDS } from "../src/platform/apiMembers";
import { createTauriApi, type TauriAppCommands } from "../src/platform/tauriApi";

type Members = Record<string, (...args: unknown[]) => any>;

const fakeCommands = (overrides: Record<string, unknown> = {}) =>
  new Proxy(overrides, {
    get: (target, property: string) => target[property] ?? vi.fn(async () => null),
  }) as unknown as TauriAppCommands;

const makeApi = (
  commands: Record<string, unknown>,
  listenersReady?: () => Promise<void>,
  onUnavailable?: (name: string) => void,
) =>
  createTauriApi({
    subscribeBackendEvents: () => () => {},
    listenChannel: () => () => {},
    listenersReady,
    onUnavailable,
    commands: fakeCommands(commands),
  }) as unknown as Members;

/** The header and the attachments of a frame. */
const readFrame = (frame: Uint8Array) => {
  const length = new DataView(frame.buffer, frame.byteOffset).getUint32(0, true);
  const header = JSON.parse(new TextDecoder().decode(frame.subarray(4, 4 + length)));
  let offset = 4 + length;
  const buffers = (header.buffers as number[]).map((size) => frame.slice(offset, (offset += size)));
  expect(offset).toBe(frame.byteLength);
  return { header, buffers };
};

describe("tauri asset host members", () => {
  it("asks for ordinals in call order, whatever order the replies and the listeners settle in", async () => {
    const replies: Array<(ordinal: number) => void> = [];
    const sent: Array<[string, number]> = [];
    let asked = 0;
    const api = makeApi({
      appAssetHostOrdinal: () => {
        asked++;
        return new Promise<number>((resolve) => replies.push(resolve));
      },
      appAssetHostRequest: async (operation: string, argsJson: string) => {
        sent.push([operation, JSON.parse(argsJson).ordinal]);
        return { success: true };
      },
      appAssetHostPainterExport: async (_frame: Uint8Array, ordinal: number) => {
        sent.push(["painterExport", ordinal]);
        return { success: true };
      },
    });
    const calls = [
      api.startWh3AssetHost(),
      api.exportVisualsModel("a", [], [], [], false),
      api.exportUnitPainterTextures("a", [], [], [], { layers: [] }, undefined),
      api.releaseVisualsModelPreview("p"),
      api.stopWh3AssetHost(),
    ];
    // Every ordinal is asked for before the calls return: the order is the order of the calls.
    expect(asked).toBe(5);
    for (let index = replies.length - 1; index >= 0; index--) replies[index](index + 1);
    await Promise.all(calls);
    expect(Object.fromEntries(sent)).toEqual({
      start: 1,
      exportModel: 2,
      painterExport: 3,
      releasePreview: 4,
      stop: 5,
    });
  });

  it("frames the painter export with the values as they were at the call", async () => {
    let frame: Uint8Array = new Uint8Array();
    const api = makeApi({
      appAssetHostOrdinal: async () => 1,
      appAssetHostPainterExport: async (body: Uint8Array) => {
        frame = body;
        return { success: true };
      },
    });
    const pixels = new Uint8Array([9, 1, 2, 3, 4, 9]).subarray(1, 5);
    const mask = new Uint8Array([7, 7]);
    const call = api.exportUnitPainterTextures(
      "asset",
      [],
      [],
      [{ rgbaBytes: pixels }],
      { selectedColor: undefined, layers: [{ mask }] },
      undefined,
    );
    pixels.fill(0);
    await call;
    const { header, buffers } = readFrame(frame);
    expect(buffers).toEqual([new Uint8Array([1, 2, 3, 4]), mask]);
    expect(header.args.textures).toEqual([{ rgbaBytes: { $buffer: 0 } }]);
    expect(header.args.projectState).toEqual({
      selectedColor: { $undefined: true },
      layers: [{ mask: { $buffer: 1 } }],
    });
    expect(header.args.targetPackPath).toEqual({ $undefined: true });
  });

  it("opens a painter project as Electron does: own typed arrays and the absent keys as undefined", async () => {
    const buffers: Uint8Array[] = [];
    const result = encodeAssetHostValue(
      {
        success: true,
        project: { layers: [{ tiles: [{ rgbaBytes: new Uint8Array([1, 2]) }, { rgbaBytes: new Uint8Array([3]) }] }] },
      },
      buffers,
    );
    const frame = encodeAssetHostFrame({ result }, buffers);
    const api = makeApi({ appAssetHostPainterOpen: async () => frame.buffer });
    const opened = await api.openUnitPainterProject();
    const { project } = opened;
    for (const key of ["usedColorHistory", "selectedColor", "factionScope"])
      expect(Object.hasOwn(project, key)).toBe(true);
    for (const key of ["kind", "decal"]) expect(Object.hasOwn(project.layers[0], key)).toBe(true);
    const [first, second] = project.layers[0].tiles.map((tile: { rgbaBytes: Uint8Array }) => tile.rgbaBytes);
    expect([first, second]).toEqual([new Uint8Array([1, 2]), new Uint8Array([3])]);
    expect(first.buffer).not.toBe(second.buffer);
    expect(first.buffer.byteLength).toBe(2);
    expect(() => decodeAssetHostFrame(frame.slice(0, frame.length - 1).buffer)).toThrow("truncated");
  });

  it("rejects a failed call with an Error and answers the calls Electron answers", async () => {
    const api = makeApi({
      appAssetHostOrdinal: async () => 1,
      appAssetHostRequest: async () => Promise.reject("boom"),
    });
    await expect(api.exportVisualsModel("a", [], [], [], false)).rejects.toThrow(new Error("boom"));
    await expect(api.startWh3AssetHost()).resolves.toEqual({ success: false, error: "boom" });
    await expect(api.stopWh3AssetHost()).resolves.toEqual({ success: true });
    await expect(api.respondWh3AssetHostDecision("", "cancelExport")).resolves.toEqual({
      success: false,
      error: "A decision request id is required.",
    });
    await expect(api.respondWh3AssetHostDecision("d", "cancelExport")).resolves.toEqual({
      success: false,
      error: "The asset-host decision is no longer pending.",
    });
  });

  it("builds the faction mask URLs with the Unit Viewer session id and keeps the default error text", async () => {
    let answer: unknown = {
      success: true,
      bindings: [
        {
          baseColourSourcePath: "tex\\a.dds",
          baseColourPreviewFileNames: ["a_1.ktx2", "a.ktx2"],
          maskPath: "Tex\\M.dds",
        },
      ],
    };
    const api = makeApi({
      appAssetHostOrdinal: async () => 1,
      appAssetHostRequest: async (operation: string, argsJson: string) => {
        expect([operation, JSON.parse(argsJson)]).toEqual([
          "factionMaskBindings",
          expect.objectContaining({ sessionId: "uv-session", assetPath: "wm_all" }),
        ]);
        return answer;
      },
    });
    await expect(api.getUnitPainterFactionMaskBindings("uv-session", "wm_all")).resolves.toEqual({
      success: true,
      bindings: [
        {
          baseColourSourcePath: "tex\\a.dds",
          baseColourPreviewFileNames: ["a_1.ktx2", "a.ktx2"],
          maskUrl: unitAssetUrl("uv-session", "Tex\\M.dds"),
        },
      ],
    });
    expect(unitAssetUrl("uv-session", "Tex\\M.dds")).toContain("uv-session");
    answer = { success: false };
    await expect(api.getUnitPainterFactionMaskBindings("uv-session", "wm_all")).resolves.toEqual({
      success: false,
      error: "Failed to resolve faction-colour masks",
    });
  });

  it("leaves only the known members unimplemented", () => {
    const unavailable: string[] = [];
    const api = makeApi({}, undefined, (name) => unavailable.push(name));
    for (const name of Object.keys(API_MEMBER_KINDS)) {
      try {
        const answer = api[name](() => {});
        if (answer && typeof answer.catch === "function") answer.catch(() => {});
      } catch {
        // Members given nonsense arguments may throw; only the unavailable ones matter here.
      }
    }
    expect(unavailable.sort()).toEqual(
      [
        // Not exposed to the page on purpose, or added by the shim (`rendererMainMounted`).
        "backendCancel",
        "backendCommand",
        "rendererMainMounted",
      ].sort(),
    );
  });
});
