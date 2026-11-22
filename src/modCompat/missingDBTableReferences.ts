import { diff } from "deep-object-diff";
import appData from "../appData";
import { getDBVersionByTableName, resolveKeyValue, chunkSchemaIntoRows } from "../packFileSerializer";
import { Pack, PackTableReferences, PackName, DBRefOrigin, DBField, DBFileName } from "../packFileTypes";
import { gameToReferences, gameToDBFieldsThatReference, DBNameToDBVersions } from "../schema";
import optionalNontextFields from "../../schema/optional_nontext_fields.json";
import additionalFieldKeysOrig from "../../schema/additional_field_keys.json"; // startpos and other keys that the game is tolerant of not existing
import { parseLiveDBTablePath } from "../utility/packFileHelpers";
import { binarySearchIncludes, insertIntoPresortedArray } from "../utility/packFileSorting";
import { appendScriptToFileChecksRegistry, appendToFileChecksRegistry, prefetchXmlFileChecks, shouldCheckXmlFile } from "./fileSyntaxChecks";
import { appendToAddListenerRegistry } from "./scriptFileListenerNames";
import { appendToUniqueIdKeysRegistry } from "./uniqueDBTableIndices";
import equals from "fast-deep-equal";
import * as fs from "fs";

const additionalFieldKeys = additionalFieldKeysOrig as Record<string, Record<string, string[]>>;

export const refSorting = (a: DBRefOrigin, b: DBRefOrigin): number => {
  const f = a.targetDBFileName.localeCompare(b.targetDBFileName);
  if (f !== 0) return f;
  const c = a.targetFieldName.localeCompare(b.targetFieldName);
  if (c !== 0) return c;
  const e = a.value.localeCompare(b.value);
  if (e !== 0) return e;
  const d = a.originFieldName.localeCompare(b.originFieldName);
  if (d !== 0) return d;
  const g = a.originDBFileName.localeCompare(b.originDBFileName);
  if (g !== 0) return g;
  return a.originFileSuffix.localeCompare(b.originFileSuffix);
};

const lengthPrefixed = (...parts: string[]) => parts.map((part) => `${part.length}:${part}`).join("");

interface ReferenceColumn {
  index: number;
  dbField: DBField;
  isOwnKey: boolean;
  isReference: boolean;
  dbNameReferenceTo: string;
  dbFieldNameReferenceTo: string;
  targetIsVanilla: boolean;
  malformedTarget?: unknown;
  // filled on first use, exactly where the unhoisted loop first created them
  ownKeys?: Set<string>;
  refValues?: string[];
  refKeys?: Set<string>;
  origins?: DBRefOrigin[];
  seenOriginValues?: Set<string>;
}

/** The per-column decisions of the DB reference loop, made once per table. Columns that do nothing are left out. */
function planReferenceColumns(
  dbName: string,
  dbversion: { fields: DBField[] },
  columnCount: number,
  isVanillaPack: boolean,
  tablesToReferenceFieldNames: Record<string, string[]>,
  tablesAndDBFieldsThatReference: Record<string, Record<string, string[]>>,
  vanillaDBFileNames: Set<string>,
) {
  const columns: ReferenceColumn[] = [];
  const ownKeyNames = tablesToReferenceFieldNames[dbName];
  // don't build refs for vanilla Packs
  const referenceTargets = isVanillaPack ? undefined : tablesAndDBFieldsThatReference[dbName];
  for (let j = 0; j < columnCount; j++) {
    const dbField = dbversion.fields[j];
    const isOwnKey = !!ownKeyNames && ownKeyNames.includes(dbField.name);
    const target = referenceTargets && referenceTargets[dbField.name];
    if (!isOwnKey && !target) continue;
    const column: ReferenceColumn = {
      index: j,
      dbField,
      isOwnKey,
      isReference: !!target,
      dbNameReferenceTo: "",
      dbFieldNameReferenceTo: "",
      targetIsVanilla: false,
    };
    if (target) {
      if (Array.isArray(target)) {
        [column.dbNameReferenceTo, column.dbFieldNameReferenceTo] = target;
        column.targetIsVanilla = vanillaDBFileNames.has(column.dbNameReferenceTo);
      } else column.malformedTarget = target;
    }
    columns.push(column);
  }
  return columns;
}

