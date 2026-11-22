// Frozen verbatim copy of findPackTableReferencesOptimized (before the DB reference loop was hoisted).
// Oracle for test/modCompat/missingRefsLoop.node.test.ts and the real-data comparison. Do not "improve" it.
import appData from "../../src/appData";
import { getDBVersionByTableName, resolveKeyValue, chunkSchemaIntoRows } from "../../src/packFileSerializer";
import { Pack, PackTableReferences, PackName, DBRefOrigin, DBField, DBFileName } from "../../src/packFileTypes";
import { gameToReferences, gameToDBFieldsThatReference, DBNameToDBVersions } from "../../src/schema";
import optionalNontextFields from "../../schema/optional_nontext_fields.json";
import additionalFieldKeysOrig from "../../schema/additional_field_keys.json";
import { parseLiveDBTablePath } from "../../src/utility/packFileHelpers";
import {
  appendScriptToFileChecksRegistry,
  appendToFileChecksRegistry,
  prefetchXmlFileChecks,
  shouldCheckXmlFile,
} from "../../src/modCompat/fileSyntaxChecks";
import { appendToAddListenerRegistry } from "../../src/modCompat/scriptFileListenerNames";
import { appendToUniqueIdKeysRegistry } from "../../src/modCompat/uniqueDBTableIndices";

const additionalFieldKeys = additionalFieldKeysOrig as Record<string, Record<string, string[]>>;

export function findPackTableReferencesOptimizedReference(packsData: Pack[], onPackChecked?: OnPackChecked) {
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
    const refOriginSignatures = new Set<string>();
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

        for (let i = 0; i < chunkedSchemaIntoRows.length; i++) {
          for (let j = 0; j < chunkedSchemaIntoRows[i].length; j++) {
            const dbField = dbversion.fields[j];
            if (tablesToReferenceFieldNames[dbName] && tablesToReferenceFieldNames[dbName].includes(dbField.name)) {
              const resolvedKeyValue = resolveKeyValue(dbField.field_type, chunkedSchemaIntoRows[i][j].fields);

              if (resolvedKeyValue != "") {
                allOwnKeys[dbName] = allOwnKeys[dbName] || {};
                allOwnKeys[dbName][dbField.name] = allOwnKeys[dbName][dbField.name] || new Set();
                allOwnKeys[dbName][dbField.name].add(resolvedKeyValue);
              }
            }

            if (
              // don't build refs for vanilla Packs
              !isVanillaPack &&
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
                continue;
                // throw e;
              }

              if (resolvedKeyValue != "")
                if (vanillaDBFileNames.has(dbNameReferenceTo)) {
                  // if it's an Assembly Kit table ignore it
                  refKeySets[dbNameReferenceTo] = refKeySets[dbNameReferenceTo] || {};
                  refKeySets[dbNameReferenceTo][dbFieldNameReferenceTo] =
                    refKeySets[dbNameReferenceTo][dbFieldNameReferenceTo] || new Set();
                  const refKeys = refKeySets[dbNameReferenceTo][dbFieldNameReferenceTo];
                  if (!refKeys.has(resolvedKeyValue)) {
                    refKeys.add(resolvedKeyValue);
                    packTableReferences.refs[dbNameReferenceTo][dbFieldNameReferenceTo].push(resolvedKeyValue);
                  }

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

                  const refOriginSignature = JSON.stringify(newRefOrigin);
                  if (!refOriginSignatures.has(refOriginSignature)) {
                    refOriginSignatures.add(refOriginSignature);
                    packTableReferences.refOrigins[dbNameReferenceTo].push(newRefOrigin);
                  }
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
