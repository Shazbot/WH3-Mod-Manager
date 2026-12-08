/** Call order is local to a native backend instance and starts at one for its first manager request. */
export const createBackendOrdinal = <T extends object>(getBackend: () => T) => {
  let owner: T | undefined;
  let ordinal = 0;
  return () => {
    const backend = getBackend();
    if (owner !== backend) {
      owner = backend;
      ordinal = 0;
    }
    return ++ordinal;
  };
};
