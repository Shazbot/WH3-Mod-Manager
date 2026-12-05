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

// ---------------------------------------------------------------------------------------------------------------
// A small builder for more than one node: Cast, Concat, Gemm and the like, with string tensors and fixed batch dimensions.

export type OnnxElement = "float" | "string" | "int64";
const ELEMENT_CODE: Record<OnnxElement, number> = { float: 1, string: 8, int64: 7 };

export interface OnnxTensorSpec {
  name: string;
  elem: OnnxElement;
  /** A number is fixed, a string is a symbol, null an unnamed dynamic dimension. */
  dims: Array<number | string | null>;
}

export interface OnnxNodeSpec {
  op: string;
  inputs: string[];
  outputs: string[];
  attrs?: Array<{ name: string; int?: number }>;
}

export interface OnnxInitializerSpec {
  name: string;
  dims: number[];
  floats: number[];
}

const tensorInfo = (spec: OnnxTensorSpec): Buffer => {
  const dimensions = spec.dims.map((dim) =>
    lengthDelimited(1, dim === null ? Buffer.alloc(0) : typeof dim === "number" ? int(1, dim) : str(2, dim)),
  );
  const tensor = lengthDelimited(
    1,
    Buffer.concat([int(1, ELEMENT_CODE[spec.elem]), lengthDelimited(2, Buffer.concat(dimensions))]),
  );
  return Buffer.concat([str(1, spec.name), lengthDelimited(2, tensor)]);
};

export const buildOnnxModel = (spec: {
  inputs: OnnxTensorSpec[];
  outputs: OnnxTensorSpec[];
  nodes: OnnxNodeSpec[];
  initializers?: OnnxInitializerSpec[];
  opset?: number;
}): Buffer => {
  const nodes = spec.nodes.map((nodeSpec, index) =>
    lengthDelimited(
      1,
      Buffer.concat([
        ...nodeSpec.inputs.map((name) => str(1, name)),
        ...nodeSpec.outputs.map((name) => str(2, name)),
        str(3, `${nodeSpec.op.toLowerCase()}_${index}`),
        str(4, nodeSpec.op),
        ...(nodeSpec.attrs ?? []).map((attr) =>
          lengthDelimited(5, Buffer.concat([str(1, attr.name), int(3, attr.int ?? 0), int(20, 2)])),
        ),
      ]),
    ),
  );
  const initializers = (spec.initializers ?? []).map((initializer) => {
    const raw = Buffer.alloc(initializer.floats.length * 4);
    initializer.floats.forEach((value, at) => raw.writeFloatLE(value, at * 4));
    return lengthDelimited(
      5,
      Buffer.concat([
        ...initializer.dims.map((dim) => int(1, dim)),
        int(2, 1),
        str(8, initializer.name),
        lengthDelimited(9, raw),
      ]),
    );
  });
  const graph = Buffer.concat([
    ...nodes,
    str(2, "graph"),
    ...initializers,
    ...spec.inputs.map((input) => lengthDelimited(11, tensorInfo(input))),
    ...spec.outputs.map((output) => lengthDelimited(12, tensorInfo(output))),
  ]);
  return Buffer.concat([int(1, 8), lengthDelimited(7, graph), lengthDelimited(8, int(2, spec.opset ?? 13))]);
};

/**
 * The preprocessor of the bundle fixtures: float inputs and string inputs (cast to float) side by side, concatenated into
 * one [batch, width] float tensor called `features`.
 */
export const preprocessorModel = (
  floatInputs: string[],
  stringInputs: string[],
  options: { batch?: number | string | null } = {},
): Buffer => {
  const batch = options.batch === undefined ? "batch" : options.batch;
  const nodes: OnnxNodeSpec[] = stringInputs.map((name) => ({
    op: "Cast",
    inputs: [name],
    outputs: [`${name}__f`],
    attrs: [{ name: "to", int: 1 }],
  }));
  nodes.push({
    op: "Concat",
    inputs: [...floatInputs, ...stringInputs.map((name) => `${name}__f`)],
    outputs: ["features"],
    attrs: [{ name: "axis", int: 1 }],
  });
  return buildOnnxModel({
    inputs: [
      ...floatInputs.map((name): OnnxTensorSpec => ({ name, elem: "float", dims: [batch, 1] })),
      ...stringInputs.map((name): OnnxTensorSpec => ({ name, elem: "string", dims: [batch, 1] })),
    ],
    outputs: [{ name: "features", elem: "float", dims: [batch, floatInputs.length + stringInputs.length] }],
    nodes,
  });
};

/** `y = features x weights` (Gemm), one float output per row. */
export const linearModel = (
  weights: number[],
  options: { batch?: number | string | null; inputName?: string } = {},
): Buffer => {
  const batch = options.batch === undefined ? "batch" : options.batch;
  const input = options.inputName ?? "features";
  return buildOnnxModel({
    inputs: [{ name: input, elem: "float", dims: [batch, weights.length] }],
    outputs: [{ name: "y", elem: "float", dims: [batch, 1] }],
    nodes: [{ op: "Gemm", inputs: [input, "w"], outputs: ["y"] }],
    initializers: [{ name: "w", dims: [weights.length, 1], floats: weights }],
  });
};
