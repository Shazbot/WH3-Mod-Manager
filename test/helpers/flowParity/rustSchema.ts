import { writeFile } from "node:fs/promises";
import type { DBVersion } from "../../../src/packFileTypes";
import { compress } from "../../../src/native/zstd";

/** Emit the synthetic bundled-schema input used by Rust parity harnesses. */
export const writeRustSchemaFixture = async (
  schemaPath: string,
  schemas: Record<string, DBVersion[]>,
): Promise<void> => {
  const definitions = Object.fromEntries(
    Object.entries(schemas).map(([table, versions]) => [
      table,
      versions.map((version) => ({
        ...version,
        fields: version.fields.map((field) => ({
          ...field,
          // Parity fixtures keep the renderer-normalized schema. The source schema stores unsuffixed names.
          ...(field.is_reference === undefined || field.is_reference === null
            ? {}
            : {
                is_reference: field.is_reference.map((name, index) =>
                  index === 0 && name.endsWith("_tables") ? name.slice(0, -"_tables".length) : name,
                ),
              }),
        })),
      })),
    ]),
  );
  const schemaJson = Buffer.from(JSON.stringify({ definitions }));
  await writeFile(schemaPath, await compress(schemaJson, 1));
};
