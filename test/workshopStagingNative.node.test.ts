import nodePath from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { WorkshopStagingCommands } from "../src/utility/workshopStagingNative";
import {
  cleanupWorkshopStagingRoot,
  getWorkshopStagingFolderInfo,
  workshopStagingNative,
} from "../src/utility/workshopStagingNative";

const originalCommands = workshopStagingNative.commands;

afterEach(() => {
  workshopStagingNative.commands = originalCommands;
  vi.restoreAllMocks();
});

describe("Workshop staging S6 housekeeping adapter", () => {
  it("routes folder info and cleanup through native commands with resolved UTF-16 paths", async () => {
    const folderInfo = vi.fn(async () => ({ size: 12, hasContents: true }));
    const cleanup = vi.fn(async () => true);
    workshopStagingNative.commands = () =>
      ({ workshopStagingFolderInfo: folderInfo, workshopStagingCleanupRoot: cleanup }) as unknown as WorkshopStagingCommands;

    await expect(getWorkshopStagingFolderInfo("relative/staging")).resolves.toEqual({ size: 12, hasContents: true });
    await expect(cleanupWorkshopStagingRoot("relative/staging")).resolves.toBe(true);
    const expected = Array.from(nodePath.resolve("relative/staging"), (character) => character.charCodeAt(0));
    expect(folderInfo).toHaveBeenCalledWith({ pathUnits: expected });
    expect(cleanup).toHaveBeenCalledWith({ pathUnits: expected });
  });

  it("keeps native command failures visible and returns undefined when no addon is available", async () => {
    const folderInfo = vi.fn(async () => {
      throw Object.assign(new Error('{"code":"CLEANUP_FAILED","message":"unsafe folder"}'), {
        code: "CLEANUP_FAILED",
      });
    });
    workshopStagingNative.commands = () => ({ workshopStagingFolderInfo: folderInfo }) as unknown as WorkshopStagingCommands;
    await expect(getWorkshopStagingFolderInfo("C:\\game\\staging")).rejects.toMatchObject({
      code: "CLEANUP_FAILED",
      message: "unsafe folder",
    });

    workshopStagingNative.commands = () => undefined;
    await expect(getWorkshopStagingFolderInfo("C:\\game\\staging")).resolves.toBeUndefined();
    await expect(cleanupWorkshopStagingRoot("C:\\game\\staging")).resolves.toBeUndefined();
  });
});
