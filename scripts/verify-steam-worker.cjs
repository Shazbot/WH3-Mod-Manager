const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const isLinux = process.platform === "linux";
const executable = path.resolve(
  process.argv[2] ?? path.join(root, "native/whmm-steam-pkg", isLinux ? "whmm-steam" : "whmm-steam.exe"),
);
const sdkDll = process.argv[3] ? path.resolve(process.argv[3]) : undefined;
const vendoredDll = path.join(
  root,
  isLinux ? "steamworks/dist/linux64/libsteam_api.so" : "steamworks/dist/win64/steam_api64.dll",
);

const fail = (message) => {
  console.error(`verify-steam-worker: ${message}`);
  process.exit(1);
};

const readCString = (buffer, offset) => {
  const end = buffer.indexOf(0, offset);
  if (end < 0) throw new Error(`unterminated string at 0x${offset.toString(16)}`);
  return buffer.toString("ascii", offset, end);
};

const parsePe = (file) => {
  const buffer = fs.readFileSync(file);
  if (buffer.toString("ascii", 0, 2) !== "MZ") throw new Error(`${file} is not a PE file`);
  const peOffset = buffer.readUInt32LE(0x3c);
  if (buffer.toString("ascii", peOffset, peOffset + 4) !== "PE\0\0") throw new Error(`${file} has no PE signature`);

  const sectionCount = buffer.readUInt16LE(peOffset + 6);
  const optionalSize = buffer.readUInt16LE(peOffset + 20);
  const optionalOffset = peOffset + 24;
  const magic = buffer.readUInt16LE(optionalOffset);
  const directoryOffset = magic === 0x20b ? optionalOffset + 112 : magic === 0x10b ? optionalOffset + 96 : -1;
  if (directoryOffset < 0) throw new Error(`${file} has unsupported optional-header magic 0x${magic.toString(16)}`);

  const sectionsOffset = optionalOffset + optionalSize;
  const sections = Array.from({ length: sectionCount }, (_, index) => {
    const offset = sectionsOffset + index * 40;
    return {
      virtualSize: buffer.readUInt32LE(offset + 8),
      virtualAddress: buffer.readUInt32LE(offset + 12),
      rawSize: buffer.readUInt32LE(offset + 16),
      rawOffset: buffer.readUInt32LE(offset + 20),
    };
  });
  const rvaToOffset = (rva) => {
    const section = sections.find(
      ({ virtualAddress, virtualSize, rawSize }) =>
        rva >= virtualAddress && rva < virtualAddress + Math.max(virtualSize, rawSize),
    );
    if (!section) throw new Error(`${file}: RVA 0x${rva.toString(16)} is outside all sections`);
    const offset = section.rawOffset + (rva - section.virtualAddress);
    if (offset >= buffer.length) throw new Error(`${file}: RVA 0x${rva.toString(16)} exceeds the file size`);
    return offset;
  };
  const directory = (index) => {
    const offset = directoryOffset + index * 8;
    return { rva: buffer.readUInt32LE(offset), size: buffer.readUInt32LE(offset + 4) };
  };

  const imports = new Map();
  const importDirectory = directory(1);
  if (importDirectory.rva !== 0) {
    let descriptor = rvaToOffset(importDirectory.rva);
    while (
      buffer.readUInt32LE(descriptor) !== 0 ||
      buffer.readUInt32LE(descriptor + 12) !== 0 ||
      buffer.readUInt32LE(descriptor + 16) !== 0
    ) {
      const name = readCString(buffer, rvaToOffset(buffer.readUInt32LE(descriptor + 12))).toLowerCase();
      const thunkRva = buffer.readUInt32LE(descriptor) || buffer.readUInt32LE(descriptor + 16);
      const thunkOffset = rvaToOffset(thunkRva);
      const names = [];
      const width = magic === 0x20b ? 8 : 4;
      for (let index = 0; ; index += 1) {
        const value =
          width === 8
            ? buffer.readBigUInt64LE(thunkOffset + index * width)
            : BigInt(buffer.readUInt32LE(thunkOffset + index * width));
        if (value === 0n) break;
        const ordinalMask = width === 8 ? 0x8000000000000000n : 0x80000000n;
        if ((value & ordinalMask) !== 0n) continue;
        const nameRva = Number(value);
        if (!Number.isSafeInteger(nameRva) || nameRva > 0xffffffff) throw new Error(`${file}: invalid import name RVA`);
        names.push(readCString(buffer, rvaToOffset(nameRva) + 2));
      }
      imports.set(name, names);
      descriptor += 20;
    }
  }

  const exports = new Set();
  const exportDirectory = directory(0);
  if (exportDirectory.rva !== 0) {
    const offset = rvaToOffset(exportDirectory.rva);
    const nameCount = buffer.readUInt32LE(offset + 24);
    const namesRva = buffer.readUInt32LE(offset + 32);
    const namesOffset = rvaToOffset(namesRva);
    for (let index = 0; index < nameCount; index += 1) {
      exports.add(readCString(buffer, rvaToOffset(buffer.readUInt32LE(namesOffset + index * 4))));
    }
  }
  return { imports, exports, buffer };
};

