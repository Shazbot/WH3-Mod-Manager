import nodePath from "node:path";

import { afterEach, describe, expect, it, vi } from "vitest";

import type { WorkshopStagingCommands } from "../src/utility/workshopStagingNative";
import {
  createWorkshopStagingDirectory,
  inspectWorkshopStagingPath,
  workshopStagingNative,
  writeWorkshopStagingText,
} from "../src/utility/workshopStagingNative";

const originalCommands = workshopStagingNative.commands;

afterEach(() => {
  workshopStagingNative.commands = originalCommands;
  vi.restoreAllMocks();
});

describe("Workshop staging native adapter", () => {
  it("sends resolved UTF-16 paths and treats Rust null as a completed mutation", async () => {
    const write = vi.fn(async () => null);
    const createDirectory = vi.fn(async () => null);
    workshopStagingNative.commands = () =>
      ({
        workshopStagingWriteText: write,
        workshopStagingCreateDirectory: createDirectory,
      }) as unknown as WorkshopStagingCommands;

    await expect(writeWorkshopStagingText("relative/manifest.json", "{}\n")).resolves.toBe(true);
    await expect(createWorkshopStagingDirectory("relative/staging")).resolves.toBe(true);

    const expectedUnits = (value: string) => Array.from(value, (character) => character.charCodeAt(0));
    expect(write).toHaveBeenCalledWith({
      pathUnits: expectedUnits(nodePath.resolve("relative/manifest.json")),
      contents: "{}\n",
    });
    expect(createDirectory).toHaveBeenCalledWith({ pathUnits: expectedUnits(nodePath.resolve("relative/staging")) });
  });

  it("propagates a dispatched command error without retrying through Node", async () => {
    const commandError = Object.assign(new Error("denied"), { code: "EACCES" });
    const inspect = vi.fn(async () => {
      throw commandError;
    });
    workshopStagingNative.commands = () => ({ workshopStagingInspect: inspect }) as unknown as WorkshopStagingCommands;

    await expect(inspectWorkshopStagingPath("relative/file.pack", true)).rejects.toMatchObject({ code: "EACCES" });
    expect(inspect).toHaveBeenCalledTimes(1);
  });
});
