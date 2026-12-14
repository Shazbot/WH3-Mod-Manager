import * as fs from "node:fs";

// Fakes the app-control harness plugs into server.ts (electron, node:net, gameProcess, campaignLoadTiming).
// No src imports here: the test file's vi.mock factories load this module, and importing server.ts or its
// dependencies would deadlock on the mocks that are still resolving.

export type Listener = (...args: unknown[]) => void;

/** One fake connection. The harness feeds `data` and records every write. */
export class FakeSocket {
  destroyed = false;
  writes: string[] = [];
  private listeners = new Map<string, Listener[]>();
  onWrite?: (text: string) => void;
  onDestroy?: () => void;
  setEncoding() {
    return this;
  }
  on(event: string, listener: Listener) {
    this.listeners.set(event, [...(this.listeners.get(event) ?? []), listener]);
    return this;
  }
  emit(event: string, ...args: unknown[]) {
    for (const listener of this.listeners.get(event) ?? []) listener(...args);
  }
  write(text: string) {
    this.writes.push(text);
    this.onWrite?.(text);
    return true;
  }
  destroy() {
    this.destroyed = true;
    this.onDestroy?.();
  }
}

export interface ListenPlan {
  /** What server.listen does: succeed, or fail with an error code/message. */
  mode: "ok" | "eaddrinuse-live" | "eaddrinuse-stale" | "error";
  message?: string;
}

export const W = {
  listenPlan: { mode: "ok" } as ListenPlan,
  onConnection: undefined as ((socket: FakeSocket) => void) | undefined,
  listens: [] as string[],
  closes: 0,
  probes: [] as string[],
  quitHandlers: [] as Array<() => void>,
  ipcHandlers: new Map<string, Listener>(),
  userData: "",
  isPackaged: false,
  hooks: {
    findGameProcessIds: (async (_name: string) => []) as (name: string) => Promise<number[]>,
    terminateGameProcess: (async (_name: string) => undefined) as (name: string) => Promise<unknown>,
    waitForCampaignLoadTime: (async () => ({ measured: false, reason: "unset" })) as (
      options: Record<string, unknown>,
    ) => Promise<unknown>,
    /** webContents.send for the fake window. */
    send: (_channel: string, _request: unknown) => undefined as void,
  },
};

export const electronModule = {
  app: {
    getVersion: () => "9.9.9-test",
    get isPackaged() {
      return W.isPackaged;
    },
    getPath: () => W.userData,
    once: (_event: string, handler: () => void) => {
      W.quitHandlers.push(handler);
    },
  },
  ipcMain: {
    on: (channel: string, handler: Listener) => {
      W.ipcHandlers.set(channel, handler);
    },
  },
};

export const gameProcessModule = {
  findGameProcessIds: (name: string) => W.hooks.findGameProcessIds(name),
  terminateGameProcess: (name: string) => W.hooks.terminateGameProcess(name),
};

export const campaignModule = {
  waitForCampaignLoadTime: (options: Record<string, unknown>) => W.hooks.waitForCampaignLoadTime(options),
};

type Handler = Listener;
const makeServer = () => {
  const handlers = new Map<string, Handler[]>();
  const server = {
    once(event: string, handler: Handler) {
      handlers.set(event, [...(handlers.get(event) ?? []), handler]);
      return server;
    },
    listen(endpoint: string, callback: () => void) {
      W.listens.push(endpoint);
      const plan = W.listenPlan;
      if (plan.mode === "ok") {
        // A real listen creates the socket file; server.ts chmods it afterwards on unix.
        if (process.platform !== "win32") fs.writeFileSync(endpoint, "");
        callback();
        return server;
      }
      const code = plan.mode === "error" ? "EACCES" : "EADDRINUSE";
      const error = Object.assign(new Error(plan.message ?? `listen ${code}: simulated ${endpoint}`), { code });
      const once = handlers.get("error") ?? [];
      handlers.delete("error");
      for (const handler of once) handler(error);
      return server;
    },
    close() {
      W.closes++;
    },
  };
  return server;
};

export const netModule = {
  createServer: (onConnection: (socket: FakeSocket) => void) => {
    W.onConnection = onConnection;
    return makeServer();
  },
  connect: (endpoint: string) => {
    W.probes.push(endpoint);
    const handlers = new Map<string, Handler>();
    const probe = {
      once(event: string, handler: Handler) {
        handlers.set(event, handler);
        return probe;
      },
      destroy() {},
    };
    // The first listen failed with EADDRINUSE: a live owner answers the probe, a stale socket refuses it.
    queueMicrotask(() => {
      if (W.listenPlan.mode === "eaddrinuse-live") handlers.get("connect")?.();
      else {
        // Stale: after the file is removed the retry listen succeeds.
        W.listenPlan = { mode: "ok" };
        handlers.get("error")?.(Object.assign(new Error("connect ECONNREFUSED"), { code: "ECONNREFUSED" }));
      }
    });
    return probe;
  },
};
