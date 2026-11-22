"use strict";
// Loader for the whmm-node addon. Only win32 binaries are built for now.
const path = require("node:path");

if (process.platform !== "win32") {
  throw new Error(`whmm-node: unsupported platform ${process.platform}-${process.arch} (only win32 is built)`);
}
const file = `whmm_node.${process.platform}-${process.arch}-msvc.node`;
const full = path.join(__dirname, file);
try {
  module.exports = require(full);
} catch (error) {
  throw new Error(`whmm-node: could not load ${full}. Run "yarn build:native". ${error && error.message}`);
}
