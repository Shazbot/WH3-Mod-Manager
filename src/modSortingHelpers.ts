import { decodeModText } from "./utility/htmlEntities";
import { applyLoadOrderEdges, EMPTY_LOAD_ORDER_EDGES, type LoadOrderEdges } from "./loadOrderRules";

const collator = new Intl.Collator("en");

/** Works on anything with a name and an optional load order, so preset entries can use it too. */
type Sortable = { name: string; loadOrder?: number };

/**
 * The rules currently in force, for the many callers that sort without being in a position to pass
 * them - main process handlers, the used_mods.txt writer, the preset and config helpers.
 *
 * React must NOT rely on this: a memo cannot list a module variable as a dependency, so a component
 * that let the rules arrive this way would keep showing a stale order. Those callers pass `edges`
 * explicitly instead, from redux, which is what makes the change visible to their dependency arrays.
 */
let activeLoadOrderEdges: LoadOrderEdges = EMPTY_LOAD_ORDER_EDGES;

export const setActiveLoadOrderEdges = (edges: LoadOrderEdges) => {
  activeLoadOrderEdges = edges;
};

export const getActiveLoadOrderEdges = () => activeLoadOrderEdges;

/** Test helper; module level state would otherwise leak from one test into the next. */
export const resetActiveLoadOrderEdges = () => {
  activeLoadOrderEdges = EMPTY_LOAD_ORDER_EDGES;
};

/**
 * The automatic order: by name, then refined so it also satisfies the load order rules.
 *
 * Rules only reorder what they actually constrain, so with none set this is exactly the name sort
 * it has always been.
 */
export function getModsSortedByNameAndRules<T extends { name: string }>(
  mods: T[],
  edges: LoadOrderEdges = activeLoadOrderEdges,
): T[] {
  return applyLoadOrderEdges(getModsSortedByName(mods), edges);
}

/**
 * Rules refine the automatic order below; the pinned mods spliced in afterwards are untouched by
 * them, which is what keeps a manual position winning over any rule.
 */
export function sortByNameAndLoadOrder<T extends Sortable>(
  mods: T[],
  edges: LoadOrderEdges = activeLoadOrderEdges,
): T[] {
  const sortedMods = getModsSortedByNameAndRules(mods, edges);
  const orderedMods = sortedMods
    .filter((mod) => mod.loadOrder != null)
    .sort((modF, modS) => (modF.loadOrder as number) - (modS.loadOrder as number));

  if (orderedMods.length === 0) return sortedMods;

  const orderedModSet = new Set(orderedMods);
  const unorderedMods = sortedMods.filter((mod) => !orderedModSet.has(mod));
  const newMods: T[] = [];
  let unorderedIndex = 0;
  let orderedIndex = 0;

  while (newMods.length < sortedMods.length) {
    while (orderedIndex < orderedMods.length && (orderedMods[orderedIndex].loadOrder as number) <= newMods.length) {
      newMods.push(orderedMods[orderedIndex]);
      orderedIndex++;
    }

    if (newMods.length >= sortedMods.length) break;

    if (unorderedIndex < unorderedMods.length) {
      newMods.push(unorderedMods[unorderedIndex]);
      unorderedIndex++;
      continue;
    }

    newMods.push(orderedMods[orderedIndex]);
    orderedIndex++;
  }

  return newMods;
}

export function getLoadOrderInsertionIndex(selectedIndex: number, placeholderIndex: number, remainingModCount: number) {
  const adjustedIndex =
    selectedIndex >= 0 && placeholderIndex > selectedIndex ? placeholderIndex - 1 : placeholderIndex;
  return Math.max(0, Math.min(adjustedIndex, remainingModCount));
}

export function getSparseLoadOrderByModName(orderedMods: Mod[], movedModName?: string) {
  const loadOrderByModName = new Map<string, number>();
  orderedMods.forEach((mod, index) => {
    if (mod.loadOrder != null || mod.name === movedModName) {
      loadOrderByModName.set(mod.name, index);
    }
  });
  return loadOrderByModName;
}

/** Orders mods to match a preset's entries, with mods the preset doesn't mention sorted after by name. */
export function sortModsAsInEntries(mods: Mod[], entries: { name: string }[]) {
  const indexMap = new Map(entries.map((entry, i) => [entry.name, i]));
  const newMods = [...mods].sort((modF, modS) => {
    const modInPresetIndexF = indexMap.get(modF.name) ?? -1;
    const modInPresetIndexS = indexMap.get(modS.name) ?? -1;

    if (modInPresetIndexF != -1 && modInPresetIndexS != -1) return modInPresetIndexF - modInPresetIndexS;
    if (modInPresetIndexF != -1) return -1;
    if (modInPresetIndexS != -1) return 1;

    return compareModNames(modF.name, modS.name);
  });
  return newMods;
}

