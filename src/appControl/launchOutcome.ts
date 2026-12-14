import { createMainCommands } from "../backend/main";
import { getNativeBinding } from "../native/loader";

/**
 * Tells the Rust control server how a `startGame` run ended (the server answers the pending `launch` request with it).
 * Main process only. With the native addon off there is no server, so reporting is a no-op.
 */
export interface GameLaunchOutcome {
  started: boolean;
  message?: string;
}

let orderedCommands: Promise<unknown> = Promise.resolve();

/**
 * `app_control_set_state`, `app_control_launch_begin` and `app_control_launch_outcome` are dispatched concurrently by
 * the backend, so every one of them goes through this single chain to keep their order.
 */
export const runInAppControlOrder = <T>(task: () => Promise<T>): Promise<T> => {
  const result = orderedCommands.then(task);
  orderedCommands = result.catch(() => undefined);
  return result;
};

let launchCounter = 0;

const logFailure = (what: string) => (error: unknown) =>
  console.log(`[appControl] Could not report ${what}:`, error instanceof Error ? error.message : error);

/** Called by the startGame handler. Returns a function that reports the outcome once. */
export const beginGameLaunch = () => {
  if (!getNativeBinding()) return (_outcome: GameLaunchOutcome) => undefined;
  const launchId = ++launchCounter;
  void runInAppControlOrder(() => createMainCommands().appControlLaunchBegin({ launchId })).catch(
    logFailure("the game launch"),
  );
  let settled = false;
  return (outcome: GameLaunchOutcome) => {
    if (settled) return;
    settled = true;
    void runInAppControlOrder(() =>
      createMainCommands().appControlLaunchOutcome({
        launchId,
        started: outcome.started,
        ...(outcome.message === undefined ? {} : { message: outcome.message }),
      }),
    ).catch(logFailure("the launch outcome"));
  };
};
