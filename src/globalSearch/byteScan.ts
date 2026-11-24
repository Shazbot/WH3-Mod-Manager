import type { SearchMatcher } from "./matcher";

const constrainWholeFileAnchors = (pattern: RegExp, allowStart: boolean, allowEnd: boolean): RegExp => {
  if (allowStart && allowEnd) return pattern;

  let source = "";
  let inCharacterClass = false;
  for (let index = 0; index < pattern.source.length; index++) {
    const character = pattern.source[index];
    if (character === "\\") {
      source += character;
      if (index + 1 < pattern.source.length) source += pattern.source[++index];
      continue;
    }
    if (character === "[") inCharacterClass = true;
    if (character === "]" && inCharacterClass) inCharacterClass = false;
    const disabledStart = character === "^" && !inCharacterClass && !allowStart;
    const disabledEnd = character === "$" && !inCharacterClass && !allowEnd;
    source += disabledStart || disabledEnd ? "(?!)" : character;
  }
  return new RegExp(source, pattern.flags);
};

const withGlobal = (pattern: RegExp): RegExp => {
  const flags = pattern.flags.includes("g") ? pattern.flags : `${pattern.flags}g`;
  return new RegExp(pattern.source, flags.replace("y", ""));
};

const forEachDecodedMatch = (
  value: string,
  matcher: SearchMatcher,
  allowStart: boolean,
  allowEnd: boolean,
  visit: (start: number, end: number) => boolean,
): boolean => {
  if (!matcher.isValidRegex || matcher.isEmpty) return false;
  const constrained = constrainWholeFileAnchors(matcher.toRegExp(), allowStart, allowEnd);
  const pattern = withGlobal(constrained);
  let foundAny = false;
  for (;;) {
    const found = pattern.exec(value);
    if (!found) break;
    const start = found.index;
    const end = start + found[0].length;
    foundAny = true;
    if (!visit(start, end)) return true;
    if (found[0].length === 0) pattern.lastIndex++;
  }
  return foundAny;
};

/**
 * Whether one window of a streamed pack search (`searchInsidePacks`) holds a match, as UTF-8 and as UTF-16LE at
 * both byte alignments. `allowStart` / `allowEnd` say whether the window starts or ends at the true file boundary,
 * which is what `^` and `$` may match. (The global search itself scans in Rust since S2b.)
 */
export const containsBytesInWindow = (
  buffer: Buffer,
  matcher: SearchMatcher,
  allowStart: boolean,
  allowEnd: boolean,
): boolean =>
  forEachDecodedMatch(buffer.toString("utf8"), matcher, allowStart, allowEnd, () => false) ||
  forEachDecodedMatch(buffer.toString("utf16le"), matcher, allowStart, allowEnd, () => false) ||
  forEachDecodedMatch(buffer.subarray(1).toString("utf16le"), matcher, allowStart, allowEnd, () => false);
