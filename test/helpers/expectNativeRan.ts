/**
 * Hook for suites that must run unchanged on Node and on Rust. A test names the native command that has to run when the
 * addon is on; for now it only records the name. S11-1 wires it to the backend command spy, so that a test fails when
 * Rust did not run (the way `test/launchIo.node.test.ts` spies `launchIoNative.commands`).
 */
const ran: string[] = [];

/** Declares that `name` (a Rust command or operation) must have run in this test when the addon is on. */
export const expectNativeRan = (name: string) => {
  ran.push(name);
};

/** The names declared since the last reset. */
export const declaredNativeRuns = () => [...ran];

export const resetNativeRuns = () => {
  ran.length = 0;
};
