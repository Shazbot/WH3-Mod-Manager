import { steamCollectionId } from "../src/utility/steamCollectionId";
import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";

import { API_MEMBER_KINDS } from "../src/platform/apiMembers";
import {
  createTauriApi,
  placeholderIpcEvent,
  unavailableMessage,
  WINDOW_CHANNEL_MEMBERS,
  type TauriAppCommands,
} from "../src/platform/tauriApi";
import type { VisualCheckReport_Serialize } from "../src/platform/tauriBindings";
import { runSmoke } from "../src/platform/tauriSmoke";
import { sortByNameAndLoadOrder } from "../src/modSortingHelpers";
import { serializeModNames, serializeSharedModList } from "../src/sharedModList";

const makeApi = (extra?: Parameters<typeof createTauriApi>[1]) => {
  const unavailable: string[] = [];
  const warn = vi.fn();
  const subscribe = vi.fn(() => () => {});
  const api = createTauriApi(
    { subscribeBackendEvents: subscribe, onUnavailable: (name, kind) => unavailable.push(`${kind}:${name}`), warn },
    extra,
  );
  return { api: api as unknown as Record<string, (...args: unknown[]) => unknown>, unavailable, warn, subscribe };
};

const fakeCommands = (overrides: Partial<TauriAppCommands> = {}): TauriAppCommands =>
  new Proxy(overrides, {
    get: (target, property: string) => (target as Record<string, unknown>)[property] ?? vi.fn(async () => null),
  }) as TauriAppCommands;

describe("tauri handshake members (listen barrier)", () => {
  /** A fake `listen`: each registration completes only when the test releases it, like Tauri's asynchronous `listen`. */
  const makeHandshake = () => {
    const order: string[] = [];
    const releases: (() => void)[] = [];
    const pending = new Set<Promise<void>>();
    const callbacks = new Map<string, (payload: unknown) => void>();
    const listenChannel = (channel: string, callback: (payload: unknown) => void) => {
      order.push(`listen:${channel}`);
      const registration = new Promise<void>((resolve) => releases.push(resolve)).then(() => {
        callbacks.set(channel, callback);
        order.push(`registered:${channel}`);
      });
      pending.add(registration);
      void registration.finally(() => pending.delete(registration));
      return () => {};
    };
    const listenersReady = async () => {
      while (pending.size > 0) await Promise.allSettled([...pending]);
    };
    const appSendApiExists = vi.fn(async () => {
      order.push("invoke:appSendApiExists");
      return null;
    });
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel,
      listenersReady,
      commands: fakeCommands({ appSendApiExists }),
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    return { api, order, releases, callbacks, appSendApiExists };
  };

  it("does not send sendApiExists before every listen registration finished, even one made while waiting", async () => {
    const { api, order, releases, callbacks, appSendApiExists } = makeHandshake();
    const onIsDev = vi.fn();
    api.setIsDev(onIsDev);
    api.setStartArgs(vi.fn());
    api.sendApiExists();
    await Promise.resolve();
    expect(appSendApiExists).not.toHaveBeenCalled();
    releases[0]();
    await new Promise((resolve) => setTimeout(resolve, 5));
    expect(appSendApiExists, "one registration is still pending").not.toHaveBeenCalled();
    // A registration made while the barrier waits is waited for as well.
    api.setIsAdmin(vi.fn());
    releases[1]();
    await new Promise((resolve) => setTimeout(resolve, 5));
    expect(appSendApiExists).not.toHaveBeenCalled();
    releases[2]();
    await vi.waitFor(() => expect(appSendApiExists).toHaveBeenCalledTimes(1));
    const invokeAt = order.indexOf("invoke:appSendApiExists");
    for (const channel of ["setIsDev", "setStartArgs", "setIsAdmin"]) {
      expect(order.indexOf(`registered:${channel}`), channel).toBeGreaterThan(-1);
      expect(order.indexOf(`registered:${channel}`), channel).toBeLessThan(invokeAt);
    }
    // Events then reach the callback with the Electron-shaped (event, payload) arguments.
    callbacks.get("setIsDev")?.(false);
    expect(onIsDev).toHaveBeenCalledWith(placeholderIpcEvent, false);
  });

  it("sends at once when nothing is pending, and a failing send is reported, not thrown", async () => {
    const onError = vi.fn();
    const appSendApiExists = vi.fn(async () => {
      throw new Error("denied");
    });
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel: () => () => {},
      listenersReady: async () => {},
      commands: fakeCommands({ appSendApiExists }),
      onError,
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    api.sendApiExists();
    await vi.waitFor(() => expect(onError).toHaveBeenCalledWith(expect.stringContaining("denied")));
  });

  it("implements the event members as listeners on the channel the renderer expects", () => {
    const { api } = makeHandshake();
    for (const name of Object.keys(WINDOW_CHANNEL_MEMBERS)) expect(() => api[name](vi.fn())).not.toThrow();
    expect(WINDOW_CHANNEL_MEMBERS).toMatchObject({
      addMod: "addMod",
      removeMod: "removeMod",
      setPackHeaderData: "setPackHeaderData",
      setModLoadOrderRules: "setModLoadOrderRules",
      setDataModLastChangedLocal: "setDataModLastChangedLocal",
      modsPopulated: "modsPopulated",
      setPacksDataRead: "setPacksDataRead",
      setOverwrittenDataPackedFiles: "setOverwrittenDataPackedFiles",
      setOutdatedPackFiles: "setOutdatedPackFiles",
      setCustomizableMods: "setCustomizableMods",
      setCurrentlyReadingMod: "setCurrentlyReadingMod",
      setLastModThatWasRead: "setLastModThatWasRead",
    });
  });
});

describe("Tauri DB Clone adapter", () => {
  it("routes execute through the Rust engine and forwards request scoped progress/direct output", async () => {
    let emit: ((name: string, payload: string) => void) | undefined;
    const progress = vi.fn();
    const execute = vi.fn(async (_args: string, requestId: string | null) => {
      emit?.("db_clone_progress", JSON.stringify({ requestId, stage: "cloning", current: 1, total: 1 }));
      return JSON.stringify({ status: "done", message: "Saved", outputPackPath: "out.pack" });
    });
    const api = createTauriApi({
      subscribeBackendEvents: (callback) => {
        emit = callback;
        return () => {};
      },
      commands: fakeCommands({ appDbCloneExecute: execute }),
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    api.setDBDuplicationProgress(progress);
    const result = await api.executeDBDuplication(
      "input.pack",
      ["units unit : u"],
      {
        "units unit : u": {
          name: "units unit : u",
          tableName: "units_tables",
          columnName: "unit",
          value: "u",
          children: [],
        },
      },
      {},
      {},
      { name: "root", tableName: "units_tables", columnName: "unit", value: "u", children: [] },
      { isAppendSave: false, savePackedFileName: "clone.pack", savePackFileName: "clone.pack", destination: "pack" },
    );
    expect(execute).toHaveBeenCalledOnce();
    expect(JSON.parse(execute.mock.calls[0][0]).destination).toBe("pack");
    expect(progress.mock.calls.map(([event, item]) => [event, item.stage])).toEqual([
      [placeholderIpcEvent, "cloning"],
      [placeholderIpcEvent, "done"],
    ]);
    expect(result).toEqual({ ok: true, outputPackPath: "out.pack" });
  });

  it("rebuilds in-memory clone bytes without a Node Buffer global", async () => {
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({
        appDbCloneExecute: async () =>
          JSON.stringify({
            status: "done",
            generatedFiles: [
              {
                kind: "db",
                name: "db\\example_tables\\clone",
                fileSize: 2,
                version: 1,
                tableSchema: '{"version":1,"fields":[]}',
                cells: [{ name: "key", value: "a", bytesBase64: "AP8=" }],
              },
            ],
          }),
      }),
    });
    const result = await api.executeDBDuplication(
      "input.pack",
      [],
      {},
      {},
      {},
      { name: "root", tableName: "example_tables", columnName: "key", value: "a", children: [] },
      { isAppendSave: false, savePackedFileName: "clone", savePackFileName: "clone.pack", destination: "memory" },
    );
    expect(result.generatedPackedFiles?.[0]?.schemaFields?.[0]?.fields[0]?.val).toEqual(new Uint8Array([0, 255]));
  });
});

