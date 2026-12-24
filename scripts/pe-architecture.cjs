"use strict";

/** Fails packaging when a Windows program or library is not built for the expected machine. */
const fs = require("node:fs");

function fail(message) {
  throw new Error(`[PE check] ${message}`);
}

function assertPeArchitecture(filePath, expectedMachine, label) {
  const bytes = fs.readFileSync(filePath);
  if (bytes.length < 0x40 || bytes.toString("ascii", 0, 2) !== "MZ") {
    fail(`${label} is not a valid Windows PE file: ${filePath}`);
  }
  const peOffset = bytes.readUInt32LE(0x3c);
  if (peOffset + 6 > bytes.length || bytes.toString("ascii", peOffset, peOffset + 4) !== "PE\0\0") {
    fail(`${label} is not a valid Windows PE file: ${filePath}`);
  }
  const machine = bytes.readUInt16LE(peOffset + 4);
  if (machine !== expectedMachine) {
    fail(
      `${label} has PE machine 0x${machine.toString(16)}, which does not match the requested architecture (expected 0x${expectedMachine.toString(16)}): ${filePath}`,
    );
  }
}

module.exports = { assertPeArchitecture };
