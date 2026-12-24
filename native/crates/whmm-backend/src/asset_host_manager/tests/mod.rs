// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Tests of the asset-host manager: the ordinal gate, the lifecycle against a scripted fake host, and the shared
//! scenario table (`test/fixtures/wh3AssetHostIpcScenarios.json`).
mod app_tests;
mod clock;
mod fake;
mod gate_tests;
mod lifecycle_tests;
mod scenarios;