describe("Tauri adapter cases kept from the Electron handler suites", () => {
  const adapter = (commands: TauriAppCommands, onError?: (message: string) => void) =>
    createTauriApi({ subscribeBackendEvents: () => () => {}, commands, onError }) as unknown as Record<
      string,
      (...args: unknown[]) => unknown
    >;
  const node = { name: "root", tableName: "example_tables", columnName: "key", value: "a", children: [] };
  const saveOptions = {
    isAppendSave: false,
    savePackedFileName: "clone",
    savePackFileName: "clone.pack",
    destination: "pack",
  };

  it("ends a DB clone with at most one terminal update and describes a failed write", async () => {
    const run = async (execute: () => Promise<string>) => {
      const progress = vi.fn();
      const api = adapter(fakeCommands({ appDbCloneExecute: execute }));
      api.setDBDuplicationProgress(progress);
      const result = await api.executeDBDuplication("input.pack", [], {}, {}, {}, node, saveOptions);
      return { result, progress: progress.mock.calls.map(([, item]) => item) };
    };
    const collision = "Key collision: names_tables.key already contains 'taken'";
    await expect(
      run(async () => JSON.stringify({ status: "error", message: collision, error: collision })),
    ).resolves.toEqual({
      result: { ok: false, error: collision },
      progress: [{ stage: "error", message: collision }],
    });
    await expect(
      run(async () => JSON.stringify({ status: "error", error: "Could not read selected pack: x" })),
    ).resolves.toEqual({
      result: { ok: false, error: "Could not read selected pack: x" },
      progress: [],
    });
    await expect(run(async () => Promise.reject(new Error("blocked")))).resolves.toEqual({
      result: { ok: false, error: "DB duplication failed: blocked" },
      progress: [{ stage: "error", message: "blocked" }],
    });
  });

  it("reports a missing visual check report and failures of opening it", async () => {
    let state: unknown = { state: "idle" };
    const appOpenPath = vi.fn(async () => null);
    const api = adapter(
      fakeCommands({ appVisualCheckState: (async () => ({ state })) as never, appOpenPath: appOpenPath as never }),
    );
    const missing = { success: false, error: "The report file no longer exists." };
    await expect(api.openVisualAssetCheckReport()).resolves.toEqual(missing);
    await expect(api.showVisualAssetCheckReportInFolder()).resolves.toEqual(missing);
    expect(appOpenPath).not.toHaveBeenCalled();

    state = { state: "done", report: { reportPath: "C:\\reports\\check.txt" } };
    await expect(api.openVisualAssetCheckReport()).resolves.toEqual({ success: true });
    await expect(api.showVisualAssetCheckReportInFolder()).resolves.toEqual({ success: true });
    expect(appOpenPath.mock.calls).toEqual([
      ["C:\\reports\\check.txt", false],
      ["C:\\reports\\check.txt", true],
    ]);
    appOpenPath.mockRejectedValue("no handler");
    await expect(api.openVisualAssetCheckReport()).resolves.toEqual({ success: false, error: "no handler" });
  });

  it("opens the files a node graph saved and keeps the result when opening fails", async () => {
    const order = {
      enabledMods: [],
      loadOrderRules: [],
      modLoadOrderRules: [],
      disabledModLoadOrderRules: [],
      loadOrderRuleDisabledPacks: [],
      presentPackNames: [],
    };
    const answer = {
      result: { success: true },
      opens: [
        { path: "viewer.pack", inViewer: true, inWindows: false },
        { path: "windows.pack", inViewer: false, inWindows: true },
      ],
    };
    const appRequestOpenViewer = vi.fn(async () => Promise.reject("viewer gone"));
    const appOpenPath = vi.fn(async () => Promise.reject("shell failed"));
    const onError = vi.fn();
    const api = adapter(
      fakeCommands({
        appManualFlowPack: (async () => order) as never,
        appExecuteManualFlow: (async () => answer) as never,
        appRequestOpenViewer: appRequestOpenViewer as never,
        appOpenPath: appOpenPath as never,
      }),
      onError,
    );
    await expect(api.executeNodeGraph({ nodes: [], connections: [] })).resolves.toEqual({ success: true });
    expect(appRequestOpenViewer).toHaveBeenCalledWith("viewer.pack", "shared");
    expect(appOpenPath).toHaveBeenCalledWith("windows.pack", false);
    expect(onError.mock.calls).toEqual([["viewer gone"], ["shell failed"]]);
  });

  it("opens a pack in the shared viewer window unless told otherwise", () => {
    const appRequestOpenViewer = vi.fn(async () => null);
    const api = adapter(fakeCommands({ appRequestOpenViewer }));
    api.requestOpenModInViewer("a.pack");
    api.requestOpenModInViewer("b.pack", "new");
    api.requestOpenModInViewer("c.pack", "current");
    expect(appRequestOpenViewer.mock.calls).toEqual([
      ["a.pack", "shared"],
      ["b.pack", "new"],
      ["c.pack", "current"],
    ]);
  });

  it("takes a collection id only from a Steam collection address", () => {
    const page = "steamcommunity.com/sharedfiles/filedetails";
    expect(steamCollectionId(` https://${page}/?id=123 `)).toBe("123");
    expect(steamCollectionId(`http://${page}?id=45`)).toBe("45");
    for (const bad of [
      "not a url",
      `ftp://${page}/?id=1`,
      `file://${page}/?id=1`,
      "https://example.com/sharedfiles/filedetails/?id=1",
      "https://steamcommunity.com.example.com/sharedfiles/filedetails/?id=1",
      `https://user@${page}/?id=1`,
      `https://user:pass@${page}/?id=1`,
      "https://steamcommunity.com:8443/sharedfiles/filedetails/?id=1",
      "https://steamcommunity.com/workshop/filedetails/?id=1",
    ])
      expect(() => steamCollectionId(bad), bad).toThrow("Invalid Steam collection URL");
    for (const bad of [
      `https://${page}/`,
      `https://${page}/?id=1&id=2`,
      `https://${page}/?id=1a`,
      `https://${page}/?id=-1`,
    ])
      expect(() => steamCollectionId(bad), bad).toThrow("Invalid Steam collection id");
  });
});

