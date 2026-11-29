export const describeDBCloneSaveError = (error: unknown, targetPath?: string) => {
  const errno = error as NodeJS.ErrnoException;
  if (errno?.code === "ENOSPC" || errno?.code === "PACK_DISK_FULL") {
    return `Not enough free disk space to write${targetPath ? ` ${targetPath}` : " the DB Clone pack"}. Free some space and try again.`;
  }
  return `DB duplication failed: ${error instanceof Error ? error.message : String(error)}`;
};
