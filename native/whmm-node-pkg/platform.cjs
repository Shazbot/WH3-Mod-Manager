"use strict";
// Single source of truth for the addon file name: whmm_node.<platform>-<arch>-<abi>.node.
// src/native/loader.ts is bundled and repeats this rule inline; keep both in sync.
const ABI = { win32: "msvc", linux: "gnu" };
const LIB = { win32: "whmm_node.dll", linux: "libwhmm_node.so" };

/** Addon file name for a platform/arch, or undefined when that platform is not built. */
function nativeFileName(platform = process.platform, arch = process.arch) {
  const abi = ABI[platform];
  return abi ? `whmm_node.${platform}-${arch}-${abi}.node` : undefined;
}

/** File name of the cargo cdylib output for a platform. */
function cargoLibName(platform = process.platform) {
  return LIB[platform];
}

module.exports = { nativeFileName, cargoLibName };
