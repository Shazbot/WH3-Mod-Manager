/** Runs one of the app hooks Rust asks for (`src/appStateEvents.ts`) in the current module registry, as Rust would. */
export const runAppHookForTest = async (kind: string, payload: unknown) => {
  const { runAppHookForTest: run } = await import("../../src/appStateEvents");
  await run(kind, payload);
};
