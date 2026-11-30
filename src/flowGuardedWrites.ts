/**
 * The only place the flow executor touches the disk. Every writer takes the clearance a sink obtains
 * from partialFlowTaint BEFORE it creates or writes anything, so data derived from a partly read
 * table cannot reach a file. test/nodeGraph/partialFlowTaint.node.test.ts fails if
 * src/nodeExecutor.ts writes anywhere else.
 */
import * as fs from "fs";
import { writePack } from "./packFileSerializer";
import { isIssuedClearance, type SinkClearance } from "./nodeGraph/partialFlowTaint";

const requireClearance = (clearance: SinkClearance) => {
  if (!isIssuedClearance(clearance)) throw new Error("A flow write needs a checked sink clearance");
};

export const guardedMkdir = (clearance: SinkClearance, directory: string): void => {
  requireClearance(clearance);
  fs.mkdirSync(directory, { recursive: true });
};

export const guardedWriteTextFile = (clearance: SinkClearance, filePath: string, content: string): void => {
  requireClearance(clearance);
  fs.writeFileSync(filePath, content, "utf-8");
};

export const guardedWritePack = async (
  clearance: SinkClearance,
  ...args: Parameters<typeof writePack>
): Promise<void> => {
  requireClearance(clearance);
  await writePack(...args);
};
