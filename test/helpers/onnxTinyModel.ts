// A hand-encoded ONNX model (no dependency): one `Sigmoid` node, float32 [1, width] in and out. Enough to run the
// same bytes through onnxruntime-node and through the Rust runtime and compare the bits.
const varint = (value: number): number[] => {
  const out: number[] = [];
  let rest = value;
  while (rest > 0x7f) {
    out.push((rest & 0x7f) | 0x80);
    rest = Math.floor(rest / 128);
  }
  out.push(rest);
  return out;
};
const text = (value: string): number[] => [...Buffer.from(value, "utf8")];
const field = (number: number, wire: number): number[] => varint(number * 8 + wire);
const lengthDelimited = (number: number, body: number[]): number[] => [
  ...field(number, 2),
  ...varint(body.length),
  ...body,
];
const intField = (number: number, value: number): number[] => [...field(number, 0), ...varint(value)];

const valueInfo = (name: string, width: number, batch: number | string): number[] => {
  const dimension = (size: number) => lengthDelimited(1, intField(1, size));
  const batchDimension =
    typeof batch === "string" ? lengthDelimited(1, lengthDelimited(2, text(batch))) : dimension(batch);
  const shape = [...batchDimension, ...dimension(width)];
  const tensor = [...intField(1, 1), ...lengthDelimited(2, shape)];
  return [...lengthDelimited(1, text(name)), ...lengthDelimited(2, lengthDelimited(1, tensor))];
};

export const tinySigmoidModel = (width = 4, batch: number | string = 1): Uint8Array => {
  const node = [
    ...lengthDelimited(1, text("x")),
    ...lengthDelimited(2, text("y")),
    ...lengthDelimited(4, text("Sigmoid")),
  ];
  const graph = [
    ...lengthDelimited(1, node),
    ...lengthDelimited(2, text("tiny")),
    ...lengthDelimited(11, valueInfo("x", width, batch)),
    ...lengthDelimited(12, valueInfo("y", width, batch)),
  ];
  const model = [...intField(1, 8), ...lengthDelimited(7, graph), ...lengthDelimited(8, intField(2, 13))];
  return Uint8Array.from(model);
};
