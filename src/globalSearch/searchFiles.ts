import { decodePackedTextBuffer, isTextPackedFilePath } from "../utility/packFileViewing";
import type { PackedFile } from "../packFileTypes";
import { scanBytesForMatches } from "./byteScan";
import { canPrefilterQuery, type PackPrefilter } from "./nativePrefilter";
import type { SearchEngineContext } from "./engineTypes";
import { scanTextForMatches } from "./textScan";
import type { GlobalSearchRigidModelResult, GlobalSearchTextResult } from "./types";

export type PackedFileBufferVisitor = (
  packPath: string,
  wanted: (name: string) => boolean,
  visit: (packedFile: PackedFile, buffer: Buffer) => Promise<void | false> | void | false,
  options: {
    maxFileBytes?: number;
    onSkipped?: (packedFile: PackedFile, reason: "tooLarge" | "unreadable") => void;
  },
) => Promise<void>;

const isRigidModelPath = (name: string): boolean => name.replace(/\//g, "\\").toLowerCase().endsWith(".rigid_model_v2");

export interface PackFilesPrefilter {
  run: PackPrefilter;
  /** Normalized names the visitor is restricted to (vanilla winning files). */
  onlyNames?: readonly string[];
  /** Read every file anyway and warn when a file claimed to have no match produced a result. */
  compare?: boolean;
}

export const searchPackFiles = async (
  packPath: string,
  context: SearchEngineContext,
  forEachPackedFileBuffer: PackedFileBufferVisitor,
  prefilter?: PackFilesPrefilter,
): Promise<"canceled" | "complete" | "stopped"> => {
  const wantsText = context.request.kinds.text;
  const wantsRigid = context.request.kinds.rigidModel;
  let stopped = false;
  const isWanted = (name: string): boolean => {
    const lowerName = name.replace(/\//g, "\\").toLowerCase();
    return (wantsText && isTextPackedFilePath(lowerName)) || (wantsRigid && isRigidModelPath(lowerName));
  };
  // Files the native pre-filter proves match-free are marked as scanned, in the same order TS would
  // have visited them, but never read. Everything else goes through the unchanged scanners.
  const noMatch =
    prefilter && (wantsText || wantsRigid) && canPrefilterQuery(context.request, context.matcher)
      ? await prefilter.run(packPath, {
          query: context.request.query,
          caseSensitive: context.request.caseSensitive,
          text: wantsText,
          rigid: wantsRigid,
          maxFileBytes: context.request.maxFileBytes ?? Number.MAX_SAFE_INTEGER,
          onlyNames: prefilter.onlyNames,
        })
      : undefined;
  const skipUnread = noMatch !== undefined && !prefilter?.compare;
  const warnIfClaimed = (name: string, matchCount: number) => {
    if (noMatch?.has(name) && matchCount > 0) {
      console.warn(`global search prefilter: ${packPath}: ${name} was claimed to have no match but has ${matchCount}`);
    }
  };
  await forEachPackedFileBuffer(
    packPath,
    skipUnread
      ? (name) => {
          if (!isWanted(name)) return false;
          if (!noMatch.has(name)) return true;
          if (!context.isCanceled()) context.markFile(packPath, name);
          return false;
        }
      : isWanted,
    async (packedFile, buffer) => {
      if (context.isCanceled()) return false;
      context.markFile(packPath, packedFile.name);
      const lowerName = packedFile.name.replace(/\//g, "\\").toLowerCase();
      const isRigid = isRigidModelPath(lowerName);
      if (isRigid) {
        const scan = scanBytesForMatches(buffer, context.matcher, { maxMatches: context.maxResultsPerFile });
        warnIfClaimed(packedFile.name, scan.length);
        if (scan.truncated) context.markTruncated();
        for (const match of scan) {
          const result: GlobalSearchRigidModelResult = {
            kind: "rigidModel",
            packPath,
            packLabel: context.packLabel,
            filePath: packedFile.name,
            offset: match.offset,
            encoding: match.encoding,
            excerpt: match.excerpt,
            matchStartInExcerpt: match.matchStartInExcerpt,
            matchEndInExcerpt: match.matchEndInExcerpt,
          };
          const outcome = context.addResult(result);
          if (outcome === "stopTarget") {
            stopped = true;
            return false;
          }
          if (outcome === "stopFile") break;
        }
      } else {
        const scan = scanTextForMatches(decodePackedTextBuffer(buffer), context.matcher, {
          maxMatches: context.maxResultsPerFile,
        });
        warnIfClaimed(packedFile.name, scan.length);
        if (scan.truncated) context.markTruncated();
        for (const match of scan) {
          const result: GlobalSearchTextResult = {
            kind: "text",
            packPath,
            packLabel: context.packLabel,
            filePath: packedFile.name,
            line: match.line,
            column: match.column,
            offset: match.offset,
            excerpt: match.excerpt,
            matchStartInExcerpt: match.matchStartInExcerpt,
            matchEndInExcerpt: match.matchEndInExcerpt,
          };
          const outcome = context.addResult(result);
          if (outcome === "stopTarget") {
            stopped = true;
            return false;
          }
          if (outcome === "stopFile") break;
        }
      }
      return context.isCanceled() ? false : undefined;
    },
    {
      maxFileBytes: context.request.maxFileBytes,
      onSkipped: (packedFile, reason) => context.addSkipped({ packPath, filePath: packedFile.name, reason }),
    },
  );
  if (context.isCanceled()) return "canceled";
  return stopped ? "stopped" : "complete";
};
