import BinaryFile from "./utility/binaryFile";
import { createWriteStream, WriteStream } from "fs";
import { pipeline, Writable } from "stream";
import { promisify } from "util";
import {
  Field,
  FIELD_TYPE,
  FIELD_VALUE,
  Pack,
  PackedFile,
  PackHeader,
  SchemaField,
  SCHEMA_FIELD_TYPE,
  AmendedSchemaField,
  NewPackedFile,
  DBVersion,
  LocVersion,
  LocFields,
} from "./packFileTypes";
import clone from "just-clone";
import {
  emptyMovie,
  autoStartCustomBattleScript,
  autoStartNewCampaignScript,
  autoStartNewCampaignContinueScript,
} from "./helperPackData";
import { DBNameToDBVersions } from "./schema";
import * as nodePath from "path";
import appData from "./appData";
import { format } from "date-fns";
import { Blob } from "buffer";
import * as fsExtra from "fs-extra";
import { getDBName, getDBPackedFilePath, parseDBTablePath, resolveParsedDBVersion } from "./utility/packFileHelpers";
import { groupPackedFilesIntoReadRuns } from "./utility/packedFileReadRuns";
import { normalizePackFilePathKey } from "./utility/packFilePathUtils";
import { isPackedFlowName } from "./nodeGraph/flowPackOperations";
import { isPartialFile } from "./nodeGraph/partialFile";
import getPackTableData, { isSchemaFieldNumber, isSchemaFieldNumberInteger } from "./utility/frontend/packDataHandling";
import { gameToIntroMovies, gameToPackHeader, supportsCompression } from "./supportedGames";
import { getSavesFolderPath } from "./gameSaves";
import { createMainCommands } from "./backend/main";
import { modFileActionsNative, statExists } from "./utility/modFileActionsNative";
import type { Commands } from "./backend/client";
import { getNativeBinding, type NativeBinding, type NativeSchemaHandle } from "./native/loader";
import * as fs from "fs";
import { comparePackedFileNames } from "./utility/packFileSorting";
import { hasPackedFileNameHash } from "./utility/packFileIndex";
import bs from "binary-search";
import {
  decompressPackedPayload as decompressPackedPayloadCore,
  findUnsupportedFieldType,
  parseTypeBufferExact,
  packGames,
  packGameSupportsCompression,
  packGameToHeader,
  openNativePackReaderAsync,
  readPackIndexMetadataFromReaderNativeAsync,
  readDbTablePreamble,
  readPackIndex,
  rewritePackFromIndex,
  serializePackFileDataToBuffer as serializePackFileDataToBufferCore,
  serializeSchemaFieldToBuffer as serializeSchemaFieldToBufferCore,
  writeRawPack,
} from "./packCore";
import {
  getCurrentVanillaPackIndex,
  rememberVanillaPackIndex,
  shouldUseVanillaPackFilesCacheWriter,
} from "./vanillaPackFilesCache";
// console.log(DBNameToDBVersions.land_units_officers_tables);
const string_schema = `{
    "units_custom_battle_permissions_tables": {
      "10": [
        ["faction", "StringU8", "1"],
        ["general_unit", "Boolean", "2"],
        ["unit", "StringU8", "0"],
        ["siege_unit_attacker", "Boolean", "3"],
        ["siege_unit_defender", "Boolean", "4"],
        ["general_portrait", "OptionalStringU8", "5"],
        ["general_uniform", "OptionalStringU8", "6"],
        ["set_piece_character", "OptionalStringU8", "7"],
        ["campaign_exclusive", "Boolean", "8"],
        ["armory_item_set", "OptionalStringU8", "9"]
      ]
    }}`;
const object_schema = JSON.parse(string_schema);
const latest_version = Object.keys(object_schema.units_custom_battle_permissions_tables).sort()[0];
const ver_schema = object_schema.units_custom_battle_permissions_tables[latest_version];
export const decompressPackedPayload = decompressPackedPayloadCore;
const PACKED_FILE_INDEX_READ_MAX_GAP_BYTES = 16 * 1024;
const PACKED_FILE_INDEX_READ_MAX_SPAN_BYTES = 4 * 1024 * 1024;
const guiReadSchemas = new WeakMap<
  NativeBinding,
  Map<string, { definitions: object; schema: NativeSchemaHandle; tableDefinitions: Map<string, object> }>
>();
const getNativeGuiReadSchema = (
  binding: NativeBinding,
  game: string,
  table: string,
): NativeSchemaHandle | undefined => {
  const definitions = DBNameToDBVersions[game as keyof typeof DBNameToDBVersions];
  if (!definitions || Object.keys(definitions).length === 0) return undefined;
  const tableDefinitions = definitions[table];
  if (!tableDefinitions) return undefined;
  let byGame = guiReadSchemas.get(binding);
  if (!byGame) {
    byGame = new Map();
    guiReadSchemas.set(binding, byGame);
  }
  let cached = byGame.get(game);
  if (!cached || cached.definitions !== definitions || cached.tableDefinitions.get(table) !== tableDefinitions) {
    cached = {
      definitions,
      schema: binding.NativeSchema.fromJson(JSON.stringify({ definitions })),
      tableDefinitions: new Map(Object.entries(definitions)),
    };
    byGame.set(game, cached);
  }
  return cached.schema;
};
const markPackedFileParseFailure = (packedFile: PackedFile, error: unknown) => {
  packedFile.readOnly = true;
  packedFile.parseError = error instanceof Error ? error.message : String(error);
};
const readSyncUntilEof = (fileId: number, buffer: Buffer, position: number): number => {
  let bytesRead = 0;
  while (bytesRead < buffer.length) {
    const justRead = fs.readSync(fileId, buffer, bytesRead, buffer.length - bytesRead, position + bytesRead);
    if (justRead === 0) break;
    bytesRead += justRead;
  }
  return bytesRead;
};
function getTypeSize(type: FIELD_TYPE, val: FIELD_VALUE): number {
  switch (type) {
    case "Int8":
    case "UInt8":
      {
        return 1;
      }
      break;
    case "Int16":
      {
        return 2;
      }
      break;
    case "String":
      {
        return (val as string).length;
      }
      break;
    case "F32":
      {
        return 4;
      }
      break;
    case "I32":
      {
        return 4;
      }
      break;
    case "I16":
      {
        return 2;
      }
      break;
    case "I64":
      {
        return 8;
      }
      break;
    case "F64":
      {
        return 8;
      }
      break;
    default:
      throw new Error("UNKNOWN TYPE_FIELD");
      break;
  }
}
function getDataSize(data: SchemaField[]): number {
  let size = 0;
  for (const field of data) {
    for (const value of field.fields) {
      size += getTypeSize(value.type, value.val);
    }
  }
  return size;
}
/** StringU8 payload: u16 LE UTF-8 byte length followed by the UTF-8 bytes. */
const encodeStringU8Payload = (value: string): Buffer => {
  const bytes = Buffer.from(value, "utf8");
  if (bytes.length > 0xffff) throw new Error(`StringU8 value is too long: ${bytes.length} bytes`);
  const lengthBuffer = Buffer.allocUnsafe(2);
  lengthBuffer.writeUInt16LE(bytes.length, 0);
  return Buffer.concat([lengthBuffer, bytes]);
};

export async function typeToBuffer(type: SCHEMA_FIELD_TYPE, value: PlainPackDataTypes): Promise<Buffer> {
  switch (type) {
    case "Boolean":
      {
        if (value == "true") value = "1";
        if (value == "false") value = "0";
        const view = new DataView(new ArrayBuffer(1));
        view.setUint8(0, Number(value));
        return Buffer.from(view.buffer);
      }
      break;
    case "ColourRGB":
      {
        const view = new DataView(new ArrayBuffer(4));
        view.setInt32(0, Number(value));
        return Buffer.from(view.buffer);
      }
      break;
    case "StringU16":
      {
        const len = (value as string).length;
        const strLenView = new DataView(new ArrayBuffer(2));
        strLenView.setInt16(0, Number(len), true);
        const strLenBuffer = Buffer.from(strLenView.buffer);
        return Buffer.concat([strLenBuffer, Buffer.from(value as string, "utf16le")]);
      }
      break;
    case "StringU8":
      {
        return encodeStringU8Payload(value as string);
      }
      break;
    case "OptionalStringU8":
      {
        const strLenView = new DataView(new ArrayBuffer(1));
        const doesExist = value && value != "";
        strLenView.setUint8(0, doesExist ? 1 : 0);
        const itExistsBuffer = Buffer.from(strLenView.buffer);
        if (itExistsBuffer && doesExist) {
          return Buffer.concat([itExistsBuffer, encodeStringU8Payload(value as string)]);
        }
        return itExistsBuffer;
      }
      break;
    case "F32":
      {
        const view = new DataView(new ArrayBuffer(4));
        view.setFloat32(0, Number(value), true);
        return Buffer.from(view.buffer);
      }
      break;
    case "I32":
      {
        const view = new DataView(new ArrayBuffer(4));
        view.setInt32(0, Number(value), true);
        return Buffer.from(view.buffer);
      }
      break;
    case "I16":
      {
        const view = new DataView(new ArrayBuffer(2));
        view.setInt16(0, Number(value), true);
        return Buffer.from(view.buffer);
      }
      break;
    case "F64":
      {
        const view = new DataView(new ArrayBuffer(8));
        view.setFloat64(0, Number(value), true);
        return Buffer.from(view.buffer);
      }
      break;
    case "I64":
      {
        const view = new DataView(new ArrayBuffer(8));
        view.setBigInt64(0, BigInt(value), true);
        return Buffer.from(view.buffer);
      }
      break;
    default:
      console.log("NO WAY TO RESOLVE " + type);
      throw new Error("NO WAY TO RESOLVE " + type);
      break;
  }
}
async function parseType(file: BinaryFile, type: SCHEMA_FIELD_TYPE, existingFields?: Field[]): Promise<Field[]> {
  const fields: Field[] = existingFields || [];
  switch (type) {
    case "Boolean":
      {
        // console.log('boolean');
        const val = await file.readUInt8();
        fields.push({ type: "UInt8", val });
        return fields;
        // await outFile.writeInt8(newVal !== undefined ? newVal : val);
      }
      break;
    case "ColourRGB":
      {
        const val = await file.readInt32();
        fields.push({ type: "I32", val });
        return fields;
      }
      break;
    case "StringU16":
      {
        try {
          const length = await file.readInt16();
          const val = (await file.read(length * 2)).toString("utf8");
          fields.push({ type: "String", val });
          return fields;
        } catch (e) {
          console.log(e);
          throw e;
        }
      }
      break;
    case "StringU8":
      {
        const length = await file.readUInt16();
        const val = await file.readString(length);
        // console.log('string');
        // console.log('position is ' + file.tell());
        // const val = await read_string(file);
        // console.log(length);
        // console.log(val);
        fields.push({ type: "Int16", val: length });
        fields.push({ type: "String", val });
        return fields;
        // await outFile.writeString(val + '\0');
        // await outFile.writeInt16(length);
        // await outFile.writeString(val);
      }
      break;
    case "OptionalStringU8":
      {
        const doesExist = await file.readUInt8();
        fields.push({ type: "Int8", val: doesExist });
        if (doesExist === 1) return await parseType(file, "StringU8", fields);
        return fields;
      }
      break;
    case "F32":
      {
        const doesExist = await file.readFloat();
        fields.push({ type: "F32", val: doesExist });
        return fields;
      }
      break;
    case "I32":
      {
        const doesExist = await file.readInt32();
        fields.push({ type: "I32", val: doesExist });
        return fields;
      }
      break;
    case "I16":
      {
        const doesExist = await file.readInt16();
        fields.push({ type: "I16", val: doesExist });
        return fields;
      }
      break;
    case "F64":
      {
        const doesExist = await file.readDouble();
        fields.push({ type: "F64", val: doesExist });
        return fields;
      }
      break;
    case "I64":
      {
        const doesExist = await file.readInt64();
        fields.push({ type: "I64", val: doesExist });
        return fields;
      }
      break;
    default:
      console.log("NO WAY TO RESOLVE " + type);
      throw new Error("NO WAY TO RESOLVE " + type);
      break;
  }
}
function parseTypeBuffer(
  buffer: Buffer,
  pos: number,
  type: SCHEMA_FIELD_TYPE,
  existingFields?: Field[],
): [Field[], number] {
  const result = parseTypeBufferExact(buffer, pos, type, existingFields, {
    strict: false,
    legacyGuiEncoding: true,
  });
  // The GUI historically exposes I64 cells as Numbers. The shared core retains exact decimal strings.
  const fields = result.fields.map((field) =>
    field.type === "I64" && typeof field.val === "string" ? { ...field, val: Number(field.val) } : field,
  );
  return [fields, result.nextPosition];
}
export function getFieldSize(value: string, type: SCHEMA_FIELD_TYPE): number {
  switch (type) {
    case "Boolean":
      {
        return 1;
      }
      break;
    case "ColourRGB":
      {
        return 4;
      }
      break;
    case "StringU16":
      {
        return (value as string).length * 2 + 2;
      }
      break;
    case "StringU8":
      {
        return Buffer.byteLength(value as string, "utf8") + 2;
      }
      break;
    case "OptionalStringU8":
      {
        const stringVal = value as string;
        if (stringVal == "") return 1;
        return Buffer.byteLength(stringVal, "utf8") + 2 + 1;
      }
      break;
    case "F32":
      {
        return 4;
      }
      break;
    case "I32":
      {
        return 4;
      }
      break;
    case "I16":
      {
        return 2;
      }
      break;
    case "F64":
      {
        return 8;
      }
      break;
    case "I64":
      {
        return 8;
      }
      break;
    default:
      throw new Error("NO WAY TO RESOLVE " + type);
      break;
  }
}
const getGUID = () => {
  const genRanHex = (size: number) => [...Array(size)].map(() => Math.floor(Math.random() * 16).toString(16)).join("");
  return [genRanHex(8), genRanHex(4), genRanHex(4), genRanHex(4), genRanHex(12)].join("-");
};
const createBattlePermissionsData = (packsData: Pack[], pack_files: PackedFile[], enabledMods: Mod[]) => {
  // console.log(packsData);
  // console.log(packsData.filter((packData) => packData == null));
  const dataDBPack = packsData.find((packData) => packData.name === "db.pack");
  if (!dataDBPack) return;
  const vanillaBattlePersmission = dataDBPack.packedFiles.find((pf) =>
    pf.name.startsWith("db\\units_custom_battle_permissions_tables\\"),
  );
  if (!vanillaBattlePersmission) return;
  const vanillaBattlePersmissionVersion = vanillaBattlePersmission.version;
  // Rows go in load order, and by table name within a pack, never in packsData order: that is the
  // order packs happened to be read this session, and multiplayer needs every PC with the same mods
  // and settings to write a byte-identical pack.
  const packsDataByPath = new Map(packsData.map((packData) => [packData.path, packData]));
  const seenPaths = new Set<string>();
  const battlePermissions = clone(
    enabledMods
      .filter((enabledMod) => !seenPaths.has(enabledMod.path) && seenPaths.add(enabledMod.path))
      .map((enabledMod) => packsDataByPath.get(enabledMod.path))
      .filter((packData): packData is Pack => !!packData)
      .map((packData) =>
        packData.packedFiles
          .filter(
            (packedFile) =>
              packedFile.name.startsWith("db\\units_custom_battle_permissions_tables\\") &&
              packedFile.version == vanillaBattlePersmissionVersion,
          )
          .sort((first, second) => (first.name < second.name ? -1 : first.name > second.name ? 1 : 0)),
      )
      .reduce((previous, packedFiles) => previous.concat(packedFiles), [] as PackedFile[]),
  );
  for (const packFile of battlePermissions) {
    const newFields: SchemaField[] = [];
    if (!packFile.schemaFields) continue;
    if (getDBName(packFile) === "units_custom_battle_permissions_tables") {
      const dbVersion = getDBVersion(packFile);
      if (dbVersion == null) continue;
      const general_unit_index = dbVersion.fields.findIndex((field) => field.name == "general_unit");
      const dbVersionNumFields = dbVersion.fields.length;
      for (let i = 0; i < packFile.schemaFields.length; i++) {
        const field = packFile.schemaFields[i];
        if (general_unit_index != null && dbVersionNumFields != null && i % dbVersionNumFields == general_unit_index) {
          // console.log("FOUND GENERAL UNIT INDEX");
          // console.log(field.name);
          if (field.fields[0].val == 1) {
            for (let j = 0; j < dbVersion.fields.length; j++) {
              const fieldToAdd = clone(packFile.schemaFields[i - general_unit_index + j]);
              if (j == general_unit_index) fieldToAdd.fields[0].val = 0;
              newFields.push(fieldToAdd);
            }
          } else {
            field.fields[0].val = 1;
          }
        }
      }
      packFile.schemaFields.push(...newFields);
    }
  }
  const battlePermissionsSchemaFields = battlePermissions.reduce((previous, packedFile) => {
    if (packedFile.version != vanillaBattlePersmissionVersion) return previous;
    return (packedFile.schemaFields && previous.concat(packedFile.schemaFields)) || previous;
  }, [] as SchemaField[]);
  pack_files.push({
    name: `db\\units_custom_battle_permissions_tables\\!!!!whmm_out`,
    file_size: getDataSize(battlePermissionsSchemaFields) + 91,
    start_pos: 0,
    // is_compressed: 0,
    schemaFields: battlePermissionsSchemaFields,
    version: 11,
    guid: "129d32d8-3563-4d4f-8e19-a815e834e456",
  });
};
const createIntroMoviesData = (pack_files: PackedFile[]) => {
  for (const moviePath of gameToIntroMovies[appData.currentGame]) {
    pack_files.push({
      name: moviePath,
      file_size: emptyMovie.length,
      start_pos: 0,
      // is_compressed: 0,
      schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: emptyMovie }] }],
    } as PackedFile);
  }
};
export const getDBVersionByTableName = (packFile: PackedFile, dbName: string) => {
  if (packFile.name.endsWith(".loc")) return LocVersion;
  const dbversions = DBNameToDBVersions[appData.currentGame][dbName];
  // console.log("GETTING DB VERSIONS, dbversions IS", dbversions);
  if (!dbversions) return;
  // console.log("getting db version for", dbName, "version in file is:", packFile.version);
  const dbversion =
    dbversions.find((dbversion) => dbversion.version == packFile.version) ||
    dbversions.find((dbversion) => dbversion.version == 0) ||
    dbversions[0];
  // console.log("GETTING DB VERSION from dbversions, dbversion IS", dbversion);
  if (!dbversion) {
    console.log("FAILED getting db version for", dbName, "version in file is:", packFile.version);
    return;
  }
  // console.log("GETTING DB VERSION packFile version IS", packFile.version);
  if (packFile.version == null) return dbversion;
  if (dbversion.version < packFile.version) return;
  return dbversion;
};
export const getDBVersion = (packFile: PackedFile) => {
  if (packFile.name.endsWith(".loc")) return LocVersion;
  // console.log("GETTING DB VERSION FOR", packFile.name);
  const dbName = getDBName(packFile);
  // console.log("GETTING DB VERSION, DBNAME IS", dbName);
  if (!dbName) return;
  return getDBVersionByTableName(packFile, dbName);
};
/**
 * Whether the reader left this DB table's rows unread because no schema version can decode them: none matches the
 * file (`getDBVersion` may still offer the newest one for display), or the matching one has an unsupported field type.
 * Its missing cells do not mean an empty table, so it must never be re-serialised; only its original bytes are safe.
 */
