import { createMainCommands } from "./backend/main";

/** The current game's saves folder. Rust owns the lookup, the saves list and the saves watcher (`app/saves.rs`). */
export const getSavesFolderPath = (): Promise<string> => createMainCommands().appSavesFolder({});
