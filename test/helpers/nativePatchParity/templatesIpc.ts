import fs from "node:fs";
import path from "node:path";

import { parseNativePatchFlowTemplate } from "../../../src/nativePatches/flowTemplate";
import { readNativePatchPackEntry, type NativePatchPack } from "../../../src/nativePatches/planner";
import { readPack } from "../../../src/packFileSerializer";
import { buildPackFolder, disposeRoot } from "./build";
import { RustEngineMarkerError, defaultRustNativePatchCommands, type RunOptions } from "./engine";
import { createPathNormalizer } from "./normalize";
import type { EngineName, HelperObservation, TemplatesIpcInput } from "./types";

/**
 * The body of `ipcMain.handle("listNativePatchFlowTemplates")` (ipcMainListeners.ts), replicated so it can be driven
 * without Electron. The parity test pins the handler's source text against this copy (a hash of the whitespace-collapsed
 * body), so a change to the handler fails the test until this copy follows.
 */
export const listNativePatchFlowTemplates = async (packPath: string) => {
  try {
    const pack = await readPack(packPath, {
      skipParsingTables: true,
      skipSorting: true,
    });
    const nativePack: NativePatchPack = {
      path: packPath,
      pack: { path: pack.path, packedFiles: pack.packedFiles },
      priority: 0,
      displayName: pack.name,
    };
    const templates: Array<Record<string, unknown>> = [];
    const errors: Array<{ path: string; error: string }> = [];
    const entries = pack.packedFiles.filter((entry) => {
      const name = entry.name.replace(/\\/g, "/").replace(/^\/+/, "");
      return /^whmm_patch_templates\/.+\.wh3patchtemplate\.json$/i.test(name);
    });
    for (const entry of entries) {
      try {
        const template = parseNativePatchFlowTemplate(
          await readNativePatchPackEntry(nativePack, entry, 8 * 1024 * 1024),
        );
        const parameterById = new Map(
          (template.native_patch.parameters as Array<Record<string, any>>).map((parameter) => [
            parameter.id,
            parameter,
          ]),
        );
        templates.push({
          path: entry.name.replace(/\\/g, "/"),
          id: template.template.id,
          version: template.template.version,
          name: template.template.name,
          fingerprint: template.fingerprint,
          scalars: template.inputs.scalars.map((input) => {
            const parameter = parameterById.get(input.parameter)!;
            return {
              id: input.id,
              parameter: input.parameter,
              type: parameter.type,
              default: parameter.default,
              min: parameter.min,
              max: parameter.max,
              capacity: parameter.capacity,
              max_key_bytes: parameter.max_key_bytes,
            };
          }),
          tables: template.inputs.tables.map((input) => ({
            ...input,
            columns: parameterById.get(input.parameter)?.columns ?? [],
          })),
        });
      } catch (error) {
        errors.push({
          path: entry.name,
          error: error instanceof Error ? error.message : String(error),
        });
      }
    }
    templates.sort((first, second) =>
      String(first.path) < String(second.path) ? -1 : String(first.path) > String(second.path) ? 1 : 0,
    );
    return { success: true, templates, errors };
  } catch (error) {
    return {
      success: false,
      error: error instanceof Error ? error.message : "Failed to read native patch templates",
    };
  }
};

/** Runs a templates fixture. The result is what the renderer receives (through `JSON`, so `undefined` fields are absent). */
export const runNativePatchTemplatesList = async (
  engine: EngineName,
  input: TemplatesIpcInput,
  options: Pick<RunOptions, "rustCommands"> = {},
): Promise<HelperObservation> => {
  const { folder, built } = await buildPackFolder([input.pack]);
  const normalize = createPathNormalizer(folder.variants);
  try {
    const packPath = path.join(folder.root, input.pack.fileName);
    if (engine === "rust") {
      const commands = options.rustCommands ?? defaultRustNativePatchCommands;
      const call =
        commands.native_patches_list_flow_templates ??
        (async () => {
          throw new Error("rust native patch template listing not available yet (S8-3)");
        });
      const response = await call({ packPath });
      if (response.engine !== "rust") throw new RustEngineMarkerError();
      return { engine: "rust", result: normalize.deep(response.result) };
    }
    void built;
    void fs;
    const result = await listNativePatchFlowTemplates(packPath);
    return { engine: "ts", result: normalize.deep(JSON.parse(JSON.stringify(result))) };
  } finally {
    disposeRoot(folder.root);
  }
};