export const isUndecodableDBTable = (packFile: PackedFile): boolean => !!getUndecodableDBTableReason(packFile);
/** Why `isUndecodableDBTable` holds for this file, worded for a player; undefined when it does not. */
export const getUndecodableDBTableReason = (packFile: PackedFile): string | undefined => {
  if (packFile.schemaFields) return undefined;
  const dbName = getDBName(packFile);
  const dbversions = dbName ? DBNameToDBVersions[appData.currentGame][dbName] : undefined;
  if (!dbversions) return undefined;
  const parsedVersion = resolveParsedDBVersion(packFile.version, dbversions);
  if (parsedVersion) {
    const unsupportedType = findUnsupportedFieldType(parsedVersion);
    return unsupportedType
      ? `its schema version ${parsedVersion.version} has the unsupported field type ${unsupportedType}`
      : undefined;
  }
  // Without a preamble the file was never read, so its version is unknown.
  if (packFile.dbPreamble == undefined) return undefined;
  return packFile.version == null
    ? "it has no version marker and no schema version 0 exists"
    : `no schema version matches its file version ${packFile.version}`;
};
/**
 * Cells split into rows of the schema's width.
 *
 * A trailing row with fewer cells than the schema has fields is dropped rather than handed back
 * short. That row appears when the game ships a table the bundled schema no longer fits, which is
 * the normal state of things for a day or two after a patch: readDBPackedFiles reads fields until it
 * runs off the end of the table and keeps whatever it had collected. Every caller pairs cell `i`
 * with `dbversion.fields[i]`, so a short row is a partial record at best and an undefined
 * dereference at worst, and the callers that re-chunk this output would have every later row shifted
 * by it. Dropping it also matches what the vanilla DB cache's builder stores.
 */
export const chunkSchemaIntoRows = (schemaFields: SchemaField[], dbversion: DBVersion) => {
  const rows: SchemaField[][] = [];
  const columnCount = dbversion.fields.length;
  const cellCount = schemaFields?.length ?? 0;
  if (columnCount < 1) return rows;

  for (let start = 0; start + columnCount <= cellCount; start += columnCount) {
    rows.push(schemaFields.slice(start, start + columnCount));
  }
  const droppedCells = cellCount - rows.length * columnCount;
  if (droppedCells > 0) {
    console.log(
      `chunkSchemaIntoRows: dropping a row with ${droppedCells} of ${columnCount} cells,` +
        " the table did not parse fully",
    );
  }
  return rows;
};
export const resolveKeyValue = (field_type: SCHEMA_FIELD_TYPE, fields: Field[]) => {
  if (isSchemaFieldNumber(field_type)) {
    return isSchemaFieldNumberInteger(field_type)
      ? (fields[0].val as number).toFixed(0).toString()
      : (fields[0].val as number).toFixed(3).toString();
  }
  if (field_type == "OptionalStringU8" || field_type == "StringU8")
    if (fields[0] && fields[0].val) {
      return (
        // eslint-disable-next-line @typescript-eslint/no-non-null-assertion
        (fields[2] && fields[2].val!.toString()) ||
        // eslint-disable-next-line @typescript-eslint/no-non-null-assertion
        (fields[1] && fields[1].val!.toString()) ||
        // eslint-disable-next-line @typescript-eslint/no-non-null-assertion
        fields[0].val!.toString()
      );
    } else {
      return "";
    }
  // eslint-disable-next-line @typescript-eslint/no-non-null-assertion
  return (fields[1] && fields[1].val!.toString()) || fields[0].val!.toString();
};
export const amendSchemaField = (schemaFields: SchemaField[], dbVersion: DBVersion) => {
  const amendedSchemaFields: AmendedSchemaField[] = [];
  const chunkedSchemaIntoRows = chunkSchemaIntoRows(schemaFields || [], dbVersion);
  // console.log("chunked into ", chunkedSchemaIntoRows.length);
  // console.log("num fields in row is ", dbversion.fields.length);
  // console.log("db types are ", dbversion.fields.map((field) => field.name).join(", "));
  // console.log("with num chunks of ", chunkedSchemaIntoRows.map((row) => row.length).join(","));
  for (const chunkedSchemaIntoRow of chunkedSchemaIntoRows) {
    for (const dbFieldsIndex of dbVersion.fields.keys()) {
      const { name, field_type } = dbVersion.fields[dbFieldsIndex];
      const fields = chunkedSchemaIntoRow[dbFieldsIndex].fields;
      if (!fields) {
        console.log("MISSING FIELD ", name);
      }
      const resolvedKeyValue = resolveKeyValue(field_type, fields);
      const newAmendedField = {
        name,
        resolvedKeyValue,
        ...chunkedSchemaIntoRow[dbFieldsIndex],
      } as AmendedSchemaField;
      amendedSchemaFields.push(newAmendedField);
      // if (chunkedSchemaIntoRow == chunkedSchemaIntoRows[0]) {
      //   console.log("AMENDING ", name, resolvedKeyValue);
      // }
    }
  }
  return amendedSchemaFields;
};
export const getPacksTableData = (packs: Pack[], tables: (DBTable | string)[], getLocs?: boolean) => {
  console.log(
    "getPacksTableData:",
    packs.map((pack) => pack.name),
    "num tables:",
    tables.length,
  );
  // console.log(
  //   "getPacksTableData:",
  //   packs.map((pack) => pack.name),
  //   tables
  // );
  const results: PackViewData[] = [];
  for (const pack of packs) {
    const locFiles: Record<string, PackedFile> = {};
    if (getLocs) {
      for (const packedFile of pack.packedFiles) {
        if (packedFile.name.endsWith(".loc")) {
          // console.log("found loc pack file", packedFile.name);
          locFiles[packedFile.name] = packedFile;
        }
      }
    }
    const result = {
      packName: pack.name,
      packPath: pack.path,
      tables,
    } as PackViewData;
    result.packedFiles = result.packedFiles || {};
    let packedFiles: PackedFile[] = [];
    if (getLocs) {
      packedFiles = packedFiles.concat(Object.values(locFiles));
    }
    for (const table of tables) {
      if (typeof table === "string") {
        packedFiles = pack.packedFiles.filter((packedFile) => packedFile.name.startsWith(table));
      } else {
        const tablePath = getDBPackedFilePath(table as DBTableSelection);
        packedFiles = pack.packedFiles.filter((packedFile) => packedFile.name.startsWith(tablePath));
      }
      // console.log("getpackviewdata packedFiles:", packedFiles);
      for (const packedFile of packedFiles) {
        const amendedSchemaFields: AmendedSchemaField[] = [];
        const dbversion = locFiles[packedFile.name] ? LocVersion : getDBVersion(packedFile);
        if (!dbversion) {
          console.log("no dbversion for", packedFile.name);
          return;
        }
        if (isUndecodableDBTable(packedFile)) {
          // Left unparsed by the reader: no cells, so nothing a flow could write back as a table with missing rows.
          packedFile.tableSchema = dbversion;
          result.packedFiles[packedFile.name] = packedFile;
          continue;
        }
        const chunkedSchemaIntoRows = chunkSchemaIntoRows(packedFile.schemaFields || [], dbversion);
        // console.log("chunked into ", chunkedSchemaIntoRows.length);
        // console.log("num fields in row is ", dbversion.fields.length);
        // console.log("db types are ", dbversion.fields.map((field) => field.name).join(", "));
        // console.log("with num chunks of ", chunkedSchemaIntoRows.map((row) => row.length).join(","));
        for (const chunkedSchemaIntoRow of chunkedSchemaIntoRows) {
          for (const dbFieldsIndex of dbversion.fields.keys()) {
            const { name, field_type } = dbversion.fields[dbFieldsIndex];
            const fields = chunkedSchemaIntoRow[dbFieldsIndex].fields;
            if (!fields) {
              console.log("MISSING FIELD ", name);
            }
            const resolvedKeyValue = resolveKeyValue(field_type, fields);
            amendedSchemaFields.push({
              name,
              resolvedKeyValue,
              ...chunkedSchemaIntoRow[dbFieldsIndex],
            });
            // if (chunkedSchemaIntoRow == chunkedSchemaIntoRows[0]) {
            //   console.log("AMENDING ", name, resolvedKeyValue);
            // }
          }
        }
        packedFile.schemaFields = amendedSchemaFields;
        if (typeof table === "string" && table.includes("character_skill_node_sets")) {
          console.log("FOUND character_skill_node_sets_tables", pack.name, packedFile.name);
        }
        packedFile.tableSchema = dbversion;
        result.packedFiles[packedFile.name] = packedFile;
      }
    }
    results.push(result);
  }
  return results;
};
export const getPackViewData = (pack: Pack, table?: DBTable | string, getLocs?: boolean) => {
  const tables = pack.packedFiles.map((packedFile) => packedFile.name);
  const locFiles: Record<string, PackedFile> = {};
  if (getLocs) {
    for (const packedFile of pack.packedFiles) {
      if (packedFile.name.endsWith(".loc")) {
        // console.log("found loc pack file", packedFile.name);
        locFiles[packedFile.name] = packedFile;
      }
    }
  }
  const result = {
    packName: pack.name,
    packPath: pack.path,
    tables,
  } as PackViewData;
  result.packedFiles = result.packedFiles || {};
  let packedFiles: PackedFile[] = [];
  if (table) {
    if (typeof table === "string") {
      packedFiles = pack.packedFiles.filter((packedFile) => packedFile.name == table);
    } else {
      const tablePath = getDBPackedFilePath(table as DBTableSelection);
      packedFiles = pack.packedFiles.filter((packedFile) => packedFile.name.startsWith(tablePath));
    }
  }
  if (getLocs) {
    packedFiles = packedFiles.concat(Object.values(locFiles));
  }
  // console.log("getpackviewdata packedFiles:", packedFiles);
  for (const packedFile of packedFiles) {
    const amendedSchemaFields: AmendedSchemaField[] = [];
    const dbversion = locFiles[packedFile.name] ? LocVersion : getDBVersion(packedFile);
    if (!dbversion) {
      console.log("no dbversion for", packedFile.name);
      return;
    }
    const chunkedSchemaIntoRows = chunkSchemaIntoRows(packedFile.schemaFields || [], dbversion);
    // console.log("chunked into ", chunkedSchemaIntoRows.length);
    // console.log("num fields in row is ", dbversion.fields.length);
    // console.log("db types are ", dbversion.fields.map((field) => field.name).join(", "));
    // console.log("with num chunks of ", chunkedSchemaIntoRows.map((row) => row.length).join(","));
    for (const chunkedSchemaIntoRow of chunkedSchemaIntoRows) {
      for (const dbFieldsIndex of dbversion.fields.keys()) {
        const { name, field_type } = dbversion.fields[dbFieldsIndex];
        const fields = chunkedSchemaIntoRow[dbFieldsIndex].fields;
        if (!fields) {
          console.log("MISSING FIELD ", name);
        }
        const resolvedKeyValue = resolveKeyValue(field_type, fields);
        amendedSchemaFields.push({
          name,
          resolvedKeyValue,
          ...chunkedSchemaIntoRow[dbFieldsIndex],
        });
        // if (chunkedSchemaIntoRow == chunkedSchemaIntoRows[0]) {
        //   console.log("AMENDING ", name, resolvedKeyValue);
        // }
      }
    }
    packedFile.schemaFields = amendedSchemaFields;
    packedFile.tableSchema = dbversion;
    result.packedFiles[packedFile.name] = packedFile;
  }
  return result;
};

/**
 * Adds the schema and amended fields the table viewer needs to a packed DB file.
 *
 * A file taken from a pack index has no schemaFields at all. It must be read from the pack before
 * it is prepared; otherwise preparing it here would turn it into a perfectly valid-looking empty
 * table. An explicitly read empty table is allowed through with `allowEmptyParsed`.
 */
export const preparePackedFileForViewer = (
  sourcePack: Pick<Pack, "name" | "path">,
  packedFile: PackedFile | undefined,
  allowEmptyParsed = false,
): PackedFile | undefined => {
  if (!packedFile || (packedFile.schemaFields !== undefined && packedFile.tableSchema !== undefined)) {
    return packedFile;
  }
  if (!allowEmptyParsed && packedFile.schemaFields === undefined) return packedFile;

  const packedFileForView = { ...packedFile };
  const packForView = {
    ...sourcePack,
    packedFiles: [packedFileForView],
  } as Pack;
  const packViewData = getPackViewData(packForView, packedFileForView.name);
  return packViewData?.packedFiles?.[packedFileForView.name] ?? packedFileForView;
};

const createScriptLoggingData = (pack_files: PackedFile[]) => {
  pack_files.push({
    name: "script\\enable_console_logging",
    file_size: 1,
    start_pos: 0,
    is_compressed: false,
    schemaFields: [
      {
        type: "Buffer",
        fields: [{ type: "Buffer", val: Buffer.from([0x00]) }],
      },
    ],
  } as PackedFile);
};
const createMixerStartposData = (pack_files: PackedFile[], startpos: Buffer) => {
  pack_files.push({
    name: "campaigns\\wh3_main_combi\\startpos.esf",
    file_size: startpos.byteLength,
    start_pos: 0,
    is_compressed: false,
    schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: startpos }] }],
  } as PackedFile);
};
const createModScriptData = (
  pack_files: PackedFile[],
  name: string,
  script: string,
  context: "frontend" | "campaign" = "frontend",
) => {
  const scriptBuffer = Buffer.from(script, "utf-8");
  pack_files.push({
    name: `script\\${context}\\mod\\${name}.lua`,
    file_size: scriptBuffer.byteLength,
    start_pos: 0,
    is_compressed: false,
    schemaFields: [
      {
        type: "Buffer",
        fields: [{ type: "Buffer", val: scriptBuffer }],
      },
    ],
  } as PackedFile);
};
// _lib/mod runs in frontend, campaign and battle (unlike script/frontend/mod).
const createLuaSocketLoaderData = (pack_files: PackedFile[], script: string) => {
  const scriptBuffer = Buffer.from(script, "utf-8");
  pack_files.push({
    name: "script\\_lib\\mod\\whmm_luasocket_late_loader.lua",
    file_size: scriptBuffer.byteLength,
    start_pos: 0,
    is_compressed: false,
    schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: scriptBuffer }] }],
  } as PackedFile);
};
export const addFakeUpdate = async (pathSource: string, pathTarget: string) => {
  const randomHexString = [...Array(100)].map(() => Math.floor(Math.random() * 16).toString(16)).join("");
  const toAdd = [
    {
      name: "whmm_update.txt",
      file_size: randomHexString.length,
      start_pos: 0,
      // is_compressed: 0,
      schemaFields: [
        {
          type: "Buffer",
          fields: [{ type: "Buffer", val: Buffer.from(randomHexString) }],
        },
      ],
    } as PackedFile,
  ];
  // The output is read back before the caller may trust it.
  let source: Pack;
  try {
    source = await readPack(pathSource, {
      skipParsingTables: true,
      skipVanillaIndexCache: true,
    });
  } catch (error) {
    throw new Error(`Fake update failed: ${(error as Error).message}`);
  }
  if (source.packedFiles.length < 1) throw new Error(`Fake update failed: could not read any files from ${pathSource}`);
  const expectedNames = new Set(source.packedFiles.map((packedFile) => packedFile.name));
  for (const added of toAdd) expectedNames.add(added.name);
  await writeCopyPack(pathSource, pathTarget, toAdd, source);
  let written: Pack | undefined;
  try {
    written = await readPack(pathTarget, {
      skipParsingTables: true,
      skipVanillaIndexCache: true,
    });
  } catch (e) {
    console.log(e);
  }
  const writtenNames = new Set(written?.packedFiles.map((packedFile) => packedFile.name));
  const [writtenStat] = await modFileActionsNative.commands().statKinds([pathTarget]);
  const writtenSize = writtenStat?.kind === "file" ? writtenStat.size : 0;
  if (
    !written ||
    written.packedFiles.length !== expectedNames.size ||
    [...expectedNames].some((name) => !writtenNames.has(name)) ||
    // The index can be complete while the data behind it was cut short.
    written.packedFiles.some((packedFile) => packedFile.start_pos + packedFile.file_size > writtenSize)
  ) {
    throw new Error(
      `Fake update failed: ${pathTarget} was not written completely ` +
        `(expected ${expectedNames.size} files, found ${written?.packedFiles.length ?? 0})`,
    );
  }
};
/**
 * Backs up a mod pack, writes a fake-updated copy next to the backup and only then replaces the mod with it.
 * On failure the mod is left untouched, the half-written copy is removed and the backup is kept.
 */
export const fakeUpdateModPack = async (mod: { name: string; path: string }) => {
  const backupFolderPath = nodePath.join(nodePath.dirname(mod.path), "whmm_backups");
  const stamp = format(new Date(), "dd-MM-yyyy-HH-mm");
  const parsedName = nodePath.parse(mod.name);
  const backupFilePath = nodePath.join(backupFolderPath, parsedName.name + "-" + stamp + parsedName.ext);
  const uploadFilePath = nodePath.join(backupFolderPath, parsedName.name + "-NEW-" + stamp + parsedName.ext);
  const files = modFileActionsNative.commands();
  await files.createDirectory(backupFolderPath);
  await files.copy(mod.path, backupFilePath);
  try {
    await addFakeUpdate(mod.path, uploadFilePath);
    await files.replace(uploadFilePath, mod.path);
  } catch (e) {
    // With the addon off, a failed overwrite-move can already have removed the mod. Then the verified copy is the only one left.
    if (!statExists((await files.statKinds([mod.path]))[0])) {
      const reason = e instanceof Error ? e.message : String(e);
      throw new Error(
        `Replacing ${mod.path} failed and the mod is gone from its folder. The updated copy was kept at ` +
          `${uploadFilePath} and the backup is at ${backupFilePath}. (${reason})`,
        { cause: e },
      );
    }
    await files.removeFile(uploadFilePath).catch(() => undefined);
    throw e;
  }
};
/**
 * An overwrite rebuilds its whole table from the parsed rows, so a table the app could not read in full would
 * silently lose the rows it never read. Thrown by createOverwritePack, which has written nothing yet when it does.
 */
export class UnreadableOverwriteTargetError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "UnreadableOverwriteTargetError";
  }
}
/** Describes the first table an overwrite targets that was not read in full, or undefined when none is. */
export const findUnreadableOverwriteTarget = (
  pack: Pick<Pack, "packedFiles" | "name" | "path">,
  overwrites: PackDataOverwrite[],
): string | undefined => {
  const targets = new Set(overwrites.map((overwrite) => overwrite.packFilePath));
  for (const packedFile of pack.packedFiles) {
    if (!targets.has(packedFile.name)) continue;
    const where = `table '${packedFile.name}' in ${pack.name} (${pack.path})`;
    if (isPartialFile(packedFile)) {
      return (
        `Data overwrites cannot be applied to ${where}: ` +
        `it was only partly read (${packedFile.parseError || "table is read-only"}), so rebuilding it would drop the rows that could not be read.`
      );
    }
    const reason = getUndecodableDBTableReason(packedFile);
    if (reason) {
      return `Data overwrites cannot be applied to ${where}: it could not be read (${reason}), so rebuilding it would drop all its rows.`;
    }
    // The reader stores the header with every table it reads, so this is a safeguard: no header, no safe rebuild.
    if (!packedFile.dbPreamble && getDBVersion(packedFile) && !packedFile.name.endsWith(".loc")) {
      return `Data overwrites cannot be applied to ${where}: its header was not read, so it cannot be rebuilt.`;
    }
  }
  return undefined;
};
const isNativeOverwriteCell = (value: unknown): value is PlainPackDataTypes =>
  typeof value === "boolean" || (typeof value === "string" && !/[\uD800-\uDFFF]/u.test(value));

