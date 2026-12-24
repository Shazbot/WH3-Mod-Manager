/**
 * What the TypeScript pack code still imports from "electron" (tsconfig `paths` and the Vitest alias point here). The
 * Electron app is gone; tests replace these with `vi.mock("electron")`. Goes with that code (plan 26, step 5).
 */
export const app = undefined as any;
export const ipcMain = undefined as unknown as {
  handle(channel: string, listener: (event: any, ...args: any[]) => unknown): void;
  on(channel: string, listener: (event: any, ...args: any[]) => unknown): void;
  removeHandler(channel: string): void;
  removeAllListeners(channel: string): void;
};
export declare class BrowserWindow {
  [member: string]: any;
  static getAllWindows(): BrowserWindow[];
}
