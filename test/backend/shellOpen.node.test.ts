// The shell open adapters (S19-2) over a mocked backend command: each must call `shell_open` with the right kind and
// target, keep Electron's contracts (openPath never rejects, reveal never throws, openExternal rejects) and map
// `ok:false` and native errors onto them. If an adapter stops calling the backend, these fail.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openExternalNative, openPathNative, showItemInFolderNative } from "../../src/backend/shellOpen";

// The global test setup mocks the adapter; this file tests the real one.
vi.unmock("../../src/backend/shellOpen");

const backend = vi.hoisted(() => ({
  command: vi.fn<(name: string, argsJson: string, requestId: string | null) => Promise<string>>(),
  missing: undefined as undefined | Error,
}));
vi.mock("../../src/backend/main", () => ({
  getMainBackend: () => {
    if (backend.missing) throw backend.missing;
    return backend;
  },
}));

const addonError = new Error("The WHMM native addon could not be loaded");
const commandError = (message: string) => new Error(JSON.stringify({ code: "SHELL", message }));
const call = (index = 0) => {
  const [name, argsJson, requestId] = backend.command.mock.calls[index];
  return { name, args: JSON.parse(argsJson), requestId };
};
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
let consoleError: ReturnType<typeof vi.spyOn>;

beforeEach(() => {
  backend.command.mockReset().mockResolvedValue('{"ok":true}');
  backend.missing = undefined;
  consoleError = vi.spyOn(console, "error").mockImplementation(() => undefined);
});
afterEach(() => vi.restoreAllMocks());

describe("openPathNative", () => {
  it("runs shell_open with kind path and resolves an empty string on success", async () => {
    await expect(openPathNative("C:\\mods\\a.pack")).resolves.toBe("");
    expect(backend.command).toHaveBeenCalledTimes(1);
    expect(call()).toEqual({
      name: "shell_open",
      args: { kind: "path", target: "C:\\mods\\a.pack" },
      requestId: null,
    });
  });

  it("resolves the error string for ok:false, with a fallback when it is empty", async () => {
    backend.command.mockResolvedValueOnce('{"ok":false,"error":"Failed to open path"}');
    await expect(openPathNative("C:\\x")).resolves.toBe("Failed to open path");
    backend.command.mockResolvedValueOnce('{"ok":false}');
    await expect(openPathNative("C:\\x")).resolves.toBe("Failed to open path");
  });

  it("never rejects: a native error and a missing addon become their message", async () => {
    backend.command.mockRejectedValueOnce(commandError("boom"));
    await expect(openPathNative("C:\\x")).resolves.toBe("boom");
    backend.command.mockRejectedValueOnce(new Error("plain failure"));
    await expect(openPathNative("C:\\x")).resolves.toBe("plain failure");
    backend.command.mockResolvedValueOnce("not json");
    await expect(openPathNative("C:\\x")).resolves.toEqual(expect.any(String));
    backend.missing = addonError;
    await expect(openPathNative("C:\\x")).resolves.toBe(addonError.message);
  });
});

describe("showItemInFolderNative", () => {
  it("runs shell_open with kind reveal, returns nothing and logs nothing on success", async () => {
    expect(showItemInFolderNative("C:\\mods\\a.pack")).toBeUndefined();
    await settle();
    expect(backend.command).toHaveBeenCalledTimes(1);
    expect(call().args).toEqual({ kind: "reveal", target: "C:\\mods\\a.pack" });
    expect(call().name).toBe("shell_open");
    expect(consoleError).not.toHaveBeenCalled();
  });

  it("logs ok:false and native errors and never throws", async () => {
    backend.command.mockResolvedValueOnce('{"ok":false,"error":"no explorer"}');
    expect(() => showItemInFolderNative("C:\\a")).not.toThrow();
    await settle();
    expect(consoleError).toHaveBeenLastCalledWith("Failed to show item in folder:", "C:\\a", "no explorer");
    const failure = new Error("rejected");
    backend.command.mockRejectedValueOnce(failure);
    expect(() => showItemInFolderNative("C:\\b")).not.toThrow();
    await settle();
    expect(consoleError).toHaveBeenLastCalledWith("Failed to show item in folder:", "C:\\b", failure);
    backend.missing = addonError;
    expect(() => showItemInFolderNative("C:\\c")).not.toThrow();
    await settle();
    expect(consoleError).toHaveBeenLastCalledWith("Failed to show item in folder:", "C:\\c", addonError);
  });
});

describe("openExternalNative", () => {
  it("runs shell_open with kind url and resolves on success", async () => {
    await expect(openExternalNative("https://example.com/")).resolves.toBeUndefined();
    expect(backend.command).toHaveBeenCalledTimes(1);
    expect(call().name).toBe("shell_open");
    expect(call().args).toEqual({
      kind: "url",
      target: "https://example.com/",
    });
  });

  it("rejects with the error text for ok:false, with a fallback when it is empty", async () => {
    backend.command.mockResolvedValueOnce('{"ok":false,"error":"Refused URL"}');
    await expect(openExternalNative("file:///x")).rejects.toThrow(new Error("Refused URL"));
    backend.command.mockResolvedValueOnce('{"ok":false}');
    await expect(openExternalNative("https://a/")).rejects.toThrow("Failed to open: https://a/");
  });

  it("rejects with the native error message and with the missing addon error", async () => {
    backend.command.mockRejectedValueOnce(commandError("boom"));
    await expect(openExternalNative("https://a/")).rejects.toThrow(new Error("boom"));
    backend.missing = addonError;
    await expect(openExternalNative("https://a/")).rejects.toThrow(addonError.message);
  });
});