export function getModsSortedByOrder(mods: Mod[], orderedMods: Mod[]) {
  const orderedModIndices = new Map(orderedMods.map((mod, index) => [mod, index]));
  return [...mods].sort(
    (firstMod, secondMod) =>
      (orderedModIndices.get(firstMod) ?? Number.MAX_SAFE_INTEGER) -
      (orderedModIndices.get(secondMod) ?? Number.MAX_SAFE_INTEGER),
  );
}

export function compareModNames(firstName: string, secondName: string): number {
  const len = Math.max(firstName.length, secondName.length);
  for (let i = 0; i < len; i++) {
    if (i === firstName.length) return 1;
    if (i === secondName.length) return -1;

    const diff = firstName.charCodeAt(i) - secondName.charCodeAt(i);
    if (diff === 0) continue;
    return diff < 0 ? -1 : 1;
  }

  return 0;
}

export function getModsSortedByName<T extends { name: string }>(mods: T[]): T[] {
  return [...mods].sort((firstMod, secondMod) => {
    return compareModNames(firstMod.name, secondMod.name);
  });
}

export function getModsSortedByIsDataPack(mods: Mod[]) {
  return [...mods].sort((firstMod, secondMod) => {
    if (firstMod.isInData && secondMod.isInData) return compareModNames(firstMod.name, secondMod.name);
    if (firstMod.isInData) return -1;
    if (secondMod.isInData) return 1;
    return compareModNames(firstMod.name, secondMod.name);
  });
}

/**
 * The title the list shows for a mod: decoded, and the pack name where the mod has no title at all,
 * which is what the row puts on its first line in that case.
 *
 * Sorting the raw humanName instead files a title that opens with an entity under "&" rather than under
 * the letter it is displayed as, and sends every untitled data mod to the top on an empty string.
 */
export function getModSortName(mod: Mod) {
  const decodedHumanName = decodeModText(mod.humanName).trim();
  return decodedHumanName !== "" ? decodedHumanName : mod.name;
}

export function getModsSortedByHumanName(mods: Mod[]) {
  // Decoding inside the comparator would decode each title as many times as it is compared, so the
  // keys are built once up front.
  const sortNamesByMod = new Map(mods.map((mod) => [mod, getModSortName(mod)]));
  return [...mods].sort((firstMod, secondMod) =>
    collator.compare(sortNamesByMod.get(firstMod) ?? "", sortNamesByMod.get(secondMod) ?? ""),
  );
}

export function getModsSortedByEnabled(mods: Mod[], orderedMods: Mod[], enabledFirst: boolean) {
  const orderedModIndices = new Map(orderedMods.map((mod, index) => [mod, index]));
  return [...mods].sort((firstMod, secondMod) => {
    if (firstMod.isEnabled == secondMod.isEnabled) {
      return (
        (orderedModIndices.get(firstMod) ?? Number.MAX_SAFE_INTEGER) -
        (orderedModIndices.get(secondMod) ?? Number.MAX_SAFE_INTEGER)
      );
    }
    return firstMod.isEnabled === enabledFirst ? -1 : 1;
  });
}

/**
 * Sorts by the author as the row shows it, and keeps the mods that name no author at the end.
 *
 * An empty author is not a name that happens to sort first, it is nothing to sort on, so those mods sit
 * out of the way at the bottom whichever way round the list is. That is also why the direction is a flag
 * rather than a reverse of the finished list: reversing would drag them back to the top.
 */
export function getModsSortedByAuthor(mods: Mod[], isReversed = false) {
  const authorsByMod = new Map(mods.map((mod) => [mod, decodeModText(mod.author).trim()]));

  return [...mods].sort((firstMod, secondMod) => {
    const firstAuthor = authorsByMod.get(firstMod) ?? "";
    const secondAuthor = authorsByMod.get(secondMod) ?? "";

    if (firstAuthor === "" || secondAuthor === "") {
      if (firstAuthor === secondAuthor) return compareModNames(firstMod.name, secondMod.name);
      return firstAuthor === "" ? 1 : -1;
    }

    const comparison = collator.compare(firstAuthor, secondAuthor);
    if (comparison !== 0) return isReversed ? -comparison : comparison;
    // One author's mods keep the same order either way round, which reads better than flipping them too.
    return compareModNames(firstMod.name, secondMod.name);
  });
}

