import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as nodePath from "node:path";
import { describe, expect, it, vi } from "vitest";
import { openHarness, type scenarioMocks } from "./helpers/wh3AssetHostIpcScenarioDriver";
import { getNativeBinding, getNativeUnavailableReason } from "../src/native/loader";
import { readPack } from "../src/packFileSerializer";
import {
  GOLDEN_ASSET,
  DEDUPED_GOLDEN_CASES,
  GOLDEN_CASES,
  goldenHostFiles,
  goldenProjectState,
  goldenTextures,
  goldenVariantSelections,
  type GoldenCase,
} from "./helpers/unitPainterGoldenFixture";

// Only the Electron/host edge is faked. The painter builders, zstd, the schema and the pack writer are the real ones.
function mocks() {
  return (globalThis as any).__whmmScenarioMocks as typeof scenarioMocks;
}

vi.mock("electron", () => mocks().electron());
vi.mock("../src/wh3AssetHostClient", async (importOriginal) => mocks().client(await importOriginal()));
vi.mock("../src/modFunctions", () => mocks().modFunctions());
vi.mock("../src/mainWindows", () => mocks().mainWindows());
vi.mock("../src/openDialog", () => mocks().openDialog());
vi.mock("../src/wh3AssetHostPacks", async (importOriginal) => mocks().packs(await importOriginal()));
vi.mock("../src/vanillaPackFilesCache", async (importOriginal) => mocks().vanillaPackFilesCachePartial(await importOriginal()));
vi.mock("../src/wh3AssetHostVanillaCache", () => mocks().vanillaCache());

const fixturePath = nodePath.join(__dirname, "fixtures", "unitPainterGolden.json");
const update = process.env.WHMM_UPDATE_GOLDEN === "1";
const addon = getNativeBinding();

const sha256 = (bytes: Uint8Array | string) => crypto.createHash("sha256").update(bytes).digest("hex");

/** The reopened project with every byte array replaced by its size and SHA-256 (tiles one by one). */
const canonicalProject = (project: any) => ({
  formatVersion: project.formatVersion,
  sourceVariantMeshDefinition: project.sourceVariantMeshDefinition,
  variantSelections: project.variantSelections,
  activeLayerId: project.activeLayerId,
  usedColorHistory: project.usedColorHistory,
  selectedColor: project.selectedColor,
  factionScope: project.factionScope,
  layers: project.layers.map((layer: any) => ({
    id: layer.id,
    name: layer.name,
    visible: layer.visible,
    opacity: layer.opacity,
    kind: layer.kind,
    textures: layer.textures.map((texture: any) => ({
      sourceVirtualPath: texture.sourceVirtualPath,
      width: texture.width,
      height: texture.height,
      tiles: texture.tiles.map((tile: any) => ({
        key: tile.key,
        size: tile.rgbaBytes.length,
        sha256: sha256(tile.rgbaBytes),
      })),
    })),
    ...(layer.decal
      ? {
          decal: {
            ...Object.fromEntries(
              Object.entries(layer.decal).filter(([key]) => key !== "sourceRgbaBytes" && key !== "placementMask"),
            ),
            sourceRgbaBytes: { size: layer.decal.sourceRgbaBytes.length, sha256: sha256(layer.decal.sourceRgbaBytes) },
            ...(layer.decal.placementMask
              ? {
                  placementMask: {
                    width: layer.decal.placementMask.width,
                    height: layer.decal.placementMask.height,
                    tiles: layer.decal.placementMask.tiles.map((tile: any) => ({
                      key: tile.key,
                      size: tile.maskBytes.length,
                      sha256: sha256(tile.maskBytes),
                    })),
                  },
                }
              : {}),
          },
        }
      : {}),
  })),
});

