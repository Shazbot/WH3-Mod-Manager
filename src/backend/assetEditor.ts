// Main process only. `openInAssetEditor` (S19): the whole open (mode and platform checks, resolving the file, the
// AssetEditor named pipe, the "is it running" hint) runs in the Rust `asset_editor_open` command. Free of Electron
// except `getMainBackend`.
import type { AssetEditorOpenArgs, AssetEditorOpenResult } from "./bindings";
import { getMainBackend } from "./main";

/** The backend's result unchanged: `{success, resolved?, response?, error?}`. */
export const openInAssetEditorNative = async (
  sessionId: string,
  packInternalPath: string,
  mode: string,
  preferredPackPath?: string,
): Promise<AssetEditorOpenResult> => {
  const args: AssetEditorOpenArgs = {
    sessionId,
    packInternalPath,
    mode,
    preferredPackPath,
  };
  return JSON.parse(
    await getMainBackend().command("asset_editor_open", JSON.stringify(args), null),
  ) as AssetEditorOpenResult;
};