describe("Tauri compression adapter", () => {
  it("passes analysis and write inputs through Rust and reports scoped progress", async () => {
    const backendListeners: Array<(name: string, payload: string) => void> = [];
    const appCompressionAnalysis = vi.fn(async (argsJson: string) => {
      const { requestId } = JSON.parse(argsJson) as { requestId: string };
      const event = JSON.stringify({
        requestId,
        phase: "complete",
        packIndex: 1,
        packCount: 1,
        testedCount: 1,
        skippedCount: 0,
        errorCount: 0,
        acceptedCount: 1,
      });
      for (const listener of backendListeners) listener("pack_compression_progress", event);
      return JSON.stringify({
        accepted: true,
        result: {
          status: "completed",
          packs: [],
          overall: {
            currentSize: 0,
            projectedSize: 0,
            bytesSaved: 0,
            wholePackPercentSaved: 0,
            projectedSizeIncludingRigidModelV2: 0,
            wholePackPercentSavedIncludingRigidModelV2: 0,
            packCount: 1,
            analyzedPackCount: 1,
            testedCount: 1,
            skippedCount: 0,
            errorCount: 0,
            acceptedCount: 1,
            sampledRejectedCount: 0,
            existing: {
              NONE: { count: 0, storedBytes: 0 },
              LZ4: { count: 0, storedBytes: 0 },
              ZSTD: { count: 0, storedBytes: 0 },
              UNKNOWN: { count: 0, storedBytes: 0 },
            },
            existingCounts: { NONE: 0, LZ4: 0, ZSTD: 0, UNKNOWN: 0 },
            existingStoredBytes: { NONE: 0, LZ4: 0, ZSTD: 0, UNKNOWN: 0 },
          },
        },
      });
    });
    const appCompressPack = vi.fn(async (_argsJson: string) =>
      JSON.stringify({ success: true, packPath: "/mods/a.pack", backupPath: "/game/whmm_backups/a.pack" }),
    );
    const api = createTauriApi({
      subscribeBackendEvents: (callback) => {
        backendListeners.push(callback);
        return () => {};
      },
      commands: fakeCommands({ appCompressionAnalysis, appCompressPack }),
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    const progress = vi.fn();
    api.onCompressionAnalysisProgress(progress);
    const analysis = (await api.startCompressionAnalysis({
      packPaths: ["/mods/a.pack", "/mods/a.pack", "/game/data/data.pack"],
    })) as { accepted: boolean; result: { status: string } };
    expect(analysis.accepted).toBe(true);
    expect(analysis.result.status).toBe("completed");
    expect(JSON.parse(appCompressionAnalysis.mock.calls[0][0]).packPaths).toEqual([
      "/mods/a.pack",
      "/mods/a.pack",
      "/game/data/data.pack",
    ]);
    expect(progress.mock.calls).toHaveLength(1);
    const compressed = (await api.compressPack({ packPath: "/mods/a.pack", includeRigidModelV2: true })) as {
      success: boolean;
    };
    expect(compressed.success).toBe(true);
    expect(JSON.parse(appCompressPack.mock.calls[0][0])).toMatchObject({
      packPath: "/mods/a.pack",
      includeRigidModelV2: true,
      copyToDataFolder: false,
    });
  });
});

describe("tauri config and game members", () => {
  const make = (overrides: Partial<TauriAppCommands> = {}) => {
    const channels: string[] = [];
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel: (channel) => {
        channels.push(channel);
        return () => {};
      },
      listenersReady: async () => {},
      commands: fakeCommands(overrides),
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    return { api, channels };
  };

  it("keeps the order of the two start-up sends", async () => {
    const order: string[] = [];
    const { api } = make({
      appSendApiExists: async () => {
        await new Promise((resolve) => setTimeout(resolve, 15));
        order.push("sendApiExists");
      },
      appReadConfig: async () => {
        order.push("readAppConfig");
      },
    });
    api.sendApiExists();
    api.readAppConfig();
    await vi.waitFor(() => expect(order).toEqual(["sendApiExists", "readAppConfig"]));
  });

  it("routes shell actions with the correct path operation", async () => {
    const appOpenPath = vi.fn(async () => undefined);
    const appCopyText = vi.fn(async () => undefined);
    const { api } = make({ appOpenPath, appCopyText });
    api.openFolderInExplorer("pack");
    api.openDirectoryInExplorer("folder");
    api.openPack("pack");
    api.putPathInClipboard("pack");
    expect(api.getPathForFile({})).toBe("");
    expect(appOpenPath.mock.calls).toEqual([
      ["pack", true],
      ["folder", false],
      ["pack", false],
    ]);
    expect(appCopyText).toHaveBeenCalledWith("pack");
  });

  it("routes readMods and customizable discovery through the shared Rust commands", async () => {
    const appReadMods = vi.fn(async () => []);
    const appGetCustomizableMods = vi.fn(async () => null);
    const { api } = make({ appReadMods, appGetCustomizableMods });
    const mods = [{ path: "C:\\mods\\one.pack", name: "One", lastChanged: 1, lastChangedLocal: 2 }];
    api.readMods(mods, true, true);
    api.getCustomizableMods([mods[0].path], ["units_tables"]);
    await vi.waitFor(() => {
      expect(appReadMods).toHaveBeenCalledWith(mods, true, true);
      expect(appGetCustomizableMods).toHaveBeenCalledWith([mods[0].path], ["units_tables"]);
    });
  });

  it("sends the settings of a save with the mod lists, as JSON text in the renderer's key order", async () => {
    const appSaveConfig = vi.fn(async () => null);
    const { api } = make({ appSaveConfig });
    api.saveConfig({
      currentGame: "wh3",
      config: { zeta: 1, alpha: 2 },
      mods: { allMods: [{ name: "a" }], currentPresetMods: [] },
    });
    expect(appSaveConfig).toHaveBeenCalledWith(
      '{"currentGame":"wh3","config":{"zeta":1,"alpha":2},"mods":{"allMods":[{"name":"a"}],"currentPresetMods":[]}}',
    );
  });

  it("maps the members that differ from their channel and passes undefined games as null", async () => {
    const appSelectContentFolder = vi.fn(async () => null);
    const { api, channels } = make({ appSelectContentFolder });
    api.onSkillsViewOptions(vi.fn());
    api.onViewerTableOptions(vi.fn());
    expect(channels).toEqual(["setSkillsViewOptions", "setViewerTableOptions"]);
    api.selectContentFolder(undefined);
    api.selectContentFolder("wh2");
    expect(appSelectContentFolder.mock.calls).toEqual([[null], ["wh2"]]);
  });

  it("sends the DB viewer table options as JSON", async () => {
    const appSetViewerTableOptions = vi.fn(async () => null);
    const { api } = make({ appSetViewerTableOptions });
    const options = {
      isViewerKeyColumnFirst: true,
      isViewerKeyColumnPinned: false,
      isViewerShowingNames: true,
      viewerTableTextSize: 16,
    };

    api.setViewerTableOptions(options);

    await vi.waitFor(() => expect(appSetViewerTableOptions).toHaveBeenCalledWith(JSON.stringify(options)));
  });

  it("calls the saves commands and listens on the saves channels", async () => {
    const appRequestSaves = vi.fn(async () => null);
    const appGetPacksInSave = vi.fn(async () => null);
    const appGetListOfPacksInSave = vi.fn(async () => ["a.pack"]);
    const { api, channels } = make({ appRequestSaves, appGetPacksInSave, appGetListOfPacksInSave });
    api.requestSaves();
    api.getPacksInSave("one.save");
    await expect(api.getListOfPacksInSave("one.save")).resolves.toEqual(["a.pack"]);
    expect(appRequestSaves).toHaveBeenCalledTimes(1);
    expect(appGetPacksInSave).toHaveBeenCalledWith("one.save");
    expect(appGetListOfPacksInSave).toHaveBeenCalledWith("one.save");
    api.savesPopulated(vi.fn());
    api.packsInSave(vi.fn());
    expect(channels).toEqual(["savesPopulated", "packsInSave"]);
  });

  it("parses the JSON answers of the invoke members", async () => {
    const { api } = make({
      appCustomModFolderStatuses: async () => JSON.stringify({ "C:\\a": true }),
      appUpdateCustomModSources: async () => '{"success":true,"folderPaths":{}}',
      appGetDataFolder: async () => null,
    });
    await expect(api.getCustomModFolderStatuses(["C:\\a"])).resolves.toEqual({ "C:\\a": true });
    await expect(api.updateCustomModSources({ game: "wh3" })).resolves.toEqual({ success: true, folderPaths: {} });
    await expect(api.getDataFolder()).resolves.toBeUndefined();
  });

  it("forwards viewer file lists to the shared app command", async () => {
    const appViewerPackFiles = vi.fn(async () => ["script\\example.lua"]);
    const { api } = make({ appViewerPackFiles });

    await expect(api.getPackFilesList("example.pack")).resolves.toEqual(["script\\example.lua"]);
    expect(appViewerPackFiles).toHaveBeenCalledWith("example.pack");
  });

  it("uses parsed JSON bodies for viewer schema, catalog and text exports", async () => {
    const versions = { units_tables: [] };
    const catalog = { success: true, packs: [] };
    const written = { success: true, writtenFiles: ["output/file.txt"] };
    const { api } = make({
      appGetSchemaDbVersions: async () => versions,
      appViewerPackCatalog: async () => catalog,
      appWriteTextFiles: async () => written,
    });

    await expect(api.getDBNameToDBVersions()).resolves.toEqual(versions);
    await expect(api.getViewerPackCatalog()).resolves.toEqual(catalog);
    await expect(
      api.writeTextFilesToDirectory("output", [{ relativePath: "file.txt", content: "test" }]),
    ).resolves.toEqual(written);
  });
});

describe("tauri dialog, clipboard and shell members (T2a)", () => {
  const make = (overrides: Partial<TauriAppCommands> = {}) =>
    createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands(overrides),
    }) as unknown as Record<string, (...args: unknown[]) => Promise<unknown> & unknown>;

  it("maps the dialog answers to the Electron shapes (null is undefined, lists stay lists)", async () => {
    const appSelectDirectory = vi.fn(async (defaultPath: string | null) => defaultPath);
    const api = make({
      appSelectDirectory,
      appSelectImportFiles: async () => ["C:\\a.pack", "C:\\b.pack"],
      appSelectImportFolders: async () => [],
      appSelectFlowPackFile: async () => null,
      appSelectFlowPackSavePath: vi.fn(async (name: string | null) => name),
    });
    await expect(api.selectDirectory()).resolves.toBeUndefined();
    await expect(api.selectDirectory("C:\\start")).resolves.toBe("C:\\start");
    expect(appSelectDirectory.mock.calls).toEqual([[null], ["C:\\start"]]);
    await expect(api.selectImportFiles()).resolves.toEqual(["C:\\a.pack", "C:\\b.pack"]);
    await expect(api.selectImportFolders()).resolves.toEqual([]);
    await expect(api.selectFlowPackFile()).resolves.toBeUndefined();
    await expect(api.selectFlowPackSavePath()).resolves.toBeUndefined();
    await expect(api.selectFlowPackSavePath("mine.pack")).resolves.toBe("mine.pack");
  });

  it("passes the report, the diagnostic target and the comparison through unchanged", async () => {
    const appExportCompatReport = vi.fn(async () => ({ success: false, canceled: true }));
    const appOpenDiagnosticPath = vi.fn(async () => ({ success: true, path: "C:\\logs\\main.log" }));
    const appCompareFiles = vi.fn(async () => ({ success: true, identical: false }));
    const appOpenInSteam = vi.fn(async () => null);
    const api = make({ appExportCompatReport, appOpenDiagnosticPath, appCompareFiles, appOpenInSteam });
    await expect(api.exportCompatReport("{}", "compat-report.json")).resolves.toEqual({
      success: false,
      canceled: true,
    });
    expect(appExportCompatReport).toHaveBeenCalledWith("{}", "compat-report.json");
    await expect(api.openDiagnosticPath("appLogFile", true)).resolves.toEqual({
      success: true,
      path: "C:\\logs\\main.log",
    });
    expect(appOpenDiagnosticPath).toHaveBeenCalledWith("appLogFile", true);
    await expect(api.compareModsByteForByte("a.pack", "b.pack")).resolves.toEqual({ success: true, identical: false });
    expect(appCompareFiles).toHaveBeenCalledWith("a.pack", "b.pack");
    api.openInSteam("https://steamcommunity.com/workshop/filedetails/?id=1");
    expect(appOpenInSteam).toHaveBeenCalledWith("https://steamcommunity.com/workshop/filedetails/?id=1");
  });

  it("copies the shared mod list and the mod names as the Electron handlers do", () => {
    const mod = (overrides: Partial<Mod>) =>
      ({ name: "a.pack", humanName: "", isEnabled: true, workshopId: "", loadOrder: undefined, ...overrides }) as Mod;
    const mods = [
      mod({ name: "z.pack", humanName: "Zeta", workshopId: "300", loadOrder: 2 }),
      mod({ name: "Local Mod.pack", humanName: "Local", loadOrder: 1 }),
      mod({ name: "off.pack", humanName: "Off", isEnabled: false }),
      mod({ name: "noname.pack", humanName: "" }),
      mod({ name: "b.pack", humanName: "Alpha", workshopId: "100" }),
    ];
    const written: string[] = [];
    const api = make({ appCopyText: async (text: string) => void written.push(text) });
    api.exportModsToClipboard(mods, mods);
    api.exportModNamesToClipboard(mods);
    // The Electron handlers wrote exactly these two texts (`serializeSharedModList`, and the enabled human names sorted).
    expect(written).toEqual([serializeSharedModList(mods, mods), serializeModNames(mods)]);
    const namesByTheOldHandler = sortByNameAndLoadOrder(mods)
      .filter((m) => m.isEnabled)
      .filter((m) => m.humanName != "")
      .map((m) => m.humanName)
      .join("\n");
    expect(written[1]).toBe(namesByTheOldHandler);
    expect(written[1].split("\n")).not.toContain("Off");
    expect(written[0]).toContain("local:Local%20Mod.pack;1");
  });
});

