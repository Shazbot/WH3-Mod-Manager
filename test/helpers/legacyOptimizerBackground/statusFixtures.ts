import type {
  WorkshopStagingOptimizerContext,
  WorkshopStagingOptimizerResult,
} from "../../../src/utility/workshopModStaging";
import {
  BackgroundOptimizer,
  type BackgroundPass,
  type BackgroundStatus,
} from "./background";

// Scripted pass: pins BackgroundOptimizer (autoSchedule:false, the production setting) status/log order.
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((r) => setImmediate(r));
};
const mod = (name: string) => ({
  name,
  path: `C:\\mods\\${name}`,
  sourceFingerprint: { size: 1, mtimeMs: 1 },
});
const abortErr = () =>
  Object.assign(new Error("aborted"), { name: "AbortError" });

interface Opts {
  jobs?: string[];
  considered?: number;
  undefinedPlan?: boolean;
  planGate?: boolean;
  noRelease?: boolean;
  planThrows?: string;
}
function world(opts: Opts = {}) {
  const t: string[] = [];
  let gameRunning = false;
  const pending = new Map<
    string,
    {
      resolve: (r: WorkshopStagingOptimizerResult) => void;
      reject: (e: unknown) => void;
      ctx: WorkshopStagingOptimizerContext;
    }
  >();
  let planResolve: (() => void) | undefined;
  const o: Opts = { ...opts };
  const bg = new BackgroundOptimizer<string>({
    autoSchedule: false,
    isGameRunning: () => gameRunning,
    log: (m) => t.push("LOG " + m),
    onStatus: (s: BackgroundStatus) => t.push("S " + JSON.stringify(s)),
    afterJob: async () => {
      t.push("AFTERJOB");
    },
    plan: async (snap, signal): Promise<BackgroundPass | undefined> => {
      t.push("PLAN " + snap);
      if (o.planGate) {
        await new Promise<void>((res, rej) => {
          planResolve = res;
          signal.addEventListener("abort", () => rej(abortErr()), {
            once: true,
          });
        });
      }
      if (o.planThrows) throw new Error(o.planThrows);
      if (o.undefinedPlan) return undefined;
      const names = o.jobs ?? [];
      return {
        considered: o.considered ?? names.length,
        jobs: names.map((n) => ({
          mod: mod(n),
          plan: { key: "k-" + n, cached: false },
        })),
        produce: (m, _p, ctx) =>
          new Promise<WorkshopStagingOptimizerResult>((resolve, reject) => {
            t.push("PRODUCE " + m.name);
            ctx.signal?.addEventListener("abort", () => reject(abortErr()), {
              once: true,
            });
            pending.set(m.name, { resolve, reject, ctx });
          }),
        release: o.noRelease
          ? undefined
          : async () => {
              t.push("RELEASE");
            },
        describe: (j, r) => `D ${j.mod.name} ${r.status}`,
      };
    },
  });
  return {
    t,
    bg,
    o,
    setGame(v: boolean) {
      gameRunning = v;
    },
    openPlan() {
      planResolve?.();
    },
    ok: (n: string) =>
      pending
        .get(n)
        ?.resolve({
          status: "ready",
          packPath: "p",
          fromCache: false,
          warnings: [],
        }),
    fail: (n: string) =>
      pending
        .get(n)
        ?.resolve({ status: "failed", message: "boom", warnings: [] }),
    throwErr: (n: string) => pending.get(n)?.reject(new Error("host crashed")),
    abortJob: (n: string) => pending.get(n)?.reject(abortErr()),
    progress: (n: string, f: number, stage = "Optimizing") =>
      pending.get(n)?.ctx.onProgress({ stage, fraction: f }),
    mark(s: string) {
      t.push("-- " + s);
    },
  };
}

