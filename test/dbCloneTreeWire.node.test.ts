import { describe, expect, it } from "vitest";

import type { DbCloneGeneratedFile } from "../src/backend/bindings";
import { rebuildDbCloneGeneratedFiles } from "../src/dbCloneTreeWire";

describe("rebuildDbCloneGeneratedFiles", () => {
  it("yields Uint8Array cell bytes, as the Electron memory destination does", () => {
    const file = {
      kind: "db",
      name: "db\\t_tables\\cloned",
      version: 3,
      fileSize: 10,
      tableSchema: JSON.stringify({ version: 3, fields: [] }),
      cells: [{ name: "n", value: "7", bytesBase64: "BwAAAA==" }],
    } as unknown as DbCloneGeneratedFile;
    const [packed] = rebuildDbCloneGeneratedFiles([file]);
    const val = (packed.schemaFields![0] as unknown as { fields: { val: unknown }[] }).fields[0].val;
    expect(val).toBeInstanceOf(Uint8Array);
    expect(Array.from(val as Uint8Array)).toEqual([7, 0, 0, 0]);
  });
});