describe("tauri members that answer as the Electron handlers do", () => {
  const make = (overrides: Partial<TauriAppCommands> = {}) =>
    createTauriApi({ subscribeBackendEvents: () => () => {}, commands: fakeCommands(overrides) }) as unknown as Record<
      string,
      (...args: unknown[]) => Promise<unknown>
    >;
  const stagingOf = (deleted: string[] = [], names: string[] = []) => ({
    upserts: names.map((name) => ({ name, size: 1, revision: 1 })),
    deleted,
  });

  it("hands the staging, cache and report answers of Rust over unchanged", async () => {
    const info = { success: true, size: 5, hasContents: true };
    const refused = { success: false, code: "GAME_RUNNING", error: "running" };
    const missing = { success: false, error: "gone" };
    const api = make({
      appGetWorkshopStagingInfo: vi.fn(async () => info),
      appClearWorkshopStaging: vi.fn(async () => refused),
      appOpenWorkshopOptimizerReport: vi.fn(async () => missing),
    });
    await expect(api.getWorkshopModStagingInfo()).resolves.toEqual(info);
    await expect(api.clearWorkshopModStaging()).resolves.toEqual(refused);
    await expect(api.openWorkshopOptimizerReport("a.pack")).resolves.toEqual(missing);
  });

  it("reports the stored names of deleted files", async () => {
    const appViewerPackStage = vi.fn(async () => stagingOf());
    const api = make({
      appViewerPackFiles: vi.fn(async () => ["Script\\A.lua"]),
      appViewerPackStaging: vi.fn(async () => stagingOf([], ["text\\New.txt"])),
      appViewerPackStage,
    });
    await expect(
      api.deletePackedFiles("p.pack", ["script/a.lua", "SCRIPT\\a.lua", "text\\new.txt", "none.txt"]),
    ).resolves.toEqual({ success: true, removedPaths: ["Script\\A.lua", "text\\New.txt"] });
  });

  it("validates a rename with the paths in the message", async () => {
    const api = make({
      appViewerPackFiles: vi.fn(async () => ["a.txt", "b.txt"]),
      appViewerPackStaging: vi.fn(async () => stagingOf()),
    });
    await expect(api.renamePackedFilesInPack("p.pack", [])).resolves.toMatchObject({
      success: false,
      error: "A pack and at least one rename entry are required",
    });
    await expect(
      api.renamePackedFilesInPack("p.pack", [{ originalPath: "no.txt", newPath: "c.txt" }]),
    ).resolves.toEqual({
      success: false,
      error: 'Could not find "no.txt" in the pack',
    });
    await expect(api.renamePackedFilesInPack("p.pack", [{ originalPath: "a.txt", newPath: "b.txt" }])).resolves.toEqual(
      {
        success: false,
        error: "The destination already exists: b.txt",
      },
    );
  });

  it("asks for a table name only when the target has that table and may not be overwritten", async () => {
    const source = "db\\units_tables\\mine";
    const appViewerPackFiles = vi.fn(async () => ["db\\units_tables\\theirs"]);
    const api = make({
      appViewerPackFiles,
      appViewerPackStaging: vi.fn(async () => stagingOf()),
      appViewerReadFile: vi.fn(async () => ({ found: true, bytesBase64: "" })),
      appViewerPackStage: vi.fn(async () => stagingOf()),
    });
    await expect(api.copyPackedFileToPack("a.pack", source, "b.pack")).resolves.toMatchObject({
      success: false,
      tableNameRequired: true,
      tableName: "units_tables",
    });
    await expect(api.copyPackedFileToPack("a.pack", source, "b.pack", true)).resolves.toMatchObject({ success: true });
    appViewerPackFiles.mockResolvedValue([]);
    await expect(api.copyPackedFileToPack("a.pack", source, "b.pack")).resolves.toMatchObject({ success: true });
  });

  it("offers the visual check report under its own name and fails an import plan softly", async () => {
    const appExportCompatReport = vi.fn(async () => ({ success: true }));
    const api = make({
      appVisualCheckReportText: vi.fn(async () => "text"),
      appVisualCheckState: vi.fn(async () => ({
        state: {
          state: "done" as const,
          report: { reportPath: "C:\\r\\mod.visual.txt" } as VisualCheckReport_Serialize,
        },
      })),
      appExportCompatReport,
      appViewerPackStaging: vi.fn(async () => stagingOf()),
      appViewerImportPlan: vi.fn(async () => {
        throw "no pack";
      }),
    });
    await api.saveVisualAssetCheckReport();
    expect(appExportCompatReport).toHaveBeenCalledWith("text", "mod.visual.txt");
    await expect(api.planPackImportFromDisk("p.pack", [], "")).resolves.toEqual({
      items: [],
      errors: [{ diskPath: "", message: "no pack" }],
    });
  });
});

describe("Tauri Workshop members", () => {
  it("sends the subscription, download and repair requests to the native Workshop commands", async () => {
    const calls = {
      appWorkshopSubscribe: vi.fn(async () => null),
      appWorkshopUnsubscribe: vi.fn(async () => null),
      appWorkshopDownload: vi.fn(async () => null),
      appWorkshopForceResubscribe: vi.fn(async () => null),
      appWorkshopRepair: vi.fn(async () => null),
      appWorkshopCancelRepair: vi.fn(async () => null),
      appWorkshopPublish: vi.fn(async () => null),
      appCopyText: vi.fn(async () => null),
    };
    const api = createTauriApi({ subscribeBackendEvents: () => () => {}, commands: fakeCommands(calls) });
    const mod = (workshopId: string) => ({ workshopId, name: `${workshopId}.pack` }) as Mod;

    api.subscribeToMods(["1", "2"]);
    api.unsubscribeToMod(mod("3"));
    api.forceModDownload(mod("4"));
    api.forceDownloadMods(["5", "6"]);
    api.forceResubscribeMods([mod("7")]);
    api.repairOutdatedWorkshopMods([{ mod: mod("8"), remoteTimestampMs: 1234 }]);
    api.cancelWorkshopRepairAndResubscribeMods([mod("9")]);
    api.createSteamCollection([mod("10"), mod("11")]);
    const pack = { path: "a.pack", name: "a.pack", imgPath: "a.png", tags: ["mod"] } as Mod;
    api.uploadMod(pack);
    api.updateMod(pack, { workshopId: "12", tags: ["units"] } as Mod);
    await Promise.resolve();

    expect(calls.appWorkshopSubscribe).toHaveBeenCalledWith(["1", "2"]);
    expect(calls.appWorkshopUnsubscribe).toHaveBeenCalledWith("3", "3.pack");
    expect(calls.appWorkshopDownload).toHaveBeenNthCalledWith(1, ["4"], false);
    expect(calls.appWorkshopDownload).toHaveBeenNthCalledWith(2, ["5", "6"], true);
    expect(calls.appWorkshopForceResubscribe).toHaveBeenCalledWith(["7"]);
    expect(calls.appWorkshopRepair).toHaveBeenCalledWith([["8", 1234]]);
    expect(calls.appWorkshopCancelRepair).toHaveBeenCalledWith(["9"]);
    expect(calls.appCopyText).toHaveBeenCalledOnce();
    const sent = { path: "a.pack", name: "a.pack", imgPath: "a.png" };
    expect(calls.appWorkshopPublish).toHaveBeenNthCalledWith(1, { ...sent, tags: ["mod"], workshopId: null });
    expect(calls.appWorkshopPublish).toHaveBeenNthCalledWith(2, { ...sent, tags: ["units"], workshopId: "12" });
    const script = (calls.appCopyText.mock.calls[0] as unknown as [string])[0];
    expect(script).toContain('var workshopIds = ["10","11"]');
  });

  const collectionUrl = "https://steamcommunity.com/sharedfiles/filedetails/?id=1234567890123456789";

  it("uses the same collection URL validation and returns an empty title on failure", async () => {
    const appSteamCollectionLookup = vi.fn(async () => ({ title: "Test collection", modIds: [] }));
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({ appSteamCollectionLookup }),
    });

    await expect(api.getSteamCollectionName(collectionUrl)).resolves.toBe("Test collection");
    expect(appSteamCollectionLookup).toHaveBeenCalledWith("1234567890123456789", false);
    await expect(api.getSteamCollectionName("https://example.com/sharedfiles/filedetails/?id=123")).resolves.toBe("");
    await expect(api.getSteamCollectionName(`${collectionUrl}&id=456`)).resolves.toBe("");
    expect(appSteamCollectionLookup).toHaveBeenCalledTimes(1);
    appSteamCollectionLookup.mockRejectedValueOnce(new Error("Steam unavailable"));
    await expect(api.getSteamCollectionName(collectionUrl)).resolves.toBe("");
  });

  it("delivers the collection item IDs and all import options through the existing callback", async () => {
    const appSteamCollectionLookup = vi.fn(async () => ({ title: "Test collection", modIds: ["234", "345"] }));
    const listenChannel = vi.fn(() => () => {});
    const onError = vi.fn();
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({ appSteamCollectionLookup }),
      listenChannel,
      onError,
    });
    const response = vi.fn();
    api.importSteamCollectionResponse(response);
    api.importSteamCollection(collectionUrl, true, false, true, false, "Saved set", true);
    await Promise.resolve();

    expect(appSteamCollectionLookup).toHaveBeenCalledWith("1234567890123456789", true);
    expect(response).toHaveBeenCalledWith(placeholderIpcEvent, {
      name: "Test collection",
      modIds: ["234", "345"],
      isImmediateImport: true,
      doDisableOtherMods: false,
      isLoadOrdered: true,
      doCreatePreset: false,
      presetName: "Saved set",
      isPresetLoadOrdered: true,
    });

    const opts = [true, false, true, false, "Saved set", true] as const;
    appSteamCollectionLookup.mockResolvedValueOnce({ title: "", modIds: [] });
    api.importSteamCollection(collectionUrl, ...opts);
    await Promise.resolve();
    appSteamCollectionLookup.mockRejectedValueOnce(new Error("Invalid item ID"));
    api.importSteamCollection(collectionUrl, ...opts);
    await Promise.resolve();
    await Promise.resolve();
    expect(onError).toHaveBeenCalledWith(expect.stringContaining("Invalid item ID"));
    expect(response).toHaveBeenCalledTimes(1);
  });

  it("waits for window listeners before asking Rust for Workshop metadata", async () => {
    const channelCallbacks = new Map<string, (payload: unknown) => void>();
    const appFetchModData = vi.fn(async () => null);
    let ready!: () => void;
    const pending = new Promise<void>((resolve) => (ready = resolve));
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({ appFetchModData }),
      listenChannel: (channel, callback) => {
        channelCallbacks.set(channel, callback);
        return () => {};
      },
      listenersReady: () => pending,
    });
    const onModData = vi.fn();
    api.setModData(onModData);
    api.getAllModData(["234"]);
    await Promise.resolve();
    expect(appFetchModData).not.toHaveBeenCalled();
    ready();
    await vi.waitFor(() => expect(appFetchModData).toHaveBeenCalledWith(["234"]));

    const batch = [{ workshopId: "234" }];
    channelCallbacks.get("setModData")?.(batch);
    expect(onModData).toHaveBeenCalledWith(placeholderIpcEvent, batch);
  });
});

