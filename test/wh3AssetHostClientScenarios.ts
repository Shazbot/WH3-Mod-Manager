/**
 * Scenario table for the WH3AssetHost serve client, shared by every client implementation.
 *
 * A scenario drives only the public client API plus a `ScenarioHost` controller that plays the part of
 * the WH3AssetHost process. Each client implementation supplies a `ClientScenarioDriver`:
 * `test/wh3AssetHostClient.node.test.ts` wraps today's `Wh3AssetHostClient`; the native adapter gets a
 * second driver and runs the same table unchanged.
 */
import { expect } from "vitest";
import {
  WH3_ASSET_HOST_DDS_TEXTURES_CAPABILITY,
  Wh3AssetHostClientError,
  Wh3AssetHostRemoteError,
  type Wh3AssetHostClient,
  type Wh3AssetHostDecisionAction,
  type Wh3AssetHostDecisionRequest,
} from "../src/wh3AssetHostClient";
import { Wh3AssetHostProtocolError } from "../src/wh3AssetHostProtocol";

/** The public client surface the scenarios may use (production surface plus `shutdown`). */
export type ScenarioClient = Pick<
  Wh3AssetHostClient,
  | "isConnected"
  | "start"
  | "hello"
  | "hasCapability"
  | "initialize"
  | "exportModel"
  | "exportAnimations"
  | "exportModels"
  | "getAnimationCatalog"
  | "exportPaintedVariant"
  | "shutdown"
  | "dispose"
>;

export interface ScenarioClientOptions {
  executablePath?: string;
  pipeName?: string;
  parentProcessId?: number;
  requestTimeoutMs?: number;
  onDecisionRequest?: (
    request: Wh3AssetHostDecisionRequest,
  ) => Wh3AssetHostDecisionAction | Promise<Wh3AssetHostDecisionAction>;
  /** The pipe never accepts a connection, so `start()` only ends through a session failure. */
  pipe?: "available" | "unavailable";
  /** Run the client on a fake clock. Required for `ScenarioHost.advanceTime`. */
  fakeTimers?: boolean;
}

/** One frame the client wrote, decoded: the envelope fields plus everything else in `fields`. */
export interface HostRequest {
  command: string;
  requestId: string;
  fields: Record<string, unknown>;
}

export type SessionFailure =
  | { kind: "Disconnected" }
  | { kind: "ProcessExited"; code: number; stderr?: string }
  | { kind: "Framing" };

export interface ScenarioHost {
  /** What the client launched: executable, pipe name and parent pid (null before `start`). */
  startArguments(): { executablePath: string; pipeName: string; parentProcessId: number } | null;
  /** Resolves with the next request the client sent (decision responses are not requests). */
  nextRequest(): Promise<HostRequest>;
  /** Sends a raw JSON message as the host (a response, or any other frame). */
  reply(response: unknown): void;
  /** Sends a decision request and resolves with the decision response the client wrote back. */
  decide(decisionRequest: unknown): Promise<HostRequest>;
  /** Ends the session the way the host side can: pipe close, process exit, or a framing error. */
  failSession(failure: SessionFailure): Promise<void>;
  /** Advances the fake clock (only with `fakeTimers: true`). */
  advanceTime(milliseconds: number): Promise<void>;
  /** True once the client asked for the host process to be killed. */
  killRequested(): boolean;
  /** Lets queued I/O callbacks run so that anything that was going to happen has happened. */
  settle(): Promise<void>;
}

export interface ClientScenarioDriver {
  readonly name: string;
  createClient(options?: ScenarioClientOptions): { client: ScenarioClient; host: ScenarioHost };
  /** Restores clocks and disposes every client this driver created. */
  cleanup(): void;
}

export interface ClientScenario {
  name: string;
  /** The audit section 10 test, or the audit finding, this scenario covers. */
  covers: string;
  run(driver: ClientScenarioDriver): Promise<void>;
}

const REQUIRED_CAPABILITIES = [
  "hello",
  "initialize",
  "getAnimationCatalog",
  "exportModel",
  "exportModelBatch",
  "exportAnimations",
  "exportPaintedVariant",
  "paintedVariantRgba",
  "paintedVariantSourceOverride",
  "missingSkeletonDecision",
  "shutdown",
];

const helloResult = (capabilities: readonly string[] = REQUIRED_CAPABILITIES, protocolVersion = 1) => ({
  hostVersion: "test-host",
  protocolVersion,
  capabilities: [...capabilities],
  maxFrameBytes: 8 * 1024 * 1024,
});

const okResponse = (request: HostRequest, result: unknown) => ({
  protocolVersion: 1,
  requestId: request.requestId,
  success: true,
  command: request.command,
  result,
  error: null,
});

const exportResult = (primaryFile = "C:\\cache\\preview\\model.glb") => ({
  success: true,
  primaryFile,
  auxiliaryFiles: [],
  warnings: [],
  errors: [],
});

