import { describe, expect, it, vi } from "vitest";

import appReducer, { setFromConfig, setViewerTableOptions } from "../src/appSlice";
import { selectConfigSavePayload } from "../src/config/configSavePayload";
import initialState from "../src/initialAppState";
import { clampViewerTableTextSize, createViewerTableOptionsSync } from "../src/utility/viewerTableOptions";
import { configWith } from "./configFixture";

const DEFAULTS: ViewerTableOptions = {
  isViewerKeyColumnFirst: true,
  isViewerKeyColumnPinned: true,
  isViewerShowingNames: false,
  viewerTableTextSize: 14,
};
const CHOSEN: ViewerTableOptions = {
  isViewerKeyColumnFirst: false,
  isViewerKeyColumnPinned: false,
  isViewerShowingNames: true,
  viewerTableTextSize: 16,
};
const pick = (state: AppState): ViewerTableOptions => ({
  isViewerKeyColumnFirst: state.isViewerKeyColumnFirst,
  isViewerKeyColumnPinned: state.isViewerKeyColumnPinned,
  isViewerShowingNames: state.isViewerShowingNames,
  viewerTableTextSize: state.viewerTableTextSize,
});

describe("DB viewer table options", () => {
  it("keeps the key first and pinned, without names, at 14px, by default", () => {
    expect(pick(initialState)).toEqual(DEFAULTS);
  });

  it("is restored from the config, with the defaults for a config that predates it", () => {
    const restored = appReducer(initialState, setFromConfig(configWith({ ...initialState, ...CHOSEN })));
    expect(pick(restored)).toEqual(CHOSEN);

    const legacy = { ...initialState } as Partial<AppState>;
    delete legacy.isViewerKeyColumnFirst;
    delete legacy.isViewerKeyColumnPinned;
    delete legacy.isViewerShowingNames;
    delete legacy.viewerTableTextSize;
    expect(pick(appReducer(initialState, setFromConfig(configWith(legacy))))).toEqual(DEFAULTS);
  });

  it("holds the text size to whole pixels from 12 to 18", () => {
    expect([8, 12.4, 17.6, 40, Number.NaN, "16", undefined].map(clampViewerTableTextSize)).toEqual([
      12, 12, 18, 18, 14, 14, 14,
    ]);
    const loaded = appReducer(initialState, setFromConfig(configWith({ ...initialState, viewerTableTextSize: 99 })));
    expect(loaded.viewerTableTextSize).toBe(18);
    expect(appReducer(initialState, setViewerTableOptions({ viewerTableTextSize: 3 })).viewerTableTextSize).toBe(12);
  });

  it("is saved with the config", () => {
    expect(selectConfigSavePayload({ ...initialState, ...CHOSEN }).config).toMatchObject(CHOSEN);
  });

  it("sends nothing before it has received the saved values, then only changes", () => {
    const send = vi.fn();
    const sync = createViewerTableOptionsSync(send);

    // A window that just opened holds only the defaults, which must not overwrite what was saved.
    sync.sync(DEFAULTS);
    expect(send).not.toHaveBeenCalled();

    sync.receive(CHOSEN);
    sync.sync(CHOSEN);
    expect(send).not.toHaveBeenCalled();

    sync.sync({ ...CHOSEN, viewerTableTextSize: 12 });
    sync.sync({ ...CHOSEN, viewerTableTextSize: 12 });
    expect(send.mock.calls).toEqual([[{ ...CHOSEN, viewerTableTextSize: 12 }]]);
  });
});