describe("tauri game log members (T2b)", () => {
  it("passes the five invokes to the commands and turns a failure into the Electron failure shape", async () => {
    const appGameLogList = vi.fn(async () => ({ success: true, logs: [], errorCounts: {} }));
    const appGameLogOpen = vi.fn(async (path: string | null) => ({ success: path !== null, lines: ["a"] }));
    const appGameLogClose = vi.fn(async () => ({ success: true }));
    const appGameLogStopWatching = vi.fn(async () => ({ success: true }));
    const appGameLogScriptMods = vi.fn(async () => ({ "script\\x.lua": ["C:\\mods\\x.pack"] }));
    const appGameLogSearch = vi.fn(async () => {
      throw new Error("boom");
    });
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({
        appGameLogList,
        appGameLogOpen,
        appGameLogClose,
        appGameLogStopWatching,
        appGameLogSearch,
        appGameLogScriptMods,
      }),
    }) as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    await expect(api.gameLogList()).resolves.toEqual({ success: true, logs: [], errorCounts: {} });
    await expect(api.gameLogOpen("C:\\game\\script_log_010124_1200.txt")).resolves.toEqual({
      success: true,
      lines: ["a"],
    });
    expect(appGameLogOpen).toHaveBeenLastCalledWith("C:\\game\\script_log_010124_1200.txt");
    // Anything but a string is no path (Electron answers "Not a game log file." for it).
    await api.gameLogOpen(5);
    expect(appGameLogOpen).toHaveBeenLastCalledWith(null);
    await expect(api.gameLogClose()).resolves.toEqual({ success: true });
    await expect(api.gameLogStopWatching()).resolves.toEqual({ success: true });
    await expect(api.gameLogSearch({ query: "x", isRegex: false, caseSensitive: false })).resolves.toEqual({
      success: false,
      error: "boom",
    });
    await api.gameLogSearch(null);
    expect(appGameLogSearch).toHaveBeenLastCalledWith({});
    await expect(api.gameLogScriptMods(["script\\x.lua"])).resolves.toEqual({ "script\\x.lua": ["C:\\mods\\x.pack"] });
    expect(appGameLogScriptMods).toHaveBeenLastCalledWith(["script\\x.lua"]);
  });

  it("subscribes to the three game log channels and hands the payloads on", () => {
    const callbacks = new Map<string, (payload: unknown) => void>();
    const off = vi.fn();
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel: (channel, callback) => {
        callbacks.set(channel, callback);
        return off;
      },
    }) as unknown as Record<string, (callback: (...args: unknown[]) => void) => () => unknown>;
    const appended = vi.fn();
    const counts = vi.fn();
    const changed = vi.fn();
    const removeAppend = api.onGameLogAppend(appended);
    api.onGameLogErrorCounts(counts);
    api.onGameLogListChanged(changed);
    expect([...callbacks.keys()].sort()).toEqual(["gameLogAppend", "gameLogErrorCounts", "gameLogListChanged"]);
    callbacks.get("gameLogAppend")!({ path: "p", lines: ["l"], isReset: true });
    callbacks.get("gameLogErrorCounts")!({ p: 2 });
    callbacks.get("gameLogListChanged")!(null);
    expect(appended).toHaveBeenCalledWith({ path: "p", lines: ["l"], isReset: true });
    expect(counts).toHaveBeenCalledWith({ p: 2 });
    expect(changed).toHaveBeenCalledWith();
    removeAppend();
    expect(off).toHaveBeenCalledTimes(1);
  });

  it("hands the vanilla cache build progress of Rust to the card like Electron's channel", () => {
    const callbacks = new Map<string, (payload: unknown) => void>();
    const off = vi.fn();
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel: (channel, callback) => {
        callbacks.set(channel, callback);
        return off;
      },
    });
    const received = vi.fn();
    const remove = api.onVanillaDbCacheBuildProgress(received) as unknown as () => unknown;
    expect([...callbacks.keys()]).toEqual(["vanillaDbCacheBuildProgress"]);
    const progress = { buildId: "wh3-1", game: "wh3", phase: "parsing", percent: 40, status: "running" };
    callbacks.get("vanillaDbCacheBuildProgress")!(progress);
    // Electron's callback takes the IpcRendererEvent first.
    expect(received).toHaveBeenCalledWith(placeholderIpcEvent, progress);
    remove();
    expect(off).toHaveBeenCalledTimes(1);
  });
});

describe("tauri Unit Viewer and Visuals members (T3c)", () => {
  const mod = (name: string, loadOrder?: number) =>
    ({
      name,
      path: `C:\\m\\${name}`,
      humanName: name.replace(".pack", ""),
      loadOrder,
      lastChangedLocal: 7,
      isEnabled: true,
      size: 1,
    }) as unknown as Mod;
  const makeMembers = () => {
    // The page's `invoke` resolves the response body (`application/json`) already parsed.
    const answer = (text: string) => vi.fn(async (..._args: unknown[]) => JSON.parse(text) as unknown);
    const commands = {
      appGetVisualsUnitsData: answer('{"success":true,"sessionId":"visuals_x","units":[]}'),
      appGetVisualsUnitParts: answer('{"success":true,"units":{}}'),
      appGetUnitViewerCatalog: answer('{"success":true,"sessionId":"s","groups":[]}'),
      appGetUnitViewerDetails: answer('{"success":true,"unit":{},"icons":{}}'),
      appGetUnitViewerModVariants: answer('{"success":true,"mods":[],"icons":{}}'),
      appGetUnitViewerAnimationBinClips: answer('{"success":true,"clips":[]}'),
      appGetUnitViewerSkeletonAnim: answer('{"success":true,"bones":[]}'),
      appGetUnitViewerVariantMeshCatalog: answer('{"success":true,"catalog":{}}'),
      appGetVisualsVariantMeshCatalog: answer('{"success":true,"catalog":{}}'),
      appPrewarmUnitViewerAssets: answer('{"success":true,"resolved":[]}'),
      appReadVariantMeshDefinition: answer('{"success":true,"text":"t","resolved":{"packPath":"p","fileName":"f"}}'),
      appSearchVisualsFiles: answer('{"success":true,"total":0,"results":[]}'),
      appOpenInAssetEditor: answer('{"success":true}'),
      appExtractVisualsFilesToDirectory: answer('{"success":true,"writtenCount":1,"skipped":[]}'),
    };
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands(commands as unknown as Partial<TauriAppCommands>),
    }) as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    return { api, commands };
  };

  it("sorts the mods by name and load order, sends the five fields Rust reads and parses the text answers", async () => {
    const { api, commands } = makeMembers();
    const mods = [mod("b.pack"), mod("c.pack", 0), mod("a.pack")];
    const sent = [
      { path: "C:\\m\\c.pack", name: "c.pack", humanName: "c", loadOrder: 0, lastChangedLocal: 7 },
      { path: "C:\\m\\a.pack", name: "a.pack", humanName: "a", loadOrder: undefined, lastChangedLocal: 7 },
      { path: "C:\\m\\b.pack", name: "b.pack", humanName: "b", loadOrder: undefined, lastChangedLocal: 7 },
    ];
    await expect(api.getVisualsUnitsData(mods)).resolves.toEqual({ success: true, sessionId: "visuals_x", units: [] });
    await expect(api.getVisualsUnitParts(mods)).resolves.toEqual({ success: true, units: {} });
    await expect(api.getUnitViewerCatalog(mods)).resolves.toEqual({ success: true, sessionId: "s", groups: [] });
    for (const command of [
      commands.appGetVisualsUnitsData,
      commands.appGetVisualsUnitParts,
      commands.appGetUnitViewerCatalog,
    ]) {
      expect(command).toHaveBeenCalledWith(sent);
    }
    // The caller's array is not reordered.
    expect(mods.map((m) => m.name)).toEqual(["b.pack", "c.pack", "a.pack"]);
    // Without mods, or with null: an empty list.
    await api.getUnitViewerCatalog(undefined);
    expect(commands.appGetUnitViewerCatalog).toHaveBeenLastCalledWith([]);
  });

  it("passes the session members their arguments with the handlers' defaults", async () => {
    const { api, commands } = makeMembers();
    await api.getUnitViewerDetails("s", "u");
    expect(commands.appGetUnitViewerDetails).toHaveBeenCalledWith("s", "u");
    await expect(api.getUnitViewerModVariants("s", "u")).resolves.toEqual({ success: true, mods: [], icons: {} });
    expect(commands.appGetUnitViewerModVariants).toHaveBeenCalledWith("s", "u");
    await api.getUnitViewerAnimationBinClips("s", "table");
    expect(commands.appGetUnitViewerAnimationBinClips).toHaveBeenLastCalledWith("s", "table", "ground");
    await api.getUnitViewerAnimationBinClips("s", "table", "rider");
    expect(commands.appGetUnitViewerAnimationBinClips).toHaveBeenLastCalledWith("s", "table", "rider");
    await api.getUnitViewerSkeletonAnim("s", "a.anim");
    expect(commands.appGetUnitViewerSkeletonAnim).toHaveBeenCalledWith("s", "a.anim");
    await api.getUnitViewerVariantMeshCatalog("s", "p");
    await api.getVisualsVariantMeshCatalog("s", "q");
    expect(commands.appGetUnitViewerVariantMeshCatalog).toHaveBeenCalledWith("s", "p");
    expect(commands.appGetVisualsVariantMeshCatalog).toHaveBeenCalledWith("s", "q");
    await expect(api.prewarmUnitViewerAssets("s", ["a"])).resolves.toEqual({ success: true, resolved: [] });
    expect(commands.appPrewarmUnitViewerAssets).toHaveBeenCalledWith("s", ["a"]);
    await api.prewarmUnitViewerAssets("s", undefined);
    expect(commands.appPrewarmUnitViewerAssets).toHaveBeenLastCalledWith("s", []);
    await api.readVariantMeshDefinition("s", "f");
    expect(commands.appReadVariantMeshDefinition).toHaveBeenCalledWith("s", "f");
    await api.searchVisualsFiles("s", "q");
    expect(commands.appSearchVisualsFiles).toHaveBeenLastCalledWith("s", "q", 0, 1000);
    await api.searchVisualsFiles("s", "q", 5, Number.NaN);
    expect(commands.appSearchVisualsFiles).toHaveBeenLastCalledWith("s", "q", 5, null);
    await api.openInAssetEditor("s", "f", "new");
    expect(commands.appOpenInAssetEditor).toHaveBeenLastCalledWith("s", "f", "new", null);
    await api.openInAssetEditor("s", "f", "existing", "pp");
    expect(commands.appOpenInAssetEditor).toHaveBeenLastCalledWith("s", "f", "existing", "pp");
    await expect(api.extractVisualsFilesToDirectory("s", "out", ["a"])).resolves.toEqual({
      success: true,
      writtenCount: 1,
      skipped: [],
    });
    expect(commands.appExtractVisualsFilesToDirectory).toHaveBeenLastCalledWith({
      sessionId: "s",
      outputDirectory: "out",
      filePaths: ["a"],
      preserveFolders: true,
      preferredPackPath: null,
      excludeCommonTextures: false,
      recursive: false,
    });
  });

  it("hands a large answer with localised and separator characters over unchanged, and passes a failure answer through", async () => {
    const answer = {
      success: true,
      groups: [{ name: "Königsmörder \u2028 \u2029 – 日本語 \u{1F409}", rows: [1.5, null, 'a"b\\c'] }],
    };
    const failure = { success: false, error: "Only available for Warhammer 3" };
    const catalog = vi.fn(async () => structuredClone(answer));
    const parts = vi.fn(async () => structuredClone(failure));
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({
        appGetUnitViewerCatalog: catalog,
        appGetVisualsUnitParts: parts,
      } as unknown as Partial<TauriAppCommands>),
    }) as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    const got = await api.getUnitViewerCatalog([]);
    expect(got).toEqual(answer);
    expect(JSON.stringify(got)).toBe(JSON.stringify(answer));
    await expect(api.getVisualsUnitParts([])).resolves.toEqual(failure);
  });

  it("answers the failure shape the Electron handlers do when a command rejects", async () => {
    const reject = vi.fn(async () => {
      throw new Error("backend down");
    });
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({
        appGetUnitViewerCatalog: reject,
        appSearchVisualsFiles: reject,
        appExtractVisualsFilesToDirectory: reject,
      } as unknown as Partial<TauriAppCommands>),
    }) as unknown as Record<string, (...args: unknown[]) => Promise<unknown>>;
    const failed = { success: false, error: "backend down" };
    await expect(api.getUnitViewerCatalog([])).resolves.toEqual(failed);
    await expect(api.searchVisualsFiles("s", "q")).resolves.toEqual(failed);
    await expect(api.extractVisualsFilesToDirectory("s", "o", ["a"])).resolves.toEqual({
      ...failed,
      writtenCount: 0,
      skipped: [],
    });
  });

  it("is safe in the renderer bundle: the mod sorting it uses imports nothing from Node", () => {
    for (const file of [
      "../src/featureModArgs.ts",
      "../src/modSortingHelpers.ts",
      "../src/loadOrderRules.ts",
      "../src/utility/htmlEntities.ts",
    ]) {
      const source = readFileSync(new URL(file, import.meta.url), "utf8");
      expect(source, file).not.toMatch(/from\s+["'](node:|fs|path|os|crypto|electron)/);
    }
  });
});

