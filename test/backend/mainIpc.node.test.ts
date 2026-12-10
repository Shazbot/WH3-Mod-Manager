import { beforeEach, describe, expect, it, vi } from "vitest";

const handlers = new Map<string, (...args: unknown[]) => unknown>();
const listeners = new Map<string, (...args: unknown[]) => unknown>();
vi.mock("electron", () => ({
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: {
    removeHandler: (channel: string) => handlers.delete(channel),
    handle: (channel: string, fn: (...args: unknown[]) => unknown) => handlers.set(channel, fn),
    removeAllListeners: (channel: string) => listeners.delete(channel),
    on: (channel: string, fn: (...args: unknown[]) => unknown) => listeners.set(channel, fn),
  },
}));

import { COMMAND_NAMES } from "../../src/backend/bindings";
import { handleBackendCommand, registerBackendIpc, RENDERER_COMMANDS } from "../../src/backend/main";
import { resetNativeBindingForTests } from "../../src/native/loader";

const env = process.env;
const names = new Set<string>(COMMAND_NAMES);
const target = { command: vi.fn(async () => "{}") };
const code = async (p: Promise<unknown>) => JSON.parse(((await p.catch((e: Error) => e)) as Error).message).code;

beforeEach(() => target.command.mockClear());

describe("backendCommand validation", () => {
  it("rejects unknown names and non-string arguments before reaching Rust", async () => {
    expect(await code(handleBackendCommand(target, names, "nope", "{}", undefined))).toBe("UNKNOWN_COMMAND");
    expect(await code(handleBackendCommand(target, names, 5, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    const allowed = new Set(["native_status"]);
    expect(await code(handleBackendCommand(target, names, "native_status", { a: 1 }, undefined, allowed))).toBe(
      "INVALID_ARGS",
    );
    expect(await code(handleBackendCommand(target, names, "native_status", "{}", 7, allowed))).toBe("INVALID_ARGS");
    expect(await code(handleBackendCommand(target, names, "native_status", "{}", "", allowed))).toBe("INVALID_ARGS");
    expect(target.command).not.toHaveBeenCalled();
  });

  it("has an empty renderer allow-list that is a subset of the registry", () => {
    expect([...RENDERER_COMMANDS].filter((name) => !names.has(name))).toEqual([]);
    expect([...RENDERER_COMMANDS]).toEqual([]);
  });

  it("refuses every registered command on the renderer path", async () => {
    expect(names.size).toBeGreaterThan(150);
    for (const name of names) {
      expect(await code(handleBackendCommand(target, names, name, "{}", undefined))).toBe("UNKNOWN_COMMAND");
    }
    expect(target.command).not.toHaveBeenCalled();
  });

  it("forwards allow-listed calls with a null request id when absent, and still validates them", async () => {
    const allowed = new Set(["native_status"]);
    await expect(handleBackendCommand(target, names, "native_status", "{}", undefined, allowed)).resolves.toBe("{}");
    await handleBackendCommand(target, names, "native_status", "{}", "id-1", allowed);
    expect(target.command.mock.calls).toEqual([
      ["native_status", "{}", null],
      ["native_status", "{}", "id-1"],
    ]);
    expect(await code(handleBackendCommand(target, names, "native_status", { a: 1 }, undefined, allowed))).toBe(
      "INVALID_ARGS",
    );
    expect(await code(handleBackendCommand(target, names, "nope", "{}", undefined, new Set(["nope"])))).toBe(
      "UNKNOWN_COMMAND",
    );
    expect(await code(handleBackendCommand(target, names, "pack_open", "{}", undefined, allowed))).toBe(
      "UNKNOWN_COMMAND",
    );
  });
});

describe("registerBackendIpc", () => {
  it("registers the two channels and rejects with the clear error when the addon is unavailable", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    registerBackendIpc();
    registerBackendIpc(); // idempotent
    expect([...handlers.keys()]).toEqual(["backendCommand"]);
    expect([...listeners.keys()]).toEqual(["backendCancel"]);
    await expect(handlers.get("backendCommand")!({}, "native_status", "{}", undefined)).rejects.toThrow(
      /The Rust backend needs the WHMM native addon/,
    );
    expect(() => listeners.get("backendCancel")!({}, "x")).not.toThrow();
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });
});
