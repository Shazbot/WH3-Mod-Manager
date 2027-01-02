// Regenerates the battle animation slot list of the Unit Viewer from the game executable. Run it after a game patch:
//   node scripts/extract-anim-slot-names.cjs "<...>/Total War WARHAMMER III/Warhammer3.exe" [output]
// The names are a table of 32-byte records { u64 name pointer, u64, u64 length, u64 } whose index is the slot number.
const fs = require("fs");
const path = require("path");

const STRIDE = 32;
const KNOWN_NAME = "STAND_IDLE_10";
const EXPECTED = { STAND: 1, STAND_IDLE_1: 32, FLY_STAND: 87 };

const [exePath, outputPath = path.join(__dirname, "../native/crates/whmm-features/src/visuals/anim_slots.txt")] =
  process.argv.slice(2);
if (!exePath) {
  console.error("Usage: node scripts/extract-anim-slot-names.cjs <Warhammer3.exe> [output]");
  process.exit(1);
}

const exe = fs.readFileSync(exePath);
const pe = exe.readUInt32LE(0x3c);
const sectionCount = exe.readUInt16LE(pe + 6);
const optionalHeaderSize = exe.readUInt16LE(pe + 20);
const imageBase = exe.readBigUInt64LE(pe + 48);
const sections = Array.from({ length: sectionCount }, (_, index) => {
  const header = pe + 24 + optionalHeaderSize + 40 * index;
  return {
    address: exe.readUInt32LE(header + 12),
    size: exe.readUInt32LE(header + 16),
    offset: exe.readUInt32LE(header + 20),
  };
});

const toAddress = (offset) => {
  const section = sections.find((s) => offset >= s.offset && offset < s.offset + s.size);
  return section && imageBase + BigInt(section.address + offset - section.offset);
};

const toOffset = (address) => {
  const relative = address - imageBase;
  const section = sections.find((s) => relative >= BigInt(s.address) && relative < BigInt(s.address + s.size));
  return section && section.offset + Number(relative) - section.address;
};

/** The printable C string a record points at, or undefined. */
const nameAt = (record) => {
  if (record < 0 || record + 8 > exe.length) return undefined;
  const start = toOffset(exe.readBigUInt64LE(record));
  if (start === undefined) return undefined;
  const end = exe.indexOf(0, start);
  if (end <= start || end - start > 120) return undefined;
  const text = exe.toString("latin1", start, end);
  return /^[\x20-\x7e]+$/.test(text) ? text : undefined;
};

const findTable = () => {
  const needle = Buffer.from(`\0${KNOWN_NAME}\0`, "latin1");
  for (let found = exe.indexOf(needle); found >= 0; found = exe.indexOf(needle, found + 1)) {
    const address = toAddress(found + 1);
    if (address === undefined) continue;
    const pointer = Buffer.alloc(8);
    pointer.writeBigUInt64LE(address);
    for (let record = exe.indexOf(pointer); record >= 0; record = exe.indexOf(pointer, record + 1)) {
      let first = record;
      while (nameAt(first - STRIDE)) first -= STRIDE;
      const names = [];
      for (let at = first; nameAt(at); at += STRIDE) names.push(nameAt(at));
      if (names.length > 1000) return names;
    }
  }
  return undefined;
};

const names = findTable();
if (!names) {
  console.error("The slot name table was not found.");
  process.exit(1);
}
for (const [name, slot] of Object.entries(EXPECTED)) {
  if (names[slot] !== name) console.warn(`Check the result: ${name} is no longer slot ${slot}.`);
}
fs.writeFileSync(outputPath, `${names.join("\n")}\n`);
console.log(`${names.length} slot names written to ${outputPath}`);
