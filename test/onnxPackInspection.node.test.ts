import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";
import appData from "../src/appData";
import { getNativeBinding } from "../src/native/loader";
import {
  findOnnxShortestForwardPaths,
  getOnnxColumnBindingOptions,
  inferOnnxInputBinding,
  inferOnnxOutputBinding,
  parseOnnxBundleMetadata,
} from "../src/nodeGraph/onnxFlow";
import { inspectStandaloneOnnxBytes } from "../src/nodeGraph/onnxInference";
import { flowsNative, inspectOnnxPackNatively } from "../src/utility/flowsNative";
import { packBytes, textEntry } from "./helpers/flowParity/cases/lib";
import { tinySigmoidModel } from "./helpers/onnxTinyModel";
import { writableAppData } from "./helpers/writableAppData";

const schemas = vi.hoisted(() => ({
  main_units_tables: [
    { version: 1, fields: [{ name: "old", field_type: "I32" }] },
    {
      version: 2,
      fields: [
        { name: "value", field_type: "F32" },
        { name: "weapon", field_type: "StringU8", is_reference: ["weapons", "key"] },
        { name: "é", field_type: "I32" },
      ],
    },
  ],
  weapons_tables: [{ version: 1, fields: [{ name: "key", field_type: "StringU8", is_key: true }] }],
}));
vi.mock("../src/schema", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/schema")>()),
  getSchemaForGame: async () => schemas,
}));

const root = "main_units_tables";
const schema = { ...schemas, main_units_tables: [schemas.main_units_tables[1]] } as unknown as Parameters<
  typeof getOnnxColumnBindingOptions
>[1];
const binding = (input: { name: string; type: "float32" | "string" }) => {
  const { defaultBinding, options } = inferOnnxInputBinding(input, root, schema);
  return { ...input, defaultBinding, options };
};
const bindingCandidates = {
  columns: getOnnxColumnBindingOptions(root, schema, "any"),
  references: inferOnnxInputBinding({ name: "is_ranged", type: "float32" }, root, schema).options,
};

it("signals the caller to run the TypeScript inspector when the addon is disabled", async () => {
  const commands = vi.spyOn(flowsNative, "commands").mockReturnValue(undefined);
  try {
    expect(
      await inspectOnnxPackNatively({ packPath: "unused.pack", rootTableName: root, mode: "bundle" }),
    ).toBeUndefined();
  } finally {
    commands.mockRestore();
  }
});

describe.skipIf(!getNativeBinding())("native ONNX pack inspection", () => {
  it("matches the editor response for bundle and standalone models", async () => {
    const directory = await mkdtemp(path.join(tmpdir(), "whmm-onnx-inspect-"));
    const packPath = path.join(directory, "fixture.pack");
    const previousGame = appData.currentGame;
    writableAppData().currentGame = "wh3";
    const versions = vi.spyOn(flowsNative, "defaultTableVersions").mockResolvedValue({ main_units_tables: 2 });
    try {
      const models = JSON.stringify({ delta_main_units__value: { constant: 2 }, weapons__key: { file: "test.onnx" } });
      const preprocessor = JSON.stringify({
        inputs: [
          { name: "main_units__value", type: "float32" },
          { name: "is_ranged", type: "float32" },
          { name: "weapons__key", type: "string" },
        ],
        categorical_missing: "",
        output: "features",
      });
      const model = tinySigmoidModel(4, "batch");
      await writeFile(
        packPath,
        await packBytes([
          textEntry("onnx_models\\models.json", models),
          textEntry("onnx_models\\preprocessor.json", preprocessor),
          textEntry("onnx_models\\main_units__value.ONNX", Buffer.from(model)),
        ]),
      );
      const metadata = parseOnnxBundleMetadata(models, preprocessor);
      expect(await inspectOnnxPackNatively({ packPath, rootTableName: root, mode: "bundle" })).toEqual({
        success: true,
        mode: "bundle",
        inputs: metadata.inputs.map(binding),
        models: metadata.models.map((entry) => ({
          ...entry,
          defaultBinding: inferOnnxOutputBinding(entry, root, schema),
          paths: findOnnxShortestForwardPaths(root, entry.defaultTableName, schema),
        })),
        bindingCandidates,
        warnings: metadata.warnings,
        errors: metadata.errors,
        preprocessorModelPath: "onnx_models/preprocessor.onnx",
      });
      const standaloneModelPath = "onnx_models/main_units__value.onnx";
      const standalone = await inspectStandaloneOnnxBytes(model);
      expect(
        await inspectOnnxPackNatively({ packPath, rootTableName: root, mode: "standalone", standaloneModelPath }),
      ).toEqual({
        ...standalone,
        success: true,
        mode: "standalone",
        inputs: standalone.inputs.map((input) => ({ ...binding(input), width: input.width })),
        bindingCandidates,
        defaultOutput: { tableName: root, column: "value", paths: [[]] },
      });
      await expect(
        inspectOnnxPackNatively({
          packPath,
          rootTableName: root,
          mode: "standalone",
          standaloneModelPath: "../x.onnx",
        }),
      ).rejects.toThrow("Standalone model path must be a safe relative packed-file path");
      await expect(
        inspectOnnxPackNatively({ packPath, rootTableName: root, mode: "bundle", modelsManifestPath: "missing.json" }),
      ).rejects.toThrow("Source pack is missing 'missing.json'");
    } finally {
      versions.mockRestore();
      writableAppData().currentGame = previousGame;
      await rm(directory, { recursive: true, force: true });
    }
  });
});
