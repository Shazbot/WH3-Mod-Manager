import { afterEach, describe, expect, it } from "vitest";

import { clearPackDataStoreForPack, packDataStore } from "../src/components/viewer/packDataStore";
import type { Pack } from "../src/packFileTypes";

describe("viewer pack data cache cleanup", () => {
  afterEach(() => {
    delete packDataStore["/mods/closed.pack"];
    delete packDataStore["/mods/remaining.pack"];
  });

  it("removes only the selected pack's data", () => {
    const closedPackPath = "/mods/closed.pack";
    const remainingPackPath = "/mods/remaining.pack";
    packDataStore[closedPackPath] = {} as Pack;
    packDataStore[remainingPackPath] = {} as Pack;

    clearPackDataStoreForPack(closedPackPath);

    expect(packDataStore[closedPackPath]).toBeUndefined();
    expect(packDataStore[remainingPackPath]).toBeDefined();
  });
});