export const buildStatusSequences = async () => {
  const out: Record<string, { timeline: string[]; extra?: unknown }> = {};
  const sc = async (
    name: string,
    fn: () => Promise<{ t: string[]; extra?: unknown }>,
  ) => {
    const result = await fn();
    out[name] = {
      timeline: result.t,
      ...(result.extra ? { extra: result.extra } : {}),
    };
  };
  // ---- runNow
  await sc("runNow.noSnapshot", async () => {
    const w = world();
    const r = await w.bg.runNow();
    return { t: w.t, extra: { result: r } };
  });
  await sc("runNow.planUndefined", async () => {
    const w = world({ undefinedPlan: true });
    w.bg.notifyChange("s");
    w.mark("runNow");
    const r = await w.bg.runNow();
    w.mark("done");
    return { t: w.t, extra: { result: r, status: w.bg.getStatus() } };
  });
  await sc("runNow.nothingToDo.considered3", async () => {
    const w = world({ jobs: [], considered: 3 });
    w.bg.notifyChange("s");
    w.mark("runNow");
    const r = await w.bg.runNow();
    return { t: w.t, extra: { result: r, status: w.bg.getStatus() } };
  });
  await sc("runNow.nothingToDo.considered0", async () => {
    const w = world({ jobs: [], considered: 0 });
    w.bg.notifyChange("s");
    w.mark("runNow");
    const r = await w.bg.runNow();
    return { t: w.t, extra: { result: r, status: w.bg.getStatus() } };
  });
  await sc("runNow.threeJobsAllOk", async () => {
    const w = world({ jobs: ["a.pack", "b.pack", "c.pack"], considered: 5 });
    w.bg.notifyChange("s");
    w.mark("runNow");
    const p = w.bg.runNow();
    await flush();
    w.progress("a.pack", 0.5);
    w.progress("a.pack", 1, "Restoring");
    w.ok("a.pack");
    await flush();
    w.ok("b.pack");
    await flush();
    w.progress("c.pack", 0.25);
    w.ok("c.pack");
    const r = await p;
    return { t: w.t, extra: { result: r, status: w.bg.getStatus() } };
  });
  await sc("runNow.oneFailedJob", async () => {
    const w = world({ jobs: ["a.pack", "b.pack", "c.pack"], considered: 3 });
    w.bg.notifyChange("s");
    w.mark("runNow");
    const p = w.bg.runNow();
    await flush();
    w.ok("a.pack");
    await flush();
    w.fail("b.pack");
    await flush();
    w.ok("c.pack");
    const r = await p;
    return { t: w.t, extra: { result: r, status: w.bg.getStatus() } };
  });
  await sc("runNow.jobThrows", async () => {
    const w = world({ jobs: ["a.pack", "b.pack"] });
    w.bg.notifyChange("s");
    w.mark("runNow");
    const p = w.bg.runNow();
    await flush();
    w.throwErr("a.pack");
    await flush();
    w.ok("b.pack");
    const r = await p;
    return { t: w.t, extra: { result: r, status: w.bg.getStatus() } };
  });
  await sc("runNow.planThrows", async () => {
    const w = world({ planThrows: "no host" });
    w.bg.notifyChange("s");
    const r = await w.bg.runNow();
    return { t: w.t, extra: { result: r, status: w.bg.getStatus() } };
  });
  // ---- runNow guards
  await sc("runNow.whilePassRunning", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("second runNow");
    const r2 = await w.bg.runNow();
    w.ok("a.pack");
    const r1 = await p;
    return { t: w.t, extra: { second: r2, first: r1 } };
  });
  await sc("runNow.whilePlanning", async () => {
    const w = world({ jobs: ["a.pack"], planGate: true });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("second runNow");
    const r2 = await w.bg.runNow();
    w.openPlan();
    await flush();
    w.ok("a.pack");
    const r1 = await p;
    return { t: w.t, extra: { second: r2, first: r1 } };
  });
  await sc("runNow.launchActive", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s");
    w.bg.setLaunchActive(true);
    const r = await w.bg.runNow();
    return { t: w.t, extra: { result: r } };
  });
  await sc("runNow.gameRunning", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s");
    w.setGame(true);
    const r = await w.bg.runNow();
    return { t: w.t, extra: { result: r } };
  });
  // ---- cancel / stop
  await sc("cancel.idle", async () => {
    const w = world();
    w.bg.notifyChange("s");
    w.mark("cancel");
    w.bg.cancel();
    return { t: w.t };
  });
  await sc("cancel.duringPlanning", async () => {
    const w = world({ jobs: ["a.pack"], planGate: true });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("cancel");
    w.bg.cancel();
    const r = await p;
    return { t: w.t, extra: { runNow: r, status: w.bg.getStatus() } };
  });
  await sc("cancel.duringJob", async () => {
    const w = world({ jobs: ["a.pack", "b.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.progress("a.pack", 0.4);
    w.mark("cancel");
    w.bg.cancel();
    const r = await p;
    return { t: w.t, extra: { runNow: r, status: w.bg.getStatus() } };
  });
  await sc("stop.duringPlanning", async () => {
    const w = world({ jobs: ["a.pack"], planGate: true });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("stop");
    await w.bg.stop();
    w.mark("stop resolved");
    const r = await p;
    return { t: w.t, extra: { runNow: r } };
  });
  await sc("stop.duringJob", async () => {
    const w = world({ jobs: ["a.pack", "b.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("stop");
    await w.bg.stop();
    w.mark("stop resolved");
    const r = await p;
    return { t: w.t, extra: { runNow: r } };
  });
  await sc("stop.idle", async () => {
    const w = world();
    w.bg.notifyChange("s");
    w.mark("stop");
    await w.bg.stop();
    w.mark("stop resolved");
    return { t: w.t };
  });
  // ---- notifyChange
  await sc("notifyChange.idleSnapshot", async () => {
    const w = world();
    w.bg.notifyChange("a");
    w.bg.notifyChange("b");
    w.bg.notifyChange(undefined);
    return { t: w.t, extra: { status: w.bg.getStatus() } };
  });
  await sc("notifyChange.duringPlanning", async () => {
    const w = world({ jobs: ["a.pack"], planGate: true });
    w.bg.notifyChange("s1");
    const p = w.bg.runNow();
    await flush();
    w.mark("notifyChange s2");
    w.bg.notifyChange("s2");
    const r = await p;
    return { t: w.t, extra: { runNow: r, status: w.bg.getStatus() } };
  });
  await sc("notifyChange.duringJob", async () => {
    const w = world({ jobs: ["a.pack", "b.pack"] });
    w.bg.notifyChange("s1");
    const p = w.bg.runNow();
    await flush();
    w.progress("a.pack", 0.3);
    w.mark("notifyChange s2");
    w.bg.notifyChange("s2");
    const r = await p;
    return { t: w.t, extra: { runNow: r, status: w.bg.getStatus() } };
  });
  await sc("notifyChange.undefinedDuringJob", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s1");
    const p = w.bg.runNow();
    await flush();
    w.mark("notifyChange undefined");
    w.bg.notifyChange(undefined);
    const r = await p;
    return { t: w.t, extra: { runNow: r, status: w.bg.getStatus() } };
  });
  await sc("notifyChange.afterUpToDate", async () => {
    const w = world({ jobs: [], considered: 2 });
    w.bg.notifyChange("s1");
    await w.bg.runNow();
    w.mark("notifyChange s1 again (identity change)");
    w.bg.notifyChange("s1");
    return { t: w.t, extra: { status: w.bg.getStatus() } };
  });
  // ---- launch
  await sc("launch.noJob.idle", async () => {
    const w = world();
    w.bg.notifyChange("s");
    w.mark("setLaunchActive true");
    w.bg.setLaunchActive(true);
    w.mark("setLaunchActive false");
    w.bg.setLaunchActive(false);
    return { t: w.t };
  });
  await sc("launch.noJob.planning", async () => {
    const w = world({ jobs: ["a.pack"], planGate: true });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("setLaunchActive true");
    w.bg.setLaunchActive(true);
    const r = await p;
    w.mark("setLaunchActive false");
    w.bg.setLaunchActive(false);
    return { t: w.t, extra: { runNow: r, status: w.bg.getStatus() } };
  });
  await sc("launch.jobRunning.jobFinishesOk", async () => {
    const w = world({ jobs: ["a.pack", "b.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("setLaunchActive true");
    w.bg.setLaunchActive(true);
    await flush();
    w.mark("job a ok");
    w.ok("a.pack");
    const r = await p;
    w.mark("setLaunchActive false");
    w.bg.setLaunchActive(false);
    return { t: w.t, extra: { runNow: r, status: w.bg.getStatus() } };
  });
  await sc("launch.jobRunning.jobPreempted", async () => {
    const w = world({ jobs: ["a.pack", "b.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("setLaunchActive true");
    w.bg.setLaunchActive(true);
    w.mark("preempt (produce rejects AbortError: backend CANCELLED)");
    w.abortJob("a.pack");
    const r = await p;
    w.mark("setLaunchActive false");
    w.bg.setLaunchActive(false);
    return { t: w.t, extra: { runNow: r } };
  });
  await sc("launch.preempted.thenRunNow", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.bg.setLaunchActive(true);
    w.abortJob("a.pack");
    await p;
    w.bg.setLaunchActive(false);
    w.mark("runNow after launch");
    w.o.jobs = [];
    w.o.considered = 1;
    const r = await w.bg.runNow();
    return { t: w.t, extra: { r } };
  });
  await sc("cancel.thenRunNow", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.bg.cancel();
    await p;
    w.mark("runNow after cancel");
    w.o.jobs = [];
    w.o.considered = 1;
    const r = await w.bg.runNow();
    return { t: w.t, extra: { r } };
  });
  // ---- game running
  await sc("game.idleStartStop", async () => {
    const w = world();
    w.bg.notifyChange("s");
    w.mark("game true");
    w.bg.gameRunningChanged(true);
    w.mark("game true again");
    w.bg.gameRunningChanged(true);
    w.mark("game false");
    w.bg.gameRunningChanged(false);
    return { t: w.t };
  });
  await sc("game.noSnapshot", async () => {
    const w = world();
    w.bg.gameRunningChanged(true);
    w.bg.gameRunningChanged(false);
    return { t: w.t };
  });
  await sc("game.duringPlanning", async () => {
    const w = world({ jobs: ["a.pack"], planGate: true });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("game true");
    w.setGame(true);
    w.bg.gameRunningChanged(true);
    const r = await p;
    w.mark("game false");
    w.setGame(false);
    w.bg.gameRunningChanged(false);
    return { t: w.t, extra: { runNow: r, status: w.bg.getStatus() } };
  });
  await sc("game.duringJob", async () => {
    const w = world({ jobs: ["a.pack", "b.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.progress("a.pack", 0.2);
    w.mark("game true");
    w.setGame(true);
    w.bg.gameRunningChanged(true);
    const r = await p;
    w.mark("game false");
    w.setGame(false);
    w.bg.gameRunningChanged(false);
    w.mark("runNow again");
    const p2 = w.bg.runNow();
    await flush();
    w.ok("a.pack");
    await flush();
    w.ok("b.pack");
    const r2 = await p2;
    return {
      t: w.t,
      extra: { first: r, second: r2, status: w.bg.getStatus() },
    };
  });
  await sc("game.gameStartedAfterJobsFinishRace", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.mark("game true (gameWasRunning only)");
    w.bg.gameRunningChanged(true);
    w.mark("job a finishes (aborted already)");
    const r = await p;
    return { t: w.t, extra: { runNow: r } };
  });
  await sc("game.afterPass", async () => {
    const w = world({ jobs: [], considered: 1 });
    w.bg.notifyChange("s");
    await w.bg.runNow();
    w.mark("game true");
    w.bg.gameRunningChanged(true);
    w.mark("game false");
    w.bg.gameRunningChanged(false);
    return { t: w.t };
  });
  await sc("game.runningWhenRunNowStartsButGameWasRunningFlag", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s");
    w.setGame(true);
    w.mark("runNow (isGameRunning true)");
    const r = await w.bg.runNow();
    return { t: w.t, extra: { result: r } };
  });
  // ---- markStale
  await sc("markStale.notUpToDate", async () => {
    const w = world();
    w.bg.notifyChange("s");
    w.mark("markStale");
    w.bg.markStale();
    return { t: w.t };
  });
  await sc("markStale.upToDate", async () => {
    const w = world({ jobs: [], considered: 1 });
    w.bg.notifyChange("s");
    await w.bg.runNow();
    w.mark("markStale");
    w.bg.markStale();
    w.mark("markStale again");
    w.bg.markStale();
    return { t: w.t, extra: { status: w.bg.getStatus() } };
  });
  await sc("markStale.duringRunningJobAfterUpToDate", async () => {
    const w = world({ jobs: ["a.pack"] });
    w.bg.notifyChange("s");
    const p = w.bg.runNow();
    await flush();
    w.progress("a.pack", 0.5);
    w.mark("markStale (upToDate false, no publish)");
    w.bg.markStale();
    w.ok("a.pack");
    await p;
    return { t: w.t };
  });
  // ---- misc
  await sc("release.skippedWhenLaunchActiveAtPassEnd", async () => {
    const w = world({ jobs: [], considered: 2 });
    w.bg.notifyChange("s");
    w.bg.setLaunchActive(true);
    w.mark("launch active; runNow refused");
    const r = await w.bg.runNow();
    return { t: w.t, extra: { r } };
  });
  return out;
};