describe("tauri pack viewer data", () => {
  const makeViewer = () => {
    const channels = new Map<string, (payload: unknown) => void>();
    const appViewerPackView = vi.fn(async (path: string) => ({ packPath: path }) as never);
    const appViewerClosePack = vi.fn(async () => null as never);
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel: (channel, callback) => {
        channels.set(channel, callback);
        return () => {};
      },
      commands: fakeCommands({ appViewerPackView, appViewerClosePack }),
    });
    const opened: string[] = [];
    const data: unknown[] = [];
    api.openModInViewer((_event, path) => opened.push(path));
    api.setPacksData((_event, packsData) => data.push(...packsData));
    const open = (path: string) => channels.get("openModInViewer")?.(path);
    return { api, open, opened, data, appViewerPackView };
  };

  it("asks for the data of each pack it is told to open, once while the pack stays open", async () => {
    const { api, open, opened, data, appViewerPackView } = makeViewer();
    open("a.pack");
    open("b.pack");
    open("a.pack");
    await vi.waitFor(() => expect(data).toEqual([{ packPath: "a.pack" }, { packPath: "b.pack" }]));
    expect(opened).toEqual(["a.pack", "b.pack", "a.pack"]);
    expect(appViewerPackView.mock.calls).toEqual([
      ["a.pack", null, false],
      ["b.pack", null, false],
    ]);

    api.viewerClosedPack?.("a.pack");
    open("a.pack");
    await vi.waitFor(() => expect(appViewerPackView).toHaveBeenCalledTimes(3));
  });

  it("reports a pack that cannot be read and reads it again when asked", async () => {
    const { api, open, data, appViewerPackView } = makeViewer();
    appViewerPackView.mockRejectedValueOnce(new Error("The system cannot find the file specified."));
    const failures: unknown[] = [];
    api.viewerPackLoadFailed?.((_event, failure) => failures.push(failure));
    open("db.pack");
    await vi.waitFor(() =>
      expect(failures).toEqual([
        { packPath: "db.pack" },
        { packPath: "db.pack", error: "The system cannot find the file specified." },
      ]),
    );
    expect(data).toEqual([]);

    open("db.pack");
    await vi.waitFor(() => expect(data).toEqual([{ packPath: "db.pack" }]));
    expect(failures).toHaveLength(3);
  });

  it("asks again in a new or reloaded page", async () => {
    const first = makeViewer();
    first.open("a.pack");
    const second = makeViewer();
    second.open("a.pack");
    await vi.waitFor(() => expect(second.data).toEqual([{ packPath: "a.pack" }]));
  });
});

describe("tauri window.api shim", () => {
  it("routes launch and staging controls through the shared Rust launch commands", async () => {
    const appStartGame = vi.fn(async (_requestJson: string) => null);
    const appCancelWorkshopStaging = vi.fn(async () => null);
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({ appStartGame, appCancelWorkshopStaging }),
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    const runId = api.startGame([], true, { workshopModStagingMode: "copy" }, "campaign-save");
    await vi.waitFor(() => expect(appStartGame).toHaveBeenCalledOnce());
    const request = JSON.parse(appStartGame.mock.calls[0][0]);
    expect(request).toMatchObject({
      mods: [],
      saveName: "campaign-save",
      senderId: "tauri-main",
      externalStagingRun: false,
    });
    expect(request.runId).toEqual(expect.any(String));
    expect(runId).toBe(request.runId);
    expect(request.utcOffsetMinutes).toEqual(expect.any(Number));
    api.cancelWorkshopModStaging("run-1");
    await vi.waitFor(() =>
      expect(appCancelWorkshopStaging).toHaveBeenCalledWith(JSON.stringify({ runId: "run-1", senderId: "tauri-main" })),
    );
  });

  it("adapts optimizer and visual-check backend events to Electron callback arguments", () => {
    const eventCallbacks: Array<(name: string, payload: string) => void> = [];
    const api = createTauriApi({
      subscribeBackendEvents: (callback) => {
        eventCallbacks.push(callback);
        return () => {};
      },
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    const optimizer = vi.fn();
    const visual = vi.fn();
    api.onWorkshopOptimizerBackgroundStatus(optimizer);
    api.onVisualAssetCheckState(visual);
    for (const eventCallback of eventCallbacks) {
      eventCallback("workshop_optimizer_background_status", JSON.stringify({ state: "running", total: 2, done: 1 }));
      eventCallback("visual_asset_check_state", JSON.stringify({ state: { state: "idle" } }));
    }
    expect(optimizer).toHaveBeenCalledWith(placeholderIpcEvent, { state: "running", total: 2, done: 1 });
    expect(visual).toHaveBeenCalledWith(placeholderIpcEvent, { state: "idle" });
  });

  it("installs every member as a function", () => {
    const { api } = makeApi();
    expect(Object.keys(api).sort()).toEqual(Object.keys(API_MEMBER_KINDS).sort());
    for (const value of Object.values(api)) expect(typeof value).toBe("function");
  });

  it("rejects unported invokes with the standard message", async () => {
    const { api, unavailable } = makeApi();
    // Without a command layer every invoke member is unavailable.
    await expect(api.getDataFolder()).rejects.toThrow(unavailableMessage("getDataFolder"));
    expect(unavailable).toContain("invoke:getDataFolder");
  });

  it("warns once per unported send", () => {
    const { api, warn } = makeApi();
    api.backendCancel("x");
    api.backendCancel("y");
    api.rendererMainMounted();
    expect(warn).toHaveBeenCalledTimes(2);
    expect(warn).toHaveBeenCalledWith("backendCancel is not available in the Tauri build yet");
  });

  it("registers nothing for on members and returns a no-op unsubscribe for subscribe members", () => {
    const { api, subscribe } = makeApi();
    const callback = vi.fn();
    expect(() => api.modsPopulated(callback)).not.toThrow();
    const off = api.onGameLogAppend(callback) as () => void;
    expect(typeof off).toBe("function");
    expect(() => off()).not.toThrow();
    expect(callback).not.toHaveBeenCalled();
    expect(subscribe).not.toHaveBeenCalled();
  });

  it("implements onBackendEvent through the subscription dependency", () => {
    const { api, subscribe } = makeApi();
    const callback = vi.fn();
    api.onBackendEvent(callback);
    expect(subscribe).toHaveBeenCalledWith(callback);
  });

  it("lets ported members override placeholders", () => {
    const rendererMainMounted = vi.fn();
    const { api, warn } = makeApi({ rendererMainMounted });
    api.rendererMainMounted();
    expect(rendererMainMounted).toHaveBeenCalledOnce();
    expect(warn).not.toHaveBeenCalled();
  });

  it("exposes a placeholder for the IpcRendererEvent first argument", () => {
    expect(placeholderIpcEvent).toBeDefined();
    expect(Object.isFrozen(placeholderIpcEvent)).toBe(true);
  });
});

describe("tauri smoke sequence", () => {
  const base = () => ({
    appInfo: vi.fn(async () => ({})),
    ping: vi.fn(async () => null),
    pong: Promise.resolve(),
    report: vi.fn(async () => null),
    unavailableMembers: () => ["invoke:getUpdateData"],
    errors: () => [],
    handshakeEvents: () => ["setIsDev", "setStartArgs"],
    pathname: "/main_window/index.html",
  });

  it("reports success after app_info and the event round trip", async () => {
    const deps = base();
    await runSmoke(deps);
    expect(deps.report).toHaveBeenCalledWith({
      pathname: "/main_window/index.html",
      mounted: true,
      appInfoOk: true,
      pongReceived: true,
      unavailableMembers: ["invoke:getUpdateData"],
      errors: [],
      handshakeEvents: ["setIsDev", "setStartArgs"],
    });
  });

  it("reports failures instead of throwing", async () => {
    const deps = { ...base(), appInfo: vi.fn(async () => Promise.reject(new Error("no ipc"))) };
    await runSmoke(deps);
    const report = (deps.report.mock.calls as unknown as [{ appInfoOk: boolean; errors: string[] }][])[0][0];
    expect(report.appInfoOk).toBe(false);
    expect(report.errors[0]).toContain("no ipc");
  });
});

describe("tauri app control members (T2c)", () => {
  it("passes the renderer's answer as JSON text and its ready report to the commands", async () => {
    const appControlResponse = vi.fn(async () => undefined);
    const appControlReady = vi.fn(async () => undefined);
    const appMainPageReady = vi.fn(async () => undefined);
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: fakeCommands({ appControlResponse, appControlReady, appMainPageReady }),
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    api.sendAppControlResponse({ v: 1, id: "x", ok: true, result: { b: 1, a: 2 } });
    api.sendAppControlReady();
    api.sendMainPageReady();
    await Promise.resolve();
    // The text keeps the member order the renderer built; Rust matches the id and hands it on unchanged.
    expect(appControlResponse).toHaveBeenCalledWith('{"v":1,"id":"x","ok":true,"result":{"b":1,"a":2}}');
    expect(appControlReady).toHaveBeenCalledTimes(1);
    expect(appMainPageReady).toHaveBeenCalledTimes(1);
  });

  it("delivers a request of the control pipe with the placeholder event first", () => {
    const callbacks = new Map<string, (payload: unknown) => void>();
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel: (channel, callback) => {
        callbacks.set(channel, callback);
        return () => {};
      },
    }) as unknown as Record<string, (callback: (...args: unknown[]) => void) => unknown>;
    const received = vi.fn();
    api.onAppControlRequest(received);
    callbacks.get("appControlRequest")!({ v: 1, id: "r", method: "listMods" });
    expect(received).toHaveBeenCalledWith(placeholderIpcEvent, { v: 1, id: "r", method: "listMods" });
  });
});

