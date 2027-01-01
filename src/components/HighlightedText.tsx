import React from "react";
import type { ModFilterMatcher } from "../modSortingHelpers";

type HighlightedTextProps = {
  text: string;
  /** Absent while nothing is filtered. */
  matcher: ModFilterMatcher | undefined;
};

/** `text` with the parts the mod filter matched marked. */
const HighlightedText = ({ text, matcher }: HighlightedTextProps) => {
  const ranges = matcher?.getRanges(text);
  if (!ranges || ranges.length === 0) return text;

  return (
    // One element, so a flex parent does not lay the pieces out as separate items.
    <span>
      {ranges.map(([start, end], index) => (
        <React.Fragment key={start}>
          {text.slice(index === 0 ? 0 : ranges[index - 1][1], start)}
          <mark className="rounded-sm bg-blue-500/40 text-inherit">{text.slice(start, end)}</mark>
        </React.Fragment>
      ))}
      {text.slice(ranges[ranges.length - 1][1])}
    </span>
  );
};

export default HighlightedText;