const isNativeOverwriteIndex = (index: number) =>
  Number.isInteger(index) && index >= -2147483648 && index <= 2147483647;

const encodeLaunchOverwriteRows = async (
  rows: PlainPackFileData,
  version: DBVersion,
  rules: PackDataOverwrite[],
): Promise<{ rowCount: number; rowBytes: Buffer }> => {
  const fieldTypes = version.fields.map((field) => field.field_type);
  const activeRules = rules.filter(({ operation }) => operation === "EDIT" || operation === "REMOVE");
  if (
    getNativeBinding() &&
    rows.every((row) => row.length === fieldTypes.length && row.every(isNativeOverwriteCell)) &&
    activeRules.every(
      ({ columnIndices, columnValues, overwriteIndex, overwriteData }) =>
        columnIndices.every(isNativeOverwriteIndex) &&
        columnValues.every(isNativeOverwriteCell) &&
        (overwriteIndex === undefined || isNativeOverwriteIndex(overwriteIndex)) &&
        (overwriteData === undefined || isNativeOverwriteCell(overwriteData)),
    )
  ) {
    const encoded = await createMainCommands().launchEncodeOverwriteRows({
      fieldTypes,
      rows,
      rules: activeRules.map(({ operation, columnIndices, columnValues, overwriteIndex, overwriteData }) => ({
        operation,
        columnIndices,
        columnValues,
        overwriteIndex: overwriteIndex ?? null,
        overwriteData: overwriteData ?? null,
      })),
    });
    return { rowCount: encoded.rowCount, rowBytes: Buffer.from(encoded.bytesBase64, "base64") };
  }

  let editedRows = rows;
  for (const rule of activeRules) {
    editedRows = editedRows.flatMap((row) => {
      if (!rule.columnIndices.every((column, index) => rule.columnValues[index] == row[column])) return [row];
      if (rule.operation === "REMOVE") return [];
      if (!rule.overwriteIndex || rule.overwriteData === undefined) return [row];
      const edited = [...row];
      edited[rule.overwriteIndex] = rule.overwriteData;
      return [edited];
    });
  }
  const chunks: Buffer[] = [];
  for (const row of editedRows) {
    for (const [index, fieldType] of fieldTypes.entries()) chunks.push(await typeToBuffer(fieldType, row[index]));
  }
  return { rowCount: editedRows.length, rowBytes: Buffer.concat(chunks) };
};

/** A targeted table that got no overwrite, and why. */
export type SkippedOverwriteTable = { table: string; reason: string };
const LOC_OVERWRITE_REFUSED = "localisation (.loc) tables cannot be overwritten";
/**
 * Writes the overwrite copy of a pack. A targeted table that is gone from the pack, or that cannot be rebuilt, is
 * skipped and reported in `skipped`; when no targeted table is left nothing is written (`written` is false).
 */
export const createOverwritePack = async (
  pathSource: string,
  pathTarget: string,
  overwrites: PackDataOverwrite[],
): Promise<{ written: boolean; skipped: SkippedOverwriteTable[] }> => {
  const skipped: SkippedOverwriteTable[] = [];
  if (overwrites.length == 0) return { written: false, skipped };
  const tablesToRead = overwrites.map((overwrite) => overwrite.packFilePath);
  console.log("to read for new overwrite pack:", tablesToRead);
  const sourceMod = await readPack(pathSource, { tablesToRead });
  // Checked on this read too, in case the file changed since the launch preflight. Nothing is written yet.
  const unreadableTarget = findUnreadableOverwriteTarget(sourceMod, overwrites);
  if (unreadableTarget) throw new UnreadableOverwriteTargetError(unreadableTarget);
  const packFilesToAdd: PackedFile[] = [];
  for (const table of new Set(tablesToRead)) {
    if (!sourceMod.packedFiles.some((packedFile) => packedFile.name == table)) {
      skipped.push({ table, reason: "the table no longer exists in the mod" });
    }
  }
  for (const packedFile of sourceMod.packedFiles) {
    if (tablesToRead.includes(packedFile.name)) {
      // A .loc is never decoded here (no rows, no preamble), so a rebuilt entry would be wrong and the write corrupt.
      if (packedFile.name.toLowerCase().endsWith(".loc")) {
        skipped.push({ table: packedFile.name, reason: LOC_OVERWRITE_REFUSED });
        continue;
      }
      const packViewData = getPackViewData(sourceMod, packedFile.name);
      if (!packViewData) {
        skipped.push({
          table: packedFile.name,
          reason: "its table data could not be prepared",
        });
      } else {
        const packTableDatas = getPackTableData(packedFile.name, packViewData);
        if (!packTableDatas) {
          skipped.push({
            table: packedFile.name,
            reason: "its table data could not be prepared",
          });
          continue;
        }
        const packTableData = packTableDatas[packedFile.name];
        const currentTableOverwrites = overwrites.filter(
          (iterOverwrite) => iterOverwrite.packFilePath == packedFile.name,
        );
        if (currentTableOverwrites.length == 0) continue;
        const dbversion = getDBVersion(packedFile);
        if (!dbversion) {
          skipped.push({
            table: packedFile.name,
            reason: "its table version is unknown",
          });
          continue;
        }
        const { rowCount, rowBytes } = await encodeLaunchOverwriteRows(
          packTableData,
          dbversion,
          currentTableOverwrites,
        );
        const newPackFile = { ...packedFile };
        packFilesToAdd.push(newPackFile);
        newPackFile.schemaFields = [];
        newPackFile.file_size = rowBytes.length;
        // The table's own header bytes (guid/version markers and flag byte) are written back unchanged, then the count.
        newPackFile.file_size += (packedFile.dbPreamble?.length ?? 0) + 4;
        newPackFile.entryCount = rowCount;
        if (rowBytes.length > 0)
          newPackFile.schemaFields.push({
            type: "Buffer",
            fields: [{ type: "Buffer", val: rowBytes }],
          });
      }
    }
  }
  console.log("packFilesToAdd:", packFilesToAdd);
  if (packFilesToAdd.length == 0) return { written: false, skipped };
  // const randomHexString = [...Array(100)].map(() => Math.floor(Math.random() * 16).toString(16)).join("");
  // const toAdd = [
  //   {
  //     name: "whmm_update.txt",
  //     file_size: randomHexString.length,
  //     start_pos: 0,
  //     // is_compressed: 0,
  //     schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: Buffer.from(randomHexString) }] }],
  //   } as PackedFile,
  // ];
  await writeCopyPack(pathSource, pathTarget, packFilesToAdd, sourceMod, {
    durable: false,
  });
  return { written: true, skipped };
};
/** The warning for one mod's skipped overwrite tables. */
const describeSkippedOverwrites = (modName: string, skipped: SkippedOverwriteTable[], written: boolean) =>
  `Data overwrites for ${modName} were skipped for ${skipped.map(({ table, reason }) => `${table} (${reason})`).join(", ")}.` +
  (written ? "" : " No overwrite pack was made; the original mod is loaded.");
/**
 * The launch's overwrite packs. Every mod's targeted tables are read first and nothing is created
 * unless none is partly read or undecodable, so a refused launch leaves no overwrite folder or file behind.
 * Returns the message to show when it refuses or when a pack can't be written (the packs this call already wrote are
 * removed again); other read failures still throw.
 * A targeted table that no longer exists (or can't be rebuilt) is skipped with a warning. A mod left with no table to
 * overwrite gets no pack (and no stale one from an earlier launch) and is not in `packs`: the caller loads the original.
 */
export const prepareLaunchOverwritePacks = async (
  mods: ReadonlyArray<{ path: string; name: string }>,
  overwritesByPath: Record<string, PackDataOverwrite[]>,
  overwritesDirPath: string,
): Promise<
  | { message: string }
  | {
      packs: Array<{ sourcePath: string; name: string; targetPath: string }>;
      warnings: string[];
    }
> => {
  const native = getNativeBinding() ? createMainCommands() : undefined;
  const game = appData.currentGame;
  for (const mod of mods) {
    const overwrites = overwritesByPath[mod.path];
    if (!overwrites || overwrites.length === 0) continue;
    const tablesToRead = [...new Set(overwrites.map((overwrite) => overwrite.packFilePath))];
    try {
      const unreadableTarget = native
        ? await native.launchOverwritePreflight({
            path: mod.path,
            name: nodePath.basename(mod.path),
            game,
            targets: tablesToRead.flatMap((name) => {
              const parsed = parseDBTablePath(name);
              const versions = parsed && DBNameToDBVersions[game][parsed.dbName];
              if (!versions?.length) return [];
              return [
                {
                  name,
                  versions: versions.map((version) => {
                    const unsupportedType = findUnsupportedFieldType(version);
                    return {
                      version: version.version,
                      schemaJson: unsupportedType ? null : JSON.stringify(version),
                      unsupportedType: unsupportedType ?? null,
                    };
                  }),
                },
              ];
            }),
          })
        : findUnreadableOverwriteTarget(await readPack(mod.path, { tablesToRead }), overwrites);
      if (unreadableTarget) return { message: unreadableTarget };
    } catch (error) {
      return {
        message: `Could not read ${mod.name} to check its data overwrites: ${(error as Error).message}`,
      };
    }
  }
  if (native) {
    await native.launchOverwriteOutput({ action: "ensureDirectory", pathUnits: toUtf16Units(overwritesDirPath) });
  } else if (!fsExtra.existsSync(overwritesDirPath)) {
    await fsExtra.ensureDir(overwritesDirPath);
  }
  const packs: Array<{ sourcePath: string; name: string; targetPath: string }> = [];
  const warnings: string[] = [];
  for (const mod of mods) {
    const targetPath = nodePath.join(overwritesDirPath, mod.name);
    let outcome: Awaited<ReturnType<typeof createOverwritePack>>;
    try {
      outcome = await createOverwritePack(mod.path, targetPath, overwritesByPath[mod.path]);
    } catch (error) {
      // The launch must not go on with a missing or partial overwrite pack, nor leave this call's earlier ones behind.
      if (native) {
        await native
          .launchOverwriteOutput({
            action: "rollbackFiles",
            pathsUnits: packs.map((pack) => toUtf16Units(pack.targetPath)),
          })
          .catch(() => undefined);
      } else {
        await Promise.all(packs.map((pack) => fs.promises.unlink(pack.targetPath).catch(() => undefined)));
      }
      if (error instanceof UnreadableOverwriteTargetError) return { message: error.message };
      const reason = error instanceof Error ? error.message : String(error);
      console.error(error);
      return {
        message: `Could not write the data overwrite pack for ${mod.name}: ${reason}`,
      };
    }
    if (outcome.skipped.length > 0)
      warnings.push(describeSkippedOverwrites(mod.name, outcome.skipped, outcome.written));
    if (!outcome.written) {
      // An overwrite pack from an earlier launch must not shadow the original mod.
      if (native) {
        await native.launchOverwriteOutput({ action: "removeStaleFile", pathUnits: toUtf16Units(targetPath) });
      } else if (fs.existsSync(targetPath) && fs.statSync(targetPath).isFile()) {
        fs.unlinkSync(targetPath);
      }
      continue;
    }
    packs.push({ sourcePath: mod.path, name: mod.name, targetPath });
  }
  return { packs, warnings };
};
/** Whether index entries of a pack with this header signature carry the is_compressed byte (PFH5 only). */
const headerHasCompressionByte = (header: string) =>
  packGames.some((game) => packGameToHeader[game] === header && packGameSupportsCompression[game]);
type CopyPackCommands = Pick<Commands, "launchWriteCopyPack">;

/** Where `writeCopyPack` writes: the Rust command when the addon is loaded, else the Node code. Tests replace it. */
export const copyPackNative: {
  commands: () => CopyPackCommands | undefined;
  /** The Node writer. Only `WHMM_NATIVE=off` reaches it; tests replace it to prove the addon never does. */
  writeNode: typeof writeCopyPackNode;
} = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
  writeNode: (...args) => writeCopyPackNode(...args),
};

/**
 * What Rust needs for `writeCopyPack`, or the first reason it cannot be given (an entry without bytes, bytes that
 * disagree with `file_size`, an entry order that is neither the index's nor sorted). Only the Node writer handles
 * those inputs, and `writeCopyPack` refuses them when the addon is on. Throws the Node writer's error for a hash it would refuse. A replacement is its whole stored entry (rebuilt table:
 * preamble, row count, rows); an appended entry is its first buffer only, as in the Node writer.
 */
const planNativeCopy = (
  sourceMod: Pack,
  packFilesToAdd: PackedFile[],
):
  | { entries: Array<{ name: string; bytesBase64: string; fileNameHash: number | null }>; sorted: boolean }
  | {
      reason: string;
    } => {
  const files = sourceMod.packedFiles;
  let sorted = true;
  let inIndexOrder = true;
  for (let i = 1; i < files.length; i++) {
    if (comparePackedFileNames(files[i - 1].name, files[i].name) > 0) sorted = false;
    if (files[i - 1].start_pos > files[i].start_pos) inIndexOrder = false;
  }
  if (!sorted && !inIndexOrder) {
    return { reason: `the entries of ${sourceMod.name} are neither sorted by name nor in index order` };
  }
  const sourceNames = new Set(files.map((file) => file.name));
  const hashed = hasPackedFileNameHash(sourceMod.packHeader.byteMask);
  const entries: Array<{
    name: string;
    bytesBase64: string;
    fileNameHash: number | null;
  }> = [];
  for (const packFile of packFilesToAdd) {
    const fields = packFile.schemaFields;
    if (!Array.isArray(fields)) return { reason: `entry ${packFile.name} has no data fields` };
    const data = fields[0]?.fields?.[0]?.val as unknown;
    if (data !== undefined && !Buffer.isBuffer(data)) return { reason: `entry ${packFile.name} data is not a Buffer` };
    const parts: Buffer[] = [];
    if (sourceNames.has(packFile.name)) {
      // Only a rebuilt DB table carries a preamble; it already holds any guid/version markers and the flag byte.
      if (packFile.dbPreamble) {
        const count = Buffer.alloc(4);
        count.writeInt32LE(packFile.entryCount ?? 0);
        parts.push(packFile.dbPreamble, count);
      }
    } else if (!data) return { reason: `appended entry ${packFile.name} has no data` };
    if (data) parts.push(data);
    const bytes = Buffer.concat(parts);
    if (bytes.length !== packFile.file_size) {
      return { reason: `entry ${packFile.name} has ${bytes.length} bytes, expected ${packFile.file_size}` };
    }
    const hash = packFile.file_name_hash;
    const validHash = Number.isInteger(hash) && hash! >= 0 && hash! <= 0xffffffff;
    if (hashed && hash != null && !validHash) {
      throw new Error(`Packed file ${packFile.name} has no filename hash and none can be generated`);
    }
    entries.push({
      name: packFile.name,
      bytesBase64: bytes.toString("base64"),
      fileNameHash: validHash ? hash! : null,
    });
  }
  return { entries, sorted };
};

/**
 * Writes the copy of `pathSource` with `packFilesToAdd` replacing the entries of the same name and the rest appended.
 * Runs in Rust when the addon is loaded (the target is published atomically, so a failure leaves the old target and
 * no partial file; a native rejection throws and never falls back to Node, and neither do inputs Rust is not given,
 * see `planNativeCopy`); else (`WHMM_NATIVE=off`) in the Node code, which writes the target in place and removes it
 * again on failure.
 * `durable` (default true) syncs the copy to disk before it replaces the target; the launch overwrite packs pass false
 * (rebuilt every launch, and the sync dominates the copy time). The Node writer never syncs.
 */