describe("Tauri Buildings, Ancillaries and campaign map members", () => {
  it("sorts mods and forwards catalog, region, row and detail arguments", async () => {
    const reply = '{"success":true,"value":42}';
    const command = () => vi.fn(async () => JSON.parse(reply) as unknown);
    const commands = {
      appGetBuildingsCatalog: command(),
      appGetBuildingsRegionView: command(),
      appGetBuildingsLandmarks: command(),
      appGetBuildingsCaiRows: command(),
      appGetAncillariesCatalog: command(),
      appGetAncillariesDetail: command(),
      appGetEsfMap: command(),
    };
    const api = createTauriApi({ commands: fakeCommands(commands), subscribeBackendEvents: () => () => {} });
    const mod = (name: string, loadOrder?: number): Mod =>
      ({ name, path: `C:\\mods\\${name}`, humanName: name, loadOrder, lastChangedLocal: 7 }) as Mod;
    const mods = [mod("b.pack"), mod("c.pack", 0), mod("a.pack")];
    const expectedMods = [mods[1], mods[2], mods[0]];
    const values = { key: "my_row", marker: "true" };
    const row = { id: "row", groupId: "group", origin: "manual" as const, values };
    const buildingsEdits = {
      rowsById: { row: { ...row, table: "building_levels" } },
      order: ["row"],
      numericIdCursors: {},
      nextRowSeq: 2,
    };
    const ancillaryEdits = {
      rowsById: { row: { ...row, table: "__loc__" } },
      order: ["row"],
      numericIdCursors: {},
      nextRowSeq: 2,
    };
    const expectedRow = { id: "row", origin: "manual", values };
    const query = { campaign: "wh3_main_combi", region: "my_region" };
    await expect(api.getBuildingsCatalog(mods, buildingsEdits)).resolves.toEqual(JSON.parse(reply));
    await expect(api.getBuildingsRegionView(mods, query)).resolves.toEqual(JSON.parse(reply));
    const landmarksQuery = { campaign: "wh3_main_combi", includeSettlementsAndPorts: true };
    await expect(api.getBuildingsLandmarks(mods, landmarksQuery)).resolves.toEqual(JSON.parse(reply));
    await expect(api.getBuildingsCaiRows(mods, "chain", buildingsEdits)).resolves.toEqual(JSON.parse(reply));
    await expect(api.getAncillariesCatalog(mods)).resolves.toEqual(JSON.parse(reply));
    await expect(api.getAncillariesDetail(mods, "item", ancillaryEdits)).resolves.toEqual(JSON.parse(reply));
    await expect(api.getEsfMap(mods, "wh3_main_combi")).resolves.toEqual(JSON.parse(reply));
    expect(commands.appGetBuildingsCatalog).toHaveBeenCalledWith({
      mods: expectedMods,
      pendingRows: { building_levels: [expectedRow] },
    });
    expect(commands.appGetBuildingsRegionView).toHaveBeenCalledWith({ mods: expectedMods, query, pendingRows: null });
    expect(commands.appGetBuildingsLandmarks).toHaveBeenCalledWith({ mods: expectedMods, query: landmarksQuery });
    expect(commands.appGetBuildingsCaiRows).toHaveBeenCalledWith({
      mods: expectedMods,
      chainKey: "chain",
      pendingRows: { building_levels: [expectedRow] },
    });
    expect(commands.appGetAncillariesCatalog).toHaveBeenCalledWith({ mods: expectedMods, pendingRows: null });
    expect(commands.appGetAncillariesDetail).toHaveBeenCalledWith({
      mods: expectedMods,
      key: "item",
      pendingRows: { __loc__: [expectedRow] },
    });
    expect(commands.appGetEsfMap).toHaveBeenCalledWith(expectedMods, "wh3_main_combi");
  });

  it("forwards the map dialog arguments and campaign edits, and preserves canceled and rejected results", async () => {
    const commands = {
      appExportRegionOwnership: vi.fn(async () => JSON.parse('{"success":false,"canceled":true}') as unknown),
      appImportRegionOwnership: vi.fn(async () => JSON.parse('{"success":true,"filePath":"input.save"}') as unknown),
      appExportCampaignSave: vi.fn(async () => {
        throw new Error("write failed");
      }),
    };
    const api = createTauriApi({ commands: fakeCommands(commands), subscribeBackendEvents: () => () => {} });
    await expect(api.exportRegionOwnership("{}", "map.json")).resolves.toEqual({ success: false, canceled: true });
    expect(commands.appExportRegionOwnership).toHaveBeenCalledWith("{}", "map.json");
    await expect(api.importRegionOwnership()).resolves.toEqual({ success: true, filePath: "input.save" });
    await api.importRegionOwnership("input.save");
    expect(commands.appImportRegionOwnership).toHaveBeenNthCalledWith(1, null);
    expect(commands.appImportRegionOwnership).toHaveBeenNthCalledWith(2, "input.save");
    await expect(api.exportCampaignSave("input.save", { ownership: { region: null }, actions: [] })).resolves.toEqual({
      success: false,
      error: "write failed",
    });
    expect(commands.appExportCampaignSave).toHaveBeenCalledWith(
      "input.save",
      '{"ownership":{"region":null},"actions":[]}',
    );
  });

  it("delivers Buildings rebuild events with the Electron callback shape", () => {
    const received = vi.fn();
    const off = vi.fn();
    let emit: ((payload: unknown) => void) | undefined;
    const listenChannel = vi.fn((channel: string, callback: (payload: unknown) => void) => {
      if (channel === "buildingsDataRebuild") emit = callback;
      return off;
    });
    const api = createTauriApi({ subscribeBackendEvents: () => () => {}, listenChannel });
    const remove = api.onBuildingsDataRebuild(received);
    expect(emit).toBeDefined();
    emit?.(true);
    emit?.(false);
    expect(received.mock.calls).toEqual([
      [placeholderIpcEvent, true],
      [placeholderIpcEvent, false],
    ]);
    remove();
    expect(off).toHaveBeenCalledOnce();
  });
});

