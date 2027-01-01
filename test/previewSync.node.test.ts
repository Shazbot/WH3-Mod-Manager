import { describe, expect, it, vi } from "vitest";
import { Box3, Vector3 } from "three";

import { mirrorAppearance } from "../src/unitViewer/appearanceSync";
import { createPreviewSync, type PreviewSyncMember } from "../src/visuals/previewSync";
import type { VisualsVariantState } from "../src/components/VisualsModelPreview";

const box = (size: number) => new Box3(new Vector3(0, 0, 0), new Vector3(size, size, size));

const member = () => ({
  box: () => undefined,
  frame: vi.fn(),
  applyCamera: vi.fn(),
  applyPlayback: vi.fn(),
});

describe("preview sync", () => {
  it("frames both sides on their common bounds and keeps a camera the user moved", () => {
    const sync = createPreviewSync();
    const left = member();
    const right = member();
    sync.join("vanilla", left as PreviewSyncMember);
    sync.join("modded", right as PreviewSyncMember);
    sync.loaded("vanilla", box(1));
    sync.loaded("modded", box(4));
    expect(left.frame.mock.lastCall![0].max.x).toBe(4);
    expect(right.frame.mock.lastCall![0].max.x).toBe(4);

    const view = { position: new Vector3(1, 2, 3), target: new Vector3() };
    sync.publishCamera("vanilla", view);
    expect(right.applyCamera).toHaveBeenCalledTimes(1);
    expect(left.applyCamera).not.toHaveBeenCalled();

    left.frame.mockClear();
    sync.loaded("modded", box(2));
    expect(left.frame).not.toHaveBeenCalled();
    expect(right.applyCamera.mock.lastCall![0].position).toEqual(view.position);
  });

  it("does not echo the moves it makes itself", () => {
    const sync = createPreviewSync();
    const left = member();
    const right = member();
    left.applyCamera.mockImplementation(() =>
      sync.publishCamera("vanilla", { position: new Vector3(), target: new Vector3() }),
    );
    sync.join("vanilla", left as PreviewSyncMember);
    sync.join("modded", right as PreviewSyncMember);
    sync.publishCamera("modded", { position: new Vector3(1, 1, 1), target: new Vector3() });
    expect(left.applyCamera).toHaveBeenCalledTimes(1);
    expect(right.applyCamera).not.toHaveBeenCalled();
  });

  it("shares playback, also with a side that loads later", () => {
    const sync = createPreviewSync();
    const left = member();
    const right = member();
    sync.join("vanilla", left as PreviewSyncMember);
    sync.publishPlayback("vanilla", { isPlaying: false, speed: 0.5, time: 2 });
    sync.join("modded", right as PreviewSyncMember);
    sync.loaded("modded", box(1));
    expect(right.applyPlayback).toHaveBeenCalledWith({ isPlaying: false, speed: 0.5 });
    expect(left.applyPlayback).toHaveBeenLastCalledWith({ time: 0 });
  });
});

describe("appearance mirroring", () => {
  const state = (labels: string[], selected?: number): VisualsVariantState => ({
    isCatalogReady: true,
    renderedChoiceKeys: [],
    selections: selected === undefined ? {} : { head: selected },
    catalog: {
      slots: [
        {
          slotPath: "head",
          label: "Head",
          defaultChoiceIndex: 0,
          choices: labels.map((label, index) => ({ index, key: `head/${index}`, label })),
        },
      ],
    } as unknown as VisualsVariantState["catalog"],
  });

  it("matches choices by name and passes nothing back", () => {
    const source = state(["a", "b"], 1);
    const target = state(["x", "a", "b"]);
    expect(mirrorAppearance(source, {}, target)).toEqual([{ slotPath: "head", choiceIndex: 2 }]);
    expect(mirrorAppearance(state(["x", "a", "b"], 2), {}, source)).toEqual([]);
    expect(mirrorAppearance(source, {}, state(["x"]))).toEqual([]);
    expect(mirrorAppearance(source, source.selections, target)).toEqual([]);
  });
});