type Outcome<T> = { status: "resolved"; value: T } | { status: "rejected"; error: unknown };

/** Observes a promise without ever leaving a rejection unhandled. */
const track = <T>(promise: Promise<T>) => {
  const tracked = {
    settled: false,
    outcome: promise.then(
      (value): Outcome<T> => {
        tracked.settled = true;
        return { status: "resolved", value };
      },
      (error): Outcome<T> => {
        tracked.settled = true;
        return { status: "rejected", error };
      },
    ),
  };
  return tracked;
};

const resolvedValue = async <T>(tracked: { outcome: Promise<Outcome<T>> }): Promise<T> => {
  const outcome = await tracked.outcome;
  if (outcome.status !== "resolved") throw new Error(`Expected a resolution, got: ${String(outcome.error)}`);
  return outcome.value;
};

const rejection = async (tracked: { outcome: Promise<Outcome<unknown>> }): Promise<unknown> => {
  const outcome = await tracked.outcome;
  if (outcome.status !== "rejected") throw new Error("Expected a rejection.");
  return outcome.error;
};

const expectClientError = (error: unknown, code: string, message: string) => {
  expect(error).toBeInstanceOf(Wh3AssetHostClientError);
  expect(error).toMatchObject({ name: "Wh3AssetHostClientError", code, message });
};

/** Answers the next request with `result` and resolves with that request and the call's value. */
const exchange = async <T>(host: ScenarioHost, call: Promise<T>, result: unknown) => {
  const [request, value] = await Promise.all([
    host.nextRequest().then((next) => {
      host.reply(okResponse(next, result));
      return next;
    }),
    call,
  ]);
  return { request, value };
};

const startHello = async (driver: ClientScenarioDriver, options?: ScenarioClientOptions) => {
  const created = driver.createClient(options);
  await created.client.start();
  return created;
};

/** Advances the fake clock to one millisecond before the timeout, checks nothing fired, then fires it. */
const expireAfter = async (host: ScenarioHost, tracked: { settled: boolean }, timeoutMs: number) => {
  await host.advanceTime(timeoutMs - 1);
  await host.settle();
  expect(tracked.settled).toBe(false);
  await host.advanceTime(1);
};

