/**
 * Smoke check (`WHMM_TAURI_SMOKE`): after the main window mounted, call `app_info`, round-trip one backend event
 * and report to Rust, which writes the result file and exits. Pure logic; `tauriShim.ts` supplies the calls.
 */
export interface SmokeDeps {
  appInfo: () => Promise<unknown>;
  ping: () => Promise<unknown>;
  /** Resolves when a `smoke_pong` backend event arrives (subscribed before `ping` is called). */
  pong: Promise<void>;
  report: (report: {
    pathname: string;
    mounted: boolean;
    appInfoOk: boolean;
    pongReceived: boolean;
    unavailableMembers: string[];
    errors: string[];
    handshakeEvents: string[];
    t5Verified?: boolean;
    treesVerified?: boolean;
    viewerVerified?: boolean;
  }) => Promise<unknown>;
  unavailableMembers: () => string[];
  errors: () => string[];
  /** Start-up channels received after `sendApiExists`, in arrival order. */
  handshakeEvents: () => string[];
  pathname: string;
  /** Lets startup calls that follow the mount reach the placeholders before the list is read. */
  settle?: () => Promise<void>;
  verifyShell?: () => Promise<void>;
  verifyT5?: () => Promise<void>;
  verifyTrees?: () => Promise<void>;
  verifyViewer?: () => Promise<void>;
}

export async function runSmoke(deps: SmokeDeps): Promise<void> {
  const errors: string[] = [];
  let appInfoOk = false;
  let pongReceived = false;
  try {
    await deps.appInfo();
    appInfoOk = true;
  } catch (error) {
    errors.push(`app_info: ${String(error)}`);
  }
  try {
    await deps.ping();
    await deps.pong;
    pongReceived = true;
  } catch (error) {
    errors.push(`backend event: ${String(error)}`);
  }
  await deps.settle?.();
  try {
    await deps.verifyShell?.();
  } catch (error) {
    errors.push(`window shell: ${String(error)}`);
  }
  let t5Verified: boolean | undefined;
  if (deps.verifyT5) {
    try {
      await deps.verifyT5();
      t5Verified = true;
    } catch (error) {
      t5Verified = false;
      errors.push(`T5: ${String(error)}`);
    }
  }
  let treesVerified: boolean | undefined;
  if (deps.verifyTrees) {
    try {
      await deps.verifyTrees();
      treesVerified = true;
    } catch (error) {
      treesVerified = false;
      errors.push(`skills and technology windows: ${String(error)}`);
    }
  }
  let viewerVerified: boolean | undefined;
  if (deps.verifyViewer) {
    try {
      await deps.verifyViewer();
      viewerVerified = true;
    } catch (error) {
      viewerVerified = false;
      errors.push(`viewer window: ${String(error)}`);
    }
  }
  await deps.report({
    pathname: deps.pathname,
    mounted: true,
    appInfoOk,
    pongReceived,
    unavailableMembers: deps.unavailableMembers(),
    errors: [...errors, ...deps.errors()],
    handshakeEvents: deps.handshakeEvents(),
    ...(t5Verified !== undefined ? { t5Verified } : {}),
    ...(treesVerified !== undefined ? { treesVerified } : {}),
    ...(viewerVerified !== undefined ? { viewerVerified } : {}),
  });
}
