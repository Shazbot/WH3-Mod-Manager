"use strict";
// Loader for the whmm-node addon (win32 and linux builds).
const path = require("node:path");
const { nativeFileName } = require("./platform.cjs");

const file = nativeFileName();
if (!file) {
  throw new Error(
    `whmm-node: unsupported platform ${process.platform}-${process.arch} (only win32 and linux are built)`,
  );
}
const full = path.join(__dirname, file);
try {
  module.exports = require(full);
} catch (error) {
  throw new Error(`whmm-node: could not load ${full}. Run "yarn build:native". ${error && error.message}`);
}
