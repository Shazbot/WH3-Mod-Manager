import { useCallback, useState } from "react";
import { useLocalizations } from "../../localizationContext";

/** Opening the log files, with the outcome kept while another category is showing. */
export const useDiagnosticPaths = () => {
  const [logPathStatus, setLogPathStatus] = useState<{ message: string; isError: boolean }>();
  const localized = useLocalizations();

  const openDiagnosticPath = useCallback(
    async (target: DiagnosticPathTarget, copyPath: boolean) => {
      const result = await window.api?.openDiagnosticPath(target, copyPath);
      if (!result) {
        setLogPathStatus({ message: "Log tools are unavailable.", isError: true });
        return;
      }
      if (!result.success) {
        setLogPathStatus({ message: result.error || "Could not open the requested path.", isError: true });
        return;
      }
      setLogPathStatus(
        copyPath
          ? {
              message: (localized.logPathCopied || "Path copied to clipboard: {{path}}").replace(
                "{{path}}",
                result.path || "",
              ),
              isError: false,
            }
          : undefined,
      );
    },
    [localized.logPathCopied],
  );

  return { logPathStatus, openDiagnosticPath };
};
