/**
 * When a handle to a model that was built while the vanilla pack index was unconfirmed ("degraded") should be built
 * again. Pure: no Electron, no `appData`; the time and the check of the index are arguments.
 *
 * A degraded handle keeps the confirmation number its build used (or undefined) and when it was built or last tried
 * (`performance.now()`, a monotonic clock a clock change cannot move). It needs a rebuild only when the index is
 * confirmed NOW and either the number differs or {@link DEGRADED_RETRY_MS} have passed. A good handle never does and
 * never asks the check.
 */
export const DEGRADED_RETRY_MS = 30_000;

export interface DegradedState {
  degraded: boolean;
  /** The confirmation number the build used; undefined when its index was not confirmed. */
  confirmation?: number;
  /** `performance.now()` when the handle was built or a rebuild of it was last tried. */
  triedAt: number;
  /** After a failed rebuild, suppress all retries until this monotonic deadline, even if confirmation changed. */
  cooldownUntil?: number;
}

export const degradedStateOf = (
  build: { degraded: boolean },
  confirmation: number | undefined,
  now: number,
): DegradedState => ({ degraded: build.degraded, confirmation, triedAt: now });

/** `confirmedNow` is only called for a degraded handle. */
export const needsDegradedRebuild = (
  handle: DegradedState,
  now: number,
  confirmedNow: () => number | undefined,
): boolean => {
  if (!handle.degraded) return false;
  if (handle.cooldownUntil !== undefined && now < handle.cooldownUntil) return false;
  const confirmation = confirmedNow();
  if (confirmation === undefined) return false;
  return confirmation !== handle.confirmation || now - handle.triedAt >= DEGRADED_RETRY_MS;
};
