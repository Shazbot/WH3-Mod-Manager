import { configureFlowbite } from "./flowbite/runtime";
import "./index.css";
import "ag-grid-community/styles/ag-grid.css";
import "ag-grid-community/styles/ag-theme-material.css";

import store from "./store";
import { renderViewerWindow } from "./appViewer";
import { setupRendererLogging } from "./rendererCommon";
import {
  requestOpenPackTab,
  setCurrentGameNaive,
  setCurrentLanguage,
  setIsFeaturesForModdersEnabled,
  setModdersPrefix,
  setPacksData,
  setRecentPackPaths,
  setStartArgs,
  setViewerTableOptions,
  setDeletedPackFilePaths,
  setUnsavedPacksData,
  applySavedPackData,
  markViewerPackStale,
  setViewerPackLoadError,
} from "./appSlice";
import { DBFieldName, DBFileName, DBVersion, PackedFile } from "./packFileTypes";
import { dataFromBackend } from "./components/viewer/packDataStore";
import { createViewerTableOptionsSync } from "./utility/viewerTableOptions";

configureFlowbite();
setupRendererLogging();

const stripUnsavedFileBuffers = (unsavedFileData: PackedFile[]): PackedFile[] =>
  unsavedFileData.map(({ buffer, ...unsavedFile }) => unsavedFile);

window.api?.setStartArgs((event, startArgs) => {
  store.dispatch(setStartArgs(startArgs));
});

window.api?.setCurrentLanguage((event, language: string) => {
  store.dispatch(setCurrentLanguage(language));
});

window.api?.setIsFeaturesForModdersEnabled((event, isFeaturesForModdersEnabled) => {
  store.dispatch(setIsFeaturesForModdersEnabled(isFeaturesForModdersEnabled));
});

window.api?.setModdersPrefix((event, moddersPrefix) => {
  store.dispatch(setModdersPrefix(moddersPrefix));
});

const viewerTableOptionsSync = createViewerTableOptionsSync((options) => window.api?.setViewerTableOptions(options));

window.api?.onViewerTableOptions((event, viewerTableOptions: ViewerTableOptions) => {
  viewerTableOptionsSync.receive(viewerTableOptions);
  store.dispatch(setViewerTableOptions(viewerTableOptions));
});

store.subscribe(() => viewerTableOptionsSync.sync(store.getState().app));

window.api?.setCurrentGameNaive((event, game) => {
  store.dispatch(setCurrentGameNaive(game));
});

window.api?.setRecentPackPaths((event, packPaths) => {
  store.dispatch(setRecentPackPaths(packPaths));
});

window.api?.openModInViewer((event, modPath: string) => {
  store.dispatch(requestOpenPackTab(modPath));
});

window.api?.viewerPackChangedOnDisk((event, packPath: string) => {
  store.dispatch(markViewerPackStale(packPath));
});

window.api?.viewerPackLoadFailed((event, failure: { packPath: string; error?: string }) => {
  store.dispatch(setViewerPackLoadError(failure));
});

window.api?.setPacksData((event, packsData: PackViewData[]) => {
  if (!packsData || packsData.length == 0) return;
  store.dispatch(setPacksData(packsData));
});

window.api?.applySavedPackData((event, payload: ApplySavedPackDataPayload) => {
  store.dispatch(
    applySavedPackData({
      ...payload,
      savedFileData: stripUnsavedFileBuffers(payload.savedFileData),
    }),
  );
});

window.api?.setUnsavedPacksData((event, packPath: string, unsavedFileData: PackedFile[]) => {
  store.dispatch(
    setUnsavedPacksData({
      packPath,
      unsavedFileData: stripUnsavedFileBuffers(unsavedFileData),
    } as SetUnsavedPacksDataPayload),
  );
});

window.api?.setDeletedPackFilePaths((event, packPath: string, deletedFilePaths: string[]) => {
  store.dispatch(
    setDeletedPackFilePaths({
      packPath,
      deletedFilePaths,
    }),
  );
});

window.api?.setDBNameToDBVersions(
  (
    event,
    DBNameToDBVersions: Record<string, DBVersion[]>,
    DBFieldsThatReference: Record<DBFileName, Record<DBFieldName, string[]>>,
    referencedColums: Record<string, string[]>,
  ) => {
    dataFromBackend.DBNameToDBVersions = DBNameToDBVersions;
    dataFromBackend.DBFieldsThatReference = DBFieldsThatReference;
    dataFromBackend.DBFieldsReferencedBy = {} as Record<DBFileName, Record<DBFieldName, string[][]>>;
    dataFromBackend.referencedColums = referencedColums;

    for (const [tableName, dbFieldToReference] of Object.entries(DBFieldsThatReference)) {
      for (const [dbFieldName, references] of Object.entries(dbFieldToReference)) {
        const [referencedTableName, referencedFieldName] = references;
        dataFromBackend.DBFieldsReferencedBy[referencedTableName] =
          dataFromBackend.DBFieldsReferencedBy[referencedTableName] || {};

        if (!dataFromBackend.DBFieldsReferencedBy[referencedTableName][referencedFieldName])
          dataFromBackend.DBFieldsReferencedBy[referencedTableName][referencedFieldName] = [];

        if (
          !dataFromBackend.DBFieldsReferencedBy[referencedTableName][referencedFieldName].some(
            (reference) => reference[0] == tableName && reference[1] == dbFieldName,
          )
        ) {
          dataFromBackend.DBFieldsReferencedBy[referencedTableName][referencedFieldName].push([tableName, dbFieldName]);
        }
      }
    }
  },
);

window.api?.viewerIsReady();

renderViewerWindow();
