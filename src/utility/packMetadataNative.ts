// Main-process access to the Rust-owned mod metadata caches.
import { app } from "electron";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";

export type PackMetadataCommands = Pick<
  Commands,
  | "packHeadersScan"
  | "packHeadersInvalidate"
  | "packSignatureStat"
  | "customizableModsScan"
  | "customizableModsCacheCurrent"
  | "customizableModsInvalidate"
  | "appReadMods"
>;

/** Tests can replace this to verify the native route and its failure behavior. */
export const packMetadataNative: {
  commands: () => PackMetadataCommands | undefined;
  userDataPath: () => string;
} = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
  userDataPath: () => app.getPath("userData"),
};
