// The set-independent technology lists (technologies, technology icons, effects) are fetched once per model and
// reused by every tree and modal that needs them; they are no longer part of a tree response.

export const emptyTechnologyCatalog: TechnologyCatalog = {
  allTechnologies: [],
  allTechnologyIcons: [],
  allEffects: [],
};

let cached: { key: string; request: Promise<TechnologyCatalog | undefined> } | undefined;

/**
 * Fetches the catalog of the current model, or returns the one fetched for `key` already. `key` is the backend's model
 * key (`getTechnologyModelKey`), so another mod set, language or English option never reuses an old catalog.
 */
export const loadTechnologyCatalog = (key: string | undefined): Promise<TechnologyCatalog | undefined> => {
  if (key === undefined) return Promise.resolve(undefined);
  if (cached?.key === key) return cached.request;
  const request = Promise.resolve(window.api?.getTechnologyCatalog()).then(
    (catalog) => {
      // A failed or missing catalog is not remembered, so the next request tries again.
      if (!catalog && cached?.request === request) cached = undefined;
      return catalog;
    },
    (error) => {
      if (cached?.request === request) cached = undefined;
      throw error;
    },
  );
  cached = { key, request };
  return request;
};

/** The model changed (a save wrote packs, the tab closed): the next request fetches again. */
export const clearTechnologyCatalogCache = () => {
  cached = undefined;
};
