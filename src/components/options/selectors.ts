import { createSelector } from "@reduxjs/toolkit";

export const selectEnabledMods = createSelector(
  (state: { app: AppState }) => state.app.currentPreset.mods,
  (mods: Mod[]) => mods.filter((iterMod) => iterMod.isEnabled),
);