export const writeCopyPack = async (
  pathSource: string,
  pathTarget: string,
  packFilesToAdd: PackedFile[],
  sourceMod?: Pack,
  options: { durable?: boolean } = {},
) => {
  const native = copyPackNative.commands();
  if (native) {
    sourceMod = sourceMod || (await readPack(pathSource, { skipParsingTables: true }));
    if (sourceMod.packedFiles.length < 1) throw new Error(`Cannot copy ${pathSource}: it has no files`);
    const plan = planNativeCopy(sourceMod, packFilesToAdd);
    if ("reason" in plan) throw new Error(`Pack write could not run natively: ${plan.reason}`);
    await native.launchWriteCopyPack({
      sourcePathUnits: toUtf16Units(pathSource),
      targetPathUnits: toUtf16Units(pathTarget),
      entries: plan.entries,
      sorted: plan.sorted,
      durable: options.durable ?? true,
    });
    return;
  }
  await copyPackNative.writeNode(pathSource, pathTarget, packFilesToAdd, sourceMod);
};
const writeCopyPackNode = async (
  pathSource: string,
  pathTarget: string,
  packFilesToAdd: PackedFile[],
  sourceMod?: Pack,
) => {
  let outFile: BinaryFile | undefined;
  let sourceFile: BinaryFile | undefined;
  // eslint-disable-next-line @typescript-eslint/no-inferrable-types
  let sourceFileId: number = -1;
  let targetOpened = false;
  let failed = false;
  try {
    // console.log(pathSource);
    sourceMod = sourceMod || (await readPack(pathSource, { skipParsingTables: true }));
    // console.log(sourceMod);
    const packFiles = sourceMod.packedFiles;
    const packFilesWithAdded = sourceMod.packedFiles.concat(
      packFilesToAdd.filter((packFiletoAdd) =>
        sourceMod?.packedFiles.every((existingPackFile) => existingPackFile.name != packFiletoAdd.name),
      ),
    );
    const packFilesToAddWithoutReplaced = packFilesToAdd.filter((packFiletoAdd) =>
      sourceMod?.packedFiles.every((existingPackFile) => existingPackFile.name != packFiletoAdd.name),
    );
    if (packFiles.length < 1) throw new Error(`Cannot copy ${pathSource}: it has no files`);
    // With the 0x40 index bit every entry carries a filename hash. Unchanged and replaced entries keep the source's;
    // packCore has no hash generator, so an added entry must bring its own (as writeRawPack and the pack tools require).
    const hasFileNameHash = hasPackedFileNameHash(sourceMod.packHeader.byteMask);
    const hashOf = (packFile: PackedFile) =>
      packFilesToAdd.find((toAdd) => toAdd.name == packFile.name)?.file_name_hash ?? packFile.file_name_hash;
    if (hasFileNameHash) {
      for (const packFile of packFilesWithAdded) {
        const hash = hashOf(packFile);
        if (!Number.isInteger(hash) || hash! < 0 || hash! > 0xffffffff) {
          throw new Error(`Packed file ${packFile.name} has no filename hash and none can be generated`);
        }
      }
    }
    outFile = new BinaryFile(pathTarget, "w", true);
    sourceFile = new BinaryFile(pathSource, "r", true);
    await sourceFile.open();
    sourceFileId = fs.openSync(pathSource, "r");
    await outFile.open();
    targetOpened = true;
    await outFile.write(sourceMod.packHeader.header);
    await outFile.writeInt32(sourceMod.packHeader.byteMask);
    await outFile.writeInt32(sourceMod.packHeader.refFileCount);
    await outFile.writeInt32(sourceMod.packHeader.pack_file_index_size);
    await outFile.writeInt32(packFilesWithAdded.length);
    const hasCompressionByte = headerHasCompressionByte(sourceMod.packHeader.header.toString("ascii"));
    const index_size = packFilesWithAdded.reduce(
      (acc, pack) =>
        acc + new Blob([pack.name]).size + 1 + 4 + (hasFileNameHash ? 4 : 0) + (hasCompressionByte ? 1 : 0),
      0,
    );
    await outFile.writeInt32(index_size);
    await outFile.writeInt32(0x7fffffff); // header_buffer
    console.log("DEP PACKS:", sourceMod.dependencyPacks);
    if (sourceMod.dependencyPacks) {
      for (const dependencyPack of sourceMod.dependencyPacks) {
        await outFile.writeString(dependencyPack);
        await outFile.writeUInt8(0);
      }
    }
    for (const packFile of packFilesWithAdded) {
      const { name, file_size } = packFile;
      // console.log("file size is " + file_size);
      const replacementPackFile = packFilesToAdd.find((toAdd) => toAdd.name == name);
      await outFile.writeInt32(replacementPackFile ? replacementPackFile.file_size : file_size);
      if (hasFileNameHash) {
        const hashBytes = Buffer.alloc(4);
        hashBytes.writeUInt32LE(hashOf(packFile)!);
        await outFile.write(hashBytes);
      }
      if (hasCompressionByte) await outFile.writeInt8(replacementPackFile ? 0 : packFile.is_compressed ? 1 : 0);
      await outFile.writeString(name + "\0");
    }
    for (const packFile of packFiles) {
      let data: Buffer | undefined;
      const fileToReplaceWith = packFilesToAdd.find((packFileToAdd) => packFileToAdd.name == packFile.name);
      if (fileToReplaceWith && fileToReplaceWith.schemaFields) {
        // Only a rebuilt DB table carries a preamble; it already holds any guid/version markers and the flag byte.
        if (fileToReplaceWith.dbPreamble) {
          await outFile.write(fileToReplaceWith.dbPreamble);
          await outFile.writeInt32(fileToReplaceWith.entryCount ?? 0);
        }
        console.log("fileToReplaceWith IS:", fileToReplaceWith.name);
        console.log("fileToReplaceWith IS:", fileToReplaceWith);
        // create an empty buffer if there isn't one (the table is now empty)
        data =
          fileToReplaceWith.schemaFields[0] &&
          fileToReplaceWith.schemaFields[0].fields &&
          (fileToReplaceWith.schemaFields[0].fields[0].val as Buffer);
        // startPosOffset += fileToReplaceWith.file_size - packFile.file_size;
      } else {
        data = Buffer.allocUnsafe(packFile.file_size);
        fs.readSync(sourceFileId, data, 0, data.length, packFile.start_pos);
        // data = await sourceFile.read(packFile.file_size, packFile.start_pos);
      }
      if (data) await outFile.write(data);
    }
    for (const packFile of packFilesToAddWithoutReplaced) {
      if (packFile.schemaFields) await outFile.write(packFile.schemaFields[0].fields[0].val as Buffer);
    }
  } catch (e) {
    failed = true;
    throw e;
  } finally {
    try {
      if (outFile) await outFile.close();
      if (sourceFile) await sourceFile.close();
      if (sourceFileId >= 0) fs.closeSync(sourceFileId);
    } finally {
      // Only a file this call opened for writing (and so created or truncated) is removed, never anything else.
      if (failed && targetOpened) fs.rmSync(pathTarget, { force: true });
    }
  }
};
// Stream-based version of writePack with better performance for large files
export const writePackStream = async (
  packFiles: NewPackedFile[],
  path: string,
  existingPackToAppend?: Pack,
  dependencyPacks: string[] = [],
) => {
  let streamWriter: StreamWriter | undefined;
  const timestamp = format(new Date(), "ddMMyy_HHmmss");
  const outPath = existingPackToAppend ? `${path}_${timestamp}` : path;
  try {
    const header = gameToPackHeader[appData.currentGame];
    const byteMask = 3;
    const refFileCount = 0;
    if (packFiles.length < 1) return;
    streamWriter = new StreamWriter(outPath);
    ensurePackFilesReadyForWrite(packFiles);
    const allPackFiles = existingPackToAppend
      ? [
          ...packFiles,
          ...existingPackToAppend.packedFiles.map(
            (pf) =>
              ({
                name: pf.name,
                file_size: pf.file_size,
                readBuffer: true,
              }) as NewPackedFile,
          ),
        ]
      : packFiles;
    allPackFiles.sort((firstPf, secondPf) => {
      return comparePackedFileNames(firstPf.name, secondPf.name);
    });
    // Use existing dependency packs if not provided
    const finalDependencyPacks =
      dependencyPacks.length > 0 ? dependencyPacks : existingPackToAppend?.dependencyPacks || [];
    // Calculate pack_file_index_size based on dependency packs
    const pack_file_index_size = finalDependencyPacks.reduce((acc, dep) => acc + Buffer.byteLength(dep, "utf8") + 1, 0);
    const index_size = allPackFiles.reduce(
      (acc, pack) => acc + new Blob([pack.name]).size + 1 + 4 + (supportsCompression[appData.currentGame] ? 1 : 0),
      0,
    );
    // Use StreamWriter to batch header writes with backpressure handling
    streamWriter.addString(header);
    streamWriter.addInt32(byteMask);
    streamWriter.addInt32(refFileCount);
    streamWriter.addInt32(pack_file_index_size);
    streamWriter.addInt32(allPackFiles.length);
    streamWriter.addInt32(index_size);
    streamWriter.addInt32(0x7fffffff); // header_buffer
    await streamWriter.flush();
    // Write dependency packs
    for (const dep of finalDependencyPacks) {
      streamWriter.addString(dep);
      streamWriter.addInt8(0);
    }
    await streamWriter.flush();
    // Write file index with stream batching
    for (const packFile of allPackFiles) {
      const { name } = packFile;
      const file_size = packFile.file_size!;
      if (packFile.schemaFields && packFile.tableSchema && !packFile.name.endsWith(".loc")) {
        streamWriter.addInt32(file_size);
      } else {
        streamWriter.addInt32(file_size);
      }
      if (supportsCompression[appData.currentGame]) streamWriter.addInt8(0); // is_compressed
      streamWriter.addString(name + "\0");
      // Flush periodically with backpressure handling
      await streamWriter.flushIfNeeded();
    }
    await streamWriter.flush();
    // Write file contents
    for (const packFile of allPackFiles) {
      if (packFile.readBuffer && existingPackToAppend) {
        const existingPack = await readPack(existingPackToAppend.path, {
          filesToRead: [packFile.name],
        });
        if (existingPack) {
          const readPF = existingPack.packedFiles.find((pf) => pf.name == packFile.name);
          if (readPF) {
            streamWriter.addBuffer(readPF.buffer!);
            readPF.buffer = undefined;
            await streamWriter.flushIfNeeded();
          }
        }
      } else if (packFile.buffer) {
        streamWriter.addBuffer(packFile.buffer);
        await streamWriter.flushIfNeeded();
      } else if (packFile.schemaFields && packFile.tableSchema) {
        if (packFile.name.endsWith(".loc")) {
          streamWriter.addBuffer(Buffer.from([0xff, 0xfe]));
          streamWriter.addBuffer(Buffer.from([0x4c, 0x4f, 0x43]));
        } else {
          if (packFile.version != null) {
            console.log(packFile.name, "version:", packFile.version);
            streamWriter.addBuffer(Buffer.from([0xfc, 0xfd, 0xfe, 0xff])); // version marker
            streamWriter.addInt32(packFile.version); // db version
          }
        }
        if (packFile.name.endsWith(".loc")) {
          streamWriter.addInt8(0);
          streamWriter.addInt32(1);
        } else {
          streamWriter.addInt8(1);
        }
        console.log("num rows:", packFile.schemaFields.length / packFile.tableSchema.fields.length);
        streamWriter.addInt32(packFile.schemaFields.length / packFile.tableSchema.fields.length);
        // Use stream-based field writing for better memory management
        await writeFieldBufferedStream(streamWriter, packFile.schemaFields);
        console.log("WROTE FILE:", packFile.name);
      } else {
        console.log("NO BUFFER AND NO SCHEMA DATA FOR", packFile.name);
      }
    }
    if (existingPackToAppend) {
      await streamWriter.close();
      await fsExtra.move(outPath, path, { overwrite: true });
    } else {
      await streamWriter.close();
    }
  } finally {
    if (streamWriter) {
      try {
        await streamWriter.close();
      } catch (e) {
        // Stream might already be closed
      }
    }
  }
};
export type PackType = "mod" | "movie";

const getPackTypeByteMask = (packType: PackType) => (packType === "movie" ? 4 : 3);

// Fast append-only implementation for existing packs - much faster than sorted insertion
export const writePackAppendFast = async (
  packFiles: NewPackedFile[],
  path: string,
  existingPackToAppend?: Pack,
  replaceDuplicates?: boolean,
  dependencyPacks: string[] = [],
  removedFileNames: string[] = [],
  packType?: PackType,
) => {
  const removedKeys = new Set(removedFileNames.map(normalizePackFilePathKey));
  if (packFiles.length === 0 && removedKeys.size === 0) return;
  ensurePackFilesReadyForWrite(packFiles);
  if (!existingPackToAppend) return writePackSorted(packFiles, path, dependencyPacks, packType ?? "mod");

  const indexedPack = readPackIndex(existingPackToAppend.path, {
    game: appData.currentGame,
  });
  const outPath = `${path}_${format(new Date(), "ddMMyy_HHmmss")}`;
  const additions = packFiles.map((packFile) => ({
    name: packFile.name,
    buffer: serializePackFileDataToBuffer(packFile),
    is_compressed: false,
    ...(packFile.file_name_hash === undefined ? {} : { file_name_hash: packFile.file_name_hash }),
  }));
  await rewritePackFromIndex(outPath, indexedPack, additions, {
    replaceDuplicates,
    removedFileNames,
    dependencyPacks,
    packType,
  });
  await fsExtra.move(outPath, path, { overwrite: true });
};

// Original sorted implementation for when no existing pack is provided
const writePackSorted = async (
  packFiles: NewPackedFile[],
  path: string,
  dependencyPacks: string[] = [],
  packType: PackType = "mod",
) => {
  ensurePackFilesReadyForWrite(packFiles);
  packFiles.sort((firstPackFile, secondPackFile) => comparePackedFileNames(firstPackFile.name, secondPackFile.name));
  await writeRawPack(
    path,
    packFiles.map((packFile) => ({
      name: packFile.name,
      buffer: serializePackFileDataToBuffer(packFile),
      is_compressed: false,
      ...(packFile.file_name_hash === undefined ? {} : { file_name_hash: packFile.file_name_hash }),
    })),
    {
      game: appData.currentGame,
      byteMask: getPackTypeByteMask(packType),
      refFileCount: 0,
      headerBuffer: Buffer.from([0xff, 0xff, 0xff, 0x7f]),
      dependencies: dependencyPacks,
    },
  );
};
export const writePack = async (
  packFiles: NewPackedFile[],
  path: string,
  existingPackToAppend?: Pack,
  replaceDuplicates?: boolean,
  dependencyPacks: string[] = [],
  removedFileNames: string[] = [],
  packType?: PackType,
) => {
  // Use fast append implementation when we have an existing pack
  if (existingPackToAppend) {
    return await writePackAppendFast(
      packFiles,
      path,
      existingPackToAppend,
      replaceDuplicates,
      dependencyPacks,
      removedFileNames,
      packType,
    );
  }
  // Fallback to sorted implementation for new packs
  return await writePackSorted(packFiles, path, dependencyPacks, packType ?? "mod");
};
// Legacy implementation (kept for reference, but replaced by the optimized versions above)
export const writePackLegacy = async (
  packFiles: NewPackedFile[],
  path: string,
  existingPackToAppend?: Pack,
  dependencyPacks: string[] = [],
) => {
  let outFile: BinaryFile | undefined;
  const timestamp = format(new Date(), "ddMMyy_HHmmss");
  const outPath = existingPackToAppend ? `${path}_${timestamp}` : path;
  try {
    const header = gameToPackHeader[appData.currentGame];
    const byteMask = 3;
    const refFileCount = 0;
    if (packFiles.length < 1) return;
    ensurePackFilesReadyForWrite(packFiles);
    outFile = new BinaryFile(outPath, "w", true);
    await outFile.open();
    const allPackFiles = existingPackToAppend
      ? [
          ...packFiles,
          ...existingPackToAppend.packedFiles.map(
            (pf) =>
              ({
                name: pf.name,
                file_size: pf.file_size,
                readBuffer: true,
              }) as NewPackedFile,
          ),
        ]
      : packFiles;
    allPackFiles.sort((firstPf, secondPf) => {
      return comparePackedFileNames(firstPf.name, secondPf.name);
    });
    // Use existing dependency packs if not provided
    const finalDependencyPacks =
      dependencyPacks.length > 0 ? dependencyPacks : existingPackToAppend?.dependencyPacks || [];
    // Calculate pack_file_index_size based on dependency packs
    const pack_file_index_size = finalDependencyPacks.reduce((acc, dep) => acc + Buffer.byteLength(dep, "utf8") + 1, 0);
    const index_size = allPackFiles.reduce(
      (acc, pack) => acc + new Blob([pack.name]).size + 1 + 4 + (supportsCompression[appData.currentGame] ? 1 : 0),
      0,
    );
    // Use BufferAccumulator to batch header writes and reduce Promise overhead
    const headerAccumulator = new BufferAccumulator(outFile);
    headerAccumulator.addString(header);
    headerAccumulator.addInt32(byteMask);
    headerAccumulator.addInt32(refFileCount);
    headerAccumulator.addInt32(pack_file_index_size);
    headerAccumulator.addInt32(allPackFiles.length);
    headerAccumulator.addInt32(index_size);
    headerAccumulator.addInt32(0x7fffffff); // header_buffer
    await headerAccumulator.flush();
    // Write dependency packs
    for (const dep of finalDependencyPacks) {
      await outFile.writeString(dep);
      await outFile.writeUInt8(0);
    }
    console.log("position after header:", outFile.tell());
    // const positionForFile = {} as Record<string, number>;
    // let currentPos = 0;
    // Use BufferAccumulator to batch file index writes
    const indexAccumulator = new BufferAccumulator(outFile);
    for (const packFile of allPackFiles) {
      const { name } = packFile;
      const file_size = packFile.file_size!;
      // console.log("writing packed file", packFile.name, "file size is ", file_size);
      if (packFile.schemaFields && packFile.tableSchema && !packFile.name.endsWith(".loc")) {
        // indexAccumulator.addInt32(file_size + 78); // if using guid, guid size is 78
        indexAccumulator.addInt32(file_size);
      } else {
        indexAccumulator.addInt32(file_size);
      }
      if (supportsCompression[appData.currentGame]) indexAccumulator.addInt8(0); // is_compressed
      indexAccumulator.addString(name + "\0");
      // Flush periodically to avoid excessive memory usage
      await indexAccumulator.flushIfNeeded();
    }
    await indexAccumulator.flush();
    // console.log("position after FILES header:", outFile.tell());
    // const posAfterFilesHeader = outFile.tell();
    // currentPos = posAfterFilesHeader;
    // for (const packFile of packFiles) {
    //   // const { name, file_size, start_pos, is_compressed } = packFile;
    //   const { name, file_size } = packFile;
    //   let sizeInc = 0;
    //   // console.log("writing packed file", packFile.name, "file size is ", file_size);
    //   if (packFile.schemaFields && packFile.tableSchema && !packFile.name.endsWith(".loc")) {
    //     sizeInc = file_size + 78;
    //   } else {
    //     sizeInc = file_size;
    //   }
    //   currentPos = currentPos + sizeInc;
    //   positionForFile[name] = currentPos;
    // }
    for (const packFile of allPackFiles) {
      if (packFile.readBuffer && existingPackToAppend) {
        const existingPack = await readPack(existingPackToAppend.path, {
          filesToRead: [packFile.name],
        });
        if (existingPack) {
          const readPF = existingPack.packedFiles.find((pf) => pf.name == packFile.name);
          if (readPF) {
            // console.log("READ BUFFER OF", readPF.name);
            await writeField(outFile, {
              type: "Buffer",
              fields: [{ type: "Buffer", val: readPF.buffer }],
            });
            readPF.buffer = undefined;
          }
        }
      } else if (packFile.buffer) {
        await writeField(outFile, {
          type: "Buffer",
          fields: [{ type: "Buffer", val: packFile.buffer }],
        });
      } else if (packFile.schemaFields && packFile.tableSchema) {
        if (packFile.name.endsWith(".loc")) {
          await outFile.write(Buffer.from([0xff, 0xfe]));
          await outFile.write(Buffer.from([0x4c, 0x4f, 0x43]));
        } else {
          // optionally include the GUID
          // const newGuid = getGUID();
          // const view = new DataView(new ArrayBuffer(2));
          // console.log("GUID LENGTS IS", newGuid.length / 2);
          // view.setInt16(0, newGuid.length, true);
          // await outFile.write(Buffer.from([0xfd, 0xfe, 0xfc, 0xff]));
          // await outFile.write(Buffer.from(view.buffer));
          // await outFile.write(Buffer.from(newGuid, "utf16le"));
          if (packFile.version != null) {
            console.log(packFile.name, "version:", packFile.version);
            await outFile.write(Buffer.from([0xfc, 0xfd, 0xfe, 0xff])); // version marker
            await outFile.writeInt32(packFile.version); // db version
          }
        }
        if (packFile.name.endsWith(".loc")) {
          await outFile.writeInt8(0);
          await outFile.writeInt32(1);
        } else {
          await outFile.writeInt8(1);
        }
        // await outFile.writeInt8(1);
        console.log("num rows:", packFile.schemaFields.length / packFile.tableSchema.fields.length);
        await outFile.writeInt32(packFile.schemaFields.length / packFile.tableSchema.fields.length);
        // Use buffered approach to write all schema fields at once
        await writeFieldBuffered(outFile, packFile.schemaFields);
        console.log("WROTE FILE:", packFile.name);
        // console.log("current pos:", outFile.tell());
        // console.log("saved pos:", positionForFile[packFile.name]);
      } else {
        console.log("NO BUFFER AND NO SCHEMA DATA FOR", packFile.name);
      }
    }
    if (existingPackToAppend) {
      await fsExtra.move(outPath, path, { overwrite: true });
    }
  } finally {
    if (outFile) await outFile.close();
  }
};
type OptionPackCommands = Pick<Commands, "launchWriteOptionPack">;

/** Where the option pack is written: the Rust command when the addon is loaded, else the Node code. Tests replace it. */
export const optionPackNative: {
  commands: () => OptionPackCommands | undefined;
} = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

