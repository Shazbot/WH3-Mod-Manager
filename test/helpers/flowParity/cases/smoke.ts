import { baseModEntries, run, standardSchemas } from "./data";
import { buildFixture, edge, node } from "./lib";

export const smokeCases = async () => [
  await buildFixture({
    name: "smoke-select-save",
    description: "Packs -> Table Selection -> Save Changes (manual).",
    packs: { "base_mod.pack": baseModEntries() },
    environment: { schemas: standardSchemas() },
    runs: [
      run(
        [
          node("packs", "packedfiles", { textValue: "base_mod.pack" }),
          node("select", "tableselection", { textValue: "land_units_tables" }),
          node("save", "savechanges", { packName: "smoke_out", flowExecutionId: "smoke" }),
        ],
        [edge("packs", "select"), edge("select", "save")],
      ),
    ],
    nodes: ["packedfiles", "tableselection", "savechanges"],
  }),
];
