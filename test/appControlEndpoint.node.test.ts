import * as os from "node:os";
import { afterEach, describe, expect, it, vi } from "vitest";
import { appControlEndpoint, appControlPipeName } from "../src/appControl/endpoint";
import fixture from "./fixtures/appControl/endpoint.json";

// `test/fixtures/appControl/endpoint.json` freezes what `src/appControl/endpoint.ts` computes. The Rust host
// (`app_control/endpoint.rs`) replays the same file in a cargo test, so both sides agree on the name the CLI connects to.
describe("app control endpoint", () => {
  afterEach(() => vi.restoreAllMocks());

  it("names the pipe after the lower-cased user, as the Rust host does", () => {
    for (const { user, pipeName } of fixture.pipeNames) expect(appControlPipeName(user)).toBe(pipeName);
  });

  it("the Windows endpoints equal the fixture", () => {
    for (const { user, endpoint } of fixture.windows) expect(`\\\\.\\pipe\\${appControlPipeName(user)}`).toBe(endpoint);
  });

  it.skipIf(process.platform === "win32")("the Unix endpoints equal the fixture", () => {
    for (const { user, env, endpoint } of fixture.unix) {
      for (const key of ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]) vi.stubEnv(key, "");
      for (const [key, value] of Object.entries(env)) vi.stubEnv(key, value as string);
      vi.spyOn(os, "userInfo").mockReturnValue({ username: user } as never);
      expect(appControlEndpoint()).toBe(endpoint);
      vi.unstubAllEnvs();
    }
  });

  it.runIf(process.platform === "win32")("the Windows endpoint of this user is the pipe name", () => {
    expect(appControlEndpoint()).toBe(`\\\\.\\pipe\\${appControlPipeName()}`);
  });
});