const toUtf16Units = (value: string): number[] => {
  const units: number[] = [];
  for (let index = 0; index < value.length; index += 1) units.push(value.charCodeAt(index));
  return units;
};

/** The bytes of one option pack entry: the optional guid and version blocks, then its serialised fields. */
const serializeOptionPackEntry = (packFile: PackedFile): Buffer => {
  const parts: Buffer[] = [];
  if (packFile.guid != null) {
    const guid = packFile.guid;
    const length = Buffer.alloc(2);
    length.writeInt16LE(guid.length, 0);
    const twoByteGUID = guid
      .split("")
      .map((str) => str + "\0")
      .join("");
    parts.push(Buffer.from([0xfd, 0xfe, 0xfc, 0xff]), length, Buffer.from(twoByteGUID, "utf-8")); // guid marker
  }
  if (packFile.version != null) {
    const version = Buffer.alloc(9);
    version.writeInt32LE(packFile.version, 0); // db version
    version.writeInt8(1, 4);
    version.writeInt32LE((packFile.schemaFields?.length ?? 0) / ver_schema.length, 5);
    parts.push(Buffer.from([0xfc, 0xfd, 0xfe, 0xff]), version); // version marker
  }
  for (const schemaField of packFile.schemaFields ?? []) parts.push(serializeSchemaFieldToBuffer(schemaField));
  return Buffer.concat(parts);
};

const writeStartGamePackNative = async (
  native: OptionPackCommands,
  packsData: Pack[],
  path: string,
  enabledMods: Mod[],
  startGameOptions: StartGameOptions,
  mixerStartposPath: string | undefined,
  luaSocketLoaderScript: string | undefined,
  onNotice: ((message: string) => void) | undefined,
): Promise<boolean> => {
  let unitsAsGenerals: Buffer | undefined;
  if (startGameOptions.isMakeUnitsGeneralsEnabled) {
    const entries: PackedFile[] = [];
    createBattlePermissionsData(packsData, entries, enabledMods);
    if (entries[0]) unitsAsGenerals = serializeOptionPackEntry(entries[0]);
  }
  const autoStart = startGameOptions.isAutoStartCustomBattleEnabled || startGameOptions.isAutoStartNewCampaignEnabled;
  const result = await native.launchWriteOptionPack({
    pathUnits: toUtf16Units(path),
    game: appData.currentGame,
    flags: {
      skipIntroMovies: !!startGameOptions.isSkipIntroMoviesEnabled,
      scriptLogging: !!startGameOptions.isScriptLoggingEnabled,
      autoStartCustomBattle: !!startGameOptions.isAutoStartCustomBattleEnabled,
      autoStartNewCampaign: !!startGameOptions.isAutoStartNewCampaignEnabled,
    },
    autoStartScripts: autoStart
      ? {
          customBattle: autoStartCustomBattleScript,
          newCampaign: autoStartNewCampaignScript,
          newCampaignContinue: autoStartNewCampaignContinueScript,
        }
      : null,
    mixerStartposPath: mixerStartposPath ?? null,
    luaSocketLoader: luaSocketLoaderScript || null,
    unitsAsGeneralsBase64: unitsAsGenerals ? unitsAsGenerals.toString("base64") : null,
  });
  if (result.notice) onNotice?.(result.notice);
  return result.written;
};

/**
 * Writes the launch option pack (`!!!!out.pack`); resolves false, leaving the file alone, when no option adds an entry.
 * Runs in Rust when the addon is loaded (a native rejection throws, never falls back to Node); the failure keeps the
 * Node errno `code` (`EBUSY`...) that `writeLaunchOptionPack` classifies.
 */
export const writeStartGamePack = async (
  packsData: Pack[],
  path: string,
  enabledMods: Mod[],
  startGameOptions: StartGameOptions,
  mixerStartposPath?: string,
  luaSocketLoaderScript?: string,
  onNotice?: (message: string) => void,
): Promise<boolean> => {
  const native = optionPackNative.commands();
  if (native)
    return writeStartGamePackNative(
      native,
      packsData,
      path,
      enabledMods,
      startGameOptions,
      mixerStartposPath,
      luaSocketLoaderScript,
      onNotice,
    );
  let outFile: BinaryFile | undefined;
  try {
    const header = gameToPackHeader[appData.currentGame];
    const byteMask = 3;
    const refFileCount = 0;
    const pack_file_index_size = 0;
    const packFiles: PackedFile[] = [];
    if (luaSocketLoaderScript) createLuaSocketLoaderData(packFiles, luaSocketLoaderScript);
    if (startGameOptions.isMakeUnitsGeneralsEnabled) createBattlePermissionsData(packsData, packFiles, enabledMods);
    if (startGameOptions.isSkipIntroMoviesEnabled) createIntroMoviesData(packFiles);
    if (startGameOptions.isScriptLoggingEnabled) createScriptLoggingData(packFiles);
    // Both scripts drive the main menu; custom battle wins if an old config has both on.
    if (startGameOptions.isAutoStartCustomBattleEnabled)
      createModScriptData(packFiles, "pj_auto_custom_battles", autoStartCustomBattleScript);
    else if (startGameOptions.isAutoStartNewCampaignEnabled) {
      createModScriptData(packFiles, "pj_auto_new_campaign", autoStartNewCampaignScript);
      createModScriptData(packFiles, "pj_auto_new_campaign_continue", autoStartNewCampaignContinueScript, "campaign");
    }
    if (mixerStartposPath) createMixerStartposData(packFiles, await fs.promises.readFile(mixerStartposPath));
    if (packFiles.length < 1) return false;
    outFile = new BinaryFile(path, "w", true);
    await outFile.open();
    const index_size = packFiles.reduce(
      (acc, pack) => acc + new Blob([pack.name]).size + 1 + 4 + (supportsCompression[appData.currentGame] ? 1 : 0),
      0,
    );
    // Use BufferAccumulator to batch header writes
    const startGameHeaderAccumulator = new BufferAccumulator(outFile);
    startGameHeaderAccumulator.addString(header);
    startGameHeaderAccumulator.addInt32(byteMask);
    startGameHeaderAccumulator.addInt32(refFileCount);
    startGameHeaderAccumulator.addInt32(pack_file_index_size);
    startGameHeaderAccumulator.addInt32(packFiles.length);
    startGameHeaderAccumulator.addInt32(index_size);
    startGameHeaderAccumulator.addInt32(0x7fffffff); // header_buffer
    await startGameHeaderAccumulator.flush();
    // Use BufferAccumulator to batch file index writes
    const startGameIndexAccumulator = new BufferAccumulator(outFile);
    for (const packFile of packFiles) {
      const { name, file_size } = packFile;
      // console.log("file size is " + file_size);
      startGameIndexAccumulator.addInt32(file_size);
      if (supportsCompression[appData.currentGame]) startGameIndexAccumulator.addInt8(0); // is_compressed
      startGameIndexAccumulator.addString(name + "\0");
      // Flush periodically to avoid excessive memory usage
      await startGameIndexAccumulator.flushIfNeeded();
    }
    await startGameIndexAccumulator.flush();
    for (const packFile of packFiles) {
      if (!packFile.schemaFields) continue;
      await outFile.write(serializeOptionPackEntry(packFile));
    }
    return true;
  } finally {
    if (outFile) await outFile.close();
  }
};
// Pre-allocated buffers for common types to reduce memory allocations
const reusableBuffers = {
  i64: Buffer.allocUnsafe(8),
  f64: Buffer.allocUnsafe(8),
  i32: Buffer.allocUnsafe(4),
  f32: Buffer.allocUnsafe(4),
  i16: Buffer.allocUnsafe(2),
  i8: Buffer.allocUnsafe(1),
};
const serializeSchemaFieldToBuffer = serializeSchemaFieldToBufferCore;
export const serializePackFileDataToBuffer = (packFile: NewPackedFile): Buffer =>
  serializePackFileDataToBufferCore(packFile);
const ensurePackFileReadyForWrite = (packFile: NewPackedFile): NewPackedFile => {
  if (packFile.buffer) {
    if (packFile.file_size == null) {
      packFile.file_size = packFile.buffer.length;
    }
    return packFile;
  }
  if (packFile.file_size != null) {
    return packFile;
  }
  if (!packFile.schemaFields || !packFile.tableSchema) {
    throw new Error(`Pack file "${packFile.name}" is missing file_size and cannot be serialized`);
  }
  const buffer = serializePackFileDataToBuffer(packFile);
  packFile.buffer = buffer;
  packFile.file_size = buffer.length;
  return packFile;
};
const ensurePackFilesReadyForWrite = (packFiles: NewPackedFile[]): NewPackedFile[] => {
  for (const packFile of packFiles) {
    ensurePackFileReadyForWrite(packFile);
  }
  return packFiles;
};
// Stream-based writing system with write queuing for better performance
class StreamWriter {
  private writeStream: WriteStream;
  private writeQueue: Buffer[] = [];
  private isWriting = false;
  private batchSize: number;
  private highWaterMark: number;
  private queuedSize = 0;
  private writePromises: Array<{
    resolve: () => void;
    reject: (error: Error) => void;
  }> = [];
  constructor(filePath: string, batchSize: number = 1024 * 1024, highWaterMark: number = 16 * 1024) {
    this.batchSize = batchSize;
    this.highWaterMark = highWaterMark;
    this.writeStream = createWriteStream(filePath, {
      highWaterMark: this.highWaterMark,
      flags: "w",
    });
    this.writeStream.on("error", (error) => {
      this.writePromises.forEach(({ reject }) => reject(error));
      this.writePromises = [];
    });
  }
  // Synchronously add buffer to queue
  addBuffer(buffer: Buffer): void {
    this.writeQueue.push(buffer);
    this.queuedSize += buffer.length;
  }
  // Synchronously add integer as buffer
  addInt32(value: number): void {
    reusableBuffers.i32.writeInt32LE(value, 0);
    this.addBuffer(Buffer.from(reusableBuffers.i32));
  }
  // Synchronously add byte as buffer
  addInt8(value: number): void {
    reusableBuffers.i8.writeInt8(value, 0);
    this.addBuffer(Buffer.from(reusableBuffers.i8));
  }
  // Synchronously add string as buffer
  addString(value: string): void {
    this.addBuffer(Buffer.from(value, "utf8"));
  }
  // Get current queued size
  getQueuedSize(): number {
    return this.queuedSize;
  }
  // Process write queue with backpressure handling
  private async processQueue(): Promise<void> {
    if (this.isWriting || this.writeQueue.length === 0) {
      return;
    }
    this.isWriting = true;
    try {
      while (this.writeQueue.length > 0) {
        const batchBuffers: Buffer[] = [];
        let batchSize = 0;
        // Collect buffers up to batch size
        while (this.writeQueue.length > 0 && batchSize < this.batchSize) {
          const buffer = this.writeQueue.shift()!;
          batchBuffers.push(buffer);
          batchSize += buffer.length;
          this.queuedSize -= buffer.length;
        }
        if (batchBuffers.length > 0) {
          const combinedBuffer = Buffer.concat(batchBuffers);
          await this.writeToStream(combinedBuffer);
        }
      }
    } finally {
      this.isWriting = false;
      // Resolve any pending promises
      this.writePromises.forEach(({ resolve }) => resolve());
      this.writePromises = [];
    }
  }
  // Write buffer to stream with backpressure handling
  private writeToStream(buffer: Buffer): Promise<void> {
    return new Promise((resolve, reject) => {
      const canContinue = this.writeStream.write(buffer);
      if (canContinue) {
        resolve();
      } else {
        // Handle backpressure
        this.writeStream.once("drain", resolve);
        this.writeStream.once("error", reject);
      }
    });
  }
  // Flush queue when batch size is reached
  async flushIfNeeded(): Promise<void> {
    if (this.queuedSize >= this.batchSize) {
      await this.flush();
    }
  }
  // Force flush all queued buffers
  async flush(): Promise<void> {
    // Nothing queued or in flight: processQueue() would return without settling, so waiting would never end.
    if (this.writeQueue.length === 0 && !this.isWriting) return;
    const promise = new Promise<void>((resolve, reject) => {
      this.writePromises.push({ resolve, reject });
    });
    this.processQueue();
    return promise;
  }
  // Close the stream
  async close(): Promise<void> {
    await this.flush();
    return new Promise((resolve, reject) => {
      this.writeStream.end((error: Error | undefined) => {
        if (error) {
          reject(error);
        } else {
          resolve();
        }
      });
    });
  }
}
// Buffer accumulator class for batching writes and reducing Promise overhead (kept for compatibility)
class BufferAccumulator {
  private buffers: Buffer[] = [];
  private file: BinaryFile;
  private batchSize: number;
  constructor(file: BinaryFile, batchSize: number = 1024 * 1024) {
    // 1MB batch size by default
    this.file = file;
    this.batchSize = batchSize;
  }
  // Synchronously add buffer to accumulator
  addBuffer(buffer: Buffer): void {
    this.buffers.push(buffer);
  }
  // Synchronously add integer as buffer
  addInt32(value: number): void {
    reusableBuffers.i32.writeInt32LE(value, 0);
    this.buffers.push(Buffer.from(reusableBuffers.i32));
  }
  // Synchronously add byte as buffer
  addInt8(value: number): void {
    reusableBuffers.i8.writeInt8(value, 0);
    this.buffers.push(Buffer.from(reusableBuffers.i8));
  }
  // Synchronously add string as buffer
  addString(value: string): void {
    this.buffers.push(Buffer.from(value, "utf8"));
  }
  // Get current accumulated size
  getCurrentSize(): number {
    return this.buffers.reduce((size, buf) => size + buf.length, 0);
  }
  // Flush buffers when batch size is reached or manually called
  async flushIfNeeded(): Promise<void> {
    if (this.getCurrentSize() >= this.batchSize) {
      await this.flush();
    }
  }
  // Force flush all accumulated buffers
  async flush(): Promise<void> {
    if (this.buffers.length > 0) {
      const combinedBuffer = Buffer.concat(this.buffers);
      await this.file.write(combinedBuffer);
      this.buffers = []; // Reset buffers
    }
  }
}
// Stream-based version of writeFieldBuffered with better memory management
const writeFieldBufferedStream = async (streamWriter: StreamWriter, schemaFields: SchemaField[]) => {
  // Synchronously serialize all fields to stream queue
  for (const schemaField of schemaFields) {
    const buffer = serializeSchemaFieldToBuffer(schemaField);
    streamWriter.addBuffer(buffer);
    // Flush periodically to avoid memory buildup and handle backpressure
    await streamWriter.flushIfNeeded();
  }
  // Final flush
  await streamWriter.flush();
};
// Optimized buffered version with reduced Promise overhead (kept for compatibility)
const writeFieldBuffered = async (file: BinaryFile, schemaFields: SchemaField[]) => {
  const accumulator = new BufferAccumulator(file);
  // Synchronously serialize all fields to buffers
  for (const schemaField of schemaFields) {
    const buffer = serializeSchemaFieldToBuffer(schemaField);
    accumulator.addBuffer(buffer);
    // Flush periodically to avoid memory buildup
    await accumulator.flushIfNeeded();
  }
  // Final flush
  await accumulator.flush();
};
// Original writeField function (kept for compatibility)
const writeField = async (file: BinaryFile, schemaField: SchemaField) => {
  // Use the buffered approach for single field
  const buffer = serializeSchemaFieldToBuffer(schemaField);
  await file.write(buffer);
};
const readUTFString = async (fileIn: BinaryFile) => {
  const length = await fileIn.readInt16();
  // console.log('length is ' + length);
  // since utf8 is 2 bytes per char
  return (await fileIn.read(length * 2)).toString("utf8");
};
const readUTFStringFromBuffer = (buffer: Buffer, pos: number): [string, number] => {
  const length = buffer.readInt16LE(pos);
  pos += 2;
  // console.log('length is ' + length);
  // since utf8 is 2 bytes per char
  return [buffer.subarray(pos, pos + length * 2).toString("utf8"), pos + length * 2];
};
const matchPackNamesInsideSaveFile = /\0[^\0]+?\.pack/g;
export const getPacksInSave = async (saveName: string): Promise<string[]> => {
  console.log("Getting packs from save: ", saveName);
  const savePath = nodePath.join(await getSavesFolderPath(), saveName);
  try {
    const file = new BinaryFile(savePath, "r", true);
    await file.open();
    let header: Buffer;
    try {
      header = await file.read(await file.size());
    } finally {
      await file.close();
    }
    const ascii = header.toString("ascii");
    console.log(
      "mods in save:",
      ascii.match(matchPackNamesInsideSaveFile)?.map((match) => match.replace("\0", "")),
    );
    const packsInSave = ascii.match(matchPackNamesInsideSaveFile);
    if (packsInSave != null) return packsInSave.map((match) => match.replace("\0", ""));
  } catch (err) {
    console.log(err);
  }
  return [];
};
let toRead: Mod[];

/**
 * Reads selected payloads through an existing pack index without attaching the resulting bytes to
 * the Pack/PackedFile objects. This is safe for long-lived indexes stored in appData.
 */
