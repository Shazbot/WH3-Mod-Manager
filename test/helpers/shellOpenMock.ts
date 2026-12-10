// The one place the S19-0 shell tests name the opener they mock. Today it is Electron's `shell`; S19-2 repoints
// `installOpenerMock` (and nothing else) at `src/backend/shellOpen` (`openPathNative`, `showItemInFolderNative`,
// `openExternalNative`), whose contracts keep Electron's: openPath resolves "" or an error string, openExternal
// rejects on failure, showItemInFolder returns nothing.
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

/** The `shell` member of a mocked `electron` module. S19-2: replace by a `vi.mock` of the adapter module over `openers`. */
export const electronShellMock = () => ({
  openPath: (path: string) => openers.openPath(path),
  showItemInFolder: (path: string) => openers.showItemInFolder(path),
  openExternal: (url: string) => openers.openExternal(url),
});