export function findPackTableReferencesOptimized(packsData: Pack[], onPackChecked?: OnPackChecked) {
  const packsTableReferences: Record<string, PackTableReferences> = {};
  const allOwnKeys: Record<DBFileName, Record<string, Set<string>>> = {};
  console.time("findPackTableReferencesOptimized");
  const tablesToReferenceFieldNames = gameToReferences[appData.currentGame];
  const tablesAndDBFieldsThatReference = gameToDBFieldsThatReference[appData.currentGame];
  const vanillaPackNames = new Set(appData.vanillaPacks.map((pack) => pack.name));
  const vanillaDBFileNames = new Set(appData.vanillaPacksDBFileNames);

  for (let i = 0; i < packsData.length; i++) {
    const pack = packsData[i];
    if (onPackChecked) onPackChecked(i, packsData.length - 1, pack.name, "", "MissingKeys");
    const packTableReferences: PackTableReferences = { ownKeys: {}, refs: {}, refOrigins: {} };
    packsTableReferences[pack.name] = packTableReferences;
    const refKeySets: Record<DBFileName, Record<string, Set<string>>> = {};
    const refOriginSignatures = new Map<string, Set<string>>();
    const isVanillaPack = vanillaPackNames.has(pack.name);

    prefetchXmlFileChecks(pack);
    for (const packFile of pack.packedFiles) {
      let wasTextAnalyzed = false;
      if (packFile.name.endsWith(".lua") && packFile.text) {
        appendToAddListenerRegistry(pack, packFile.name, packFile.text);
        appendScriptToFileChecksRegistry(pack, packFile);
        wasTextAnalyzed = true;
      }

      if (shouldCheckXmlFile(packFile)) {
        appendToFileChecksRegistry(pack, packFile);
        wasTextAnalyzed = true;
      }
      if (wasTextAnalyzed) packFile.text = undefined;

      if (!packFile.schemaFields) {
        continue;
      }

      try {
        const dbName = parseLiveDBTablePath(packFile.name)?.dbName;
        if (!dbName) {
          console.log("findPackTableReferences: cannot find db name for", packFile.name);
          continue;
        }

        const dbversion = getDBVersionByTableName(packFile, dbName);

        if (!dbversion) {
          console.log("findPackTableReferences: cannot find dbversion for", packFile.name);
          continue;
        }

        const chunkedSchemaIntoRows = chunkSchemaIntoRows(packFile.schemaFields || [], dbversion);

        appendToUniqueIdKeysRegistry(pack, packFile.name, dbName, dbversion, chunkedSchemaIntoRows);

        if (chunkedSchemaIntoRows.length > 0) {
          const columns = planReferenceColumns(
            dbName,
            dbversion,
            chunkedSchemaIntoRows[0].length,
            isVanillaPack,
            tablesToReferenceFieldNames,
            tablesAndDBFieldsThatReference,
            vanillaDBFileNames,
          );
          for (let i = 0; i < chunkedSchemaIntoRows.length; i++) {
            const row = chunkedSchemaIntoRows[i];
            for (let k = 0; k < columns.length; k++) {
              const column = columns[k];
              const dbField = column.dbField;
              const cellFields = row[column.index].fields;
              let resolvedKeyValue: string | undefined;

              if (column.isOwnKey) {
                // not in a try/catch on purpose: a throw here aborts the rest of the table
                resolvedKeyValue = resolveKeyValue(dbField.field_type, cellFields);

                if (resolvedKeyValue != "") {
                  let ownKeys = column.ownKeys;
                  if (!ownKeys) {
                    allOwnKeys[dbName] = allOwnKeys[dbName] || {};
                    allOwnKeys[dbName][dbField.name] = allOwnKeys[dbName][dbField.name] || new Set();
                    ownKeys = column.ownKeys = allOwnKeys[dbName][dbField.name];
                  }
                  ownKeys.add(resolvedKeyValue);
                }
              }

              if (column.isReference) {
                // a non-array entry (an Object.prototype name) used to throw on destructuring, at this point
                if (column.malformedTarget) {
                  const [,] = column.malformedTarget as unknown as unknown[];
                }
                const dbNameReferenceTo = column.dbNameReferenceTo;
                const dbFieldNameReferenceTo = column.dbFieldNameReferenceTo;
                let refValues = column.refValues;
                if (!refValues) {
                  packTableReferences.refs[dbNameReferenceTo] = packTableReferences.refs[dbNameReferenceTo] || {};
                  packTableReferences.refs[dbNameReferenceTo][dbFieldNameReferenceTo] =
                    packTableReferences.refs[dbNameReferenceTo][dbFieldNameReferenceTo] || [];
                  refValues = column.refValues = packTableReferences.refs[dbNameReferenceTo][dbFieldNameReferenceTo];
                }

                if (resolvedKeyValue === undefined) {
                  try {
                    resolvedKeyValue = resolveKeyValue(dbField.field_type, cellFields);
                  } catch (e) {
                    console.log(dbField);
                    console.log(pack.name, packFile.name, dbName, dbField.name, cellFields);
                    continue;
                    // throw e;
                  }
                }

                // if the target is an Assembly Kit table ignore it
                if (resolvedKeyValue != "" && column.targetIsVanilla) {
                  let refKeys = column.refKeys;
                  if (!refKeys) {
                    refKeySets[dbNameReferenceTo] = refKeySets[dbNameReferenceTo] || {};
                    refKeySets[dbNameReferenceTo][dbFieldNameReferenceTo] =
                      refKeySets[dbNameReferenceTo][dbFieldNameReferenceTo] || new Set();
                    refKeys = column.refKeys = refKeySets[dbNameReferenceTo][dbFieldNameReferenceTo];
                  }
                  if (!refKeys.has(resolvedKeyValue)) {
                    refKeys.add(resolvedKeyValue);
                    refValues.push(resolvedKeyValue);
                  }

                  let origins = column.origins;
                  if (!origins) {
                    packTableReferences.refOrigins[dbNameReferenceTo] =
                      packTableReferences.refOrigins[dbNameReferenceTo] || [];
                    origins = column.origins = packTableReferences.refOrigins[dbNameReferenceTo];
                  }

                  let seenValues = column.seenOriginValues;
                  if (!seenValues) {
                    // Everything in a DBRefOrigin but `value` is constant for a column, so the dedupe key is the
                    // column plus the value. Length prefixes keep the column key injective.
                    const originKey = lengthPrefixed(
                      dbName,
                      dbNameReferenceTo,
                      dbField.name,
                      dbFieldNameReferenceTo,
                      packFile.name,
                    );
                    seenValues = refOriginSignatures.get(originKey);
                    if (!seenValues) {
                      seenValues = new Set();
                      refOriginSignatures.set(originKey, seenValues);
                    }
                    column.seenOriginValues = seenValues;
                  }
                  if (!seenValues.has(resolvedKeyValue)) {
                    seenValues.add(resolvedKeyValue);
                    origins.push({
                      originDBFileName: dbName,
                      targetDBFileName: dbNameReferenceTo,
                      value: resolvedKeyValue,
                      originFieldName: dbField.name,
                      targetFieldName: dbFieldNameReferenceTo,
                      originFileSuffix: packFile.name,
                    });
                  }
                }
              }
            }
          }
        }

        // console.log("FOUND CONFLICT");
        // console.log(pack.name, packTwo.name, packFile.name, packTwoFile.name, v1);
      } catch (e) {
        console.log(e);
      }
    }
  }

  const foundMissingRefs: Record<PackName, DBRefOrigin[]> = {};
  for (const [packName, packTableReferences] of Object.entries(packsTableReferences)) {
    // don't check vanilla packs for missing refs
    if (vanillaPackNames.has(packName)) continue;

    for (const [dbFileName, dbFieldNameToRefKeys] of Object.entries(packTableReferences.refs)) {
      for (const [dbFieldName, refKeys] of Object.entries(dbFieldNameToRefKeys)) {
        let reference: DBField | undefined = undefined;
        // console.log("dbFileName:", dbFileName);
        for (const version of DBNameToDBVersions[appData.currentGame][dbFileName]) {
          reference = version.fields.find((field) => field.name == dbFieldName);
          if (reference) break;
        }
        if (!reference) {
          console.log("couldn't find reference for", dbFileName, dbFieldName);
          continue;
        }

        // console.log("dbFieldName is", dbFieldName);
        // console.log("ref is", reference.is_reference);
        const dbFileNameToSearch = dbFileName;
        const dbFieldNameToSearch = dbFieldName;

        // console.log("searching for", dbFileNameToSearch, dbFieldNameToSearch);

        // if it's an Assembly Kit table ignore it
        if (!vanillaDBFileNames.has(dbFileNameToSearch)) continue;

        for (const refKey of refKeys) {
          const foundRef =
            !!allOwnKeys[dbFileNameToSearch] &&
            !!allOwnKeys[dbFileNameToSearch][dbFieldNameToSearch] &&
            allOwnKeys[dbFileNameToSearch][dbFieldNameToSearch].has(refKey);
          if (!foundRef) {
            // console.log(
            //   `DIDN'T FIND ${refKey} IN ${dbFileNameToSearch} ${dbFieldNameToSearch}, source is ${dbFieldName} from ${dbFileName}`
            // );

            if (packTableReferences.refOrigins[dbFileNameToSearch]) {
              const refs = packTableReferences.refOrigins[dbFileNameToSearch].filter(
                (refOrigin) =>
                  refOrigin.targetDBFileName === dbFileNameToSearch &&
                  refOrigin.value === refKey &&
                  refOrigin.targetFieldName === dbFieldNameToSearch,
              );
              for (const ref of refs) {
                // check if it's an optional non-text field with value 0 and skip it in that case
                const optionalNonTextFieldsInTable = (optionalNontextFields as Record<string, string[]>)[
                  ref.originDBFileName
                ];
                if (
                  optionalNonTextFieldsInTable &&
                  optionalNonTextFieldsInTable.includes(ref.originFieldName) &&
                  ref.value == "0"
                ) {
                  console.log("Found optional missing ref, skipping it:", ref);
                  continue;
                }

                const additionalFieldKeysTableName = additionalFieldKeys[ref.targetDBFileName];
                if (additionalFieldKeysTableName) {
                  if (additionalFieldKeysTableName[ref.targetFieldName]?.includes(ref.value)) {
                    console.log("Found missing ref that is in additional field keys, skipping it:", ref);
                    continue;
                  }
                }

                foundMissingRefs[packName] = foundMissingRefs[packName] || [];
                foundMissingRefs[packName].push(ref);
                // console.log("missing ref:", ref);
                // console.log(
                //   `MISSING ${refKey} referenced in ${ref.originDBFileName}, column: ${ref.originFieldName}`
                // );
              }
            }
          }
        }
      }
    }
  }

  console.timeEnd("findPackTableReferencesOptimized");

  return foundMissingRefs;
}

