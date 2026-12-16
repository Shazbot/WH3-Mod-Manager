// The mods a Unit Viewer or Visuals member is asked for, as the Rust `ModArg` list in `sortByNameAndLoadOrder` order. Rust
// trusts the order (the load order rules are TypeScript's until T6), so both shells sort here: the Electron handlers with
// the rules `setActiveLoadOrderEdges` holds in main, the Tauri shim with the renderer's. Shared code: no Node imports.
import type { ModArg } from "./backend/bindings";
import { sortByNameAndLoadOrder } from "./modSortingHelpers";

type SortableMod = Pick<Mod, "path" | "name" | "humanName" | "loadOrder" | "lastChangedLocal">;

export const toSortedModArgs = (mods: readonly SortableMod[] | null | undefined): ModArg[] =>
  sortByNameAndLoadOrder((mods ?? []).map((mod) => ({ ...mod }))).map((mod) => ({
    path: mod.path,
    name: mod.name,
    humanName: mod.humanName,
    loadOrder: mod.loadOrder,
    lastChangedLocal: mod.lastChangedLocal,
  }));
