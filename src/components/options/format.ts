export const formatWorkshopStagingBytes = (bytes: number): string => {
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = Math.max(0, bytes);
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  return `${value.toLocaleString(undefined, { maximumFractionDigits: 1 })} ${units[unitIndex]}`;
};

export const formatWorkshopStagingFolderSize = (template: string | undefined, bytes: number): string =>
  (template || "Folder size: {{size}}").replace("{{size}}", formatWorkshopStagingBytes(bytes));

export const formatWorkshopStagingError = (template: string | undefined, fallback: string, detail: string): string =>
  (template || fallback).replace("{{error}}", detail);
