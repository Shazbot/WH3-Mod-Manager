import fs from "node:fs";
import { describe, expect, it } from "vitest";

import { getNativeBinding, getNativeMode } from "../../src/native/loader";
import { buildFixture, col, dbEntry, edge, node, saveNode, schemaOf } from "../helpers/flowParity/cases/lib";
import { runFlowEngine } from "../helpers/flowParity/engine";
import { findMismatch } from "../helpers/flowParity/fixtures";

import { joinOnnxPackPath, parseOnnxBundleMetadata } from "../../src/nodeGraph/onnxFlow";
import { runOnnxInference } from "../../src/nodeGraph/onnxInference";
import { readPack } from "../../src/packFileSerializer";
import { normalizePackFilePathKey } from "../../src/utility/packFilePathUtils";

const SAMPLE_PATH = "SteamLibrary/steamapps/workshop/content/1142710/3827334042/radious_stat_scaler.pack";
const SAMPLE_PACK = fs.existsSync(`/mnt/k/${SAMPLE_PATH}`) ? `/mnt/k/${SAMPLE_PATH}` : `K:/${SAMPLE_PATH}`;
const canReadSamplePack = fs.existsSync(SAMPLE_PACK);

const packedBytes = (entry: PackedFile | undefined, name: string): Buffer => {
  if (entry?.buffer) return Buffer.from(entry.buffer);
  if (entry?.text !== undefined) return Buffer.from(entry.text, "utf8");
  throw new Error(`Sample pack entry '${name}' was not loaded`);
};