// TEST METHOD, test the optimized algorithm against the unoptimized one to check for equality
export function findPackTableMissingReferencesAndCompareWithUnoptimizedMethod(
  packsData: Pack[],
  onPackChecked?: OnPackChecked,
) {
  const missingRefs1 = findPackTableReferences(packsData, onPackChecked);
  const missingRefs2 = findPackTableMissingReferences(packsData, onPackChecked);

  Object.values(missingRefs1).forEach((refs) => refs.sort(refSorting));
  Object.values(missingRefs2).forEach((refs) => refs.sort(refSorting));
  const areEqual = equals(missingRefs1, missingRefs2);
  console.log("missingRefs1 and missingRefs2 EQUAL:", areEqual);
  const diffData = diff(missingRefs1, missingRefs2);
  if (!areEqual) {
    fs.writeFileSync("findPackTableMissingReferences.json", JSON.stringify(diffData));
    fs.writeFileSync("findPackTableMissingReferencesFIRST.json", JSON.stringify(missingRefs1));
    fs.writeFileSync("findPackTableMissingReferencesSECOND.json", JSON.stringify(missingRefs2));
  }
  return missingRefs1;
}

export function findPackTableMissingReferences(packsData: Pack[], onPackChecked?: OnPackChecked) {
  const missingRefs = findPackTableReferencesOptimized(packsData, onPackChecked);

  Object.values(missingRefs).forEach((refs) => refs.sort(refSorting));

  return missingRefs;
}

