import { describe, expect, it } from "vitest";
import {
  BackendCommandError,
  createBackendCommands,
  describeBackend,
  toBackendCommandError,
  windowTransport,
} from "../../src/backend/client";

describe("backend client", () => {
  it("stringifies args, parses the typed result and forwards the request id", async () => {
    const calls: unknown[][] = [];
    const commands = createBackendCommands(async (name, argsJson, requestId) => {
      calls.push([name, argsJson, requestId]);
      return JSON.stringify({ ticks: 3 });
    });
    await expect(commands.devTicker({ count: 3, intervalMs: 1 }, "r1")).resolves.toEqual({ ticks: 3 });
    expect(calls).toEqual([["dev_ticker", '{"count":3,"intervalMs":1}', "r1"]]);
  });

  it("maps transport failures to BackendCommandError", async () => {
    const wrapped = new Error(
      `Error invoking remote method 'backendCommand': Error: ${JSON.stringify({ code: "CANCELLED", message: "Cancelled" })}`,
    );
    const commands = createBackendCommands(async () => {
      throw wrapped;
    });
    const error = await commands.nativeStatus({}).catch((e) => e);
    expect(error).toBeInstanceOf(BackendCommandError);
    expect(error.code).toBe("CANCELLED");
    expect(toBackendCommandError(new Error("plain failure"))).toMatchObject({
      code: "INTERNAL",
      message: "plain failure",
    });
  });

  it("describes the backend and the window transport passes through", async () => {
    const commands = createBackendCommands(
      windowTransport({ backendCommand: async () => JSON.stringify({ commands: ["a", "b"] }) }),
    );
    await expect(describeBackend(commands)).resolves.toBe("backend: ok (2 commands)");
    const failing = createBackendCommands(async () => {
      throw new Error("nope");
    });
    await expect(describeBackend(failing)).resolves.toBe("backend: error (nope)");
  });
});
