import appData from "../appData";
import { serializePackFileDataToBuffer } from "../packCore/dbCodec";
import type { NewPackedFile } from "../packFileTypes";
import { createMainCommands } from "./main";

export const writeGeneratedPack = async (files: NewPackedFile[], path: string) => {
  const game = appData.currentGame;
  const entries = files.map((file) => {
    try {
      return { name: file.name, bytesBase64: serializePackFileDataToBuffer(file).toString("base64") };
    } catch (error) {
      throw new Error(`Could not serialize packed file "${file.name}": ${String(error)}`);
    }
  });
  return createMainCommands().packWriteGenerated({ path, game, files: entries });
};