export const readPackedFileBuffersFromIndex = async (
  pack: Pick<Pack, "path" | "packedFiles">,
  fileNames: readonly string[],
  game?: (typeof packGames)[number],
): Promise<Map<string, Buffer>> => {
  const buffers = new Map<string, Buffer>();
  if (fileNames.length === 0) return buffers;

  let fileId = -1;
  try {
    // Resolve all names before opening the pack. Besides avoiding an open for all-miss requests,
    // retaining the request list separately lets disk reads run in physical order while returned
    // Map keys keep the caller's order (including repeated names).
    const requestMatches: Array<{
      fileName: string;
      fileIndex: number;
      packedFile: PackedFile;
    }> = [];
    const uniqueMatches = new Map<number, { fileIndex: number; packedFile: PackedFile }>();
    for (const fileName of fileNames) {
      const fileIndex = bs(pack.packedFiles, fileName, (a: PackedFile, b: string) => comparePackedFileNames(a.name, b));
      if (fileIndex < 0) continue;
      const packedFile = pack.packedFiles[fileIndex];
      requestMatches.push({ fileName, fileIndex, packedFile });
      if (!uniqueMatches.has(fileIndex)) uniqueMatches.set(fileIndex, { fileIndex, packedFile });
    }
    if (uniqueMatches.size === 0) return buffers;

    const sortedMatches = [...uniqueMatches.values()].toSorted(
      (first, second) =>
        first.packedFile.start_pos - second.packedFile.start_pos ||
        first.packedFile.file_size - second.packedFile.file_size ||
        first.fileIndex - second.fileIndex,
    );

    // Narrow reads use the Rust-owned reader directly. This avoids converting every entry in a large pack's index
    // to JavaScript objects just to load a few selected payloads. Without an explicit game or the addon, retain the
    // TypeScript path below.
    const nativeReader = game ? await openNativePackReaderAsync(pack.path, { game }) : undefined;
    if (nativeReader) {
      try {
        const decodedPayloadsByIndex = new Map<number, Buffer>();
        for (const match of sortedMatches) {
          const { name, start_pos: startPos, file_size: fileSize, is_compressed: isCompressed } = match.packedFile;
          if (
            !Number.isSafeInteger(startPos) ||
            startPos < 0 ||
            !Number.isSafeInteger(fileSize) ||
            fileSize < 0 ||
            !Number.isSafeInteger(startPos + fileSize)
          ) {
            throw new Error(`Invalid indexed payload range for ${name}`);
          }
          try {
            decodedPayloadsByIndex.set(
              match.fileIndex,
              await nativeReader.readPayloadAt(name, startPos, fileSize, isCompressed ?? false),
            );
          } catch (error) {
            console.log(error);
          }
        }
        const returnedNamesByIndex = new Map<number, string>();
        for (const { fileName, fileIndex } of requestMatches) {
          const decodedPayload = decodedPayloadsByIndex.get(fileIndex);
          if (!decodedPayload) break;
          const hasReturnedIndex = returnedNamesByIndex.has(fileIndex);
          const firstReturnedName = returnedNamesByIndex.get(fileIndex);
          const buffer =
            hasReturnedIndex && firstReturnedName !== fileName ? Buffer.from(decodedPayload) : decodedPayload;
          if (!hasReturnedIndex) returnedNamesByIndex.set(fileIndex, fileName);
          buffers.set(fileName, buffer);
        }
        return buffers;
      } finally {
        nativeReader.close();
      }
    }
    const readRuns: Array<{
      startPos: number;
      endPos: number;
      matches: Array<{ fileIndex: number; packedFile: PackedFile }>;
    }> = [];
    for (const match of sortedMatches) {
      const { start_pos: startPos, file_size: fileSize } = match.packedFile;
      const endPos = startPos + fileSize;
      if (
        !Number.isSafeInteger(startPos) ||
        startPos < 0 ||
        !Number.isSafeInteger(fileSize) ||
        fileSize < 0 ||
        !Number.isSafeInteger(endPos)
      ) {
        throw new Error(`Invalid indexed payload range for ${match.packedFile.name}`);
      }

      const currentRun = readRuns[readRuns.length - 1];
      const gap = currentRun ? startPos - currentRun.endPos : Number.POSITIVE_INFINITY;
      const combinedEnd = currentRun ? Math.max(currentRun.endPos, endPos) : endPos;
      const canJoinRun =
        currentRun !== undefined &&
        fileSize <= PACKED_FILE_INDEX_READ_MAX_SPAN_BYTES &&
        gap <= PACKED_FILE_INDEX_READ_MAX_GAP_BYTES &&
        combinedEnd - currentRun.startPos <= PACKED_FILE_INDEX_READ_MAX_SPAN_BYTES;
      if (canJoinRun) {
        currentRun.matches.push(match);
        currentRun.endPos = combinedEnd;
      } else {
        readRuns.push({ startPos, endPos, matches: [match] });
      }
    }

    const decodedPayloadsByIndex = new Map<number, Buffer>();
    fileId = fs.openSync(pack.path, "r");
    const readFully = (buffer: Buffer, position: number): number => {
      let bytesRead = 0;
      while (bytesRead < buffer.length) {
        const requestedBytes = Math.min(buffer.length - bytesRead, PACKED_FILE_INDEX_READ_MAX_SPAN_BYTES);
        const justRead = fs.readSync(fileId, buffer, bytesRead, requestedBytes, position + bytesRead);
        if (justRead === 0) break;
        bytesRead += justRead;
      }
      return bytesRead;
    };

    let shortRead = false;
    for (const run of readRuns) {
      let runBuffer: Buffer;
      let bytesRead: number;
      try {
        const runLength = run.endPos - run.startPos;
        runBuffer = Buffer.allocUnsafe(runLength);
        bytesRead = readFully(runBuffer, run.startPos);
      } catch (error) {
        // A failed run leaves its requested entries unavailable while other bounded runs can still succeed.
        console.log(error);
        continue;
      }

      for (const match of run.matches) {
        const offset = match.packedFile.start_pos - run.startPos;
        const payloadEnd = offset + match.packedFile.file_size;
        if (payloadEnd > bytesRead) {
          shortRead = true;
          continue;
        }
        const payload = runBuffer.subarray(offset, payloadEnd);
        const isWholeSingleFileRun = run.matches.length === 1 && offset === 0 && payload.length === runBuffer.length;
        try {
          decodedPayloadsByIndex.set(
            match.fileIndex,
            match.packedFile.is_compressed
              ? await decompressPackedPayload(payload, match.packedFile.name)
              : isWholeSingleFileRun
                ? runBuffer
                : Buffer.from(payload),
          );
        } catch (error) {
          // Do not publish a corrupt entry; final request-order reconstruction stops at it.
          console.log(error);
        }
      }
    }

    if (shortRead) console.log(new Error(`Short read while loading indexed payloads from ${pack.path}`));
    const returnedNamesByIndex = new Map<number, string>();
    for (const { fileName, fileIndex } of requestMatches) {
      const decodedPayload = decodedPayloadsByIndex.get(fileIndex);
      if (!decodedPayload) break;
      const hasReturnedIndex = returnedNamesByIndex.has(fileIndex);
      const firstReturnedName = returnedNamesByIndex.get(fileIndex);
      const buffer = hasReturnedIndex && firstReturnedName !== fileName ? Buffer.from(decodedPayload) : decodedPayload;
      if (!hasReturnedIndex) returnedNamesByIndex.set(fileIndex, fileName);
      buffers.set(fileName, buffer);
    }
  } catch (error) {
    console.log(error);
  } finally {
    if (fileId >= 0) fs.closeSync(fileId);
  }

  return buffers;
};

export const readFromExistingPack = async (
  pack: Pack,
  packReadingOptions: PackReadingOptions = { skipParsingTables: false },
): Promise<Pack> => {
  const pack_files = pack.packedFiles;
  let packHeader: PackHeader | undefined;
  const modPath = pack.path;
  const game = packReadingOptions.game ?? appData.currentGame;
  console.log(`reading from existing pack ${modPath}`);
  let lastChangedLocal = -1;
  let size = 0;
  try {
    const stats = await fsExtra.stat(modPath);
    lastChangedLocal = stats.mtimeMs;
    size = stats.size;
  } catch (e) {
    console.log(e);
  }
  // let file: BinaryFile | undefined;
  // eslint-disable-next-line @typescript-eslint/no-inferrable-types
  let fileId: number = -1;
  let nativeReader: Awaited<ReturnType<typeof openNativePackReaderAsync>>;
  let nativeBindingForRead: NativeBinding | undefined;
  try {
    // file = new BinaryFile(modPath, "r", true);
    nativeReader =
      packReadingOptions.filesToRead?.length || !packReadingOptions.skipParsingTables
        ? await openNativePackReaderAsync(modPath, { game })
        : undefined;
    nativeBindingForRead = nativeReader ? getNativeBinding() : undefined;
    if (!nativeReader) fileId = fs.openSync(modPath, "r");
    // await file.open();
    console.log(`${modPath} file opened`);
    if (packReadingOptions.tablesToRead)
      console.log(`readFromExistingPack: TABLES TO READ:`, packReadingOptions.tablesToRead.join(", "));
    if (packReadingOptions.filesToRead && packReadingOptions.filesToRead.length > 0) {
      for (const fileToRead of packReadingOptions.filesToRead) {
        // console.log("FIND", fileToRead);
        const indexOfFileToRead = bs(pack_files, fileToRead, (a: PackedFile, b: string) =>
          comparePackedFileNames(a.name, b),
        );
        if (indexOfFileToRead >= 0) {
          // console.log("FOUND", fileToRead);
          const packedFileToRead = pack_files[indexOfFileToRead];
          let buffer: Buffer;
          if (nativeReader) {
            buffer = await nativeReader.readPayloadAt(
              packedFileToRead.name,
              packedFileToRead.start_pos,
              packedFileToRead.file_size,
              packedFileToRead.is_compressed ?? false,
            );
          } else {
            buffer = Buffer.allocUnsafe(packedFileToRead.file_size);
            fs.readSync(fileId, buffer, 0, buffer.length, packedFileToRead.start_pos);
            if (packedFileToRead.is_compressed) {
              buffer = Buffer.concat([Buffer.from(await decompressPackedPayload(buffer, packedFileToRead.name))]);
            }
          }
          packedFileToRead.buffer = buffer;
        }
      }
    }
    const dbPackFiles = packReadingOptions.skipParsingTables
      ? []
      : pack_files.filter((packFile) => parseDBTablePath(packFile.name) != undefined);
    if (packReadingOptions.skipParsingTables || dbPackFiles.length < 1) {
      return {
        name: nodePath.basename(modPath),
        path: modPath,
        packedFiles: pack_files,
        packHeader,
        lastChangedLocal,
        size,
        readTables: [],
      } as Pack;
    }
    const startPos = dbPackFiles.reduce(
      (previous, current) => (previous < current.start_pos ? previous : current.start_pos),
      Number.MAX_SAFE_INTEGER,
    );
    const startOfLastPack = dbPackFiles.reduce(
      (previous, current) => (previous > current.start_pos ? previous : current.start_pos),
      -1,
    );
    const endPos =
      (dbPackFiles.find((packFile) => packFile.start_pos === startOfLastPack)?.file_size ?? 0) + startOfLastPack;
    // console.log("endPos is ", endPos);
    if (nativeReader) {
      for (const packedFile of dbPackFiles) {
        try {
          const payload = await nativeReader.readPayloadAt(
            packedFile.name,
            packedFile.start_pos,
            packedFile.file_size,
            packedFile.is_compressed ?? false,
          );
          if (nativeBindingForRead) await readNativeDbPayload(nativeBindingForRead, packedFile, payload, game);
          else await readDBPackedFiles(packReadingOptions, [packedFile], payload, packedFile.start_pos, modPath, true);
        } catch (error) {
          markPackedFileParseFailure(packedFile, error);
        }
      }
    } else {
      const buffer = Buffer.allocUnsafe(endPos - startPos);
      fs.readSync(fileId, buffer, 0, buffer.length, startPos);
      // const buffer = await file.read(endPos - startPos, startPos);
      // console.log("len:", endPos - startPos);
      // console.log("startPos:", startPos);
      await readDBPackedFiles(packReadingOptions, dbPackFiles, buffer, startPos, modPath);
    }
  } catch (e) {
    console.log(e);
  } finally {
    nativeReader?.close();
    // if (file) await file.close();
    if (fileId >= 0) fs.closeSync(fileId);
  }
  console.log("done reading");
  let readTables: string[] | "all" = "all";
  if (packReadingOptions.skipParsingTables) readTables = [];
  if (packReadingOptions.tablesToRead) readTables = packReadingOptions.tablesToRead;
  return {
    name: nodePath.basename(modPath),
    path: modPath,
    packedFiles: pack_files,
    packHeader,
    lastChangedLocal,
    size,
    readTables,
  } as Pack;
};
const readDBPackedFiles = async (
  packReadingOptions: PackReadingOptions,
  dbPackFiles: PackedFile[],
  buffer: Buffer,
  startPos: number,
  modPath: string,
  alreadyDecoded = false,
) => {
  let currentPos = 0;
  for (const pack_file of dbPackFiles) {
    if (
      packReadingOptions.tablesToRead &&
      !packReadingOptions.tablesToRead.some((tableToRead) => pack_file.name.startsWith(tableToRead))
    )
      continue;
    // if (packReadingOptions.tablesToRead) {
    //   console.log("READING TABLE ", pack_file.name);
    // }
    currentPos = pack_file.start_pos - startPos;
    const parsedTablePath = parseDBTablePath(pack_file.name);
    if (parsedTablePath == undefined) continue;
    const dbName = parsedTablePath.dbName;
    const dbversions = DBNameToDBVersions[appData.currentGame][dbName];
    if (!dbversions) continue;
    let packBuffer = alreadyDecoded ? buffer : buffer.subarray(currentPos, currentPos + pack_file.file_size);
    if (packBuffer.length !== pack_file.file_size) {
      markPackedFileParseFailure(
        pack_file,
        new Error(
          `Truncated packed file ${pack_file.name}: expected ${pack_file.file_size} bytes, got ${packBuffer.length}`,
        ),
      );
      continue;
    }
    if (pack_file.is_compressed && !alreadyDecoded) {
      try {
        packBuffer = Buffer.from(await decompressPackedPayload(packBuffer, pack_file.name));
      } catch (error) {
        markPackedFileParseFailure(pack_file, error);
        continue;
      }
    }
    currentPos = 0;
    // console.log(`reading ${pack_file.name}`);
    let preamble;
    try {
      preamble = readDbTablePreamble(packBuffer);
    } catch (error) {
      markPackedFileParseFailure(pack_file, error);
      continue;
    }
    pack_file.guid = preamble.guid;
    pack_file.version = preamble.version;
    pack_file.dbPreamble = preamble.bytes;
    const version = preamble.version;
    currentPos = preamble.dataPosition;
    // if (version == null) {
    //   console.log("version is", version);
    //   console.log(pack_file.guid);
    //   console.log(pack_file.name);
    //   console.log(pack_file.start_pos);
    // }
    // if (version == null) continue;
    const dbversion = resolveParsedDBVersion(version, dbversions);
    if (!dbversion) continue;
    // A field the codec cannot decode stops the first row partway, and a writer would then re-serialise the cells
    // read so far as a table with no rows. Leave the table unparsed instead; its bytes stay in the pack.
    const unsupportedType = findUnsupportedFieldType(dbversion);
    if (unsupportedType) {
      console.log(
        `skipping ${pack_file.name}: version ${dbversion.version} has unsupported field type ${unsupportedType}`,
      );
      continue;
    }
    // if (version == null) {
    //   console.log("USING VERSION", dbversion.version, dbName, pack_file.name, modPath);
    // }
    const entryCount = preamble.rowCount;
    // console.log("entry count is ", entryCount);
    // console.log("pos is ", currentPos);
    // console.log(dbName);
    // outFile.seek(file.tell());
    try {
      for (let i = 0; i < entryCount; i++) {
        for (const field of dbversion.fields) {
          const { name, field_type, is_key } = field;
          // console.log(name);
          // console.log(field_type);
          // console.log(currentPos);
          // console.log("real_pos:", currentPos + startPos);
          // if (name === 'general_unit') console.log("it's a general");
          // console.log("pos is " + outFile.tell());
          // console.log('i is ' + i);
          // const fields = await parseType(file, field_type);
          const lastPos = currentPos;
          try {
            const fieldsRet = parseTypeBuffer(packBuffer, currentPos, field_type);
            const fields = fieldsRet[0];
            currentPos = fieldsRet[1];
            if (!fields[1] && !fields[0]) {
              console.log(name);
              console.log(field_type);
            }
            if (fields[0].val == undefined) {
              console.log(name);
              console.log(field_type);
            }
            if (fields.length == 0) {
              console.log(name);
              console.log(field_type);
            }
            const schemaField: SchemaField = {
              // name,
              type: field_type,
              fields,
              // isKey: is_key,
              // resolvedKeyValue: (is_key && fields[1] && fields[1].val.toString()) || fields[0].val.toString(),
            };
            if (is_key) {
              schemaField.isKey = true;
            }
            pack_file.schemaFields = pack_file.schemaFields || [];
            pack_file.schemaFields.push(schemaField);
            // if (pack_file.name.includes("xyz")) {
            // console.log(dbName, name, field_type);
            //   console.log("lastPos:", lastPos);
            //   console.log("currentPos:", currentPos);
            //   console.log("read", fields[0]);
            //   console.log("read", fields[1]);
            // }
          } catch (e) {
            console.log(e);
            console.log("ERROR PARSING DB FIELD");
            console.log(modPath);
            console.log(pack_file.name);
            console.log(dbName, name, field_type);
            console.log("lastPos:", lastPos);
            console.log("currentPos:", currentPos);
            console.log("real_pos:", currentPos + startPos);
            throw e;
          }
        }
      }
    } catch (error) {
      markPackedFileParseFailure(pack_file, error);
      console.log(`cannot read ${pack_file.name} in ${modPath}, skipping it`);
    }
  }
};

/**
 * Reads and parses only entries already resolved from a compact pack index. The pack directory is
 * deliberately not parsed here; flow execution can therefore reuse one index across many nodes.
 */
export const readDBPackedFilesFromIndex = async (
  modPath: string,
  indexedFiles: readonly PackedFile[],
): Promise<PackedFile[]> => {
  const packedFiles = indexedFiles.map((file) => ({
    name: file.name,
    file_size: file.file_size,
    start_pos: file.start_pos,
    is_compressed: file.is_compressed,
  }));
  const readRuns = groupPackedFilesIntoReadRuns(packedFiles);
  if (readRuns.length === 0) return packedFiles;

  const fileId = fs.openSync(modPath, "r");
  try {
    for (const run of readRuns) {
      const buffer = Buffer.allocUnsafe(run.endPos - run.startPos);
      const bytesRead = readSyncUntilEof(fileId, buffer, run.startPos);
      await readDBPackedFiles({}, run.packedFiles, buffer.subarray(0, bytesRead), run.startPos, modPath);
    }
  } finally {
    fs.closeSync(fileId);
  }
  return packedFiles;
};

const readPartialTableNative = async (
  binding: NativeBinding,
  schema: NativeSchemaHandle,
  packedFile: PackedFile,
  buffer: Buffer,
  dbVersion: DBVersion,
): Promise<void> => {
  const parsed = JSON.parse(
    await binding.parseDbTableGuiPartialJson(buffer, schema, getDBName(packedFile)!, packedFile.name),
  ) as {
    preamble: { guid?: string; version?: number; bytes: string; rowCount: number };
    rows: Array<{ cells: Array<{ fieldIndex: number; fields: Array<Field | { u16: number[] }> }> }>;
    partialCells: Array<{ fieldIndex: number; fields: Array<Field | { u16: number[] }> }>;
    parseError?: string;
  };
  packedFile.guid = parsed.preamble.guid;
  packedFile.version = parsed.preamble.version;
  packedFile.dbPreamble = Buffer.from(parsed.preamble.bytes, "base64");
  const schemaFields = packedFile.schemaFields ?? [];
  for (const cell of [...parsed.rows.flatMap((row) => row.cells), ...parsed.partialCells]) {
    const field = dbVersion.fields[cell.fieldIndex];
    if (!field) continue;
    const fields = restoreNativeFieldValues(cell.fields);
    const schemaField: SchemaField = { type: field.field_type, fields };
    if (field.is_key) schemaField.isKey = true;
    schemaFields.push(schemaField);
  }
  if (schemaFields.length > 0) packedFile.schemaFields = schemaFields;
  if (parsed.parseError) markPackedFileParseFailure(packedFile, new Error(parsed.parseError));
};

const readNativeDbPayload = async (
  binding: NativeBinding,
  packedFile: PackedFile,
  buffer: Buffer,
  game: keyof typeof DBNameToDBVersions,
): Promise<void> => {
  const parsedPath = parseDBTablePath(packedFile.name);
  if (!parsedPath) return;
  const dbVersions = DBNameToDBVersions[game][parsedPath.dbName];
  if (!dbVersions) return;
  const preamble = readDbTablePreamble(buffer);
  packedFile.guid = preamble.guid;
  packedFile.version = preamble.version;
  packedFile.dbPreamble = preamble.bytes;
  const dbVersion = resolveParsedDBVersion(preamble.version, dbVersions);
  if (!dbVersion) return;
  const unsupportedType = findUnsupportedFieldType(dbVersion);
  if (unsupportedType) {
    console.log(
      `skipping ${packedFile.name}: version ${dbVersion.version} has unsupported field type ${unsupportedType}`,
    );
    return;
  }
  const schema = getNativeGuiReadSchema(binding, game, parsedPath.dbName);
  if (!schema) return;
  await readPartialTableNative(binding, schema, packedFile, buffer, dbVersion);
};

