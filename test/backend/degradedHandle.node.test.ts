import { describe, expect, it, vi } from "vitest";
import { DEGRADED_RETRY_MS, degradedStateOf, needsDegradedRebuild } from "../../src/utility/degradedHandle";

describe("needsDegradedRebuild", () => {
  it("never asks the check for a good handle, and never rebuilds it", () => {
    const check = vi.fn(() => 7);
    const good = degradedStateOf({ degraded: false }, 3, 0);
    expect(needsDegradedRebuild(good, 10 * DEGRADED_RETRY_MS, check)).toBe(false);
    expect(check).not.toHaveBeenCalled();
  });

  it("does not rebuild while the index is not confirmed, however long it has been", () => {
    const handle = degradedStateOf({ degraded: true }, undefined, 0);
    expect(needsDegradedRebuild(handle, 100 * DEGRADED_RETRY_MS, () => undefined)).toBe(false);
  });

  it("rebuilds at once when the confirmation number differs", () => {
    expect(needsDegradedRebuild(degradedStateOf({ degraded: true }, undefined, 5), 5, () => 1)).toBe(true);
    expect(needsDegradedRebuild(degradedStateOf({ degraded: true }, 1, 5), 5, () => 2)).toBe(true);
  });

  it("waits the exact limit when the number is the same, counted from the last build or try", () => {
    const handle = degradedStateOf({ degraded: true }, 4, 1000);
    expect(needsDegradedRebuild(handle, 1000, () => 4)).toBe(false);
    expect(needsDegradedRebuild(handle, 1000 + DEGRADED_RETRY_MS - 1, () => 4)).toBe(false);
    expect(needsDegradedRebuild(handle, 1000 + DEGRADED_RETRY_MS, () => 4)).toBe(true);
    // a try moves the clock
    const tried = { ...handle, triedAt: 1000 + DEGRADED_RETRY_MS };
    expect(needsDegradedRebuild(tried, 1000 + DEGRADED_RETRY_MS + 10, () => 4)).toBe(false);
  });

  it("keeps what the build says", () => {
    expect(degradedStateOf({ degraded: true }, 9, 12)).toEqual({ degraded: true, confirmation: 9, triedAt: 12 });
  });
});
