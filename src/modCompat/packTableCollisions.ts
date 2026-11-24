import { getDBVersion } from "../packFileSerializer";
import { Pack, PackTableCollision } from "../packFileTypes";
import { parseLiveDBTablePath } from "../utility/packFileHelpers";
import appData from "../appData";

export function findPackTableCollisionsBetweenPacks(
  pack: Pack,
  packTwo: Pack,
  packTableCollisions: PackTableCollision[],
) {
  for (const packFile of pack.packedFiles) {
    if (!packFile.schemaFields) continue;
    if (packFile.name.endsWith(".rpfm_reserved")) continue;

    // Only the live db folder: a spare copy elsewhere in a pack is not loaded by the game, so it
    // cannot collide with anything and must not be reported as a conflict.
    const dbName1 = parseLiveDBTablePath(packFile.name)?.dbName;
    if (dbName1 == null) continue;

    for (const packTwoFile of packTwo.packedFiles) {
      if (!packTwoFile.schemaFields) continue;
      if (packTwoFile.name.endsWith(".rpfm_reserved")) continue;

      const dbName2 = parseLiveDBTablePath(packTwoFile.name)?.dbName;
      if (dbName2 == null) continue;

      try {
        if (dbName1 === dbName2) {
          // console.log("MATCHED", dbName1, dbName2);
          const firstVer = getDBVersion(packFile);
          const secondVer = getDBVersion(packTwoFile);
          // console.log("ver", firstVer, secondVer);
          if (firstVer == null || secondVer == null) continue;

          // console.log("length:");
          // console.log(firstVer.fields.filter((field) => field.is_key).length);
          // console.log(secondVer.fields.filter((field) => field.is_key).length);

          if (firstVer.fields.filter((field) => field.is_key).length > 1) continue;
          if (secondVer.fields.filter((field) => field.is_key).length > 1) continue;
          const firstVerKeyField = firstVer.fields.filter((field) => field.is_key)[0];

          // console.log("key field", firstVerKeyField);

          const v1Keys = packFile.schemaFields.filter((field) => field.isKey);
          // console.log(packFile);
          // console.log(packTwoFile);
          // console.log(v1Keys);
          if (v1Keys.length < 1) continue;
          const v2Keys = packTwoFile.schemaFields.filter((field) => field.isKey);
          // console.log(v2Keys);
          if (v2Keys.length < 1) continue;

          for (let ii = 0; ii < v1Keys.length; ii++) {
            const v1Fields = v1Keys[ii].fields;
            const v1 =
              (v1Fields[1] && v1Fields[1].val != null && v1Fields[1].val.toString()) || v1Fields[0]?.val?.toString();
            for (let jj = 0; jj < v2Keys.length; jj++) {
              const v2Fields = v2Keys[jj].fields;
              const v2 =
                (v2Fields[1] && v2Fields[1].val != null && v2Fields[1].val.toString()) ||
                (v2Fields[0]?.val?.toString() ?? "");

              if (v1 === v2) {
                if (
                  !packTableCollisions.some(
                    (collision) =>
                      collision.firstPackName == pack.name &&
                      collision.secondPackName == packTwo.name &&
                      collision.fileName == packFile.name &&
                      collision.secondFileName == packTwoFile.name &&
                      collision.key == firstVerKeyField.name &&
                      collision.value == v1,
                  )
                ) {
                  packTableCollisions.push({
                    firstPackName: pack.name,
                    secondPackName: packTwo.name,
                    fileName: packFile.name,
                    secondFileName: packTwoFile.name,
                    // key: packFile.schemaFields.find((field) => field.isKey).name,
                    key: firstVerKeyField.name,
                    value: v1,
                  });
                }

                if (
                  !packTableCollisions.some(
                    (collision) =>
                      collision.firstPackName == packTwo.name &&
                      collision.secondPackName == pack.name &&
                      collision.fileName == packTwoFile.name &&
                      collision.secondFileName == packFile.name &&
                      collision.key == firstVerKeyField.name &&
                      collision.value == v1,
                  )
                ) {
                  packTableCollisions.push({
                    secondPackName: pack.name,
                    firstPackName: packTwo.name,
                    secondFileName: packFile.name,
                    fileName: packTwoFile.name,
                    // key: packFile.schemaFields.find((field) => field.isKey).name,
                    key: firstVerKeyField.name,
                    value: v1,
                  });
                }
                // console.log("FOUND CONFLICT");
                // console.log(pack.name, packTwo.name, packFile.name, packTwoFile.name, v1);
              }
            }
          }
        }
      } catch (e) {
        console.log(e);
      }
    }
  }
}

export function removeFromPackTableCollisions(packTableCollisions: PackTableCollision[], removedPackName: string) {
  return packTableCollisions.filter((collision) => {
    return collision.firstPackName != removedPackName && collision.secondPackName != removedPackName;
  });
}

export function appendPackTableCollisions(packsData: Pack[], packTableCollisions: PackTableCollision[], newPack: Pack) {
  console.time("appendPackTableCollisions");
  for (let i = 0; i < packsData.length; i++) {
    const pack = packsData[i];
    if (pack === newPack) continue;
    if (pack.name === newPack.name) continue;
    if (appData.allVanillaPackNames.has(pack.name) || appData.allVanillaPackNames.has(newPack.name)) continue;

    findPackTableCollisionsBetweenPacks(pack, newPack, packTableCollisions);
  }
  console.timeEnd("appendPackTableCollisions");

  return packTableCollisions;
}
