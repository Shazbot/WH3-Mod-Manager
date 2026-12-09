const EXCLUDED_CLIP = /camera|(^|[\\/_])cam[\\/_]|death|matched|dock|fall/i;
const PREFERRED_CLIP_PATTERNS = [/crew_stand_idle/i, /stand_idle/i, /[\\/_]stand[\\/_]/i];

/** Picks the standing idle of a table's clips, or undefined when none qualifies. */
export const pickStandingClip = (clips: readonly string[]): string | undefined => {
  const candidates = clips.filter((clip) => !EXCLUDED_CLIP.test(clip));
  for (const pattern of PREFERRED_CLIP_PATTERNS) {
    const match = candidates.find((clip) => pattern.test(clip));
    if (match) return match;
  }
  return undefined;
};