const buildCase = async (golden: GoldenCase) => {
  const harness = await openHarness(
    {},
    golden.projectOnly ? {} : { exportPaintedVariant: [{ painted: { generated: goldenHostFiles, warnings: ["golden warning"] } }] },
    { fakeTimers: false },
  );
  try {
    const packPath = nodePath.join(harness.tmpRoot, `${golden.name}.pack`);
    if (!golden.projectOnly) expect(await harness.invoke("startWh3AssetHost")).toEqual({ success: true });
    const result = await harness.invoke(
      "exportUnitPainterTextures",
      GOLDEN_ASSET,
      [],
      goldenVariantSelections(golden.slots),
      golden.projectOnly ? [] : goldenTextures(),
      goldenProjectState({ factionScope: golden.factionScope }),
      packPath,
    );
    expect(result.success, JSON.stringify(result)).toBe(true);

    const packBytes = fs.readFileSync(packPath);
    const index = await readPack(packPath, { skipParsingTables: true, skipSorting: true });
    const withFiles = await readPack(packPath, {
      skipParsingTables: true,
      skipSorting: true,
      filesToRead: index.packedFiles.map((file) => file.name),
    });
    const entries = withFiles.packedFiles.map((file) => ({
      name: file.name,
      size: file.buffer!.length,
      sha256: sha256(file.buffer!),
    }));
    const manifest = withFiles.packedFiles.find((file) => file.name === "whmm_unit_painter\\project.json")!;

    const opened = await harness.invoke("openUnitPainterProject", packPath);
    expect(opened.success, JSON.stringify(opened)).toBe(golden.slots !== "caseOnly");
    const project = opened.success ? canonicalProject(opened.project) : { error: opened.error as string };

    return {
      packBytes: packBytes.length,
      packSha256: sha256(packBytes),
      entries,
      files: result.files as string[],
      variantMeshPath: result.variantMeshPath ?? null,
      warnings: result.warnings as string[],
      projectJson: Buffer.from(manifest.buffer!).toString("utf8"),
      openedProject: project,
      openedProjectSha256: opened.success ? sha256(JSON.stringify(project)) : null,
    };
  } finally {
    await harness.close();
  }
};

describe("unit painter pack goldens (current TypeScript output)", () => {
  if (!addon) {
    it.skip(`needs the WHMM native addon for zstd and the pack writer (${getNativeUnavailableReason() ?? "unavailable"})`, () => undefined);
    return;
  }

  it("matches test/fixtures/unitPainterGolden.json for every case", async () => {
    const built: Record<string, unknown> = {};
    for (const golden of GOLDEN_CASES) built[golden.name] = await buildCase(golden);
    const builtDeduped: Record<string, unknown> = {};
    for (const golden of DEDUPED_GOLDEN_CASES) builtDeduped[golden.name] = await buildCase(golden);

    if (update) {
      fs.writeFileSync(
        fixturePath,
        `${JSON.stringify(
          {
            format: "unitPainterGolden/1: pack SHA-256, [{name,size,sha256}] in pack order, the result's files, project.json text and the reopened project; inputs in test/helpers/unitPainterGoldenFixture.ts",
            cases: built,
            rustCaseOnlyDeduped: builtDeduped,
          },
          null,
          2,
        )}\n`,
      );
      return;
    }
    const golden = JSON.parse(fs.readFileSync(fixturePath, "utf8")) as { cases: Record<string, any>; rustCaseOnlyDeduped: Record<string, any> };
    expect(Object.keys(golden.cases)).toEqual(GOLDEN_CASES.map((entry) => entry.name));
    for (const entry of GOLDEN_CASES) {
      const expected = golden.cases[entry.name];
      const actual = built[entry.name] as Record<string, any>;
      expect(actual.packSha256, `${entry.name} pack sha256`).toBe(expected.packSha256);
      expect(actual.entries, `${entry.name} entries`).toEqual(expected.entries);
      expect(actual.files, `${entry.name} files`).toEqual(expected.files);
      expect(actual.projectJson, `${entry.name} project.json`).toBe(expected.projectJson);
      expect(actual.openedProject, `${entry.name} reopened project`).toEqual(expected.openedProject);
      expect(actual, `${entry.name} whole case`).toEqual(expected);
    }
    // Rust-only goldens: the Rust painter export dedupes case-only slot repeats, so its packs equal what the TypeScript
    // writer produces from the deduped list (and they reopen, unlike the TypeScript caseOnly cases).
    expect(Object.keys(golden.rustCaseOnlyDeduped)).toEqual(DEDUPED_GOLDEN_CASES.map((entry) => entry.name));
    for (const entry of DEDUPED_GOLDEN_CASES) {
      expect(builtDeduped[entry.name], `${entry.name} deduped`).toEqual(golden.rustCaseOnlyDeduped[entry.name]);
    }
  });

  it("writes the sorted pack with the project files for the faction-scoped case", async () => {
    const built = (await buildCase(GOLDEN_CASES[1])) as { files: string[]; variantMeshPath: string };
    expect(built.variantMeshPath).toBe("variantmeshes\\variantmeshdefinitions\\emp_ch_karl_painted.variantmeshdefinition");
    expect(built.files).toEqual([...built.files].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)));
    expect(built.files).toContain("db\\unit_variants_tables\\whmm_unit_painter_emp_ch_karl_painted");
  });
});
