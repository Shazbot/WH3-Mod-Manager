/**
 * A hand-encoded ONNX model (protobuf), so the ONNX fixture needs no new dependency or binary asset:
 * `y = x + c` over float32 [batch, 1], with `c` an initializer holding one float32.
 */
const varint = (value: number): Buffer => {
  const bytes: number[] = [];
  let rest = value;
  while (rest > 0x7f) {
    bytes.push((rest & 0x7f) | 0x80);
    rest = Math.floor(rest / 128);
  }
  bytes.push(rest);
  return Buffer.from(bytes);
};
const field = (number: number, wireType: number) => varint(number * 8 + wireType);
const lengthDelimited = (number: number, payload: Buffer) =>
  Buffer.concat([field(number, 2), varint(payload.length), payload]);
const str = (number: number, value: string) => lengthDelimited(number, Buffer.from(value, "utf8"));
const int = (number: number, value: number) => Buffer.concat([field(number, 0), varint(value)]);

/** ValueInfoProto for a float32 tensor shaped [batch (dynamic), 1]. */
const floatInfo = (name: string): Buffer => {
  const batchDim = lengthDelimited(1, str(2, "batch"));
  const widthDim = lengthDelimited(1, int(1, 1));
  const shape = lengthDelimited(2, Buffer.concat([batchDim, widthDim]));
  const tensor = lengthDelimited(1, Buffer.concat([int(1, 1), shape]));
  return Buffer.concat([str(1, name), lengthDelimited(2, tensor)]);
};

export const tinyAddModel = (inputName: string, outputName: string, constant: number): Buffer => {
  const raw = Buffer.alloc(4);
  raw.writeFloatLE(constant);
  const initializer = Buffer.concat([int(1, 1), int(2, 1), str(8, "c"), lengthDelimited(9, raw)]);
  const addNode = Buffer.concat([
    str(1, inputName),
    str(1, "c"),
    str(2, outputName),
    str(3, "add_node"),
    str(4, "Add"),
  ]);
  const graph = Buffer.concat([
    lengthDelimited(1, addNode),
    str(2, "tiny_graph"),
    lengthDelimited(5, initializer),
    lengthDelimited(11, floatInfo(inputName)),
    lengthDelimited(12, floatInfo(outputName)),
  ]);
  return Buffer.concat([int(1, 8), lengthDelimited(7, graph), lengthDelimited(8, int(2, 13))]);
};
