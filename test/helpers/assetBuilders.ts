// Binary asset builders shared by the RMV2 and DDS tests and the headless parity corpus.

type FixtureOptions = {
  version?: 6 | 7 | 8;
  format?: number;
  materialType?: number;
  textures?: Array<[number, string]>;
  alpha?: number[];
  invalidIndex?: boolean;
  nonFiniteUv?: boolean;
  nonFiniteNormal?: boolean;
  unsupportedMaterial?: number;
};

const halfBits = (value: number): number => {
  if (value === 0) return 0;
  if (value === 1) return 0x3c00;
  if (value === 2) return 0x4000;
  if (value === 3) return 0x4200;
  return 0x3800;
};

export const makeWeightedFixture = (options: FixtureOptions = {}): Buffer => {
  const version = options.version ?? 6;
  const format = options.format ?? 3;
  const materialType = options.materialType ?? 65;
  const textures = options.textures ?? [
    [0, "diffuse.dds"],
    [11, "spec.dds"],
    [12, "gloss.dds"],
    [777, "unknown.dds"],
  ];
  const alpha = options.alpha ?? [0, 1];
  const strings: Array<[number, string]> = [
    [800, "first"],
    [800, "second"],
  ];
  const floats: Array<[number, number]> = [
    [0, 1.5],
    [901, -2.25],
  ];
  const ints: Array<[number, number]> = [...alpha.map((value) => [0, value] as [number, number]), [901, 9]];
  const vec4s: Array<[number, [number, number, number, number]]> = [[77, [1, 2, 3, 4]]];
  const stringBytes = strings.reduce((size, [, value]) => size + 6 + Buffer.byteLength(value), 0);
  const materialSize =
    860 + textures.length * 260 + stringBytes + floats.length * 8 + ints.length * 8 + vec4s.length * 20;
  const stride =
    format === 0
      ? 32
      : format === 1
        ? 24
        : format === 3
          ? version === 8
            ? 32
            : 28
          : format === 4
            ? version === 8
              ? 36
              : 32
            : format === 5
              ? 16
              : format === 6
                ? 36
                : format === 13
                  ? 48
                  : 32;
  const vertexOffset = 80 + materialSize;
  const indexOffset = vertexOffset + stride;
  const paddingSize = 3;
  const sectionSize = indexOffset + 6 + paddingSize;
  const lodHeaderSize = version === 6 ? 20 : 28;
  const meshOffset = 140 + lodHeaderSize;
  const bytes = Buffer.alloc(meshOffset + sectionSize);

  bytes.write("RMV2", 0, "ascii");
  bytes.writeUInt32LE(version, 4);
  bytes.writeUInt32LE(1, 8);
  bytes.write("test_skeleton", 12, "utf8");
  bytes.writeUInt32LE(1, 140);
  bytes.writeUInt32LE(stride, 144);
  bytes.writeUInt32LE(6, 148);
  bytes.writeUInt32LE(meshOffset, 152);
  bytes.writeFloatLE(25, 156);
  if (version !== 6) {
    bytes.writeUInt32LE(2, 160);
    bytes.writeUInt8(3, 164);
    bytes[165] = 0xaa;
    bytes[166] = 0xbb;
    bytes[167] = 0xcc;
  }

  const common = meshOffset;
  const material = common + 80;
  bytes.writeUInt16LE(materialType, common);
  bytes.writeUInt16LE(5, common + 2);
  bytes.writeUInt32LE(sectionSize, common + 4);
  bytes.writeUInt32LE(vertexOffset, common + 8);
  bytes.writeUInt32LE(1, common + 12);
  bytes.writeUInt32LE(indexOffset, common + 16);
  bytes.writeUInt32LE(3, common + 20);
  for (let i = 0; i < 6; i++) bytes.writeFloatLE(i < 3 ? -1 : 1, common + 24 + i * 4);

  bytes.writeUInt16LE(format, material);
  bytes.write("fixture_part", material + 2, "ascii");
  if (options.unsupportedMaterial !== undefined) bytes.writeUInt32LE(options.unsupportedMaterial, material + 712);
  else {
    bytes.writeUInt32LE(0, material + 712);
    bytes.writeUInt32LE(textures.length, material + 716);
    bytes.writeUInt32LE(strings.length, material + 720);
    bytes.writeUInt32LE(floats.length, material + 724);
    bytes.writeUInt32LE(ints.length, material + 728);
    bytes.writeUInt32LE(vec4s.length, material + 732);
  }
  let cursor = material + 860;
  for (const [type, texturePath] of textures) {
    bytes.writeInt32LE(type, cursor);
    bytes.write(texturePath, cursor + 4, "utf8");
    cursor += 260;
  }
  for (const [id, value] of strings) {
    const encoded = Buffer.from(value, "utf8");
    bytes.writeInt32LE(id, cursor);
    bytes.writeInt16LE(encoded.length, cursor + 4);
    encoded.copy(bytes, cursor + 6);
    cursor += 6 + encoded.length;
  }
  for (const [id, value] of floats) {
    bytes.writeInt32LE(id, cursor);
    bytes.writeFloatLE(value, cursor + 4);
    cursor += 8;
  }
  for (const [id, value] of ints) {
    bytes.writeInt32LE(id, cursor);
    bytes.writeInt32LE(value, cursor + 4);
    cursor += 8;
  }
  for (const [id, value] of vec4s) {
    bytes.writeInt32LE(id, cursor);
    value.forEach((component, index) => bytes.writeFloatLE(component, cursor + 4 + index * 4));
    cursor += 20;
  }

  const vertex = common + vertexOffset;
  if (format === 0 || format === 3 || format === 4) {
    for (let i = 0; i < 4; i++) bytes.writeUInt16LE(halfBits(i === 1 ? 1 : 0), vertex + i * 2);
    if (format === 0) {
      for (let i = 0; i < 4; i++) bytes.writeUInt16LE(halfBits(i === 0 ? 2 : 0), vertex + 8 + i * 2);
      for (let i = 0; i < 2; i++) bytes.writeUInt16LE(halfBits(i === 1 ? 3 : 0), vertex + 12 + i * 2);
    } else {
      const uvOffset = format === 4 ? 20 : 16;
      bytes.writeUInt16LE(halfBits(2), vertex + uvOffset);
      bytes.writeUInt16LE(options.nonFiniteUv ? 0x7c00 : halfBits(3), vertex + uvOffset + 2);
    }
  } else if (format === 1) {
    for (let i = 0; i < 6; i++)
      bytes.writeFloatLE(options.nonFiniteNormal && i === 3 ? Number.NaN : i < 3 ? i : 0, vertex + i * 4);
  } else if (format === 5) {
    for (let i = 0; i < 4; i++) bytes.writeFloatLE(i, vertex + i * 4);
  } else if (format === 6 || format === 13) {
    for (let i = 0; i < 8; i++)
      bytes.writeFloatLE(options.nonFiniteNormal && i === 4 ? Number.NaN : i < 4 ? i : 0, vertex + i * 4);
    bytes.writeUInt16LE(halfBits(2), vertex + 32);
    bytes.writeUInt16LE(halfBits(3), vertex + 34);
  }
  const indices = common + indexOffset;
  bytes.writeUInt16LE(0, indices);
  bytes.writeUInt16LE(0, indices + 2);
  bytes.writeUInt16LE(options.invalidIndex ? 1 : 0, indices + 4);
  bytes.fill(0xe7, indices + 6);
  return bytes;
};

