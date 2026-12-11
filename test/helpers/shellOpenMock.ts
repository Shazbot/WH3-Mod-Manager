// The one place the shell tests name the opener they mock: the `shell_open` backend command behind
// `src/backend/shellOpen` (S19-2; before that it was Electron's `shell`). The `openers` keep Electron's contracts:
// openPath resolves "" or an error string, openExternal rejects on failure, showItemInFolder returns nothing.
import { vi } from "vitest";

interface Openers {
  openPath: ReturnType<typeof vi.fn<(path: string) => Promise<string>>>;
  showItemInFolder: ReturnType<typeof vi.fn<(path: string) => void>>;
  openExternal: ReturnType<typeof vi.fn<(url: string) => Promise<void>>>;
}
// Kept on globalThis: the tests call `vi.resetModules()` (the handlers are loaded fresh), which would otherwise give
// the mock factory a different copy of this module than the test file holds.
const holder = globalThis as unknown as { __whmmShellOpeners?: Openers };
export const openers: Openers = (holder.__whmmShellOpeners ??= {
  openPath: vi.fn<(path: string) => Promise<string>>(),
  showItemInFolder: vi.fn<(path: string) => void>(),
  openExternal: vi.fn<(url: string) => Promise<void>>(),
});

export const resetOpeners = () => {
  openers.openPath.mockReset().mockResolvedValue("");
  openers.showItemInFolder.mockReset().mockReturnValue(undefined);
  openers.openExternal.mockReset().mockResolvedValue(undefined);
};

/**
 * The backend `getMainBackend()` returns in the shell tests: `shell_open` runs the matching `openers` mock (called
 * synchronously, like the real command is started), so the adapters of `src/backend/shellOpen.ts` really run. Any other
 * command is a test error.
 */
export const shellOpenBackendMock = () => ({
  command: (name: string, argsJson: string): Promise<string> => {
    // Startup cache migration is unrelated to these shell contracts; a false result means no old cache existed.
    if (name === "workshop_optimizer_cache_remove_legacy") return Promise.resolve("false");
    if (name !== "shell_open") return Promise.reject(new Error(`Unexpected backend command: ${name}`));
    const { kind, target } = JSON.parse(argsJson) as {
      kind: "path" | "reveal" | "url";
      target: string;
    };
    try {
      if (kind === "path")
        return Promise.resolve(openers.openPath(target)).then((error) =>
          JSON.stringify(error ? { ok: false, error } : { ok: true }),
        );
      if (kind === "reveal") {
        openers.showItemInFolder(target);
        return Promise.resolve(JSON.stringify({ ok: true }));
      }
      return Promise.resolve(openers.openExternal(target)).then(() => JSON.stringify({ ok: true }));
    } catch (error) {
      return Promise.reject(error);
    }
  },
  commandWithBuffers: async () => ({ json: "{}", buffers: [] }),
  commandNames: () => ["shell_open"],
  cancel: () => undefined,
});
