/** The owning pack exists only when the editor is working on an internal whmmflows file. */
export const resolveManualFlowSourcePack = (
  flowFile: string | undefined,
  currentPack: string | undefined,
): string | undefined => {
  return flowFile && currentPack && /^whmmflows[\\/]/i.test(flowFile) ? currentPack : undefined;
};