const restoreNativeFieldValues = (rawFields: Array<Field | { u16: number[] }>): Field[] =>
  rawFields.map((rawField) => {
    const u16 =
      "u16" in rawField
        ? rawField.u16
        : "type" in rawField &&
            rawField.type === "String" &&
            typeof rawField.val === "object" &&
            rawField.val !== null &&
            "u16" in rawField.val
          ? (rawField.val as { u16: number[] }).u16
          : undefined;
    if (u16) {
      const chunks: string[] = [];
      for (let start = 0; start < u16.length; start += 8192) {
        chunks.push(String.fromCharCode(...u16.slice(start, start + 8192)));
      }
      return { type: "String", val: chunks.join("") };
    }
    const field = rawField as Field;
    if ((field.type === "F32" || field.type === "F64") && typeof field.val === "string") {
      return { ...field, val: Number(field.val) };
    }
    return field;
  });

const readLocNative = async (
  binding: NativeBinding,
  locPackFile: PackedFile,
  buffer: Buffer,
  modPath: string,
): Promise<void> => {
  if (buffer.subarray(0, 2).toString("hex") !== "fffe") {
    markPackedFileParseFailure(locPackFile, new Error("Invalid LOC UTF-16 marker"));
    console.log("FF FE marker is wrong!");
    return;
  }
  if (buffer.subarray(2, 5).toString("hex") !== "4c4f43") {
    markPackedFileParseFailure(locPackFile, new Error("Invalid LOC marker"));
    console.log("LOC marker is wrong!");
    return;
  }
  if (buffer.length < 14) {
    markPackedFileParseFailure(locPackFile, new Error("Truncated LOC entry count at 10"));
    console.log(`cannot read ${locPackFile.name} in ${modPath}, skipping it`);
    return;
  }
  const entryCount = buffer.readInt32LE(10);
  if (entryCount < 0) {
    markPackedFileParseFailure(locPackFile, new Error(`Invalid negative LOC entry count ${entryCount}`));
    console.log(`cannot read ${locPackFile.name} in ${modPath}, skipping it`);
    return;
  }
  try {
    const parsed = JSON.parse(await binding.parseLocTableGuiPartialJson(buffer)) as {
      rows: Array<{
        cells: Array<{ fieldIndex: number; fields: Array<Field | { u16: number[] }> }>;
      }>;
      partialCells: Array<{ fieldIndex: number; fields: Array<Field | { u16: number[] }> }>;
      trailingBytes: string;
      parseError?: string;
    };
    const schemaFields = locPackFile.schemaFields ?? [];
    for (const cell of [...parsed.rows.flatMap((row) => row.cells), ...parsed.partialCells]) {
      const field = LocFields[cell.fieldIndex];
      if (!field) continue;
      const schemaField: SchemaField = { type: field.field_type, fields: restoreNativeFieldValues(cell.fields) };
      if (field.is_key) schemaField.isKey = true;
      schemaFields.push(schemaField);
    }
    if (schemaFields.length > 0) locPackFile.schemaFields = schemaFields;
    const trailingBytes = Buffer.from(parsed.trailingBytes, "base64").length;
    if (parsed.parseError) markPackedFileParseFailure(locPackFile, new Error(parsed.parseError));
    else if (trailingBytes > 0) {
      markPackedFileParseFailure(
        locPackFile,
        new Error(`Unexpected trailing LOC bytes at ${buffer.length - trailingBytes}: ${trailingBytes}`),
      );
    }
  } catch (error) {
    markPackedFileParseFailure(locPackFile, error);
    console.log(`cannot read ${locPackFile.name} in ${modPath}, skipping it`);
  }
};

const readLoc = (packReadingOptions: PackReadingOptions, locPackFile: PackedFile, buffer: Buffer, modPath: string) => {
  let currentPos = 0;
  // console.log("READING LOC file", locPackFile.name);
  const marker = buffer.subarray(currentPos, currentPos + 2);
  currentPos += 2;
  if (marker.toString("hex") != "fffe") {
    markPackedFileParseFailure(locPackFile, new Error("Invalid LOC UTF-16 marker"));
    console.log("FF FE marker is wrong!");
    return;
  }
  const locMarker = buffer.subarray(currentPos, currentPos + 3);
  currentPos += 3;
  if (locMarker.toString("hex") != "4c4f43") {
    markPackedFileParseFailure(locPackFile, new Error("Invalid LOC marker"));
    console.log("LOC marker is wrong!");
    return;
  }
  currentPos += 1; // null byte
  currentPos += 4; // pack file version, loc is always 1
  try {
    if (currentPos + 4 > buffer.length) throw new Error(`Truncated LOC entry count at ${currentPos}`);
    const entryCount = buffer.readInt32LE(currentPos);
    currentPos += 4;
    if (entryCount < 0) throw new Error(`Invalid negative LOC entry count ${entryCount}`);
    for (let i = 0; i < entryCount; i++) {
      for (const field of LocFields) {
        const { name, field_type, is_key } = field;
        // console.log("reading", name, field_type, currentPos);
        const lastPos = currentPos;
        try {
          const fieldsRet = parseTypeBuffer(buffer, currentPos, field_type);
          const fields = fieldsRet[0];
          currentPos = fieldsRet[1];
          // console.log("after read:", fieldsRet);
          // console.log("fields 0:", fields[0] && fields[0].val);
          // console.log("fields 1:", fields[1] && fields[1].val);
          if (!fields[1] && !fields[0]) {
            console.log(name);
            console.log(field_type);
          }
          if (fields[0].val == undefined) {
            console.log(name);
            console.log(field_type);
          }
          if (fields.length == 0) {
            console.log(name);
            console.log(field_type);
          }
          const schemaField: SchemaField = {
            // name,
            type: field_type,
            fields,
          };
          if (is_key) {
            schemaField.isKey = true;
          }
          locPackFile.schemaFields = locPackFile.schemaFields || [];
          locPackFile.schemaFields.push(schemaField);
        } catch (e) {
          console.log(e);
          console.log("ERROR PARSING LOC FIELD");
          console.log(modPath);
          console.log(locPackFile.name);
          console.log(name, field_type);
          console.log("lastPos:", lastPos);
          console.log("currentPos:", currentPos);
          throw e;
        }
      }
    }
    if (currentPos !== buffer.length) {
      throw new Error(`Unexpected trailing LOC bytes at ${currentPos}: ${buffer.length - currentPos}`);
    }
  } catch (error) {
    markPackedFileParseFailure(locPackFile, error);
    console.log(`cannot read ${locPackFile.name} in ${modPath}, skipping it`);
  }
};
/**
 * @deprecated Prefer parseDBTablePath / parseLiveDBTablePath from utility/packFileHelpers.
 *
 * Kept only because it is exported; it matches the live db folder alone.
 */
export const matchDBFileRegex = /^db\\(.*?)\\/;
export const readPack = async (
  modPath: string,
  packReadingOptions: PackReadingOptions = { skipParsingTables: false },
): Promise<Pack> => {
  const pack_files: PackedFile[] = [];
  let packHeader: PackHeader | undefined;
  const dependencyPacks: string[] = [];
  let lastChangedLocal = -1;
  let size = 0;
  let statFailed = false;
  try {
    const stats = await fsExtra.stat(modPath);
    lastChangedLocal = stats.mtimeMs;
    size = stats.size;
  } catch (e) {
    statFailed = true;
    console.log(e);
  }
  if (statFailed) {
    return {
      name: nodePath.basename(modPath),
      path: modPath,
      packedFiles: pack_files,
      packHeader,
      lastChangedLocal,
      size,
      readTables: packReadingOptions.skipParsingTables ? [] : (packReadingOptions.tablesToRead ?? "all"),
      dependencyPacks,
    } as Pack;
  }
  const canUseVanillaIndexCache =
    !packReadingOptions.skipVanillaIndexCache &&
    packReadingOptions.skipParsingTables &&
    !packReadingOptions.readScripts &&
    !packReadingOptions.readLocs &&
    !packReadingOptions.readFlows &&
    (!packReadingOptions.filesToRead || packReadingOptions.filesToRead.length === 0);
  const cachedVanillaPackIndex = canUseVanillaIndexCache ? await getCurrentVanillaPackIndex(modPath) : undefined;
  const usableCachedVanillaPackIndex =
    cachedVanillaPackIndex && !hasPackedFileNameHash(cachedVanillaPackIndex.packHeader.byteMask)
      ? cachedVanillaPackIndex
      : undefined;
  const canReturnCachedIndex = usableCachedVanillaPackIndex && canUseVanillaIndexCache;
  if (canReturnCachedIndex) {
    const packedFiles = usableCachedVanillaPackIndex.packedFiles;
    if (!packReadingOptions.skipSorting) packedFiles.sort((a, b) => comparePackedFileNames(a.name, b.name));
    console.log(`[readPack] vanilla index cache hit: ${nodePath.basename(modPath)}`);
    return {
      name: nodePath.basename(modPath),
      path: modPath,
      packedFiles,
      packHeader: usableCachedVanillaPackIndex.packHeader,
      lastChangedLocal: usableCachedVanillaPackIndex.lastChangedLocal,
      size: usableCachedVanillaPackIndex.size,
      readTables: [],
      dependencyPacks: usableCachedVanillaPackIndex.dependencyPacks,
    } as Pack;
  }
  // let file: BinaryFile | undefined;
  // eslint-disable-next-line @typescript-eslint/no-inferrable-types
  let fileId: number = -1;
  let nativeReader: Awaited<ReturnType<typeof openNativePackReaderAsync>>;
  let badIndexError: unknown;
  try {
    const game = packReadingOptions.game ?? appData.currentGame;
    const readPackedPayload = async (packedFile: PackedFile): Promise<Buffer> => {
      if (nativeReader) {
        return nativeReader.readPayloadAt(
          packedFile.name,
          packedFile.start_pos,
          packedFile.file_size,
          packedFile.is_compressed ?? false,
        );
      }
      const buffer = Buffer.allocUnsafe(packedFile.file_size);
      const bytesRead = readSyncUntilEof(fileId, buffer, packedFile.start_pos);
      const raw = buffer.subarray(0, bytesRead);
      return packedFile.is_compressed ? Buffer.from(await decompressPackedPayload(raw, packedFile.name)) : raw;
    };
    // console.log(`${modPath} file opened`);
    // if (packReadingOptions.tablesToRead)
    //   console.log(`NUM OF TABLES TO READ:`, packReadingOptions.tablesToRead.length);
    // Append with loops, not push(...array): large packs (audio_base.pack has ~160k files)
    // exceed the engine's argument limit and throw "Maximum call stack size exceeded".
    if (usableCachedVanillaPackIndex) {
      for (const packedFile of usableCachedVanillaPackIndex.packedFiles) pack_files.push(packedFile);
      packHeader = usableCachedVanillaPackIndex.packHeader;
      dependencyPacks.push(...usableCachedVanillaPackIndex.dependencyPacks);
      console.log(`[readPack] vanilla index cache hit: ${nodePath.basename(modPath)}`);
    } else {
      try {
        // Keep the index and subsequent selected payload reads on one Rust-owned handle when the addon is present.
        // The accepted Windows bulk adapter cost is intentional; addon-off still uses the TS parser below.
        nativeReader = await openNativePackReaderAsync(modPath, { game });
        const indexedPack = nativeReader
          ? await readPackIndexMetadataFromReaderNativeAsync(nativeReader)
          : readPackIndex(modPath, { game });
        packHeader = {
          header: indexedPack.header.signature,
          byteMask: indexedPack.header.byteMask,
          refFileCount: indexedPack.header.refFileCount,
          pack_file_index_size: indexedPack.header.dependencyIndexSize,
          pack_file_count: indexedPack.header.fileCount,
          packed_file_index_size: indexedPack.header.fileIndexSize,
          header_buffer: indexedPack.header.headerBuffer,
        };
        dependencyPacks.push(...indexedPack.dependencies);
        for (const entry of indexedPack.entries) pack_files.push(entry);
      } catch (indexError) {
        // If the file was removed after the initial stat, preserve readPack's empty-pack behavior.
        try {
          await fsExtra.stat(modPath);
        } catch (statError) {
          if ((statError as NodeJS.ErrnoException).code === "ENOENT") {
            return {
              name: nodePath.basename(modPath),
              path: modPath,
              packedFiles: pack_files,
              packHeader,
              lastChangedLocal,
              size,
              readTables: packReadingOptions.skipParsingTables ? [] : (packReadingOptions.tablesToRead ?? "all"),
              dependencyPacks,
            } as Pack;
          }
        }
        // A pack whose index does not fit is not an empty pack: raise it (the catch below swallows other failures).
        badIndexError = indexError;
        throw indexError;
      }
      if (!packReadingOptions.skipVanillaIndexCache && shouldUseVanillaPackFilesCacheWriter()) {
        rememberVanillaPackIndex(modPath, size, lastChangedLocal, pack_files, packHeader, dependencyPacks);
      }
    }
    if (!packReadingOptions.skipSorting) pack_files.sort((a, b) => comparePackedFileNames(a.name, b.name));
    // Early return if no additional processing needed
    if (
      !packReadingOptions.readScripts &&
      !packReadingOptions.readLocs &&
      !packReadingOptions.readFlows &&
      (!packReadingOptions.filesToRead || packReadingOptions.filesToRead.length === 0) &&
      packReadingOptions.skipParsingTables
    ) {
      return {
        name: nodePath.basename(modPath),
        path: modPath,
        packedFiles: pack_files,
        packHeader,
        lastChangedLocal,
        size,
        readTables: [],
        dependencyPacks,
      } as Pack;
    }
    const needsPayloadReads =
      !!packReadingOptions.readScripts ||
      !!packReadingOptions.readLocs ||
      !!packReadingOptions.readFlows ||
      !!packReadingOptions.filesToRead?.length ||
      (!packReadingOptions.skipParsingTables && pack_files.some((packedFile) => parseDBTablePath(packedFile.name)));
    if (needsPayloadReads) {
      nativeReader ??= await openNativePackReaderAsync(modPath, { game });
      if (!nativeReader) fileId = fs.openSync(modPath, "r");
    }
    const nativeBindingForRead = nativeReader ? getNativeBinding() : undefined;
    if (packReadingOptions.readScripts) {
      const scriptFiles: PackedFile[] = [];
      const xmlFiles: PackedFile[] = [];
      const xmlExtensions = new Set([".xml", ".variantmeshdefinition", ".wsmodel"]);
      for (const packFile of pack_files) {
        const name = packFile.name;
        const lastDot = name.lastIndexOf(".");
        if (lastDot === -1) continue;
        const ext = name.substring(lastDot);
        if (ext === ".lua") {
          scriptFiles.push(packFile);
        } else if (xmlExtensions.has(ext) || name.endsWith(".xml.material")) {
          xmlFiles.push(packFile);
        }
      }
      // const scriptFiles = pack_files.filter((packFile) => {
      //   return packFile.name.endsWith(".lua");
      // });
      // const xmlFiles = pack_files.filter((packFile) => {
      //   return (
      //     packFile.name.endsWith(".xml") ||
      //     packFile.name.endsWith(".variantmeshdefinition") ||
      //     packFile.name.endsWith(".wsmodel") ||
      //     packFile.name.endsWith(".xml.material")
      //   );
      // });
      for (const scriptFile of scriptFiles) {
        const buffer = await readPackedPayload(scriptFile);
        scriptFile.text = buffer.toString("utf8");
      }
      for (const scriptFile of xmlFiles) {
        const buffer = await readPackedPayload(scriptFile);
        if (buffer.subarray(0, 2).toString("hex") == "fffe") {
          scriptFile.text = buffer.subarray(2).toString("utf16le");
        } else {
          scriptFile.text = buffer.toString("utf8");
        }
      }
    }
    if (packReadingOptions.readLocs) {
      const locPackFiles = pack_files.filter((packFile) => packFile.name.endsWith(".loc"));
      for (const locPackFile of locPackFiles) {
        // console.log("LOC file to read:", locPackFile);
        // const buffer = await file.read(locPackFile.file_size, locPackFile.start_pos);
        const buffer = await readPackedPayload(locPackFile);
        if (nativeBindingForRead) await readLocNative(nativeBindingForRead, locPackFile, buffer, modPath);
        else readLoc(packReadingOptions, locPackFile, buffer, modPath);
      }
    }
    if (packReadingOptions.filesToRead && packReadingOptions.filesToRead.length > 0) {
      for (const fileToRead of packReadingOptions.filesToRead) {
        // console.log("FIND", fileToRead);
        const indexOfFileToRead = bs(pack_files, fileToRead, (a: PackedFile, b: string) =>
          comparePackedFileNames(a.name, b),
        );
        if (indexOfFileToRead >= 0) {
          // console.log("FOUND", fileToRead);
          const packedFileToRead = pack_files[indexOfFileToRead];
          const buffer = await readPackedPayload(packedFileToRead);
          packedFileToRead.buffer = buffer;
        }
      }
    }
    if (packReadingOptions.readFlows) {
      const flowFiles = pack_files.filter((packFile) => isPackedFlowName(packFile.name));
      for (const flowFile of flowFiles) {
        const buffer = await readPackedPayload(flowFile);
        flowFile.buffer = buffer;
      }
    }
    // Early return if skipping tables
    if (packReadingOptions.skipParsingTables) {
      return {
        name: nodePath.basename(modPath),
        path: modPath,
        packedFiles: pack_files,
        packHeader,
        lastChangedLocal,
        size,
        readTables: [],
        dependencyPacks,
      } as Pack;
    }
    const dbPackFiles = pack_files.filter((packFile) => parseDBTablePath(packFile.name) != undefined);
    if (packReadingOptions.tablesToRead) {
      if (dbPackFiles.length < 1) console.log(`NO DB TABLES PRESENT IN PACK:`, modPath);
      else console.log(`readPack: TABLES TO READ:`, packReadingOptions.tablesToRead.join(", "));
    }
    // we've already checked packReadingOptions.skipParsingTables above
    if (dbPackFiles.length < 1) {
      // A full read of a pack with no DB tables has parsed everything there is to parse, so it reports the same
      // readTables as the final return below (compat reuse requires "all").
      return {
        name: nodePath.basename(modPath),
        path: modPath,
        packedFiles: pack_files,
        packHeader,
        lastChangedLocal,
        size,
        readTables: packReadingOptions.tablesToRead ?? "all",
        dependencyPacks,
      } as Pack;
    }
    // Narrow to the requested tables before working out what to read, using the same prefix test
    // readDBPackedFiles applies. Without this the span below covers every db file in the pack, so
    // opening one table in the viewer reads the whole DB region of db.pack - hundreds of megabytes -
    // to parse a few kilobytes of it.
    const tablesToRead = packReadingOptions.tablesToRead;
    const dbPackFilesToRead = tablesToRead
      ? dbPackFiles.filter((dbFile) => tablesToRead.some((tableToRead) => dbFile.name.startsWith(tableToRead)))
      : dbPackFiles;

    const readRuns = groupPackedFilesIntoReadRuns(dbPackFilesToRead);
    const dbReadStartedAt = performance.now();
    let dbBytesRead = 0;

    for (const run of readRuns) {
      if (nativeReader) {
        // Keep index offsets and payload reads on the same retained file handle. Read each selected table via
        // Rust's exact indexed lookup; this also keeps narrow viewer reads bounded to the requested tables.
        for (const packedFile of run.packedFiles) {
          try {
            const payload = await nativeReader.readPayloadAt(
              packedFile.name,
              packedFile.start_pos,
              packedFile.file_size,
              packedFile.is_compressed ?? false,
            );
            if (nativeBindingForRead) {
              await readNativeDbPayload(nativeBindingForRead, packedFile, payload, game);
            } else {
              await readDBPackedFiles(packReadingOptions, [packedFile], payload, packedFile.start_pos, modPath, true);
            }
          } catch (error) {
            markPackedFileParseFailure(packedFile, error);
          }
        }
        dbBytesRead += run.packedFiles.reduce((sum, packedFile) => sum + packedFile.file_size, 0);
        continue;
      }
      const buffer = Buffer.allocUnsafe(run.endPos - run.startPos);
      const bytesRead = readSyncUntilEof(fileId, buffer, run.startPos);
      const readableBuffer = buffer.subarray(0, bytesRead);
      dbBytesRead += readableBuffer.length;
      await readDBPackedFiles(packReadingOptions, run.packedFiles, readableBuffer, run.startPos, modPath);
    }

    if (dbPackFilesToRead.length > 0) {
      // Bytes read is the number worth watching: it is what narrowing to the requested tables
      // changes, and reading the whole DB region of db.pack to parse one table does not otherwise
      // show up anywhere.
      console.log(
        `[readPack] ${nodePath.basename(modPath)}: ${dbPackFilesToRead.length}/${dbPackFiles.length} db files` +
          ` in ${readRuns.length} read(s), ${(dbBytesRead / 1048576).toFixed(1)} MB` +
          ` in ${(performance.now() - dbReadStartedAt).toFixed(0)}ms`,
      );
    }
  } catch (e) {
    if (badIndexError !== undefined) throw badIndexError;
    console.log(e);
  } finally {
    try {
      nativeReader?.close();
      // if (file) await file.close();
      if (fileId >= 0) fs.closeSync(fileId);
    } catch (e) {
      console.log(e);
    }
  }
  // console.log("readPack:", modPath);
  // const mod = toRead.find((iterMod) => modName === iterMod.name);
  // if (mod) {
  //   toRead.splice(toRead.indexOf(mod), 1);
  // }
  // console.log(toRead.map((mod) => mod.name));
  let readTables: string[] | "all" = "all";
  if (packReadingOptions.skipParsingTables) readTables = [];
  if (packReadingOptions.tablesToRead) readTables = packReadingOptions.tablesToRead;
  return {
    name: nodePath.basename(modPath),
    path: modPath,
    packedFiles: pack_files,
    packHeader,
    lastChangedLocal,
    size,
    readTables,
    dependencyPacks,
  } as Pack;
};

