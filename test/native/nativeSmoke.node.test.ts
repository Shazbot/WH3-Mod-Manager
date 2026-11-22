import { afterEach, describe, expect, it } from "vitest";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native";
import * as fs from "node:fs";
import * as path from "node:path";

// Not `process.env.X`: vitest.config.mjs inlines that form at transform time.
const env = process.env;
const root = path.resolve(__dirname, "../..");
const cargoVersion = /^version\s*=\s*"([^"]+)"/m.exec(
  fs.readFileSync(path.join(root, "native/Cargo.toml"), "utf8"),
)?.[1];

afterEach(() => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

const binding = getNativeBinding();
describe.skipIf(!binding)("native addon", () => {
  it("reports the Cargo version", () => {
    expect(binding!.nativeVersion()).toBe(cargoVersion);
  });

  it("echoBuffer copies into a distinct buffer", () => {
    const input = Buffer.from([0, 1, 2, 254, 255]);
    const output = binding!.echoBuffer(input);
    expect(output.equals(input)).toBe(true);
    expect(output).not.toBe(input);
    input[0] = 9;
    expect(output[0]).toBe(0);
  });

  it("sleepTask completes", async () => {
    await expect(binding!.sleepTask(20, new binding!.CancelToken())).resolves.toBe(true);
  });

  it("sleepTask resolves false quickly when cancelled", async () => {
    const token = new binding!.CancelToken();
    const started = Date.now();
    const pending = binding!.sleepTask(10_000, token);
    setTimeout(() => token.cancel(), 20);
    await expect(pending).resolves.toBe(false);
    expect(token.cancelled).toBe(true);
    expect(Date.now() - started).toBeLessThan(2000);
  });

  it("surfaces panics as JS errors", () => {
    expect(() => binding!.panicForTest()).toThrow(/native panic/);
  });
});

describe("WHMM_NATIVE", () => {
  it("off returns undefined", () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(getNativeBinding()).toBeUndefined();
  });
});