type PartOptions = {
  name?: string;
  materialType?: number;
  textures?: Array<[number, string]>;
  alpha?: number | null;
  alphaDuplicates?: number[];
  positionShift?: number;
  uvShift?: number;
  indexValues?: [number, number, number];
};
type ModelOptions = { lods: PartOptions[][]; physicalOrder?: number[]; trailing?: Buffer };

const half = (value: number): number =>
  value === 0 ? 0 : value === 1 ? 0x3c00 : value === 2 ? 0x4000 : value === 3 ? 0x4200 : 0x3800;

export const buildModel = ({
  lods,
  physicalOrder,
  trailing = Buffer.from([0xe1, 0xe2, 0xe3]),
}: ModelOptions): Buffer => {
  const lodHeaderSize = 28;
  const headerEnd = 140 + lodHeaderSize * lods.length;
  const headers = Buffer.alloc(headerEnd);
  headers.write("RMV2", 0, "ascii");
  headers.writeUInt32LE(8, 4);
  headers.writeUInt32LE(lods.length, 8);
  headers.write("rigid_ops_skeleton", 12, "utf8");
  const sectionsByLod = lods.map((parts) =>
    parts.map((options) => {
      const textures = options.textures ?? [
        [0, "textures\\diffuse.dds"],
        [11, "textures\\spec.dds"],
        [12, "textures\\gloss.dds"],
      ];
      const attachments = Buffer.alloc(84, 0x2a);
      const stringBytes = Buffer.alloc(11);
      stringBytes.writeInt32LE(800, 0);
      stringBytes.writeInt16LE(5, 4);
      stringBytes.write("keep!", 6, "utf8");
      const floatBytes = Buffer.alloc(8);
      floatBytes.writeInt32LE(88, 0);
      floatBytes.writeFloatLE(1.5, 4);
      const alphaValues = options.alphaDuplicates ?? (options.alpha === null ? [] : [options.alpha ?? 0]);
      const intBytes = Buffer.alloc(alphaValues.length * 8);
      alphaValues.forEach((value, index) => {
        intBytes.writeInt32LE(0, index * 8);
        intBytes.writeInt32LE(value, index * 8 + 4);
      });
      const vecBytes = Buffer.alloc(20);
      vecBytes.writeInt32LE(99, 0);
      [1, 2, 3, 4].forEach((value, index) => vecBytes.writeFloatLE(value, 4 + index * 4));
      const materialSize =
        860 +
        attachments.length +
        textures.length * 260 +
        stringBytes.length +
        floatBytes.length +
        intBytes.length +
        vecBytes.length;
      const vertexBytes = Buffer.alloc(3 * 32, 0x11);
      for (let vertex = 0; vertex < 3; vertex++) {
        const base = vertex * 32;
        vertexBytes.writeUInt16LE(half(vertex), base);
        vertexBytes.writeUInt16LE(half(options.positionShift ?? 0), base + 2);
        vertexBytes.writeUInt16LE(half(0), base + 4);
        vertexBytes.writeUInt16LE(half(1), base + 6);
        vertexBytes.writeUInt16LE(half(vertex + (options.uvShift ?? 0)), base + 8);
        vertexBytes.writeUInt16LE(half(1), base + 10);
        vertexBytes.writeUInt16LE(half(2), base + 12);
        vertexBytes.writeUInt16LE(half(3), base + 14);
      }
      const indexValues = options.indexValues ?? [0, 1, 2];
      const indexBytes = Buffer.alloc(6);
      indexValues.forEach((value, index) => indexBytes.writeUInt16LE(value, index * 2));
      const padding = Buffer.alloc(5, 0xbc);
      const vertexOffset = 80 + materialSize;
      const indexOffset = vertexOffset + vertexBytes.length;
      const sectionSize = indexOffset + indexBytes.length + padding.length;
      const section = Buffer.alloc(sectionSize);
      section.writeUInt16LE(options.materialType ?? 65, 0);
      section.writeUInt16LE(7, 2);
      section.writeUInt32LE(sectionSize, 4);
      section.writeUInt32LE(vertexOffset, 8);
      section.writeUInt32LE(3, 12);
      section.writeUInt32LE(indexOffset, 16);
      section.writeUInt32LE(3, 20);
      for (let component = 0; component < 6; component++)
        section.writeFloatLE(component < 3 ? -1 : 1, 24 + component * 4);
      const material = Buffer.alloc(materialSize);
      material.writeUInt16LE(0, 0);
      material.write(options.name ?? "body", 2, "utf8");
      material.writeUInt32LE(1, 712);
      material.writeUInt32LE(textures.length, 716);
      material.writeUInt32LE(1, 720);
      material.writeUInt32LE(1, 724);
      material.writeUInt32LE(alphaValues.length, 728);
      material.writeUInt32LE(1, 732);
      let cursor = 860;
      attachments.copy(material, cursor);
      cursor += attachments.length;
      for (const [type, texturePath] of textures) {
        material.writeInt32LE(type, cursor);
        material.write(texturePath, cursor + 4, "utf8");
        cursor += 260;
      }
      stringBytes.copy(material, cursor);
      cursor += stringBytes.length;
      floatBytes.copy(material, cursor);
      cursor += floatBytes.length;
      intBytes.copy(material, cursor);
      cursor += intBytes.length;
      vecBytes.copy(material, cursor);
      material.copy(section, 80);
      vertexBytes.copy(section, vertexOffset);
      indexBytes.copy(section, indexOffset);
      padding.copy(section, indexOffset + indexBytes.length);
      return { section, vertexBytes, indexBytes };
    }),
  );
  const order = physicalOrder ?? lods.map((_, index) => index);
  const body: Buffer[] = [Buffer.alloc(2, 0x91)];
  let position = headerEnd + 2;
  for (let lodIndex = 0; lodIndex < lods.length; lodIndex++) {
    const lodOffset = 140 + lodIndex * lodHeaderSize;
    const parts = sectionsByLod[lodIndex];
    headers.writeUInt32LE(parts.length, lodOffset);
    headers.writeUInt32LE(
      parts.reduce((sum, part) => sum + part.vertexBytes.length, 0),
      lodOffset + 4,
    );
    headers.writeUInt32LE(
      parts.reduce((sum, part) => sum + part.indexBytes.length, 0),
      lodOffset + 8,
    );
    headers.writeFloatLE(10 * (lodIndex + 1), lodOffset + 16);
    headers.writeUInt32LE(lodIndex, lodOffset + 20);
    headers.writeUInt8(lodIndex, lodOffset + 24);
  }
  order
    .filter((lodIndex) => sectionsByLod[lodIndex].length > 0)
    .forEach((lodIndex, orderIndex, nonemptyOrder) => {
      const lodOffset = 140 + lodIndex * lodHeaderSize;
      headers.writeUInt32LE(position, lodOffset + 12);
      for (const part of sectionsByLod[lodIndex]) {
        body.push(part.section);
        position += part.section.length;
      }
      if (orderIndex + 1 < nonemptyOrder.length) {
        body.push(Buffer.alloc(3, 0xa7));
        position += 3;
      }
    });
  body.push(trailing);
  return Buffer.concat([headers, ...body]);
};

