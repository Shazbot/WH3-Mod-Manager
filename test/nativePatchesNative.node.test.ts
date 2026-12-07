import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, expect, it } from "vitest";

import { createMainCommands } from "../src/backend/main";
import { edge, node } from "./helpers/flowParity/cases/lib";
import { buildPackFolder } from "./helpers/nativePatchParity/build";
import { e, mf, ok, pk } from "./helpers/nativePatchParity/generators/plannerKit";
import { encode, FAKE_TARGET, template } from "./helpers/nativePatchParity/manifests";
import { getNativeBinding } from "../src/native/loader";
import { nativePatchUserMessage } from "../src/nativePatches/messages";
import type { InspectIdentity, NativePatchesSkipped } from "../src/backend/bindings";
import {
  discardNativePatchHandle,
  launchNativePatches,
  nativePatchesNative,
  prepareNativePatches,
  requireNativePatchesCommands,
} from "../src/utility/nativePatchesNative";

const noticeIdentity = (identity: InspectIdentity) => ({
  packageId: identity.packageId,
  packageName: identity.packageName ?? undefined,
  sourcePackPath: identity.sourcePackPath ?? undefined,
  sourceModName: identity.sourceModName ?? undefined,
});

describe("nativePatchesNative adapter", () => {
  it("uses the replaced commands and never falls back", async () => {
    const original = nativePatchesNative.commands;
    nativePatchesNative.commands = () => ({
      nativePatchesPrepare: async () => ({ planHandle: null, packages: [] }),
      nativePatchesLaunch: async () => ({ kind: "unpatched", packages: [] }),
      nativePatchesDiscard: async () => ({ discarded: false }),
      nativePatchesListFlowTemplates: async () => ({ engine: "rust", result: {} }),
      nativePatchesDecodeEntry: async () => ({ engine: "rust", ok: false, error: "boom" }),
      nativePatchesInspectPlan: async () => {
        throw new Error("not used");
      },
      nativePatchesProtocolRun: async () => {
        throw new Error("not used");
      },
    });
    try {
      const result = await requireNativePatchesCommands().nativePatchesDecodeEntry({
        packPath: "x",
        entry: { name: "n", file_size: 0, start_pos: 0, is_compressed: false },
      });
      expect(result.error).toBe("boom");
    } finally {
      nativePatchesNative.commands = original;
    }
    nativePatchesNative.commands = () => undefined;
    try {
      expect(() => requireNativePatchesCommands()).toThrow("needs the WHMM native addon");
    } finally {
      nativePatchesNative.commands = original;
    }
  });

  it.skipIf(!getNativeBinding())("decodes a stored entry on the real addon and returns its size and hash", async () => {
    const folder = mkdtempSync(path.join(tmpdir(), "whmm-np-adapter-"));
    try {
      const packPath = path.join(folder, "p.pack");
      writeFileSync(packPath, Buffer.from("hello decoder"));
      const result = await requireNativePatchesCommands().nativePatchesDecodeEntry({
        packPath,
        entry: { name: "n", file_size: 13, start_pos: 0, is_compressed: false },
      });
      expect(result).toEqual({
        engine: "rust",
        ok: true,
        length: 13,
        sha256: "b74564948ed5c3bb209e93f59688607770128e24bcd5564fcf1a2d4abcf7928f",
      });
    } finally {
      rmSync(folder, { recursive: true, force: true });
    }
  });

  it.skipIf(!getNativeBinding())("consumes plans on launch and supports idempotent discard", async () => {
    const root = mkdtempSync(path.join(tmpdir(), "whmm-np-handles-"));
    const handles = new Set<string>();
    try {
      const targetPath = path.join(root, "Warhammer3.exe");
      writeFileSync(targetPath, FAKE_TARGET);
      const missingPack = path.join(root, "missing.pack");
      await expect(
        prepareNativePatches({
          runId: "test-prepare",
          targetPath,
          packs: [{ path: missingPack, priority: 0 }],
          effective: [],
        }),
      ).resolves.toMatchObject({
        planHandle: null,
        error: { kind: "pack", message: `Final WH3 pack is missing: ${missingPack}` },
        userMessage: `The game wasn't started because a pack couldn't be read. Final WH3 pack is missing: ${missingPack}`,
      });
      for (const policy of ["abort", "warn"]) {
        const { built } = await buildPackFolder(
          [{ ...pk(policy, [mf(policy, ok(`parity.${policy}`, { on_failure: policy }))]), priority: 0 }],
          { root, variants: [] },
        );
        const pack = built.get(policy)!;
        const request = { runId: "test-prepare", targetPath, packs: [{ path: pack.path, priority: 0 }], effective: [] };
        const prepared = await prepareNativePatches(request);
        expect(prepared.error).toBeUndefined();
        expect(prepared.packages).toMatchObject([{ id: `parity.${policy}`, version: "1.0.0" }]);
        const planHandle = prepared.planHandle!;
        expect(planHandle).toEqual(expect.any(String));
        handles.add(planHandle);
        const packaged = path.join(root, `packaged-${policy}`);
        const development = path.join(root, `missing-development-${policy}.exe`);
        // A directory is enough to test packaged precedence. Neither candidate can be started.
        if (policy === "warn") mkdirSync(packaged);
        const launch = {
          planHandle,
          appDataPath: root,
          platform: process.platform,
          steamId: "0",
          gameArguments: [],
          gameWorkingDirectory: root,
          helperResourcePath: packaged,
          helperDevelopmentPath: development,
        };
        const notices: NativePatchesSkipped[] = [];
        const result = await launchNativePatches(launch, { onSkipped: (notice) => notices.push(notice) });
        expect(result.kind).toBe(policy === "abort" ? "failed" : "unpatched");
        if (policy === "abort") {
          expect(result.cancellationAcknowledged).toBe(true);
          expect(result.message).toContain(development);
          expect(result.userMessage).toBe(nativePatchUserMessage(result.packages.map(noticeIdentity), "stopped"));
          expect(notices).toEqual([]);
        } else {
          expect(notices).toHaveLength(1);
          const notice = notices[0];
          expect(notice.packageId).toBe("parity.warn");
          expect(notice.message).toContain(packaged);
          expect(notice.logMessage).toBe(
            `Native patch '${notice.packageId}' from '${notice.sourceModName || notice.sourcePackPath || "unknown mod"}' was skipped: ${notice.message}`,
          );
          expect(notice.userMessage).toBe(nativePatchUserMessage([noticeIdentity(notice)], "skipped"));
        }
        await expect(launchNativePatches(launch)).rejects.toThrow("Unknown or already used native patch plan handle");
        const discarded = (await prepareNativePatches(request)).planHandle!;
        handles.add(discarded);
        await expect(discardNativePatchHandle(discarded)).resolves.toEqual({ discarded: true });
        await expect(discardNativePatchHandle(discarded)).resolves.toEqual({ discarded: false });
      }
    } finally {
      await Promise.all([...handles].map(discardNativePatchHandle));
      rmSync(root, { recursive: true, force: true });
    }
  });

  it.skipIf(!getNativeBinding())(
    "prepares the same package from a terminal contribution handle and inline bytes",
    async () => {
      const root = mkdtempSync(path.join(tmpdir(), "whmm-np-flow-handle-"));
      let contributionsHandle: string | null | undefined;
      let planHandle: string | null | undefined;
      try {
        const templatePath = "whmm_patch_templates/base.wh3patchtemplate.json";
        const nodes = [
          node("schema", "customschema", {
            schemaColumns: [
              { name: "flag", type: "StringU8" },
              { name: "unit_set", type: "StringU8" },
            ],
          }),
          node("rows", "customrowsinput", { tableName: "rows", customRows: [{ flag: "a", unit_set: "b" }] }),
          node("patch", "nativepatch", { templatePath, scalarValues: {}, tableBindings: ["mappings"] }),
        ];
        const connections = [
          edge("schema", "rows", "output", "input"),
          edge("rows", "patch", "output", "input-table:mappings"),
        ];
        const { built } = await buildPackFolder(
          [
            {
              ...pk("flow", [
                e(templatePath, encode(template())),
                e("whmmflows\\patch", encode({ version: "1.0.0", nodes, connections, options: [] })),
              ]),
              priority: 0,
            },
          ],
          { root, variants: [] },
        );
        const pack = built.get("flow")!;
        const mods = [{ name: pack.spec.fileName, path: pack.path }];
        const commands = createMainCommands();
        const request = {
          environment: {
            context: "launch" as const,
            gamePath: root,
            dataFolder: root,
            modsFolder: root,
            appData: {
              currentGame: "wh3",
              enabledMods: mods,
              allMods: mods,
              allVanillaPackNames: [],
              moddersPrefix: "",
            },
            nativePatchPacks: mods,
            runs: [],
          },
          mods,
          launch: {},
          testFailures: {},
        };
        const inline = await commands.flowsRunLaunch(request);
        const contributions = inline.nativePatchContributions as Array<{
          sourcePackPath: string;
          sourceModName: string;
          fileName: string;
          bytes: number[];
        }>;
        expect(contributions).toHaveLength(1);
        expect(inline.nativePatchContributionsHandle).toBeUndefined();
        const stored = await commands.flowsRunLaunch({ ...request, nativePatchContributionsAsHandle: true });
        contributionsHandle = stored.nativePatchContributionsHandle;
        expect(contributionsHandle).toEqual(expect.any(String));
        expect(stored.nativePatchContributions).toEqual([]);
        expect(stored.nativePatchContributionMetadata).toEqual(
          contributions.map(({ bytes, ...metadata }) => ({ ...metadata, byteLength: bytes.length })),
        );
        const targetPath = path.join(root, "Warhammer3.exe");
        writeFileSync(targetPath, FAKE_TARGET);
        const finalPath = path.join(root, "staged.pack");
        copyFileSync(pack.path, finalPath);
        const planner = {
          runId: "test-flow",
          targetPath,
          packs: [{ path: finalPath, priority: 0, sourcePaths: [pack.path], displayName: "Staged mod" }],
          effective: [],
        };
        const diagnostic = await commands.nativePatchesInspectPlan({
          ...planner,
          runtimeContributions: contributions.map(({ bytes, ...metadata }) => ({
            ...metadata,
            bytesBase64: Buffer.from(bytes).toString("base64"),
          })),
        });
        const prepared = await prepareNativePatches({ ...planner, contributionsHandle });
        planHandle = prepared.planHandle;
        expect(prepared.error).toBeUndefined();
        expect(prepared.packages).toMatchObject([{ sourcePackPath: finalPath }]);
        expect(prepared.packages).toEqual(
          diagnostic.plan?.packages.map(({ manifestJson, sourcePackPath, manifestPath }) => {
            const { id, version } = JSON.parse(manifestJson).package;
            return { id, version, sourcePackPath, manifestPath };
          }),
        );
        await expect(discardNativePatchHandle(contributionsHandle!)).resolves.toEqual({ discarded: false });
      } finally {
        if (contributionsHandle) await discardNativePatchHandle(contributionsHandle);
        if (planHandle) await discardNativePatchHandle(planHandle);
        rmSync(root, { recursive: true, force: true });
      }
    },
  );
});
