/**
 * The one `window.api` type both shells satisfy. It is the shape of the Electron preload object (`src/preload.ts`,
 * which assigns it to `window.api`, so Electron satisfies it by construction); the Tauri shim
 * (`tauriApi.ts`) must return exactly this type, and `apiMembers.ts` must list exactly its keys.
 * Type-only imports: nothing here reaches Electron at runtime.
 */
import type { api as PreloadApi } from "../preload";

export type WhmmApi = PreloadApi;
export type WhmmApiMember = keyof WhmmApi;

/** What `Window["api"]` (src/index.d.ts) holds: the preload type, so these two can never drift apart. */
type Assert<T extends true> = T;
export type _WindowApiIsTheContract = Assert<
  NonNullable<Window["api"]> extends WhmmApi ? (WhmmApi extends NonNullable<Window["api"]> ? true : false) : false
>;
