// Main-process schema/default-version commands. The renderer-facing shapes stay unchanged, while Rust owns the
// addon-on schema decode and the compatible default table version store.
import nodePath from "node:path";
import { app } from "electron";

import appData from "../appData";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import { gameToPackWithDBTablesName, type SupportedGames } from "../supportedGames";
import { getSchemaFilePath } from "../schema";

type SchemaNativeCommands = Pick<Commands, "schemaDbVersions" | "defaultTableVersions">;

export const schemaNative: {
  commands: () => SchemaNativeCommands | undefined;
  defaultTableVersions: (
    game: SupportedGames,
    commands: SchemaNativeCommands,
  ) => Promise<Awaited<ReturnType<Commands["defaultTableVersions"]>> | undefined>;
} = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
  defaultTableVersions: async (game, commands) => {
    const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder;
    const dbPackPath = dataFolder ? nodePath.join(dataFolder, gameToPackWithDBTablesName[game]) : undefined;
    return commands.defaultTableVersions({
      game,
      dbPackPath: dbPackPath ?? null,
      schemaPath: getSchemaFilePath(game),
      userDataPath: app.getPath("userData"),
    });
  },
};