export function getModsSortedByCustomizable(mods: Mod[], customizableMods: Record<string, string[]>) {
  return [...mods].sort((firstMod, secondMod) => {
    if (customizableMods[firstMod.path] && !customizableMods[secondMod.path]) return -1;
    if (!customizableMods[firstMod.path] && customizableMods[secondMod.path]) return 1;
    return collator.compare(firstMod.author, secondMod.author);
  });
}

export function getModsSortedByLastUpdated(mods: Mod[]) {
  return [...mods].sort((firstMod, secondMod) => {
    const firstModLastChanged = getModLastChanged(firstMod);
    const secondModLastChanged = getModLastChanged(secondMod);
    if (firstModLastChanged === undefined && secondModLastChanged === undefined) return 0;
    if (firstModLastChanged === undefined) return 1;
    if (secondModLastChanged === undefined) return -1;
    return secondModLastChanged - firstModLastChanged;
  });
}

/** Data folder mods use the file timestamp because it reflects local edits to Workshop copies. */
export function getModLastChanged(mod: Pick<Mod, "isInData" | "lastChanged" | "lastChangedLocal">) {
  return mod.isInData ? mod.lastChangedLocal || mod.lastChanged : mod.lastChanged || mod.lastChangedLocal;
}

export function getModsSortedBySubbedTime(mods: Mod[]) {
  return [...mods].sort((firstMod, secondMod) => {
    const firstModLastChanged = firstMod.subbedTime || getModLastChanged(firstMod);
    const secondModLastChanged = secondMod.subbedTime || getModLastChanged(secondMod);
    if (firstModLastChanged === undefined && secondModLastChanged === undefined) return 0;
    if (firstModLastChanged === undefined) return 1;
    if (secondModLastChanged === undefined) return -1;
    return secondModLastChanged - firstModLastChanged;
  });
}

/** Half-open [start, end) offsets into a string. */
export type TextRange = [number, number];

export type ModFilterMatcher = {
  matches: (text: string) => boolean;
  /** Where `text` matched, for highlighting. Non-empty exactly when `matches` is, unless the match is empty. */
  getRanges: (text: string) => TextRange[];
};

const getSubstringRanges = (text: string, needle: string): TextRange[] => {
  if (needle === "") return [];

  let lowered = text.toLowerCase();
  // A few characters ("\u0130") lowercase to two code units, which would shift every offset after them.
  let originalOffsets: number[] | undefined;
  if (lowered.length !== text.length) {
    const offsets: number[] = [];
    lowered = "";
    for (let index = 0; index < text.length; index += 1) {
      const character = text[index].toLowerCase();
      for (let unit = 0; unit < character.length; unit += 1) offsets.push(index);
      lowered += character;
    }
    originalOffsets = offsets;
  }

  const ranges: TextRange[] = [];
  for (let from = lowered.indexOf(needle); from !== -1; from = lowered.indexOf(needle, from + needle.length)) {
    const to = from + needle.length;
    ranges.push(originalOffsets ? [originalOffsets[from], originalOffsets[to - 1] + 1] : [from, to]);
  }
  return ranges;
};

const createSubstringMatcher = (needle: string): ModFilterMatcher => ({
  matches: (text) => text.toLowerCase().includes(needle),
  getRanges: (text) => getSubstringRanges(text, needle),
});

/** How the mod filter matches: a substring, or a regex when written as `/.../`. `filter` is already lowercased. */
export function createModFilterMatcher(filter: string): ModFilterMatcher {
  if (!filter.startsWith("/") || !filter.endsWith("/")) return createSubstringMatcher(filter);

  const regexPattern = filter.slice(1, filter.length - 1);
  try {
    const regexFilter = new RegExp(regexPattern, "i");
    const globalRegexFilter = new RegExp(regexPattern, "gi");
    return {
      matches: (text) => regexFilter.test(text),
      // matchAll steps past zero-length matches itself; they have nothing to highlight.
      getRanges: (text) =>
        Array.from(text.matchAll(globalRegexFilter))
          .filter((match) => match[0].length > 0)
          .map((match): TextRange => [match.index, match.index + match[0].length]),
    };
  } catch {
    return createSubstringMatcher(regexPattern.toLowerCase());
  }
}

export function getFilteredMods(mods: Mod[], filter: string, doAuthorFiltering: boolean) {
  const { matches } = createModFilterMatcher(filter);
  // Titles and authors are matched as the rows show them, entities decoded.
  return mods.filter(
    (mod) =>
      matches(mod.name.replace(".pack", "")) ||
      (mod.humanName && matches(decodeModText(mod.humanName))) ||
      (doAuthorFiltering && matches(decodeModText(mod.author))),
  );
}
