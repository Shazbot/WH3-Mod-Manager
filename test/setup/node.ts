import { afterEach, vi } from "vitest";

vi.mock("electron", () => ({}));
vi.mock("../../src/backend/shellOpen", () => ({
  openExternalNative: vi.fn(async () => undefined),
  openPathNative: vi.fn(async () => ""),
  showItemInFolderNative: vi.fn(),
}));

vi.mock("../../src/packsDataLoader", () => ({
  getDefaultTableVersions: vi.fn(() => ({})),
  getVanillaLocLookup: vi.fn(async () => ({})),
}));

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  vi.useRealTimers();
});
