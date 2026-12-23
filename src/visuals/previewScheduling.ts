import * as THREE from "three";

/** Lets input, scrolling and painting run between two pieces of preview loading work. */
export const createTimeSlicer = (sliceMs = 12) => {
  let sliceStartedAt = performance.now();
  return async () => {
    if (performance.now() - sliceStartedAt < sliceMs) return;
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    sliceStartedAt = performance.now();
  };
};

/** A content key of a geometry: equal keys mean the preview can draw both from one copy. */
export const hashGeometry = (geometry: THREE.BufferGeometry) => {
  let first = 0x811c9dc5;
  let second = 0x9e3779b9;
  let totalBytes = 0;
  const mix = (value: number, index: number) => {
    first = Math.imul(first ^ value, 0x01000193);
    second = Math.imul(second ^ (value + index), 0x85ebca6b);
    second = (second << 13) | (second >>> 19);
  };
  // Four bytes a step: a unit's vertex data is many megabytes, and a byte at a time held the UI for 300 ms.
  const hashArray = (array: { buffer: ArrayBufferLike; byteOffset: number; byteLength: number }) => {
    const wordCount = array.byteOffset % 4 === 0 ? array.byteLength >>> 2 : 0;
    const words = new Uint32Array(array.buffer, wordCount ? array.byteOffset : 0, wordCount);
    for (let index = 0; index < wordCount; index += 1) mix(words[index], index);
    const tail = new Uint8Array(array.buffer, array.byteOffset + wordCount * 4, array.byteLength - wordCount * 4);
    for (let index = 0; index < tail.length; index += 1) mix(tail[index], index);
    totalBytes += array.byteLength;
  };

  const attributeMetadata: string[] = [];
  for (const [name, attribute] of Object.entries(geometry.attributes).sort(([firstName], [secondName]) =>
    firstName.localeCompare(secondName),
  )) {
    attributeMetadata.push(`${name}:${attribute.itemSize}:${attribute.count}:${attribute.normalized ? 1 : 0}`);
    const array = attribute instanceof THREE.InterleavedBufferAttribute ? attribute.data.array : attribute.array;
    hashArray(array);
  }
  if (geometry.index) {
    attributeMetadata.push(`index:${geometry.index.itemSize}:${geometry.index.count}`);
    hashArray(geometry.index.array);
  }

  return `${totalBytes}:${first >>> 0}:${second >>> 0}:${attributeMetadata.join("|")}`;
};