export const buildDds = (width = 8, height = 4, mipCount = 4, dxgi?: number, surfaces = 1) => {
  const header = Buffer.alloc(dxgi === undefined ? 128 : 148);
  header.write("DDS ");
  header.writeUInt32LE(124, 4);
  header.writeUInt32LE(0x21007, 8);
  header.writeUInt32LE(height, 12);
  header.writeUInt32LE(width, 16);
  header.writeUInt32LE(mipCount, 28);
  header.writeUInt32LE(32, 76);
  header.writeUInt32LE(4, 80);
  header.write(dxgi === undefined ? "DXT1" : "DX10", 84);
  if (dxgi !== undefined) {
    header.writeUInt32LE(dxgi, 128);
    header.writeUInt32LE(3, 132);
    header.writeUInt32LE(surfaces, 140);
  }
  const chunks = [header];
  for (let surface = 0; surface < surfaces; surface++) {
    for (let level = 0; level < mipCount; level++) {
      const bytes =
        Math.max(1, Math.ceil(Math.max(1, Math.floor(width / 2 ** level)) / 4)) *
        Math.max(1, Math.ceil(Math.max(1, Math.floor(height / 2 ** level)) / 4)) *
        8;
      const chunk = Buffer.alloc(bytes);
      for (let index = 0; index < bytes; index += 8)
        chunk.writeUInt16LE([0xf800, 0x07e0, 0x001f, 0xffff][(level + surface) % 4], index);
      chunks.push(chunk);
    }
  }
  return Buffer.concat(chunks);
};
