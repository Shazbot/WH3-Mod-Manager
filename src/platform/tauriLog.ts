/**
 * Replaces `electron-log/renderer` in the Tauri bundles (webpack alias in `webpack.renderer.tauri.config.js`):
 * every call goes to the `renderer_log` command, which prints to stderr in T0 (the main.log sink is T1).
 */
import { commands } from "./tauriBindings";

type Level = "error" | "warn" | "info" | "verbose" | "debug" | "silly";

const describe = (value: unknown): string => {
  if (typeof value === "string") return value;
  if (value instanceof Error) return value.stack ?? `${value.name}: ${value.message}`;
  try {
    return JSON.stringify(value) ?? String(value);
  } catch {
    return String(value);
  }
};

export const formatLogArgs = (args: unknown[]): string => args.map(describe).join(" ");

const send = (level: Level, args: unknown[]): void => {
  // Never let logging throw or reject (the log path itself must not raise unhandled rejections).
  commands.rendererLog(level, formatLogArgs(args)).catch(() => {});
};

const log = {
  error: (...args: unknown[]) => send("error", args),
  warn: (...args: unknown[]) => send("warn", args),
  info: (...args: unknown[]) => send("info", args),
  log: (...args: unknown[]) => send("info", args),
  verbose: (...args: unknown[]) => send("verbose", args),
  debug: (...args: unknown[]) => send("debug", args),
  silly: (...args: unknown[]) => send("silly", args),
};

export default log;