export const clientScenarios: ClientScenario[] = [
  {
    name: "start launches the host in serve mode for the given pipe and parent pid",
    covers: "test 2 (start arguments, the part a fake backend can assert)",
    async run(driver) {
      const { client, host } = driver.createClient({
        executablePath: "C:\\test\\WH3AssetHost.exe",
        pipeName: "wh3mm-test",
        parentProcessId: 4321,
      });
      expect(host.startArguments()).toBeNull();
      await client.start();
      expect(host.startArguments()).toEqual({
        executablePath: "C:\\test\\WH3AssetHost.exe",
        pipeName: "wh3mm-test",
        parentProcessId: 4321,
      });
      expect(client.isConnected).toBe(true);
      const { value } = await exchange(host, client.hello(), helloResult());
      expect(value).toMatchObject({ hostVersion: "test-host", protocolVersion: 1 });
      client.dispose();
      expect(host.killRequested()).toBe(true);
    },
  },
  {
    name: "correlates concurrent responses by requestId even when they arrive out of order",
    covers: "test 3 (two concurrent public calls, replies reversed; no private request access)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const first = track(client.getAnimationCatalog("first"));
      const second = track(client.getAnimationCatalog("second"));
      const firstRequest = await host.nextRequest();
      const secondRequest = await host.nextRequest();
      expect(firstRequest).toMatchObject({ command: "getAnimationCatalog", fields: { assetPath: "first" } });
      expect(secondRequest).toMatchObject({ command: "getAnimationCatalog", fields: { assetPath: "second" } });
      expect(firstRequest.requestId).not.toBe(secondRequest.requestId);

      host.reply(okResponse(secondRequest, { value: "second" }));
      await expect(resolvedValue(second)).resolves.toEqual({ value: "second" });
      expect(first.settled).toBe(false);
      host.reply(okResponse(firstRequest, { value: "first" }));
      await expect(resolvedValue(first)).resolves.toEqual({ value: "first" });
      client.dispose();
    },
  },
  {
    name: "sends initialize, getAnimationCatalog and exportModel with canonical fields and defaults",
    covers: "test 4",
    async run(driver) {
      const { client, host } = await startHello(driver);

      const initialize = await exchange(
        host,
        client.initialize({ packPaths: ["a.pack", "b.pack"], outputRoot: "C:\\cache" }),
        { outputRoot: "C:\\cache", packPaths: ["a.pack", "b.pack"] },
      );
      const catalog = await exchange(host, client.getAnimationCatalog("variantmeshes\\foo.variantmeshdefinition"), {
        success: true,
        assetPath: "variantmeshes\\foo.variantmeshdefinition",
        skeletonName: "human",
        hasSkeletonFile: true,
        animations: [{ path: "animations\\battle\\human\\stand_idle.anim" }],
        animationDefaults: {
          ground: { path: "animations\\battle\\human\\stand_idle.anim", slot: "STAND_IDLE_1" },
        },
        diagnostics: [],
      });
      const plain = await exchange(
        host,
        client.exportModel({
          assetPath: "variantmeshes\\foo.variantmeshdefinition",
          outputPath: "p\\model.glb",
          variantSelections: [{ slotPath: "root/slot[0]", choiceIndex: 1 }],
        }),
        exportResult(),
      );
      const withContext = await exchange(
        host,
        client.exportModel({
          assetPath: "variantmeshes\\foo.variantmeshdefinition",
          outputPath: "p\\model-with-context.glb",
          animationSelections: [
            {
              path: "animations\\battle\\human\\stand_idle.anim",
              packIndex: 2,
              fragmentPath: "animations\\fragments\\human.fragment",
              metadataPath: "animations\\metadata\\human.meta",
            },
          ],
        }),
        exportResult(),
      );

      expect(initialize.value).toMatchObject({ outputRoot: "C:\\cache", packPaths: ["a.pack", "b.pack"] });
      expect(initialize.request).toMatchObject({
        command: "initialize",
        fields: { packPaths: ["a.pack", "b.pack"], outputRoot: "C:\\cache" },
      });
      expect(initialize.request.fields).not.toHaveProperty("vanillaPackFilesCachePath");
      expect(catalog.value).toMatchObject({
        skeletonName: "human",
        animations: [{ path: "animations\\battle\\human\\stand_idle.anim" }],
        animationDefaults: {
          ground: { path: "animations\\battle\\human\\stand_idle.anim", slot: "STAND_IDLE_1" },
        },
      });
      expect(catalog.request).toMatchObject({
        command: "getAnimationCatalog",
        fields: { assetPath: "variantmeshes\\foo.variantmeshdefinition" },
      });
      expect(plain.request).toMatchObject({
        command: "exportModel",
        fields: {
          assetPath: "variantmeshes\\foo.variantmeshdefinition",
          outputPath: "p\\model.glb",
          animationPaths: [],
          variantSelections: [{ slotPath: "root/slot[0]", choiceIndex: 1 }],
          exportMaterials: true,
          includeSkeleton: true,
          mirrorMesh: true,
        },
      });
      expect(plain.request.fields).not.toHaveProperty("animationSelections");
      expect(plain.request.fields).not.toHaveProperty("ddsTextures");
      expect(withContext.request).toMatchObject({
        command: "exportModel",
        fields: {
          animationPaths: ["animations\\battle\\human\\stand_idle.anim"],
          animationSelections: [
            {
              path: "animations\\battle\\human\\stand_idle.anim",
              packIndex: 2,
              fragmentPath: "animations\\fragments\\human.fragment",
              metadataPath: "animations\\metadata\\human.meta",
            },
          ],
        },
      });
      client.dispose();
    },
  },
  {
    name: "sends initialize with the vanilla pack files cache path only when given",
    covers: "audit section 4 (initialize fields)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const { request } = await exchange(
        host,
        client.initialize({ packPaths: ["a.pack"], outputRoot: "C:\\cache", vanillaPackFilesCachePath: "C:\\v.bin" }),
        { outputRoot: "C:\\cache", packPaths: ["a.pack"] },
      );
      expect(request.fields).toMatchObject({ vanillaPackFilesCachePath: "C:\\v.bin" });
      client.dispose();
    },
  },
  {
    name: "sends ddsTextures only when requested and reports the optional capability after hello",
    covers: "test 5",
    async run(driver) {
      const run = async (capabilities: string[]) => {
        const { client, host } = await startHello(driver);
        const before = client.hasCapability(WH3_ASSET_HOST_DDS_TEXTURES_CAPABILITY);
        await exchange(host, client.hello(), helloResult(capabilities));
        const plain = await exchange(
          host,
          client.exportModel({ assetPath: "a", outputPath: "a.glb" }),
          exportResult("m.glb"),
        );
        const flagged = await exchange(
          host,
          client.exportModel({ assetPath: "a", outputPath: "b.glb", ddsTextures: true }),
          exportResult("m.glb"),
        );
        const batch = await exchange(
          host,
          client.exportModels({ assetPath: "a", items: [{ outputPath: "c.glb" }], ddsTextures: true }),
          { exports: [] },
        );
        const supported = client.hasCapability(WH3_ASSET_HOST_DDS_TEXTURES_CAPABILITY);
        client.dispose();
        return { before, supported, plain: plain.request, flagged: flagged.request, batch: batch.request };
      };

      // An older host without the capability still passes hello(); the flag is optional.
      const older = await run(REQUIRED_CAPABILITIES);
      expect(older.before).toBe(false);
      expect(older.supported).toBe(false);
      const withDds = await run([...REQUIRED_CAPABILITIES, WH3_ASSET_HOST_DDS_TEXTURES_CAPABILITY]);
      expect(withDds.supported).toBe(true);
      expect(withDds.plain.fields).not.toHaveProperty("ddsTextures");
      expect(withDds.flagged).toMatchObject({ command: "exportModel", fields: { ddsTextures: true } });
      expect(withDds.batch).toMatchObject({ command: "exportModelBatch", fields: { ddsTextures: true } });
    },
  },
  {
    name: "sends exportModelBatch with shared options and per-item selections",
    covers: "test 6",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const { request, value } = await exchange(
        host,
        client.exportModels({
          assetPath: "variantmeshes\\foo.variantmeshdefinition",
          items: [
            { outputPath: "batch\\one.glb", variantSelections: [{ slotPath: "root/slot[0]", choiceIndex: 0 }] },
            { outputPath: "batch\\two.glb", variantSelections: [{ slotPath: "root/slot[0]", choiceIndex: 1 }] },
          ],
        }),
        {
          exports: [{ ...exportResult("batch\\one.glb") }, { ...exportResult("batch\\two.glb") }],
        },
      );
      expect(value).toMatchObject({ exports: [{ success: true }, { success: true }] });
      expect(request).toMatchObject({
        command: "exportModelBatch",
        fields: {
          assetPath: "variantmeshes\\foo.variantmeshdefinition",
          animationPaths: [],
          exportMaterials: true,
          includeSkeleton: true,
          mirrorMesh: true,
          items: [
            { outputPath: "batch\\one.glb", variantSelections: [{ slotPath: "root/slot[0]", choiceIndex: 0 }] },
            { outputPath: "batch\\two.glb", variantSelections: [{ slotPath: "root/slot[0]", choiceIndex: 1 }] },
          ],
        },
      });
      client.dispose();
    },
  },
  {
    name: "sends exportAnimations with the clip selections and its defaults",
    covers: "audit section 4 (exportAnimations fields)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const { request } = await exchange(
        host,
        client.exportAnimations({
          assetPath: "variantmeshes\\foo.variantmeshdefinition",
          outputPath: "p\\animations.glb",
          animationSelections: [{ path: "animations\\a.anim", packIndex: 1 }],
        }),
        exportResult("p\\animations.glb"),
      );
      expect(request).toMatchObject({
        command: "exportAnimations",
        fields: {
          assetPath: "variantmeshes\\foo.variantmeshdefinition",
          outputPath: "p\\animations.glb",
          animationSelections: [{ path: "animations\\a.anim", packIndex: 1 }],
          variantSelections: [],
          mirrorMesh: true,
        },
      });
      client.dispose();
    },
  },
  {
    name: "sends exportPaintedVariant with texture source paths and selected VMD choices (10 minute timeout)",
    covers: "test 7 (+ the 600000 ms timeout)",
    async run(driver) {
      const { client, host } = await startHello(driver, { fakeTimers: true });
      const { request, value } = await exchange(
        host,
        client.exportPaintedVariant({
          assetPath: "variantmeshes\\unit.variantmeshdefinition",
          outputDirectory: "painted\\generated",
          variantName: "unit_painted",
          textures: [
            {
              sourceVirtualPath: "variantmeshes\\unit\\body_base_colour.dds",
              rgbaPath: "painted\\input\\body.rgba",
              width: 1024,
              height: 1024,
            },
          ],
          variantSelections: [{ slotPath: "root/slot[0]", choiceIndex: 2 }],
        }),
        {
          success: true,
          variantMeshVirtualPath: "variantmeshes\\unit.variantmeshdefinition",
          files: ["variantmeshes\\whmm_unit_painter\\unit_painted\\textures\\body.dds"],
          warnings: [],
          errors: [],
        },
      );
      expect(value).toMatchObject({
        success: true,
        variantMeshVirtualPath: "variantmeshes\\unit.variantmeshdefinition",
      });
      expect(request).toMatchObject({
        command: "exportPaintedVariant",
        fields: {
          assetPath: "variantmeshes\\unit.variantmeshdefinition",
          outputDirectory: "painted\\generated",
          variantName: "unit_painted",
          textures: [
            {
              sourceVirtualPath: "variantmeshes\\unit\\body_base_colour.dds",
              rgbaPath: "painted\\input\\body.rgba",
              width: 1024,
              height: 1024,
            },
          ],
          variantSelections: [{ slotPath: "root/slot[0]", choiceIndex: 2 }],
        },
      });

      // The painter request waits 10 minutes, not the default 2 minutes.
      const pending = track(
        client.exportPaintedVariant({
          assetPath: "variantmeshes\\unit.variantmeshdefinition",
          outputDirectory: "painted\\generated",
          variantName: "unit_painted",
          textures: [],
        }),
      );
      const second = await host.nextRequest();
      await expireAfter(host, pending, 600_000);
      expectClientError(
        await rejection(pending),
        "RequestTimeout",
        `WH3AssetHost 'exportPaintedVariant' request '${second.requestId}' timed out after 600000 ms.`,
      );
      client.dispose();
    },
  },
  {
    name: "ordinary requests time out after 120000 ms",
    covers: "audit section 3 (default request timeout)",
    async run(driver) {
      const { client, host } = await startHello(driver, { fakeTimers: true });
      const pending = track(client.initialize({ packPaths: ["a.pack"], outputRoot: "C:\\cache" }));
      const request = await host.nextRequest();
      await expireAfter(host, pending, 120_000);
      expectClientError(
        await rejection(pending),
        "RequestTimeout",
        `WH3AssetHost 'initialize' request '${request.requestId}' timed out after 120000 ms.`,
      );
      client.dispose();
    },
  },
  {
    name: "handles a manager decision request while an export is in flight",
    covers: "test 8",
    async run(driver) {
      const onDecisionRequest = async () => "continueWithoutSkeleton" as const;
      const seenDecisions: Wh3AssetHostDecisionRequest[] = [];
      const { client, host } = await startHello(driver, {
        onDecisionRequest: (request) => {
          seenDecisions.push(request);
          return onDecisionRequest();
        },
      });

      const exportCall = track(client.exportModel({ assetPath: "model.rigid_model_v2", outputPath: "model.glb" }));
      const exportRequest = await host.nextRequest();
      const decisionResponse = await host.decide({
        protocolVersion: 1,
        requestId: "decision-1",
        command: "decisionRequest",
        decisionType: "missingSkeleton",
        skeletonName: "missing_skeleton",
        message: "A skeleton is not present.",
      });
      host.reply(okResponse(exportRequest, exportResult()));

      await expect(resolvedValue(exportCall)).resolves.toMatchObject({
        success: true,
        primaryFile: "C:\\cache\\preview\\model.glb",
      });
      expect(seenDecisions).toHaveLength(1);
      expect(seenDecisions[0]).toMatchObject({
        requestId: "decision-1",
        command: "decisionRequest",
        decisionType: "missingSkeleton",
        skeletonName: "missing_skeleton",
        message: "A skeleton is not present.",
      });
      expect(decisionResponse).toMatchObject({
        command: "decisionResponse",
        requestId: "decision-1",
        fields: { success: true, action: "continueWithoutSkeleton" },
      });
      client.dispose();
    },
  },
  {
    name: "answers cancelExport when the decision callback throws, rejects or returns an unknown action",
    covers: "audit section 5 (callback failure gives cancelExport)",
    async run(driver) {
      const callbacks: Array<() => Wh3AssetHostDecisionAction | Promise<Wh3AssetHostDecisionAction>> = [
        () => {
          throw new Error("modal failed");
        },
        () => Promise.reject(new Error("modal failed")),
        () => "somethingElse" as unknown as Wh3AssetHostDecisionAction,
      ];
      for (const callback of callbacks) {
        const { client, host } = await startHello(driver, { onDecisionRequest: callback });
        const exportCall = track(client.exportModel({ assetPath: "m", outputPath: "m.glb" }));
        const exportRequest = await host.nextRequest();
        const decisionResponse = await host.decide({
          protocolVersion: 1,
          requestId: "decision-2",
          command: "decisionRequest",
          decisionType: "missingSkeleton",
          skeletonName: "missing_skeleton",
        });
        expect(decisionResponse).toMatchObject({
          command: "decisionResponse",
          requestId: "decision-2",
          fields: { success: true, action: "cancelExport" },
        });
        host.reply(okResponse(exportRequest, exportResult()));
        await resolvedValue(exportCall);
        client.dispose();
      }
    },
  },
  {
    name: "answers cancelExport when no decision callback is installed",
    covers: "audit section 5 (missing callback gives cancelExport)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const exportCall = track(client.exportModel({ assetPath: "m", outputPath: "m.glb" }));
      const exportRequest = await host.nextRequest();
      const decisionResponse = await host.decide({
        protocolVersion: 1,
        requestId: "decision-3",
        command: "decisionRequest",
        decisionType: "missingSkeleton",
        skeletonName: "missing_skeleton",
      });
      expect(decisionResponse.fields).toMatchObject({ success: true, action: "cancelExport" });
      host.reply(okResponse(exportRequest, exportResult()));
      await resolvedValue(exportCall);
      client.dispose();
    },
  },
  {
    name: "preserves host error code, details, request id, command and result",
    covers: "test 9",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const call = track(client.exportModel({ assetPath: "missing", outputPath: "x.glb" }));
      const request = await host.nextRequest();
      host.reply({
        protocolVersion: 1,
        requestId: request.requestId,
        success: false,
        command: request.command,
        result: { errors: [{ code: "AssetNotFound" }] },
        error: { code: "AssetNotFound", message: "missing", details: "detail" },
      });
      const error = await rejection(call);
      expect(error).toBeInstanceOf(Wh3AssetHostRemoteError);
      expect(error).toMatchObject({
        name: "Wh3AssetHostRemoteError",
        code: "AssetNotFound",
        message: "missing",
        details: "detail",
        requestId: request.requestId,
        command: "exportModel",
        result: { errors: [{ code: "AssetNotFound" }] },
      });
      // A host error does not tear the session down.
      expect(client.isConnected).toBe(true);

      const bare = track(client.getAnimationCatalog("x"));
      const bareRequest = await host.nextRequest();
      host.reply({
        protocolVersion: 1,
        requestId: bareRequest.requestId,
        success: false,
        command: "getAnimationCatalog",
      });
      expect(await rejection(bare)).toMatchObject({
        name: "Wh3AssetHostRemoteError",
        code: "RequestFailed",
        message: "WH3AssetHost request failed.",
        requestId: bareRequest.requestId,
        command: "getAnimationCatalog",
      });
      client.dispose();
    },
  },
  {
    name: "rejects hello when the bundled host is missing a required capability",
    covers: "test 10",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const call = track(client.hello());
      const request = await host.nextRequest();
      host.reply(
        okResponse(request, helloResult(["hello", "initialize", "exportModel", "missingSkeletonDecision", "shutdown"])),
      );
      expectClientError(
        await rejection(call),
        "MissingCapabilities",
        "WH3AssetHost is missing required capabilities: getAnimationCatalog, exportModelBatch, exportAnimations, exportPaintedVariant, paintedVariantRgba, paintedVariantSourceOverride.",
      );
      client.dispose();
    },
  },
  {
    name: "rejects a pre-RGBA painted-variant host even when the older painter capability exists",
    covers: "test 11",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const call = track(client.hello());
      const request = await host.nextRequest();
      host.reply(
        okResponse(
          request,
          helloResult([
            "hello",
            "initialize",
            "getAnimationCatalog",
            "exportModel",
            "exportModelBatch",
            "exportPaintedVariant",
            "missingSkeletonDecision",
            "shutdown",
          ]),
        ),
      );
      expectClientError(
        await rejection(call),
        "MissingCapabilities",
        "WH3AssetHost is missing required capabilities: exportAnimations, paintedVariantRgba, paintedVariantSourceOverride.",
      );
      client.dispose();
    },
  },
  {
    name: "rejects a painter host that cannot override the source VMD path",
    covers: "test 12",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const call = track(client.hello());
      const request = await host.nextRequest();
      host.reply(
        okResponse(
          request,
          helloResult([
            "hello",
            "initialize",
            "getAnimationCatalog",
            "exportModel",
            "exportModelBatch",
            "exportPaintedVariant",
            "paintedVariantRgba",
            "missingSkeletonDecision",
            "shutdown",
          ]),
        ),
      );
      expectClientError(
        await rejection(call),
        "MissingCapabilities",
        "WH3AssetHost is missing required capabilities: exportAnimations, paintedVariantSourceOverride.",
      );
      client.dispose();
    },
  },
  {
    name: "rejects hello when the host reports an incompatible protocol",
    covers: "test 13",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const call = track(client.hello());
      const request = await host.nextRequest();
      host.reply(okResponse(request, helloResult(REQUIRED_CAPABILITIES, 2)));
      expectClientError(
        await rejection(call),
        "ProtocolVersionMismatch",
        "WH3AssetHost did not report protocol version 1.",
      );
      client.dispose();
    },
  },
  {
    name: "rejects a hello without a capability list",
    covers: "audit section 2 (MalformedHello)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const call = track(client.hello());
      const request = await host.nextRequest();
      host.reply(okResponse(request, { hostVersion: "x", protocolVersion: 1, maxFrameBytes: 1 }));
      expectClientError(await rejection(call), "MalformedHello", "WH3AssetHost hello response has no capability list.");
      client.dispose();
    },
  },
  {
    name: "rejects pending requests when the pipe closes",
    covers: "test 14",
    async run(driver) {
      const { client, host } = await startHello(driver, { requestTimeoutMs: 1000 });
      const pending = track(client.hello());
      await host.nextRequest();
      await host.failSession({ kind: "Disconnected" });
      expectClientError(await rejection(pending), "Disconnected", "WH3AssetHost pipe closed.");
      expect(client.isConnected).toBe(false);
      expectClientError(await rejection(track(client.hello())), "NotConnected", "WH3AssetHost is not connected.");
      client.dispose();
    },
  },
  {
    name: "surfaces unexpected process exit during start with the captured stderr",
    covers: "test 15",
    async run(driver) {
      const { client, host } = driver.createClient({ pipe: "unavailable" });
      const start = track(client.start());
      await host.failSession({ kind: "ProcessExited", code: 3, stderr: "fatal startup error" });
      expectClientError(
        await rejection(start),
        "ProcessExited",
        "WH3AssetHost exited unexpectedly (code 3, signal none).\nfatal startup error",
      );
      expect(client.isConnected).toBe(false);
    },
  },
  {
    name: "fails the pending requests with ProcessExited when the host dies mid-request",
    covers: "audit section 2 (ProcessExited with stderr tail)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const first = track(client.hello());
      const second = track(client.getAnimationCatalog("a"));
      await host.nextRequest();
      await host.nextRequest();
      await host.failSession({ kind: "ProcessExited", code: 7, stderr: "  crash dump  \n" });
      const message = "WH3AssetHost exited unexpectedly (code 7, signal none).\ncrash dump";
      expectClientError(await rejection(first), "ProcessExited", message);
      expectClientError(await rejection(second), "ProcessExited", message);
      expect(client.isConnected).toBe(false);
      client.dispose();
    },
  },
  {
    name: "times out an unanswered request, keeps the session usable and ignores the late reply",
    covers: "test 16 (RequestTimeout, session survives)",
    async run(driver) {
      const { client, host } = await startHello(driver, { requestTimeoutMs: 25, fakeTimers: true });
      const slow = track(client.hello());
      const slowRequest = await host.nextRequest();
      await expireAfter(host, slow, 25);
      expectClientError(
        await rejection(slow),
        "RequestTimeout",
        `WH3AssetHost 'hello' request '${slowRequest.requestId}' timed out after 25 ms.`,
      );
      expect(client.isConnected).toBe(true);

      // The host answering late must not disturb anything.
      host.reply(okResponse(slowRequest, helloResult()));
      await host.settle();
      expect(client.isConnected).toBe(true);

      const { value } = await exchange(host, client.hello(), helloResult());
      expect(value).toMatchObject({ hostVersion: "test-host" });
      client.dispose();
    },
  },
  {
    name: "sends shutdown and ignores the host's expected process exit afterwards",
    covers: "test 17",
    async run(driver) {
      const { client, host } = await startHello(driver);
      await exchange(host, client.shutdown(), { shuttingDown: true });
      await host.failSession({ kind: "ProcessExited", code: 0 });

      expect(client.isConnected).toBe(false);
      // The expected exit leaves no sticky failure behind: later requests are plain NotConnected.
      expectClientError(await rejection(track(client.hello())), "NotConnected", "WH3AssetHost is not connected.");
    },
  },
  {
    name: "shutdown rejects the other pending requests with Shutdown",
    covers: "audit section 2 (Shutdown) and section 12 item 1 context",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const other = track(client.getAnimationCatalog("other"));
      const otherRequest = await host.nextRequest();
      const shutdown = track(client.shutdown());
      const shutdownRequest = await host.nextRequest();
      expect(otherRequest.command).toBe("getAnimationCatalog");
      expect(shutdownRequest.command).toBe("shutdown");

      host.reply(okResponse(shutdownRequest, { shuttingDown: true }));
      await resolvedValue(shutdown);
      expectClientError(await rejection(other), "Shutdown", "WH3AssetHost client shut down.");
      expect(client.isConnected).toBe(false);
    },
  },
  {
    name: "reports protocol framing failures as client failures",
    covers: "test 18 (instanceof Wh3AssetHostProtocolError)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const pending = track(client.hello());
      await host.nextRequest();
      await host.failSession({ kind: "Framing" });
      const error = await rejection(pending);
      expect(error).toBeInstanceOf(Wh3AssetHostProtocolError);
      expect(error).toMatchObject({
        name: "Wh3AssetHostProtocolError",
        code: "EmptyFrame",
        message: "A frame payload must contain at least one byte.",
      });
      expect(client.isConnected).toBe(false);
      client.dispose();
    },
  },
  {
    name: "rejects use before start",
    covers: "test 19",
    async run(driver) {
      const { client } = driver.createClient();
      expect(client.isConnected).toBe(false);
      expectClientError(await rejection(track(client.hello())), "NotConnected", "WH3AssetHost is not connected.");
      expectClientError(
        await rejection(track(client.initialize({ packPaths: [], outputRoot: "x" }))),
        "NotConnected",
        "WH3AssetHost is not connected.",
      );
      expect(client.hasCapability(WH3_ASSET_HOST_DDS_TEXTURES_CAPABILITY)).toBe(false);
    },
  },
  {
    name: "dispose rejects every pending request with Disposed and acts synchronously",
    covers: "audit section 2 (Disposed) and section 6 (synchronous dispose)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const first = track(client.getAnimationCatalog("a"));
      const second = track(client.hello());
      await host.nextRequest();
      await host.nextRequest();
      expect(client.isConnected).toBe(true);
      expect(host.killRequested()).toBe(false);

      client.dispose();
      // Nothing has been awaited since dispose(): both effects must already be visible.
      expect(client.isConnected).toBe(false);
      expect(host.killRequested()).toBe(true);

      const message = "WH3AssetHost client was disposed.";
      expectClientError(await rejection(first), "Disposed", message);
      expectClientError(await rejection(second), "Disposed", message);
      expect(() => client.dispose()).not.toThrow();
      expectClientError(await rejection(track(client.hello())), "NotConnected", "WH3AssetHost is not connected.");
    },
  },
  {
    name: "ignores a reply with an unknown requestId",
    covers: "audit section 2 (late and unknown replies are ignored)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const pending = track(client.getAnimationCatalog("a"));
      const request = await host.nextRequest();

      host.reply({
        protocolVersion: 1,
        requestId: "does-not-exist",
        success: true,
        command: "getAnimationCatalog",
        result: { stray: true },
        error: null,
      });
      await host.settle();
      expect(pending.settled).toBe(false);
      expect(client.isConnected).toBe(true);

      host.reply(okResponse(request, { value: "answer" }));
      await expect(resolvedValue(pending)).resolves.toEqual({ value: "answer" });
      client.dispose();
    },
  },
  {
    name: "a response with the wrong protocolVersion rejects only its own request",
    covers: "audit section 2 (ProtocolVersionMismatch, response form)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      const first = track(client.getAnimationCatalog("first"));
      const second = track(client.getAnimationCatalog("second"));
      const firstRequest = await host.nextRequest();
      const secondRequest = await host.nextRequest();

      host.reply({ ...okResponse(firstRequest, { value: "first" }), protocolVersion: 2 });
      expectClientError(
        await rejection(first),
        "ProtocolVersionMismatch",
        "WH3AssetHost response used protocol version 2; expected 1.",
      );
      expect(second.settled).toBe(false);
      expect(client.isConnected).toBe(true);

      host.reply(okResponse(secondRequest, { value: "second" }));
      await expect(resolvedValue(second)).resolves.toEqual({ value: "second" });
      client.dispose();
    },
  },
  {
    name: "a malformed decision request fails every pending request with MalformedDecisionRequest",
    covers: "audit section 2 (MalformedDecisionRequest)",
    async run(driver) {
      const malformed = [
        { protocolVersion: 1, requestId: "d", command: "decisionRequest", decisionType: "other", skeletonName: "s" },
        {
          protocolVersion: 1,
          requestId: "",
          command: "decisionRequest",
          decisionType: "missingSkeleton",
          skeletonName: "s",
        },
        {
          protocolVersion: 2,
          requestId: "d",
          command: "decisionRequest",
          decisionType: "missingSkeleton",
          skeletonName: "s",
        },
        { protocolVersion: 1, requestId: "d", command: "decisionRequest", decisionType: "missingSkeleton" },
      ];
      for (const decisionRequest of malformed) {
        const { client, host } = await startHello(driver);
        const first = track(client.getAnimationCatalog("a"));
        const second = track(client.hello());
        await host.nextRequest();
        await host.nextRequest();

        host.reply(decisionRequest);
        const message = "WH3AssetHost decision request was malformed.";
        expectClientError(await rejection(first), "MalformedDecisionRequest", message);
        expectClientError(await rejection(second), "MalformedDecisionRequest", message);
        expect(client.isConnected).toBe(false);
        client.dispose();
      }
    },
  },
  {
    name: "a malformed response fails every pending request with MalformedResponse",
    covers: "audit section 2 (MalformedResponse)",
    async run(driver) {
      const cases: Array<[unknown, string]> = [
        ["not an object", "WH3AssetHost response was not an object."],
        [{ requestId: "1", success: true }, "WH3AssetHost response was missing envelope fields."],
      ];
      for (const [response, message] of cases) {
        const { client, host } = await startHello(driver);
        const pending = track(client.hello());
        await host.nextRequest();
        host.reply(response);
        expectClientError(await rejection(pending), "MalformedResponse", message);
        expect(client.isConnected).toBe(false);
        client.dispose();
      }
    },
  },
  {
    name: "a host exit after start and before the first request gives NotConnected",
    covers: "audit section 12 item 3 (pinned: today's behaviour, not the session's ProcessExited)",
    async run(driver) {
      const { client, host } = await startHello(driver);
      await host.failSession({ kind: "ProcessExited", code: 1, stderr: "boom" });
      expect(client.isConnected).toBe(false);
      // Audit section 12 item 3: the exit has nothing pending to reject, and the cause is not kept
      // for later requests, so the first request reports NotConnected rather than ProcessExited.
      expectClientError(await rejection(track(client.hello())), "NotConnected", "WH3AssetHost is not connected.");
      client.dispose();
    },
  },
];
