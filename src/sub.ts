import { logSteamError, runSteamWorkerMode } from "./steamWorkerMode";
import type { SteamWorkerClient } from "./steamWorkerMode";

export { runSteamWorkerMode } from "./steamWorkerMode";

if (typeof require !== "undefined" && require.main === module) {
  const steamworksNative = require("../steamworks") as typeof import("../steamworks");
  const createSteamClient = (): SteamWorkerClient => {
    try {
      return steamworksNative.init(Number(process.argv[2])) as SteamWorkerClient;
    } catch (error) {
      logSteamError("init", error);
      console.error("Steam is unavailable. Start Steam before using Workshop features.", error);
      process.exit(1);
    }
  };

  const send = process.send
    ? (message: unknown, callback?: (error: Error | null) => void) =>
        callback ? process.send!(message, callback) : process.send!(message)
    : undefined;

  runSteamWorkerMode(createSteamClient, process.argv, send, (code) => process.exit(code));
}