/** ELF64 little-endian: undefined and defined dynamic symbols, DT_NEEDED and the run path. */
const parseElf = (file) => {
  const buffer = fs.readFileSync(file);
  if (buffer.readUInt32BE(0) !== 0x7f454c46) throw new Error(`${file} is not an ELF file`);
  if (buffer[4] !== 2 || buffer[5] !== 1) throw new Error(`${file} is not a little-endian ELF64 file`);
  const sectionOffset = Number(buffer.readBigUInt64LE(0x28));
  const sectionSize = buffer.readUInt16LE(0x3a);
  const sectionCount = buffer.readUInt16LE(0x3c);
  const sections = Array.from({ length: sectionCount }, (_, index) => {
    const offset = sectionOffset + index * sectionSize;
    return {
      type: buffer.readUInt32LE(offset + 4),
      offset: Number(buffer.readBigUInt64LE(offset + 24)),
      size: Number(buffer.readBigUInt64LE(offset + 32)),
      link: buffer.readUInt32LE(offset + 40),
      entrySize: Number(buffer.readBigUInt64LE(offset + 56)),
    };
  });
  const undefinedSymbols = new Set();
  const definedSymbols = new Set();
  const needed = [];
  const runPaths = [];
  for (const section of sections) {
    if (section.type !== 11 && section.type !== 6) continue; // SHT_DYNSYM, SHT_DYNAMIC
    const strings = sections[section.link];
    if (!strings) throw new Error(`${file}: section links to a missing string table`);
    const string = (offset) => readCString(buffer, strings.offset + offset);
    if (section.type === 11) {
      for (let offset = section.offset; offset < section.offset + section.size; offset += section.entrySize || 24) {
        const name = string(buffer.readUInt32LE(offset));
        const bind = buffer[offset + 4] >> 4;
        const sectionIndex = buffer.readUInt16LE(offset + 6);
        if (!name || (bind !== 1 && bind !== 2)) continue; // STB_GLOBAL, STB_WEAK
        (sectionIndex === 0 ? undefinedSymbols : definedSymbols).add(name.split("@")[0]);
      }
    } else {
      for (let offset = section.offset; offset < section.offset + section.size; offset += section.entrySize || 16) {
        const tag = Number(buffer.readBigUInt64LE(offset));
        const value = Number(buffer.readBigUInt64LE(offset + 8));
        if (tag === 0) break;
        if (tag === 1) needed.push(string(value)); // DT_NEEDED
        if (tag === 15 || tag === 29) runPaths.push(...string(value).split(":")); // DT_RPATH, DT_RUNPATH
      }
    }
  }
  return { undefinedSymbols, definedSymbols, needed, runPaths };
};

const verifyLinux = () => {
  const exe = parseElf(executable);
  const library = parseElf(vendoredDll);
  if (!exe.needed.includes("libsteam_api.so")) fail(`${path.basename(executable)} does not need libsteam_api.so`);
  if (!exe.runPaths.includes("$ORIGIN"))
    fail(`${path.basename(executable)} has no $ORIGIN run path (found: ${exe.runPaths.join(":") || "none"})`);
  const required = [...exe.undefinedSymbols].filter(
    (name) => name.startsWith("Steam") || library.definedSymbols.has(name),
  );
  if (required.length === 0) fail(`${path.basename(executable)} imports no Steam API symbols`);
  const missing = required.filter((name) => !library.definedSymbols.has(name));
  if (missing.length > 0) fail(`vendored libsteam_api.so is missing imported symbols: ${missing.join(", ")}`);
  console.log(`verify-steam-worker: ${required.length} libsteam_api.so symbols are exported by the vendored library.`);
};

const sha256 = (file) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");

try {
  if (!fs.existsSync(executable)) fail(`missing executable ${executable}`);
  if (!fs.existsSync(vendoredDll)) fail(`missing vendored DLL ${vendoredDll}`);
  if (isLinux) verifyLinux();
  else verifyWindows();
  console.log(`verify-steam-worker: sidecar sha256 ${sha256(executable)}`);
  console.log(`verify-steam-worker: vendored library sha256 ${sha256(vendoredDll)}`);
  if (sdkDll && fs.existsSync(sdkDll)) {
    console.log(`verify-steam-worker: pinned SDK library sha256 ${sha256(sdkDll)}`);
    if (sha256(sdkDll) === sha256(vendoredDll))
      console.log("verify-steam-worker: SDK and vendored library hashes match.");
    else
      console.log(
        "verify-steam-worker: SDK and vendored library hashes differ; import compatibility was checked by symbol name.",
      );
  }
} catch (error) {
  fail(error instanceof Error ? error.message : String(error));
}

function verifyWindows() {
  const exe = parsePe(executable);
  const dll = parsePe(vendoredDll);
  const required = exe.imports.get("steam_api64.dll");
  if (!required || required.length === 0) fail(`${path.basename(executable)} does not import steam_api64.dll`);

  const missing = required.filter((name) => !dll.exports.has(name));
  if (missing.length > 0) fail(`vendored DLL is missing imported exports: ${missing.join(", ")}`);

  console.log(`verify-steam-worker: ${required.length} steam_api64.dll imports are exported by the vendored DLL.`);
}
