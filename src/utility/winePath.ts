import path from "node:path";

export const toWinePath = (absolutePath: string): string => {
  const resolved = path.resolve(absolutePath);
  if (!path.isAbsolute(resolved)) throw new Error(`Expected an absolute path for Proton: ${absolutePath}`);
  return `Z:${resolved.replace(/\//g, "\\")}`;
};