describe("tauri skills and technology members (T8c)", () => {
  const setup = (overrides: Partial<TauriAppCommands> = {}, listening: Promise<void> = Promise.resolve()) => {
    const calls: unknown[][] = [];
    const record = (name: string, answer: unknown = null) =>
      vi.fn(async (...args: unknown[]) => {
        calls.push([name, ...args]);
        return answer;
      });
    const commands = fakeCommands(
      new Proxy(overrides, {
        get: (target, property: string) => (target as Record<string, unknown>)[property] ?? record(property),
      }),
    );
    const callbacks = new Map<string, (payload: unknown) => void>();
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel: (channel, callback) => {
        callbacks.set(channel, callback);
        return () => {};
      },
      listenersReady: () => listening,
      commands,
    }) as unknown as Record<string, (...args: unknown[]) => any>;
    return { api, calls, callbacks, record };
  };
  const settle = () => new Promise((resolve) => setTimeout(resolve, 5));
  const mod = (name: string, isEnabled: boolean) => ({ name, path: `${name}.pack`, isEnabled, loadOrder: undefined });

  it("sends the enabled mods before it asks for the skills window or data, sorted", async () => {
    const { api, calls } = setup();
    api.requestOpenSkillsWindow([mod("b", true), mod("c", false), mod("a", true)]);
    await settle();
    expect(calls.map(([name]) => name)).toEqual(["appSetEnabledMods", "appRequestOpenSkillsWindow"]);
    expect(JSON.parse(calls[0][1] as string).map((one: { name: string }) => one.name)).toEqual(["b", "a"]);
    expect((calls[1][1] as Array<{ name: string }>).map((one) => one.name)).toEqual(["a", "b"]);
    calls.length = 0;
    api.requestSkillsData([mod("a", true)]);
    api.requestOpenTechTreesWindow();
    await settle();
    expect(calls.map(([name]) => name).sort()).toEqual(
      ["appRequestOpenTechTreesWindow", "appSetEnabledMods", "appSkillsRequestData"].sort(),
    );
  });

  it("says a tree window is ready only after its listeners, and parses the tree Rust sends as text", async () => {
    let listen = () => {};
    const { api, calls, callbacks } = setup({}, new Promise<void>((resolve) => (listen = resolve)));
    const trees: unknown[] = [];
    api.techTreesAreReady();
    api.skillsAreReady();
    api.setSkillsData((_event: unknown, data: unknown) => trees.push(data));
    await settle();
    expect(calls, "nothing is sent before the listeners are registered").toEqual([]);
    listen();
    await settle();
    expect(calls.map(([name]) => name)).toEqual(["appTreeWindowReady", "appTreeWindowReady"]);
    callbacks.get("setSkillsData")!('{"currentSubtype":"st"}');
    expect(trees).toEqual([{ currentSubtype: "st" }]);
  });

  it("answers what the Electron preload answers when Rust has nothing", async () => {
    const { api } = setup();
    await expect(api.getSkillsEditorData()).resolves.toBeUndefined();
    await expect(api.prefetchSkillsForSubtype("st", 0)).resolves.toBeUndefined();
    await expect(api.getTechnologyNodeSets()).resolves.toEqual([]);
    await expect(api.getTechnologyTree("set")).resolves.toBeUndefined();
    await expect(api.getTechnologyModelKey()).resolves.toBeUndefined();
    await expect(api.getTechnologyCatalog()).resolves.toBeUndefined();
    const failing = setup({ appSkillsPrefetch: vi.fn(async () => Promise.reject(new Error("gone"))) as never });
    await expect(failing.api.prefetchSkillsForSubtype("st", 0)).resolves.toBeUndefined();
  });

  it("passes the calls through and sends saves as JSON text with the clock", async () => {
    const { api, calls } = setup();
    vi.spyOn(Date, "now").mockReturnValue(42);
    api.getSkillsForSubtype("st", 1, "r1");
    api.setSkillsSelection("st", 2);
    api.createNewSkillTree("st");
    await api.saveSkillsPack({ packName: "p" });
    await api.saveSkillsChanges({ packName: "c" });
    await api.saveTechnologyPack({ packName: "t" });
    await api.saveTechnologyChanges({ packName: "u" });
    await api.getTechnologyTree("set");
    await settle();
    vi.restoreAllMocks();
    expect(calls).toEqual([
      ["appSkillsForSubtype", { subtype: "st", subtypeIndex: 1, requestId: "r1" }],
      ["appSkillsSetSelection", { subtype: "st", subtypeIndex: 2 }],
      ["appSkillsCreateTree", { subtype: "st" }],
      ["appSaveSkillsPack", '{"packName":"p"}', 42],
      ["appSaveSkillsChanges", '{"packName":"c"}', 42],
      ["appSaveTechnologyPack", '{"packName":"t"}', 42, null],
      ["appSaveTechnologyChanges", '{"packName":"u"}', 42, null],
      ["appTechTree", { setKey: "set" }],
    ]);
  });

  it("answers a failed save as a result", async () => {
    const { api } = setup({ appSaveSkillsPack: vi.fn(async () => Promise.reject(new Error("disk"))) as never });
    await expect(api.saveSkillsPack({})).resolves.toEqual({ success: false, error: "disk" });
  });

  it("leaves no skills or technology member unavailable", () => {
    const unavailable: string[] = [];
    const built = createTauriApi({
      subscribeBackendEvents: () => () => {},
      listenChannel: () => () => {},
      listenersReady: async () => {},
      commands: fakeCommands(),
      onUnavailable: (name) => unavailable.push(name),
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    const members = Object.keys(API_MEMBER_KINDS).filter((name) => /skill|tech/i.test(name));
    expect(members.length).toBeGreaterThan(15);
    for (const name of members) {
      const result = built[name]([], 0);
      if (result instanceof Promise) result.catch(() => {});
    }
    expect(unavailable).toEqual([]);
  });
});

describe("Tauri staged pack edits in every window", () => {
  const PACK = "C:\\mods\\a.pack";
  const TABLE = "db\\units_tables\\mine";
  type Staged = { content: string; revision: number };

  /** Rust's staging: one copy, a report of names and sizes to every page after each change, content on demand. */
  const rust = () => {
    const staged = new Map<string, Staged>();
    let deleted: string[] = [];
    let revision = 0;
    const pages: Array<(payload: unknown) => void> = [];
    const state = () => ({
      upserts: [...staged].map(([name, file]) => ({ name, size: file.content.length, revision: file.revision })),
      deleted: [...deleted],
    });
    const report = (saved?: unknown) => {
      const { upserts, deleted: gone } = state();
      const payload = JSON.parse(JSON.stringify({ path: PACK, files: upserts, deleted: gone, saved }));
      for (const page of pages) setTimeout(() => page(payload), 0);
    };
    const commands: Partial<TauriAppCommands> = {
      appViewerPackStage: async (_path, json) => {
        for (const op of JSON.parse(json) as Array<Record<string, string>>) {
          if (op.kind === "delete") {
            staged.delete(op.name);
            deleted.push(op.name);
          } else {
            const content = op.text ?? op.bytesBase64 ?? JSON.stringify(op.schemaFields);
            staged.set(op.name, { content, revision: ++revision });
            deleted = deleted.filter((name) => name !== op.name);
          }
        }
        report();
        return state();
      },
      appViewerPackStaging: async () => state(),
      appViewerStagedView: async (_path, names) => ({
        packedFiles: Object.fromEntries(
          (JSON.parse(names) as string[]).map((name) => [
            name,
            { name, schemaFields: JSON.parse(staged.get(name)!.content), tableSchema: { version: 1, fields: [] } },
          ]),
        ),
      }),
      appViewerPackSave: async () => {
        const { upserts, deleted: gone } = state();
        staged.clear();
        deleted = [];
        report({ files: upserts, deleted: gone, replacedOriginal: true });
        return { success: true, savedPath: PACK, replacedOriginal: true };
      },
      appViewerPackFiles: async () => ["script\\old.lua"],
      appViewerReadFile: async (_path, name) => ({
        found: true,
        text: staged.get(name)?.content ?? "disk",
        bytesBase64: staged.get(name)?.content ?? "disk",
      }),
      appViewerPackView: async () => ({ packPath: PACK, tables: [TABLE], packedFiles: {} }),
    };
    const page = () => {
      const api = createTauriApi({
        subscribeBackendEvents: () => () => {},
        commands: fakeCommands(commands),
        listenChannel: (channel, callback) => {
          if (channel === "packStagingChanged") pages.push(callback);
          return () => {};
        },
      });
      const seen = { unsaved: [] as any[], deleted: [] as string[], saved: [] as any[], log: [] as string[] };
      api.setUnsavedPacksData((_event, _path, files) => {
        seen.unsaved = files;
        seen.log.push("staged");
      });
      api.setDeletedPackFilePaths((_event, _path, files) => (seen.deleted = files));
      api.applySavedPackData((_event, payload) => seen.saved.push(payload));
      api.setPacksData(() => seen.log.push("packData"));
      return { api, seen };
    };
    return { page, staged, report };
  };
  const settle = () => new Promise((resolve) => setTimeout(resolve, 10));
  const table = (value: string) =>
    ({
      name: TABLE,
      schemaFields: [value],
      tableSchema: { version: 1, fields: [] },
      file_size: 0,
      start_pos: 0,
    }) as never;

  it("shows what one window stages, deletes and saves in the other", async () => {
    const { page } = rust();
    const viewer = page();
    const main = page();

    await viewer.api.saveDBTableEdits(PACK, table("one"));
    await viewer.api.saveTextPackedFileEdits(PACK, "script\\new.lua", "text");
    await settle();
    expect(main.seen.unsaved.map((file) => file.name)).toEqual([TABLE, "script\\new.lua"]);
    expect(main.seen.unsaved[0].schemaFields).toEqual(["one"]);
    expect(main.seen.unsaved[1].text).toBeUndefined();

    await main.api.saveDBTableEdits(PACK, table("two"));
    await settle();
    expect(viewer.seen.unsaved[0].schemaFields).toEqual(["two"]);

    await main.api.deletePackedFiles(PACK, ["script\\new.lua"]);
    await settle();
    expect(viewer.seen.unsaved.map((file) => file.name)).toEqual([TABLE]);
    expect(viewer.seen.deleted).toEqual(["script\\new.lua"]);

    await viewer.api.savePackWithUnsavedFiles(PACK);
    await settle();
    for (const window of [viewer, main]) {
      expect(window.seen.saved).toHaveLength(1);
      expect(window.seen.saved[0].savedFileData[0].schemaFields).toEqual(["two"]);
      expect(window.seen.saved[0].deletedFilePaths).toEqual(["script\\new.lua"]);
      expect(window.seen.unsaved).toEqual([]);
      expect(window.seen.deleted).toEqual([]);
    }
  });

  it("reads the staging when a page opens a pack it was never told about", async () => {
    const { page, staged } = rust();
    staged.set(TABLE, { content: JSON.stringify(["staged"]), revision: 50 });
    const reopened = page();

    reopened.api.getPackData(PACK);
    await settle();
    expect(reopened.seen.log).toEqual(["staged", "packData"]);
    expect(reopened.seen.unsaved[0].schemaFields).toEqual(["staged"]);
  });

  it("gives a reloaded page the staged content before the pack, and renames that content", async () => {
    const { page, staged, report } = rust();
    staged.set(TABLE, { content: JSON.stringify(["staged"]), revision: 50 });
    staged.set("script\\old.lua", { content: "staged text", revision: 51 });
    const reloaded = page();

    report();
    await new Promise((resolve) => setTimeout(resolve, 0));
    reloaded.api.getPackData(PACK);
    await settle();
    expect(reloaded.seen.log).toEqual(["staged", "packData"]);
    expect(reloaded.seen.unsaved[0].schemaFields).toEqual(["staged"]);
    await expect(reloaded.api.readFileFromPack(PACK, "script\\old.lua")).resolves.toEqual({
      success: true,
      text: "staged text",
    });

    await reloaded.api.saveDBTableEdits(PACK, reloaded.seen.unsaved[0]);
    expect(staged.get(TABLE)!.content).toBe(JSON.stringify(["staged"]));

    await reloaded.api.renamePackedFilesInPack(PACK, [
      { originalPath: "script\\old.lua", newPath: "script\\renamed.lua" },
    ]);
    expect(staged.get("script\\renamed.lua")!.content).toBe("staged text");
  });
});
