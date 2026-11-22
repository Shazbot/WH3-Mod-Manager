import { XMLParser, XMLValidator } from "fast-xml-parser";
import * as parser from "luaparse";
import { DBFileName, FileAnalysisError, Pack, PackedFile } from "../packFileTypes";
import { getNativeBinding, getNativeMode } from "../native/loader";
import { appendToFileToFileRegistry } from "./fileToFileReferences";

export const packFileAnalysisErrors: Record<string, Record<DBFileName, FileAnalysisError[]>> = {};

export const emptyPackFileAnalysisErrors = () => {
  for (const packName of Object.keys(packFileAnalysisErrors)) {
    delete packFileAnalysisErrors[packName];
  }
};

let xmlParserAttributesCache: string[] = [];
const vmdParser = new XMLParser({
  ignoreAttributes: false,
  attributeValueProcessor: (attrName, attrValue, jPath) => {
    if (attrName == "model" || attrName == "definition") {
      xmlParserAttributesCache.push(attrValue);
    }
    return attrValue;
  },
});

const wsmodelParser = new XMLParser({
  ignoreAttributes: false,
  tagValueProcessor: (attrName, attrValue, jPath) => {
    if (attrName == "material" || attrName == "geometry") {
      xmlParserAttributesCache.push(attrValue);
    }
    return attrValue;
  },
});

const toIgnoreInMaterials = ["commontextures/default_black.dds", "MASK_PATH", "commontextures\\default_black.dds"];
const materialParser = new XMLParser({
  ignoreAttributes: false,
  tagValueProcessor: (attrName, attrValue, jPath) => {
    if (attrName == "shader" || attrName == "source") {
      if (!toIgnoreInMaterials.includes(attrValue) && !attrValue.endsWith("test_mask.dds"))
        xmlParserAttributesCache.push(attrValue);
    }
    return attrValue;
  },
});

export type XmlCheckKind = "vmd" | "wsmodel" | "material" | "xml";

export interface XmlCheckResult {
  /** Referenced files collected by the parser callbacks (kinds vmd/wsmodel/material only). */
  values?: string[];
  /** The validator error to record (never "Multiple possible root nodes found."). */
  error?: { code?: string; msg: string; line: number; col?: number };
  /** The JS validator threw (TypeError): the original JS path has to run. */
  fallback?: boolean;
}

export const xmlCheckKindForName = (name: string): XmlCheckKind =>
  name.endsWith(".variantmeshdefinition")
    ? "vmd"
    : name.endsWith(".wsmodel")
      ? "wsmodel"
      : name.endsWith(".xml.material")
        ? "material"
        : "xml";

/** Files that reach `appendToFileChecksRegistry` from `findPackTableReferencesOptimized`. */
export const shouldCheckXmlFile = (packFile: PackedFile): boolean =>
  (packFile.name.endsWith(".xml") ||
    packFile.name.endsWith(".xml.material") ||
    packFile.name.endsWith(".variantmeshdefinition") ||
    packFile.name.endsWith(".wsmodel")) &&
  !!packFile.text;

const parserForKind = (kind: XmlCheckKind): XMLParser | undefined =>
  kind === "vmd" ? vmdParser : kind === "wsmodel" ? wsmodelParser : kind === "material" ? materialParser : undefined;

/**
 * Pure JavaScript reference of steps 1-2 of `appendToFileChecksRegistry` (parse with callbacks, then
 * validate with allowBooleanAttributes). Shared by the native comparison and the tests.
 */
export function computeXmlCheckJs(kind: XmlCheckKind, text: string): XmlCheckResult {
  const parser = parserForKind(kind);
  if (parser) {
    try {
      xmlParserAttributesCache = [];
      parser.parse(text, true);
      return { values: xmlParserAttributesCache };
    } catch (e) {
      /* run it inside XMLValidator.validate */
    }
  }
  try {
    const result = XMLValidator.validate(text, { allowBooleanAttributes: true });
    if (result != true && result.err.msg != "Multiple possible root nodes found.") {
      return { error: { code: result.err.code, msg: result.err.msg, line: result.err.line, col: result.err.col } };
    }
    return {};
  } catch (e) {
    return { fallback: true };
  }
}

