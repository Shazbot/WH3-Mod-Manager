/**
 * Whether a packed file was only partly read. No Node-only imports, so any module may use it
 * (the provenance tracking in partialFlowTaint.ts needs node:async_hooks and cannot be shared).
 */
export const isPartialFile = (file: { readOnly?: boolean; parseError?: string } | undefined): boolean =>
  !!file && (file.readOnly === true || !!file.parseError);
