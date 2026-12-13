// Frozen from runtime.ts at 86d9f789.
import type { WorkshopOptimizerHousekeepResult } from "../../../src/backend/bindings";

const formatBytes = (bytes: number) => {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${Math.round(bytes / 1024 ** 2)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
};

export const formatOptimizerHousekeepingLine = (result: WorkshopOptimizerHousekeepResult) => {
  const reasonOrder = ["missing source", "expired", "over budget", "per-source cap", "orphan files"] as const;
  const parts = reasonOrder
    .map((reason) => [reason, result.removed[reason]] as const)
    .filter(([, value]) => (value.count ?? 0) > 0)
    .map(([reason, value]) => `${reason} ${value.count} (${formatBytes(value.bytes ?? 0)})`);
  if (parts.length === 0) return undefined;
  const count = Object.values(result.removed).reduce((total, value) => total + (value.count ?? 0), 0);
  const bytes = Object.values(result.removed).reduce((total, value) => total + (value.bytes ?? 0), 0);
  return `Optimizer cache housekeeping: removed ${count} item(s), ${formatBytes(bytes)}: ${parts.join(", ")}` +
    ((result.skipped ?? 0) > 0 ? `; ${result.skipped} in use, retried next time` : "");
};