const normalizeXmlResult = (r: XmlCheckResult) => ({
  values: r.values ?? null,
  error: r.error ? { msg: r.error.msg, line: r.error.line, col: r.error.col ?? null } : null,
  fallback: !!r.fallback,
});

/** Short description of the first difference, or undefined when equal. */
export function diffXmlCheckResults(js: XmlCheckResult, native: XmlCheckResult): string | undefined {
  const a = normalizeXmlResult(js);
  const b = normalizeXmlResult(native);
  if (a.fallback !== b.fallback) return `fallback js=${a.fallback} native=${b.fallback}`;
  if (JSON.stringify(a.error) !== JSON.stringify(b.error)) return `error js=${JSON.stringify(a.error)} native=${JSON.stringify(b.error)}`;
  const av = a.values;
  const bv = b.values;
  if (!av || !bv) return av === bv ? undefined : `values js=${av ? av.length : "none"} native=${bv ? bv.length : "none"}`;
  if (av.length !== bv.length) return `values length js=${av.length} native=${bv.length}`;
  for (let i = 0; i < av.length; i++) {
    if (av[i] !== bv[i]) return `values[${i}] js=${JSON.stringify(av[i])} native=${JSON.stringify(bv[i])}`;
  }
  return undefined;
}

const prefetchedXmlChecks = new WeakMap<PackedFile, XmlCheckResult>();
let warnedNativeXmlFailure = false;

/**
 * Native prefetch for one pack: one parallel call for every file the loop of
 * `findPackTableReferencesOptimized` will hand to `appendToFileChecksRegistry`. No-op without the binding
 * or with `WHMM_NATIVE=off`; a native failure warns once and leaves the JavaScript path in charge.
 */
export function prefetchXmlFileChecks(pack: Pack): void {
  if (getNativeMode() === "off") return;
  const binding = getNativeBinding();
  if (!binding) return;
  const files = pack.packedFiles.filter(shouldCheckXmlFile);
  if (files.length === 0) return;
  try {
    const results = binding.checkXmlFiles(
      files.map((f) => ({ kind: xmlCheckKindForName(f.name), text: f.text as string })),
    );
    for (let i = 0; i < files.length; i++) prefetchedXmlChecks.set(files[i], results[i]);
  } catch (e) {
    if (!warnedNativeXmlFailure) {
      warnedNativeXmlFailure = true;
      console.warn("[native] checkXmlFiles failed, using the JavaScript XML checks:", e);
    }
  }
}

function pushFileError(pack: Pack, packFile: PackedFile, error: FileAnalysisError) {
  const packFileName = packFile.name;

  packFileAnalysisErrors[pack.name] = packFileAnalysisErrors[pack.name] || {};
  packFileAnalysisErrors[pack.name][packFileName] = packFileAnalysisErrors[pack.name][packFileName] || [];

  if (
    packFileAnalysisErrors[pack.name][packFileName].find(
      (existingError) =>
        existingError.msg == error.msg &&
        existingError.packName == error.packName &&
        existingError.packFileName == error.packFileName &&
        existingError.lineNum == error.lineNum &&
        existingError.colNum == error.colNum,
    )
  )
    return;

  packFileAnalysisErrors[pack.name][packFileName].push(error);
}

function recordValidationError(pack: Pack, packFile: PackedFile, err: NonNullable<XmlCheckResult["error"]>) {
  console.log("FAILED PARSING XML", packFile.name);
  console.log("pack name:", pack.name);
  console.log({ code: err.code, msg: err.msg, line: err.line, col: err.col });
  pushFileError(pack, packFile, {
    msg: err.msg,
    lineNum: err.line,
    colNum: err.col,
    packName: pack.name,
    packFileName: packFile.name,
  } as FileAnalysisError);
}

