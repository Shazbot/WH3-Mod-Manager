import { createMainCommands, getMainBackend } from "./main";

/** Request ids of the ESF commands (Mixer trim, campaign save read and write) that are running right now. */
const activeEsfRequests = new Set<string>();
let requestCounter = 0;

/** Cancels every running ESF command; quitting does this in place of killing the old worker forks. */
export const cancelActiveEsfRequests = () => {
  for (const requestId of [...activeEsfRequests]) {
    try {
      getMainBackend().cancel(requestId);
    } catch (error) {
      console.error("Failed to cancel ESF request:", error);
    }
  }
  activeEsfRequests.clear();
};

/**
 * Runs an ESF backend command under a fresh request id. After `timeoutMs` the request is cancelled (the backend
 * leaves no output behind) and the promise rejects with `timeoutMessage`.
 */
export const runEsfRequest = async <T>(
  prefix: string,
  timeoutMs: number,
  timeoutMessage: string,
  run: (commands: ReturnType<typeof createMainCommands>, requestId: string) => Promise<T>,
): Promise<T> => {
  const requestId = `${prefix}-${++requestCounter}`;
  activeEsfRequests.add(requestId);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let timedOut = false;
  const timeout = new Promise<never>((_resolve, reject) => {
    timer = setTimeout(() => {
      timedOut = true;
      try {
        getMainBackend().cancel(requestId);
      } catch (error) {
        console.error("Failed to cancel ESF request:", error);
      }
      reject(new Error(timeoutMessage));
    }, timeoutMs);
  });
  const running = run(createMainCommands(), requestId);
  // The cancelled command rejects later; nobody is waiting for it by then.
  running.catch(() => undefined);
  try {
    return await Promise.race([running, timeout]);
  } catch (error) {
    if (timedOut) throw new Error(timeoutMessage);
    throw error;
  } finally {
    clearTimeout(timer);
    activeEsfRequests.delete(requestId);
  }
};