export function findPackTableReferences(packsData: Pack[], onPackChecked?: OnPackChecked) {
  const packsTableReferences: Record<string, PackTableReferences> = {};
  console.time("packTableReferences");
  const tablesToReferenceFieldNames = gameToReferences[appData.currentGame];
  const tablesAndDBFieldsThatReference = gameToDBFieldsThatReference[appData.currentGame];

  for (let i = 0; i < packsData.length; i++) {
    const pack = packsData[i];
    const packTableReferences: PackTableReferences = { ownKeys: {}, refs: {}, refOrigins: {} };
    packsTableReferences[pack.name] = packTableReferences;

    for (const packFile of pack.packedFiles) {
      if (!packFile.schemaFields) {
        continue;
      }

      try {
        const dbName = parseLiveDBTablePath(packFile.name)?.dbName;
        if (!dbName) {
          console.log("findPackTableReferences: cannot find db name for", packFile.name);
          continue;
        }

        const dbversion = getDBVersionByTableName(packFile, dbName);

        if (!dbversion) {
          console.log("findPackTableReferences: cannot find dbversion for", packFile.name);
          continue;
        }

        const chunkedSchemaIntoRows = chunkSchemaIntoRows(packFile.schemaFields || [], dbversion);

        for (let i = 0; i < chunkedSchemaIntoRows.length; i++) {
          for (let j = 0; j < chunkedSchemaIntoRows[i].length; j++) {
            const dbField = dbversion.fields[j];
            if (tablesToReferenceFieldNames[dbName] && tablesToReferenceFieldNames[dbName].includes(dbField.name)) {
              packTableReferences.ownKeys[dbName] = packTableReferences.ownKeys[dbName] || {};
              packTableReferences.ownKeys[dbName][dbField.name] =
                packTableReferences.ownKeys[dbName][dbField.name] || [];

              const resolvedKeyValue = resolveKeyValue(dbField.field_type, chunkedSchemaIntoRows[i][j].fields);

              if (
                resolvedKeyValue != "" &&
                !packTableReferences.ownKeys[dbName][dbField.name].includes(resolvedKeyValue)
              )
                packTableReferences.ownKeys[dbName][dbField.name].push(resolvedKeyValue);
            }

            if (
              // don't build refs for vanilla Packs
              !appData.vanillaPacks.some((vanillaPack) => vanillaPack.name == pack.name) &&
              tablesAndDBFieldsThatReference[dbName] &&
              tablesAndDBFieldsThatReference[dbName][dbField.name]
            ) {
              const [dbNameReferenceTo, dbFieldNameReferenceTo] = tablesAndDBFieldsThatReference[dbName][dbField.name];
              packTableReferences.refs[dbNameReferenceTo] = packTableReferences.refs[dbNameReferenceTo] || {};
              packTableReferences.refs[dbNameReferenceTo][dbFieldNameReferenceTo] =
                packTableReferences.refs[dbNameReferenceTo][dbFieldNameReferenceTo] || [];

              let resolvedKeyValue = "";
              try {
                resolvedKeyValue = resolveKeyValue(dbField.field_type, chunkedSchemaIntoRows[i][j].fields);
              } catch (e) {
                console.log(dbField);
                console.log(pack.name, packFile.name, dbName, dbField.name, chunkedSchemaIntoRows[i][j].fields);
                throw e;
              }

              if (resolvedKeyValue != "")
                if (appData.vanillaPacksDBFileNames.includes(dbNameReferenceTo)) {
                  // if it's an Assembly Kit table ignore it
                  if (!packTableReferences.refs[dbNameReferenceTo][dbFieldNameReferenceTo].includes(resolvedKeyValue))
                    packTableReferences.refs[dbNameReferenceTo][dbFieldNameReferenceTo].push(resolvedKeyValue);

                  const newRefOrigin = {
                    originDBFileName: dbName,
                    targetDBFileName: dbNameReferenceTo,
                    value: resolvedKeyValue,
                    originFieldName: dbField.name,
                    targetFieldName: dbFieldNameReferenceTo,
                    originFileSuffix: packFile.name,
                  };

                  packTableReferences.refOrigins[dbNameReferenceTo] =
                    packTableReferences.refOrigins[dbNameReferenceTo] || [];

                  if (
                    !packTableReferences.refOrigins[dbNameReferenceTo].some(
                      (refOrigin) =>
                        refOrigin.originDBFileName === newRefOrigin.originDBFileName &&
                        refOrigin.targetDBFileName === newRefOrigin.targetDBFileName &&
                        refOrigin.value === newRefOrigin.value &&
                        refOrigin.originFieldName === newRefOrigin.originFieldName &&
                        refOrigin.targetFieldName === newRefOrigin.targetFieldName &&
                        refOrigin.originFileSuffix === newRefOrigin.originFileSuffix,
                    )
                  )
                    packTableReferences.refOrigins[dbNameReferenceTo].push(newRefOrigin);
                } else {
                  // console.log("NOT IN VANILLA PACKS:", dbNameReferenceTo);
                }
            }
          }
        }

        // console.log("FOUND CONFLICT");
        // console.log(pack.name, packTwo.name, packFile.name, packTwoFile.name, v1);
      } catch (e) {
        console.log(e);
      }
    }
  }

  const foundMissingRefs: Record<PackName, DBRefOrigin[]> = {};
  for (const [packName, packTableReferences] of Object.entries(packsTableReferences)) {
    // don't check vanilla packs for missing refs
    if (appData.vanillaPacks.some((vanillaPack) => vanillaPack.name == packName)) continue;

    for (const [dbFileName, dbFieldNameToRefKeys] of Object.entries(packTableReferences.refs)) {
      for (const [dbFieldName, refKeys] of Object.entries(dbFieldNameToRefKeys)) {
        let reference: DBField | undefined = undefined;
        // console.log("dbFileName:", dbFileName);
        for (const version of DBNameToDBVersions[appData.currentGame][dbFileName]) {
          reference = version.fields.find((field) => field.name == dbFieldName);
          if (reference) break;
        }
        if (!reference) continue;

        // console.log("dbFieldName is", dbFieldName);
        // console.log("ref is", reference.is_reference);
        // const dbFileNameToSearch = `${reference.is_reference[0]}_tables`;
        // const dbFieldNameToSearch = reference.is_reference[1];
        const dbFileNameToSearch = dbFileName;
        const dbFieldNameToSearch = dbFieldName;

        // if it's an Assembly Kit table ignore it
        if (!appData.vanillaPacksDBFileNames.includes(dbFileNameToSearch)) continue;

        for (const refKey of refKeys) {
          let foundRef = false;
          for (const packTableReferenceForRefSearch of Object.values(packsTableReferences)) {
            foundRef =
              packTableReferenceForRefSearch.ownKeys[dbFileNameToSearch] &&
              !!packTableReferenceForRefSearch.ownKeys[dbFileNameToSearch][dbFieldNameToSearch]?.find(
                (ownKeyInOtherPack) => ownKeyInOtherPack == refKey,
              );
            if (foundRef) {
              // console.log(
              //   "FOUND",
              //   packName,
              //   dbFileName,
              //   refKey,
              //   "IN",
              //   dbFileNameToSearch,
              //   dbFieldNameToSearch
              // );
              break;
            }
          }
          if (!foundRef) {
            // console.log(
            //   `DIDN'T FIND ${refKey} IN ${dbFileNameToSearch} ${dbFieldNameToSearch}, source is ${dbFieldName} from ${dbFileName}`
            // );

            if (packTableReferences.refOrigins[dbFileNameToSearch]) {
              const refs = packTableReferences.refOrigins[dbFileNameToSearch].filter(
                (refOrigin) =>
                  refOrigin.targetDBFileName === dbFileNameToSearch &&
                  refOrigin.value === refKey &&
                  refOrigin.targetFieldName === dbFieldNameToSearch,
              );
              for (const ref of refs) {
                // check if it's an optional non-text field with value 0 and skip it in that case
                const optionalNonTextFieldsInTable = (optionalNontextFields as Record<string, string[]>)[
                  ref.originDBFileName
                ];
                if (
                  optionalNonTextFieldsInTable &&
                  optionalNonTextFieldsInTable.includes(ref.originFieldName) &&
                  ref.value == "0"
                ) {
                  console.log("Found optional missing ref, skipping it:", ref);
                  continue;
                }

                const additionalFieldKeysTableName = additionalFieldKeys[ref.targetDBFileName];
                if (additionalFieldKeysTableName) {
                  if (additionalFieldKeysTableName[ref.targetFieldName]?.includes(ref.value)) {
                    console.log("Found missing ref that is in additional field keys, skipping it:", ref);
                    continue;
                  }
                }

                foundMissingRefs[packName] = foundMissingRefs[packName] || [];
                foundMissingRefs[packName].push(ref);
                // console.log(
                //   `MISSING ${refKey} referenced in ${ref.originDBFileName}, column: ${ref.originFieldName}`
                // );
              }
            }
          }
        }
      }
    }
  }

  console.timeEnd("packTableReferences");
  return foundMissingRefs;
}
