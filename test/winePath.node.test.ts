import path from "node:path";
import { describe, expect, it } from "vitest";

import { toWinePath } from "../src/utility/winePath";

describe("toWinePath", () => {
  it("converts an absolute host path to Wine's Z drive", () => {
    expect(toWinePath(path.resolve("game files", "lua socket.dll"))).toBe(`Z:${path.resolve("game files", "lua socket.dll")}`);
  });
});
