import { useMemo } from "react";
import type { TableFeature, TableFeatureContext } from "./types";
import { useBulkEdit } from "./useBulkEdit";
import { useFindReferences } from "./useFindReferences";
import { useReferencePicker } from "./useReferencePicker";
import { useRowTools } from "./useRowTools";
import { useTableCheck } from "./useTableCheck";
import { useVanillaComparison } from "./useVanillaComparison";

/** Runs every feature. The order is the order of their menu items, toolbar controls and key handling. */
export const useTableFeatures = (context: TableFeatureContext | undefined): TableFeature[] => {
  const references = useFindReferences(context);
  const rowTools = useRowTools(context);
  const bulkEdit = useBulkEdit(context);
  const picker = useReferencePicker(context);
  const comparison = useVanillaComparison(context);
  const check = useTableCheck(context);
  // The grid refreshes every cell when this array changes.
  return useMemo(
    () => [references, rowTools, bulkEdit, picker, comparison, check],
    [references, rowTools, bulkEdit, picker, comparison, check],
  );
};