describe.skipIf(!canReadSamplePack)("real ONNX bundle inference", () => {
  it("runs every sample prediction model on CPU", async () => {
    const paths = {
      modelsManifest: "onnx_models/models.json",
      preprocessorManifest: "onnx_models/preprocessor.json",
      preprocessor: "onnx_models/preprocessor.onnx",
    };
    const index = await readPack(SAMPLE_PACK, { skipParsingTables: true, skipSorting: true });
    const entryNames = new Map(index.packedFiles.map((entry) => [normalizePackFilePathKey(entry.name), entry.name]));
    const manifestNames = [paths.modelsManifest, paths.preprocessorManifest].map((name) =>
      entryNames.get(normalizePackFilePathKey(name)),
    );
    if (manifestNames.some((name) => !name)) throw new Error("Sample pack is missing ONNX manifests");
    const manifests = await readPack(SAMPLE_PACK, {
      skipParsingTables: true,
      skipSorting: true,
      filesToRead: manifestNames as string[],
    });
    const manifestMap = new Map(manifests.packedFiles.map((entry) => [normalizePackFilePathKey(entry.name), entry]));
    const modelsText = packedBytes(
      manifestMap.get(normalizePackFilePathKey(paths.modelsManifest.replace(/\//g, "\\"))),
      paths.modelsManifest,
    ).toString("utf8");
    const preprocessorText = packedBytes(
      manifestMap.get(normalizePackFilePathKey(paths.preprocessorManifest.replace(/\//g, "\\"))),
      paths.preprocessorManifest,
    ).toString("utf8");
    const metadata = parseOnnxBundleMetadata(modelsText, preprocessorText);
    const fileModels = metadata.models.filter((candidate) => candidate.file);
    if (fileModels.length === 0) throw new Error("Sample pack contains no file-backed prediction model");
    const payloadPaths = [
      paths.preprocessor,
      ...fileModels.map((model) => joinOnnxPackPath("onnx_models", model.file!)),
    ];
    const indexedPayloads = payloadPaths.map((name) =>
      entryNames.get(normalizePackFilePathKey(name.replace(/\//g, "\\"))),
    );
    if (indexedPayloads.some((name) => !name)) throw new Error("Sample pack is missing an ONNX model payload");
    const payloadPack = await readPack(SAMPLE_PACK, {
      skipParsingTables: true,
      skipSorting: true,
      filesToRead: indexedPayloads as string[],
    });
    const payloadByPath = new Map(
      payloadPack.packedFiles.map((entry) => [normalizePackFilePathKey(entry.name), entry]),
    );
    const predictions = await runOnnxInference({
      preprocessorBytes: packedBytes(
        payloadByPath.get(normalizePackFilePathKey(paths.preprocessor.replace(/\//g, "\\"))),
        paths.preprocessor,
      ),
      preprocessorOutput: metadata.preprocessorOutput,
      inputs: metadata.inputs,
      inputBindings: Object.fromEntries(
        metadata.inputs.map((input) => [
          input.name,
          {
            kind: "constant" as const,
            value: input.type === "string" ? metadata.categoricalMissing : 0,
          },
        ]),
      ),
      categoricalMissing: metadata.categoricalMissing,
      rows: [[]],
      models: metadata.models.map((definition) => ({
        definition,
        ...(definition.file
          ? {
              bytes: packedBytes(
                payloadByPath.get(
                  normalizePackFilePathKey(joinOnnxPackPath("onnx_models", definition.file).replace(/\//g, "\\")),
                ),
                definition.file,
              ),
            }
          : {}),
      })),
      resolvePath: () => undefined,
    });
    expect(Object.keys(predictions)).toHaveLength(metadata.models.length);
    for (const model of metadata.models) {
      expect(predictions[model.key]).toHaveLength(1);
      expect(Number.isFinite(predictions[model.key][0])).toBe(true);
    }
    const resultFile = process.env.WHMM_ONNX_TEST_RESULT_FILE;
    if (resultFile) fs.writeFileSync(resultFile, JSON.stringify({ predictions, modelCount: metadata.models.length }));
  }, 120_000);

  it.skipIf(getNativeMode() === "off" || getNativeBinding() === undefined)(
    "predicts the same bytes on the TS engine and on the Rust engine (the real preprocessor and the main_units models)",
    async () => {
      const index = await readPack(SAMPLE_PACK, { skipParsingTables: true, skipSorting: true });
      const names = new Map(index.packedFiles.map((entry) => [normalizePackFilePathKey(entry.name), entry.name]));
      const manifests = await readPack(SAMPLE_PACK, {
        skipParsingTables: true,
        skipSorting: true,
        filesToRead: ["onnx_models/models.json", "onnx_models/preprocessor.json"].map((name) =>
          names.get(normalizePackFilePathKey(name.replace(/\//g, "\\")))!,
        ),
      });
      const text = (name: string) =>
        packedBytes(
          manifests.packedFiles.find(
            (entry) => normalizePackFilePathKey(entry.name) === normalizePackFilePathKey(name),
          ),
          name,
        ).toString("utf8");
      const metadata = parseOnnxBundleMetadata(
        text("onnx_models\\models.json"),
        text("onnx_models\\preprocessor.json"),
      );
      // A synthetic main_units table holding every main_units input and every main_units output of the bundle; the
      // inputs of other tables and the outputs written to other tables stay constants and disabled.
      const unitInputs = metadata.inputs.filter((input) => input.name.startsWith("main_units__"));
      const unitOutputs = metadata.models.filter((model) => model.key.startsWith("delta_main_units__"));
      const columnNames = [
        ...new Set([
          ...unitInputs.map((input) => input.name.slice(12)),
          ...unitOutputs.map((model) => model.key.slice(18)),
        ]),
      ];
      const stringColumns = new Set(
        unitInputs.filter((input) => input.type === "string").map((input) => input.name.slice(12)),
      );
      const schema = schemaOf([
        col("unit", "StringU8", { key: true }),
        ...columnNames.map((name) => col(name, stringColumns.has(name) ? "StringU8" : "F32")),
      ]);
      const casteWords = ["melee_infantry", "cavalry", "ranged_infantry", "monster", "", "unknown_caste"];
      const rows = Array.from({ length: 700 }, (_, at) => [
        `unit_${at}`,
        ...columnNames.map((name, column) =>
          stringColumns.has(name)
            ? casteWords[(at + column) % casteWords.length]
            : Math.round(((at * 37 + column * 11) % 900) * 100) / 100,
        ),
      ]);
      const outputBindings = Object.fromEntries(
        metadata.models.filter((model) => !unitOutputs.includes(model)).map((model) => [model.key, { enabled: false }]),
      );
      const inputBindings = Object.fromEntries(
        metadata.inputs
          .filter((input) => !input.name.startsWith("main_units__"))
          .map((input) => [
            input.name,
            { kind: "constant", value: input.type === "string" ? metadata.categoricalMissing : "1" },
          ]),
      );
      const fixture = await buildFixture({
        name: "onnx-real",
        description: "The real Radious stat scaler bundle on a synthetic main_units table",
        packs: { "table_mod.pack": [dbEntry(schema, "main_units_tables", "data__", rows)] },
        extraFiles: { "packs/radious_stat_scaler.pack": fs.readFileSync(SAMPLE_PACK) },
        // The real pack is a fixture file that is not built from entries, so the environment lists it as a mod itself.
        environment: {
          schemas: { main_units_tables: [schema] },
          modPacks: ["table_mod.pack", "radious_stat_scaler.pack"],
        } as never,
        runs: [
          {
            nodes: [
              node("packs", "packedfiles", { textValue: "table_mod.pack" }),
              node("predict", "onnx", {
                mode: "bundle",
                selectedPackName: "radious_stat_scaler.pack",
                rootTableName: "main_units_tables",
                inputBindings,
                outputBindings,
                strength: 0.75,
              }),
              saveNode("save", "real_out"),
            ],
            connections: [edge("packs", "predict"), edge("predict", "save")],
            flowFileName: "whmmflows\\real",
            flowSourcePackName: "table_mod.pack",
          },
        ],
        nodes: ["onnx"],
      });
      const ts = await runFlowEngine("ts", fixture);
      expect(ts.runs[0].nodes.predict.success, ts.runs[0].nodes.predict.error).toBe(true);
      const rust = await runFlowEngine("rust", fixture);
      expect(rust.runs[0].nodes.predict.error).toBeUndefined();
      expect(findMismatch(rust, ts)).toBeUndefined();
      expect(ts.files.some((file) => file.path.endsWith("real_out.pack"))).toBe(true);
    },
    600_000,
  );
});
