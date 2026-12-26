/**
 * A game's config slot with nothing in it. The app config itself (read, migrated, merged and written) is Rust
 * (`native/crates/whmm-platform/src/config.rs`); this is only the value the `appData` mirror starts from and tests
 * build on, the same one as `empty_game_config` there (the config goldens pin Rust's).
 */
export const emptyGameConfig = (): GameConfig => ({
  currentPreset: { name: "", mods: [], version: 2 },
  presets: [],
  modUserData: {},
  loadOrderRules: [],
  disabledModLoadOrderRules: [],
  loadOrderRuleDisabledPacks: [],
});

/** The version `config.json` is stored at (`CONFIG_VERSION` in Rust's `whmm-platform/src/config.rs`, which migrates older files). */
export const CONFIG_VERSION = 3;