/** Applies a precomputed native result. Returns false when the JavaScript path has to run instead. */
function consumeXmlCheck(pack: Pack, packFile: PackedFile, native: XmlCheckResult): boolean {
  if (native.fallback) return false;
  if (getNativeMode() === "compare") {
    const js = computeXmlCheckJs(xmlCheckKindForName(packFile.name), packFile.text as string);
    const diff = diffXmlCheckResults(js, native);
    if (diff) console.warn(`[native] XML check mismatch for ${packFile.name} in ${pack.name}: ${diff}`);
    return false;
  }
  let result = native;
  if (result.values) {
    try {
      appendToFileToFileRegistry(pack, packFile, result.values);
      return true;
    } catch (e) {
      /* run it inside XMLValidator.validate */
    }
    result = computeXmlCheckJs("xml", packFile.text as string);
    if (result.fallback) return false;
  }
  if (result.error) recordValidationError(pack, packFile, result.error);
  return true;
}

export function appendScriptToFileChecksRegistry(pack: Pack, packFile: PackedFile) {
  if (!packFile.text) return;

  try {
    parser.parse(packFile.text, { luaVersion: "5.2" });
  } catch (e) {
    console.log("FAILED PARSING SCRIPT", packFile.name);
    console.log("pack name:", pack.name);
    console.log(e);

    if (e instanceof Error) {
      const error = {
        msg: e.message,
        packName: pack.name,
        packFileName: packFile.name,
      } as FileAnalysisError;

      packFileAnalysisErrors[pack.name] = packFileAnalysisErrors[pack.name] || {};
      packFileAnalysisErrors[pack.name][packFile.name] = packFileAnalysisErrors[pack.name][packFile.name] || [];

      if (
        packFileAnalysisErrors[pack.name][packFile.name].find(
          (existingError) =>
            existingError.msg == error.msg &&
            existingError.packName == error.packName &&
            existingError.packFileName == error.packFileName,
        )
      )
        return;

      packFileAnalysisErrors[pack.name][packFile.name].push(error);
    }
  }
}

export function appendToFileChecksRegistry(pack: Pack, packFile: PackedFile) {
  if (!packFile.text) return;
  const prefetched = prefetchedXmlChecks.get(packFile);
  if (prefetched) {
    prefetchedXmlChecks.delete(packFile);
    if (consumeXmlCheck(pack, packFile, prefetched)) return;
  }
  let error = null;

  try {
    if (packFile.name.endsWith(".variantmeshdefinition")) {
      try {
        xmlParserAttributesCache = [];
        vmdParser.parse(packFile.text, true);
        appendToFileToFileRegistry(pack, packFile, xmlParserAttributesCache);
        return;
      } catch (e) {
        /* run it inside XMLValidator.validate */
      }
    }
    if (packFile.name.endsWith(".wsmodel")) {
      try {
        xmlParserAttributesCache = [];
        wsmodelParser.parse(packFile.text, true);
        appendToFileToFileRegistry(pack, packFile, xmlParserAttributesCache);
        return;
      } catch (e) {
        /* run it inside XMLValidator.validate */
      }
    }
    if (packFile.name.endsWith(".xml.material")) {
      try {
        xmlParserAttributesCache = [];
        materialParser.parse(packFile.text, true);
        appendToFileToFileRegistry(pack, packFile, xmlParserAttributesCache);
        return;
      } catch (e) {
        /* run it inside XMLValidator.validate */
      }
    }

    const result = XMLValidator.validate(packFile.text, {
      allowBooleanAttributes: true,
    });
    if (result != true) {
      if (result.err.msg != "Multiple possible root nodes found.") {
        console.log("FAILED PARSING XML", packFile.name);
        console.log("pack name:", pack.name);
        console.log(result.err);
        error = {
          msg: result.err.msg,
          lineNum: result.err.line,
          colNum: result.err.col,
          packName: pack.name,
          packFileName: packFile.name,
        } as FileAnalysisError;
      }
      // console.log(packFile.text);
    } else {
      // appendToFileToFileRegistry(pack, packFile, result);
    }
  } catch (e) {
    console.log(e);
    if (e instanceof SyntaxError) {
      error = {
        msg: e.message,
        packName: pack.name,
        packFileName: packFile.name,
      } as FileAnalysisError;
    }
    console.log("XMLValidator error when reading", pack.name, packFile.name);
    console.log(e);
  }

  if (!error) return;
  pushFileError(pack, packFile, error);
}
