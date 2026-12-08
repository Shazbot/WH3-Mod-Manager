import { afterEach, describe, expect, it } from "vitest";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { createNativeBackend } from "../../src/backend/native";
import { BackendCommandError, createBackendCommands } from "../../src/backend/client";
import { COMMAND_NAMES } from "../../src/backend/bindings";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();

afterEach(() => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

const setup = () => {
  const events: { name: string; payload: { requestId: string | null; n: number } }[] = [];
  const logs: string[][] = [];
  const backend = createNativeBackend(
    (name, json) => events.push({ name, payload: JSON.parse(json) }),
    (...args) => logs.push(args),
  );
  const commands = createBackendCommands((name, argsJson, requestId) =>
    backend.command(name, argsJson, requestId ?? null),
  );
  return { backend, commands, events, logs };
};

const waitFor = async (predicate: () => boolean, ms = 2000) => {
  const deadline = Date.now() + ms;
  while (!predicate() && Date.now() < deadline) await new Promise((r) => setTimeout(r, 5));
  expect(predicate()).toBe(true);
};

describe.skipIf(!binding)("Rust backend through the real addon", () => {
  it("round-trips native_status and lists the generated command names", async () => {
    const { backend, commands } = setup();
    const status = await commands.nativeStatus({});
    expect(status.version).toBe(binding!.nativeVersion());
    expect(status.platform).toBe(process.platform === "win32" ? "windows" : process.platform);
    expect(status.rayonThreads).toBeGreaterThanOrEqual(1);
    expect(status.commands).toEqual([...COMMAND_NAMES]);
    expect(backend.commandNames()).toEqual([...COMMAND_NAMES]);
  });

  it("delivers dev_tick events in order", async () => {
    const { commands, events } = setup();
    const result = await commands.devTicker({ count: 5, intervalMs: 2 }, "ticker-order");
    expect(result).toEqual({ ticks: 5 });
    // Events travel on their own callback queue, so they can land just after the promise settles.
    await waitFor(() => events.length === 5);
    expect(events.map((e) => e.name)).toEqual(Array(5).fill("dev_tick"));
    expect(events.map((e) => e.payload.n)).toEqual([1, 2, 3, 4, 5]);
    expect(events.every((e) => e.payload.requestId === "ticker-order")).toBe(true);
  });

  it("cancels a running ticker", async () => {
    const { backend, commands, events } = setup();
    const running = commands.devTicker({ count: 10_000, intervalMs: 5 }, "ticker-cancel");
    await waitFor(() => events.length >= 2);
    backend.cancel("ticker-cancel");
    await expect(running).rejects.toMatchObject({ code: "CANCELLED" });
    await new Promise((r) => setTimeout(r, 50));
    const settled = events.length;
    expect(settled).toBeLessThan(10_000);
    await new Promise((r) => setTimeout(r, 60));
    expect(events.length).toBe(settled);
  });

  it("rejects an unknown command and bad args with a BackendCommandError code", async () => {
    const { backend, commands } = setup();
    const raw = createBackendCommands((name, argsJson) => backend.command(name, argsJson, null));
    await expect(backend.command("nope", "{}", null)).rejects.toThrow('"code":"UNKNOWN_COMMAND"');
    const unknown = await createBackendCommands((_n, a) => backend.command("nope", a, null))
      .nativeStatus({})
      .catch((e) => e);
    expect(unknown).toBeInstanceOf(BackendCommandError);
    expect(unknown.code).toBe("UNKNOWN_COMMAND");
    await expect(backend.command("dev_ticker", "{", null)).rejects.toThrow('"code":"INVALID_ARGS"');
    await expect(raw.devTicker({ count: "x" } as never)).rejects.toMatchObject({ code: "INVALID_ARGS" });
    expect((await commands.nativeStatus({})).commands.length).toBeGreaterThan(0);
  });

  it.skipIf(process.platform !== "win32")("starts and stops the asset-host manager without a host, and has retired serve commands", async () => {
    const { backend, commands } = setup();
    const missingPath = "C:\\WHMM-test-only\\missing\\WH3AssetHost.exe";
    const started = await commands.assetHostManagerStart({
      ordinal: 1,
      executable: { pathUnits: Array.from(missingPath, (character) => character.charCodeAt(0)) },
      parentPid: process.pid,
      outputRoot: "C:\\WHMM-test-only\\previews",
    });
    expect(started.success).toBe(false);
    await expect(commands.assetHostManagerStop({ ordinal: 2 })).resolves.toEqual({ success: true });
    for (const name of ["asset_host_serve_start", "asset_host_serve_request", "asset_host_serve_decide"]) {
      await expect(backend.command(name, "{}", null)).rejects.toThrow('"code":"UNKNOWN_COMMAND"');
    }
  });
});

describe("Rust backend without the addon", () => {
  it("fails with the clear addon error under WHMM_NATIVE=off", () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(() =>
      createNativeBackend(
        () => {},
        () => {},
      ),
    ).toThrow(/The Rust backend needs the WHMM native addon.*WHMM_NATIVE=off/);
  });
});
