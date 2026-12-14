import { describe, expect, it } from "vitest";

import golden from "./fixtures/s24RpfmTsvGolden.json";
import { loadOrRegenerate } from "./helpers/s24Freeze/common";
import { buildRpfmTsvFixture } from "./helpers/s24Freeze/rpfmTsv";

describe("S24 frozen RPFM TSV conversion", () => {
  it("matches the stored metadata, conversion results and error messages", () => {
    const built = buildRpfmTsvFixture();
    expect(built).toEqual(loadOrRegenerate("s24RpfmTsvGolden.json", built, golden));
  });
});