/**
 * Visits accepted packed-file payloads without retaining them on a Pack object.
 *
 * The index is parsed once, then each payload is read and released before the next one. This is
 * intentionally separate from `readModsByPath`: that path appends the returned Pack to appData and
 * would pin every file encountered by an all-mods search.
 */
// Helper function to extract the base filename from a packed file path
const getBaseFilename = (filePath: string): string => {
  const parts = filePath.split("\\");
  return parts[parts.length - 1];
};
// Helper function to replace the base filename in a packed file path
const replaceBaseFilename = (filePath: string, newBasename: string): string => {
  const parts = filePath.split("\\");
  parts[parts.length - 1] = newBasename;
  return parts.join("\\");
};
// Helper function to escape special regex characters for literal string matching
const escapeRegExp = (string: string): string => {
  return string.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
};
// Buffer pool for efficient memory reuse during pack operations
class BufferPool {
  private pools = new Map<number, Buffer[]>();
  private readonly MAX_POOL_SIZE = 10; // Maximum buffers per size pool
  getBuffer(size: number): Buffer {
    // Round up to nearest power of 2 for better reuse (with minimum of 1KB)
    const poolSize = Math.max(1024, Math.pow(2, Math.ceil(Math.log2(size))));
    let pool = this.pools.get(poolSize);
    if (!pool) {
      pool = [];
      this.pools.set(poolSize, pool);
    }
    // Try to reuse an existing buffer
    const buffer = pool.pop();
    if (buffer) {
      return buffer; // Return full buffer, caller uses only what they need
    }
    // Create new buffer if none available
    return Buffer.allocUnsafe(poolSize);
  }
  returnBuffer(buffer: Buffer, originalSize: number): void {
    const poolSize = Math.max(1024, Math.pow(2, Math.ceil(Math.log2(originalSize))));
    // Only return if it's the right size for the pool
    if (buffer.length !== poolSize) {
      return; // Different size, don't pool it
    }
    let pool = this.pools.get(poolSize);
    if (!pool) {
      pool = [];
      this.pools.set(poolSize, pool);
    }
    // Return buffer to pool for reuse (but don't let pool grow too large)
    if (pool.length < this.MAX_POOL_SIZE) {
      pool.push(buffer);
    }
    // If pool is full, let buffer get garbage collected
  }
  // Clear all pools (useful for cleanup)
  clear(): void {
    this.pools.clear();
  }
  // Get stats for debugging
  getStats(): {
    totalPools: number;
    totalBuffers: number;
    poolSizes: number[];
  } {
    let totalBuffers = 0;
    const poolSizes: number[] = [];
    for (const [size, pool] of this.pools) {
      totalBuffers += pool.length;
      if (pool.length > 0) {
        poolSizes.push(size);
      }
    }
    return {
      totalPools: this.pools.size,
      totalBuffers,
      poolSizes: poolSizes.sort((a, b) => a - b),
    };
  }
}
export const renamePackedFilesWithOptions = async (
  packPath: string,
  searchPattern: string,
  replaceTarget: string,
  useRegex: boolean,
  isDev?: boolean,
  pathFilter?: string,
): Promise<void> => {
  const backupPath = packPath + ".backup." + Date.now();
  // Create temporary pack path we use to create the new pack
  const tempPath = packPath + ".temp." + Date.now();
  try {
    // Create backup
    await fsExtra.copy(packPath, backupPath);
    console.log(`Created backup at: ${backupPath}`);
    // Read the original pack
    const originalPack = await readPack(packPath, {
      skipParsingTables: true,
      skipSorting: true,
    });
    // Find files that match the pattern and create renamed copies
    const renamedFiles: PackedFile[] = [];
    let hasChanges = false;
    // Create a map from original names to renamed files for quick lookup
    const renameMap = new Map<string, PackedFile>();
    for (const packedFile of originalPack.packedFiles) {
      // Check path filter first (if provided)
      if (pathFilter?.trim()) {
        const filePath = packedFile.name.substring(0, packedFile.name.lastIndexOf("\\"));
        if (!filePath.includes(pathFilter.trim())) {
          continue; // Skip files that don't match path filter
        }
      }
      const baseFilename = getBaseFilename(packedFile.name);
      let newBaseFilename: string | null = null;
      if (useRegex) {
        const regex = new RegExp(searchPattern, "g");
        if (regex.test(baseFilename)) {
          regex.lastIndex = 0; // Reset for replacement
          newBaseFilename = baseFilename.replace(regex, replaceTarget);
        }
      } else {
        // Simple string replacement
        if (baseFilename.includes(searchPattern)) {
          newBaseFilename = baseFilename.replace(new RegExp(escapeRegExp(searchPattern), "g"), replaceTarget);
        }
      }
      if (newBaseFilename && newBaseFilename !== baseFilename) {
        const newFileName = replaceBaseFilename(packedFile.name, newBaseFilename);
        console.log(`Renaming with options: ${packedFile.name} -> ${newFileName}`);
        // Create a copy of the packed file with new name
        // The old hash belongs to the old name and packCore has no hash generator, so a renamed entry carries none.
        const renamedFile: PackedFile = {
          ...packedFile,
          name: newFileName,
          file_name_hash: undefined,
        };
        renameMap.set(packedFile.name, renamedFile);
        renamedFiles.push(renamedFile);
        hasChanges = true;
      }
    }
    if (!hasChanges) {
      if (isDev) {
        console.log("No files matched the rename pattern - but continuing for dev testing");
        // Don't return early in dev mode - allow the process to continue for testing
      } else {
        console.log("No files matched the rename pattern");
        // Remove backup since no changes were made
        await fsExtra.remove(backupPath);
        return;
      }
    }
    // A hashed pack needs a hash for every entry; refuse before anything is written.
    if (hasPackedFileNameHash(originalPack.packHeader.byteMask)) {
      for (const packedFile of originalPack.packedFiles) {
        const hash = renameMap.get(packedFile.name)?.file_name_hash ?? packedFile.file_name_hash;
        if (!Number.isInteger(hash) || hash! < 0 || hash! > 0xffffffff) {
          throw new Error(
            `Cannot rename ${packedFile.name}: this pack stores a filename hash per entry and a hash for the new name cannot be generated`,
          );
        }
      }
    }
    // Create new pack with renamed files (safe - doesn't touch original)
    await createPackWithRenamedFilesWithOptions(originalPack, tempPath, renameMap);
  } catch (error) {
    console.error("Error during pack creation (original file safe):", error);
    // Original file is still intact, just clean up temp file and backup
    try {
      if (await fsExtra.pathExists(tempPath)) {
        await fsExtra.remove(tempPath);
      }
      await fsExtra.remove(backupPath);
    } catch (cleanupError) {
      console.error("Failed to clean up temp files:", cleanupError);
    }
    throw error;
  }
  // Atomically replace original with temporary pack (ONLY dangerous step)
  try {
    await fsExtra.move(tempPath, packPath, { overwrite: true });
    console.log(`Successfully renamed files in pack: ${packPath}`);
    console.log(`Backup available at: ${backupPath}`);
  } catch (moveError) {
    console.error("Error during final file replacement:", moveError);
    // Try to restore from backup since original might be corrupted
    try {
      if (await fsExtra.pathExists(backupPath)) {
        await fsExtra.copy(backupPath, packPath);
        console.log("Restored from backup due to move failure");
      }
    } catch (restoreError) {
      console.error("Failed to restore from backup:", restoreError);
    }
    throw moveError;
  }
};
const createPackWithRenamedFilesWithOptions = async (
  originalPack: Pack,
  tempPath: string,
  renameMap: Map<string, PackedFile>,
): Promise<void> => {
  let outFile: BinaryFile | undefined;
  let sourceFileId = -1;
  try {
    // Create the final list of packed files
    const finalPackedFiles: PackedFile[] = [];
    // Add all files, using renamed versions where applicable
    for (const originalFile of originalPack.packedFiles) {
      const renamedFile = renameMap.get(originalFile.name);
      if (renamedFile) {
        finalPackedFiles.push(renamedFile);
      } else {
        finalPackedFiles.push(originalFile);
      }
    }
    // Write the new pack file
    outFile = new BinaryFile(tempPath, "w", true);
    sourceFileId = fs.openSync(originalPack.path, "r");
    await outFile.open();
    // Write header
    await writePackHeader(outFile, originalPack.packHeader, finalPackedFiles, originalPack.dependencyPacks || []);
    // Pre-build file lookup map for O(1) instead of O(N) lookups
    const originalFileMap = new Map<string, PackedFile>();
    for (const pf of originalPack.packedFiles) {
      originalFileMap.set(pf.name, pf);
    }
    // Build reverse lookup for renamed files
    const renamedToOriginalMap = new Map<string, string>();
    for (const [originalName, renamedFile] of renameMap.entries()) {
      renamedToOriginalMap.set(renamedFile.name, originalName);
    }
    // Sort files by original pack position for sequential disk reads (much faster I/O)
    finalPackedFiles.sort((a, b) => {
      // eslint-disable-next-line @typescript-eslint/no-non-null-assertion
      const origA = originalFileMap.get(a.name) || originalFileMap.get(renamedToOriginalMap.get(a.name)!);
      // eslint-disable-next-line @typescript-eslint/no-non-null-assertion
      const origB = originalFileMap.get(b.name) || originalFileMap.get(renamedToOriginalMap.get(b.name)!);
      return (origA?.start_pos || 0) - (origB?.start_pos || 0);
    });
    // Create buffer pool for efficient memory reuse
    const bufferPool = new BufferPool();
    // Optimized batching for files mostly <1MB
    const SMALL_FILE_BATCH_SIZE = 2 * 1024 * 1024; // 2MB batches for small files
    const LARGE_FILE_THRESHOLD = 1024 * 1024; // 1MB threshold
    let currentBatchSize = 0;
    let batchBuffers: {
      buffer: Buffer;
      actualSize: number;
      poolBuffer: Buffer;
    }[] = [];
    const flushBatch = async () => {
      if (batchBuffers.length > 0) {
        // Create array of buffer slices for concatenation
        const bufferSlices = batchBuffers.map((item) => item.buffer.subarray(0, item.actualSize));
        const combinedBuffer = Buffer.concat(bufferSlices);
        // eslint-disable-next-line @typescript-eslint/no-non-null-assertion
        await outFile!.write(combinedBuffer);
        // Return all buffers to pool
        for (const item of batchBuffers) {
          bufferPool.returnBuffer(item.poolBuffer, item.actualSize);
        }
        batchBuffers = [];
        currentBatchSize = 0;
      }
    };
    try {
      for (const file of finalPackedFiles) {
        // Fast O(1) lookup instead of O(N) find operations
        let originalFile = originalFileMap.get(file.name);
        if (!originalFile) {
          const originalName = renamedToOriginalMap.get(file.name);
          if (originalName) {
            originalFile = originalFileMap.get(originalName);
          }
        }
        // Get buffer from pool (reuses existing if available)
        const poolBuffer = bufferPool.getBuffer(file.file_size);
        const data = poolBuffer.subarray(0, file.file_size);
        if (originalFile) {
          fs.readSync(sourceFileId, data, 0, file.file_size, originalFile.start_pos);
        } else {
          console.warn(`Could not find original data for file: ${file.name}`);
          data.fill(0);
        }
        // Handle large files differently - write immediately to avoid memory buildup
        if (file.file_size >= LARGE_FILE_THRESHOLD) {
          // Flush any pending small files first
          await flushBatch();
          // Write large file directly
          await outFile.write(data);
          // Return buffer to pool immediately
          bufferPool.returnBuffer(poolBuffer, file.file_size);
        } else {
          // Batch small files together
          batchBuffers.push({
            buffer: data,
            actualSize: file.file_size,
            poolBuffer: poolBuffer,
          });
          currentBatchSize += file.file_size;
          // Flush batch when it reaches optimal size
          if (currentBatchSize >= SMALL_FILE_BATCH_SIZE) {
            await flushBatch();
          }
        }
      }
      // Flush remaining batch
      await flushBatch();
    } finally {
      // Clean up buffer pool
      bufferPool.clear();
    }
  } finally {
    if (outFile) await outFile.close();
    if (sourceFileId >= 0) fs.closeSync(sourceFileId);
  }
};
const writePackHeader = async (
  outFile: BinaryFile,
  originalHeader: PackHeader,
  packedFiles: PackedFile[],
  dependencyPacks: string[],
): Promise<void> => {
  // Write base header
  await outFile.write(originalHeader.header);
  await outFile.writeInt32(originalHeader.byteMask);
  await outFile.writeInt32(originalHeader.refFileCount);
  // Calculate pack index size
  const pack_file_index_size = dependencyPacks.reduce((acc, dep) => acc + Buffer.byteLength(dep, "utf8") + 1, 0);
  await outFile.writeInt32(pack_file_index_size);
  await outFile.writeInt32(packedFiles.length);
  // Calculate packed file index size
  const hasCompressionByte = headerHasCompressionByte(originalHeader.header.toString("ascii"));
  const hasFileNameHash = hasPackedFileNameHash(originalHeader.byteMask);
  const packed_file_index_size = packedFiles.reduce(
    (acc, file) =>
      acc + 4 + (hasFileNameHash ? 4 : 0) + (hasCompressionByte ? 1 : 0) + Buffer.byteLength(file.name, "utf8") + 1,
    0,
  );
  await outFile.writeInt32(packed_file_index_size);
  await outFile.writeInt32(0x7fffffff); // header_buffer
  // Write dependency packs
  for (const dep of dependencyPacks) {
    await outFile.writeString(dep);
    await outFile.writeUInt8(0);
  }
  // Write file index
  // Pre-calculate total size for file index to write in one batch
  let totalIndexSize = 0;
  for (const file of packedFiles) {
    totalIndexSize += 4; // file_size (int32)
    if (hasFileNameHash) totalIndexSize += 4; // filename hash (uint32)
    if (hasCompressionByte) totalIndexSize += 1; // is_compressed (int8)
    totalIndexSize += Buffer.byteLength(file.name + "\0", "utf8"); // filename + null terminator
  }
  // Create buffer for entire file index and write all at once
  const indexBuffer = Buffer.allocUnsafe(totalIndexSize);
  let offset = 0;
  for (const file of packedFiles) {
    // Write file_size
    indexBuffer.writeInt32LE(file.file_size, offset);
    offset += 4;
    if (hasFileNameHash) {
      if (file.file_name_hash === undefined) throw new Error(`Packed file ${file.name} has no filename hash`);
      indexBuffer.writeUInt32LE(file.file_name_hash, offset);
      offset += 4;
    }
    // Write is_compressed flag (PFH5 only)
    if (hasCompressionByte) {
      indexBuffer.writeInt8(file.is_compressed ? 1 : 0, offset);
      offset += 1;
    }
    // Write filename with null terminator
    const filenameBytes = Buffer.from(file.name + "\0", "utf8");
    filenameBytes.copy(indexBuffer, offset);
    offset += filenameBytes.length;
  }
  // Single write operation for entire file index
  await outFile.write(indexBuffer);
};
export const readDataFromPacks = async (mods: Mod[]) => {
  // console.log("READ PACKS STARTED");
  // mods = mods.filter((mod) => mod.name === "!!pj_test1.pack" || mod.name === "!!pj_test1_dupe.pack");
  // mods = mods.filter((mod) => mod.name === "!!pj_test1.pack");
  // mods = mods.filter((mod) => mod.name === "cthdwf.pack");
  // mods = mods.filter((mod) => mod.name != "data.pack");
  // mods = mods.filter((mod) => mod.name === "merged-11-10-2022-15-22.pack");
  toRead = [...mods];
  try {
    const packFieldsPromises = mods.map((mod) => {
      return readPack(mod.path);
    });
    console.time("readPacks");
    const packFieldsSettled = await Promise.allSettled(packFieldsPromises);
    const newPacksData = (
      packFieldsSettled.filter((pfs) => pfs.status === "fulfilled") as PromiseFulfilledResult<Pack>[]
    )
      .map((r) => r.value)
      .filter((packData) => packData);
    console.timeEnd("readPacks"); //26.580s
    console.log("READ PACKS DONE");
    return newPacksData;
  } catch (e) {
    console.log(e);
  }
  // console.log("num conflicts: " + num_conf);
  // console.log("num packs: " + packsData.length);
};
