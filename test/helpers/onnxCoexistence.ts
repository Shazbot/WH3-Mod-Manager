import { execFileSync } from "node:child_process";
import path from "node:path";

import { createBackendCommands } from "../../src/backend/client";
import { createNativeBackend } from "../../src/backend/native";
import { flowsNative } from "../../src/utility/flowsNative";
import { tinySigmoidModel } from "./onnxTinyModel";

export const INPUT = [-2, -0.5, 0.5, 3];
export const SHAPE = [1, 4];

export const runtimePath = (): string => {
  const found = flowsNative.onnxRuntimePath();
  if (!found) throw new Error("onnxruntime-node ships no runtime library for this platform");
  return found;
};

/** The model through the Rust runtime: the raw bits of the output. */
export const runWithRust = async (dllPath: string = runtimePath()): Promise<number[]> => {
  const backend = createNativeBackend(
    () => {},
    () => {},
  );
  const commands = createBackendCommands((name, argsJson, requestId) =>
    backend.command(name, argsJson, requestId ?? null),
  );
  const result = await commands.flowsOnnxProbe({
    runtimePath: dllPath,
    model: [...tinySigmoidModel(4)],
    shape: SHAPE,
    input: INPUT,
    intraOpNumThreads: 2,
  });
  expectShape(result.outputShape.map(Number));
  return result.outputBits.map(Number);
};

const expectShape = (shape: number[]) => {
  if (shape.join(",") !== SHAPE.join(",")) throw new Error(`unexpected output shape ${shape.join(",")}`);
};

/** The same model through onnxruntime-node (the fallback engine): the raw bits of the output. */
export const runWithNode = async (): Promise<number[]> => {
  const ort = await import("onnxruntime-node");
  const session = await ort.InferenceSession.create(tinySigmoidModel(4), {
    executionProviders: ["cpu"],
    intraOpNumThreads: 2,
    interOpNumThreads: 1,
    graphOptimizationLevel: "all",
  });
  const outputs = await session.run({ x: new ort.Tensor("float32", Float32Array.from(INPUT), SHAPE) });
  const data = outputs.y.data as Float32Array;
  return [...new Uint32Array(data.buffer, data.byteOffset, data.length)];
};

/** The ONNX Runtime libraries this process has loaded (by its own PID), as file paths. */
export const loadedRuntimeLibraries = (): string[] => {
  const script = `(Get-Process -Id ${process.pid}).Modules | Where-Object { $_.ModuleName -like 'onnxruntime*.dll' } | ForEach-Object { $_.FileName }`;
  const output = execFileSync("powershell.exe", ["-NoProfile", "-Command", script], { encoding: "utf8" });
  return output
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .map((file) => path.resolve(file).toLowerCase());
};
