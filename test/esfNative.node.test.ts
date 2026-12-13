// The mini startpos fixtures of native/crates/whmm-esf/tests/fixtures match the TypeScript builders. The removal goldens
// that used to run here through the napi call now run in Rust (whmm-backend `esf_removal_golden_tests`, fed by
// fixtures/removal_cases.json); S22-2 removed the napi functions.
import * as fs from "fs";
import * as nodePath from "path";
import { afterEach, describe, expect, it } from "vitest";
import { requireNativeBinding, resetNativeBindingForTests } from "../src/native/loader";
import { buildMiniStartpos, wrapCompressed } from "./helpers/esfFixture";

const env = process.env;
const FIXTURE_DIR = nodePath.join(__dirname, "..", "native", "crates", "whmm-esf", "tests", "fixtures");

describe("Rust faction removal fixture inputs", () => {
  it.skipIf(env.WHMM_WRITE_ESF_FIXTURES !== "1")("writes them", async () => {
    // Only the inputs; the expected outputs (mini_removed*.esf, mini_transfer_removed.esf) are frozen.
    const mini = buildMiniStartpos();
    fs.mkdirSync(FIXTURE_DIR, { recursive: true });
    fs.writeFileSync(nodePath.join(FIXTURE_DIR, "mini_startpos.esf"), mini.inner);
    fs.writeFileSync(nodePath.join(FIXTURE_DIR, "mini_startpos.compressed.esf"), await wrapCompressed(mini.inner));
  });

  it("are what the fixture builders produce", async () => {
    const mini = buildMiniStartpos();
    const files = { "mini_startpos.esf": mini.inner, "mini_startpos.compressed.esf": await wrapCompressed(mini.inner) };
    for (const [name, bytes] of Object.entries(files)) {
      const file = nodePath.join(FIXTURE_DIR, name);
      expect(fs.existsSync(file), `${name} (regenerate with WHMM_WRITE_ESF_FIXTURES=1)`).toBe(true);
      expect(fs.readFileSync(file).equals(bytes), name).toBe(true);
    }
  });
});

describe("without the native addon", () => {
  const previous = env.WHMM_NATIVE;
  afterEach(() => {
    if (previous === undefined) delete env.WHMM_NATIVE;
    else env.WHMM_NATIVE = previous;
    resetNativeBindingForTests();
  });

  it("requireNativeBinding throws a clear error with WHMM_NATIVE=off", () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(() => requireNativeBinding("Testing")).toThrow(
      "Testing needs the WHMM native addon, which is unavailable: disabled by WHMM_NATIVE=off. Run yarn build:native.",
    );
  });
});
