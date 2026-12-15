import appData, { type MirroredAppData } from "../../src/appData";

/**
 * `appData` with the fields Rust owns writable, for tests that set up state without the backend. Production code can
 * not do this (the mirror is the only writer); a test that wants versioned deltas uses `src/appStateMirror.ts`.
 * A test that loads `appData` after `vi.resetModules()` passes ITS instance to `asWritable`.
 */
export const asWritable = <T extends object>(data: T) =>
  data as unknown as Omit<T, keyof MirroredAppData> & MirroredAppData;

export const writableAppData = () => asWritable(appData);
