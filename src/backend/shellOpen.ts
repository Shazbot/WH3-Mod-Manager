// Main process only. The shell opens (S19) over the Rust `shell_open` command, keeping Electron's `shell` contracts:
// `openPathNative` resolves "" or an error string and never rejects, `showItemInFolderNative` returns nothing and logs,
// `openExternalNative` rejects on failure. Free of Electron except `getMainBackend`.
import type { ShellOpenArgs, ShellOpenResult } from "./bindings";
import { getMainBackend } from "./main";

/** The backend rejects with the JSON of its `CommandError`; the addon-missing error is a plain message. */
const errorText = (error: unknown): string => {
  const message = error instanceof Error ? error.message : String(error);
  try {
    const parsed = JSON.parse(message) as { message?: unknown };
    if (typeof parsed?.message === "string") return parsed.message;
  } catch {
    // Not a CommandError.
  }
  return message;
};

const run = async (args: ShellOpenArgs): Promise<ShellOpenResult> =>
  JSON.parse(await getMainBackend().command("shell_open", JSON.stringify(args), null)) as ShellOpenResult;

/** Resolves "" on success and the error string on failure, like Electron's `shell.openPath`. Never rejects. */
export const openPathNative = async (path: string): Promise<string> => {
  try {
    const result = await run({ kind: "path", target: path });
    return result.ok ? "" : result.error || "Failed to open path";
  } catch (error) {
    return errorText(error);
  }
};

/** Reveals the item in the file manager, like `shell.showItemInFolder`. Fire and forget; failures are logged. */
export const showItemInFolderNative = (path: string): void => {
  const report = (error: unknown) => console.error("Failed to show item in folder:", path, error);
  try {
    run({ kind: "reveal", target: path }).then((result) => {
      if (!result.ok) report(result.error || "Failed to show item in folder");
    }, report);
  } catch (error) {
    report(error);
  }
};

/** Rejects with the error text on failure, like `shell.openExternal`. */
export const openExternalNative = async (url: string): Promise<void> => {
  let result: ShellOpenResult;
  try {
    result = await run({ kind: "url", target: url });
  } catch (error) {
    throw new Error(errorText(error));
  }
  if (!result.ok) throw new Error(result.error || `Failed to open: ${url}`);
};
