import React, { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { Provider } from "react-redux";
import { ErrorBoundary } from "react-error-boundary";

import store from "./store";
import TopBar from "./components/TopBar";
import { Toasts } from "./components/Toasts";
import LocalizationContext, { useLocalizations } from "./localizationContext";
import { rendererStaticText } from "./rendererLocalization";
import { useAppSelector } from "./hooks";
import TechTreesTab from "./components/techTrees/TechTreesTab";

function ErrorFallback({ error }: { error: Error }) {
  const localized = useLocalizations();
  return (
    <div role="alert" className="text-red-600">
      <p>{localized.errorSomethingWentWrong}</p>
      <pre>{error.message}</pre>
      <p>{localized.errorScreenshotInstructions}</p>
    </div>
  );
}

const AppTechTrees = React.memo(() => {
  const currentLanguage = useAppSelector((state) => state.app.currentLanguage);
  const localization = React.useMemo(() => rendererStaticText(currentLanguage), [currentLanguage]);

  return (
    <LocalizationContext.Provider value={localization}>
      <ErrorBoundary FallbackComponent={ErrorFallback}>
        <TopBar />
        <div className="m-auto px-8 pb-4 pt-11">
          <TechTreesTab />
        </div>
        <Toasts />
      </ErrorBoundary>
    </LocalizationContext.Provider>
  );
});

export function renderTechTreesWindow() {
  const root = createRoot(document.getElementById("root") as HTMLElement);
  root.render(
    <StrictMode>
      <Provider store={store}>
        <AppTechTrees />
      </Provider>
    </StrictMode>,
  );
}
