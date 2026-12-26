// Tauri entry: the shim must come first, then the unchanged renderer entry.
import "../tauriShim";
import "../../rendererViewer";

import { getCurrentWebview } from "@tauri-apps/api/webview";

void getCurrentWebview()
  .onDragDropEvent(({ payload }) => {
    window.dispatchEvent(new CustomEvent("whmm-viewer-file-drag", { detail: payload }));
  })
  .catch((error: unknown) => console.error("Could not register viewer file drops:", error));
