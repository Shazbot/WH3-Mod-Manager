import { useMemo, useState } from "react";
import ReferenceKeyEditor, { type ReferenceKeyEditorParams } from "./ReferenceKeyEditor";
import { createReferenceKeyStore } from "./referenceKeys";
import type { TableFeature, TableFeatureContext } from "./types";

const runTool: ReferenceKeyEditorParams["runTool"] = async (tool, packPath, args) => {
  const api = window.api;
  if (!api) throw new Error("The backend is not available");
  return api.runDbTableTool(tool, packPath, args);
};

/** Suggests the keys a reference cell may hold. */
export const useReferencePicker = (context: TableFeatureContext | undefined): TableFeature => {
  const [store] = useState(() => createReferenceKeyStore());
  const packPath = context?.packPath;
  const schema = context?.schema;
  const packFile = context?.packFile;
  const columns = context?.prepared.columns;
  const localized = context?.localized;
  const canEdit = !!context?.canEdit;

  return useMemo((): TableFeature => {
    if (!canEdit || !packPath || !schema || !columns || !localized) return { id: "referencePicker" };
    return {
      id: "referencePicker",
      getCellEditor: (col) => {
        const [table, column] = schema.fields[col]?.is_reference ?? [];
        if (!table || !column || columns[col]?.type !== "text") return undefined;
        const params: ReferenceKeyEditorParams = {
          store,
          request: { packPath, table, column, revision: packFile },
          runTool,
          localized,
        };
        return { component: ReferenceKeyEditor, params };
      },
    };
  }, [canEdit, columns, localized, packFile, packPath, schema, store]);
};
