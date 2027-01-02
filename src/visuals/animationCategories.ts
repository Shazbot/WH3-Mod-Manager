/** Grouping of a battle animation table's clips for the Unit Viewer's animation dropdown. */

/** The dropdown's groups in display order. Ids are the backend's; `hidden` slots are not listed. */
export const LISTED_ANIMATION_CATEGORIES = [
  "idle",
  "movement",
  "melee",
  "ranged",
  "spells",
  "defence",
  "duels",
  "hitReactions",
  "deaths",
  "artillery",
  "other",
] as const;

export type ListedAnimationCategory = (typeof LISTED_ANIMATION_CATEGORIES)[number];
export type AnimationCategory = ListedAnimationCategory | "hidden";

/** One clip of one slot of a table, by slot number. */
export type BinAnimationEntry = {
  slot: string;
  category: AnimationCategory;
  path: string;
  metadataPath?: string;
};

export type ListedBinAnimation = BinAnimationEntry & { category: ListedAnimationCategory };

type AnimationIdentity = {
  path: string;
  packIndex?: number | string | null;
  fragmentPath?: string | null;
  metadataPath?: string | null;
};

const normalizePath = (path?: string | null) => (path ?? "").replaceAll("\\", "/").toLowerCase();

/** Identifies what is actually exported, so that options naming the same clip share one fetch. */
export const getAnimationClipKey = ({ path, packIndex, fragmentPath, metadataPath }: AnimationIdentity) =>
  [normalizePath(path), packIndex ?? "", normalizePath(fragmentPath), normalizePath(metadataPath)].join("\0");

/** `ATTACK_1` as `Attack 1`. */
export const formatAnimationSlot = (slot: string) => {
  const words = slot.replaceAll("_", " ").toLowerCase();
  return words.charAt(0).toUpperCase() + words.slice(1);
};

/**
 * The clips to list, in category order and by slot inside one. A clip used by several slots of a category appears once
 * there; `standing` gives that clip its metadata, as slots can share a clip and differ in it.
 */
export const listBinAnimations = (
  entries: readonly BinAnimationEntry[],
  standing?: { path: string; metadataPath?: string | null },
): ListedBinAnimation[] =>
  LISTED_ANIMATION_CATEGORIES.flatMap((category) => {
    const byPath = new Map<string, ListedBinAnimation>();
    for (const entry of entries) {
      const path = normalizePath(entry.path);
      if (entry.category !== category || byPath.has(path)) continue;
      const isStanding = category === "idle" && path === normalizePath(standing?.path);
      byPath.set(path, {
        ...entry,
        category,
        metadataPath: isStanding ? (standing?.metadataPath ?? undefined) : entry.metadataPath,
      });
    }
    return [...byPath.values()];
  });

/**
 * The option standing for the same animation in another list: the same clip and fragment (with the same metadata when
 * there is a choice), else the same clip.
 */
export const findMatchingAnimation = <T extends { path: string; reference?: AnimationIdentity }>(
  options: readonly T[],
  wanted: AnimationIdentity,
): T | undefined => {
  if (!wanted.path) return options.find((option) => !option.reference);
  const samePath = options.filter((option) => normalizePath(option.path) === normalizePath(wanted.path));
  const sameFragment = samePath.filter(
    (option) => normalizePath(option.reference?.fragmentPath) === normalizePath(wanted.fragmentPath),
  );
  return (
    sameFragment.find(
      (option) => normalizePath(option.reference?.metadataPath) === normalizePath(wanted.metadataPath),
    ) ??
    sameFragment[0] ??
    samePath[0]
  );
};

/** Background loading order: as listed, duels last (the largest group and the least picked). */
export const getAnimationPrefetchOrder = <T extends { clipKey: string; category?: AnimationCategory }>(
  options: readonly T[],
) => [
  ...new Set(
    [
      ...options.filter((option) => option.category !== "duels"),
      ...options.filter((option) => option.category === "duels"),
    ]
      .map((option) => option.clipKey)
      .filter(Boolean),
  ),
];
