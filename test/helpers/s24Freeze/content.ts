// Pure content helpers (no fs import: some test files mock node:fs and load this from their mock factories).

/** File content in a form JSON can carry. */
export type ContentSpec = string | { repeat: string; count: number } | { base64: string } | { concat: ContentSpec[] };

export const materialize = (spec: ContentSpec): Buffer => {
  if (typeof spec === "string") return Buffer.from(spec, "utf8");
  if ("repeat" in spec) return Buffer.from(spec.repeat.repeat(spec.count), "utf8");
  if ("base64" in spec) return Buffer.from(spec.base64, "base64");
  return Buffer.concat(spec.concat.map(materialize));
};
