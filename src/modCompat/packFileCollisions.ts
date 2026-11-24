import appData from "../appData";
import { PackFileCollision, Pack } from "../packFileTypes";

export function removeFromPackFileCollisions(packFileCollisions: PackFileCollision[], removedPackName: string) {
  return packFileCollisions.filter((collision) => {
    return collision.firstPackName != removedPackName && collision.secondPackName != removedPackName;
  });
}

export function appendPackFileCollisions(packsData: Pack[], packFileCollisions: PackFileCollision[], newPack: Pack) {
  for (let i = 0; i < packsData.length; i++) {
    const pack = packsData[i];
    if (pack === newPack) continue;
    if (pack.name === newPack.name) continue;
    if (appData.allVanillaPackNames.has(pack.name) || appData.allVanillaPackNames.has(newPack.name)) continue;

    findPackFileCollisionsBetweenPacks(pack, newPack, packFileCollisions);
  }

  return packFileCollisions;
}

export function findPackFileCollisionsBetweenPacks(pack: Pack, packTwo: Pack, conflicts: PackFileCollision[]) {
  for (const packFile of pack.packedFiles) {
    if (packFile.name.endsWith(".rpfm_reserved")) continue;
    for (const packTwoFile of packTwo.packedFiles) {
      if (packTwoFile.name.endsWith(".rpfm_reserved")) continue;
      if (packFile.name === packTwoFile.name) {
        conflicts.push({
          firstPackName: pack.name,
          secondPackName: packTwo.name,
          fileName: packFile.name,
        });

        conflicts.push({
          secondPackName: pack.name,
          firstPackName: packTwo.name,
          fileName: packFile.name,
        });
        // console.log("FOUND CONFLICT");
        // console.log(pack.name, packTwo.name, packFile.name);
      }
    }
  }
}
