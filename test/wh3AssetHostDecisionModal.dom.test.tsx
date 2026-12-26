import React from "react";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import Wh3AssetHostDecisionModal from "../src/components/Wh3AssetHostDecisionModal";
import LocalizationContext from "../src/localizationContext";
import enTranslation from "../locales/en/translation.json";
import type { Wh3AssetHostDecisionRequest } from "../src/wh3AssetHostDecision";

const originalApi = window.api;

const decisionRequest: Wh3AssetHostDecisionRequest = {
  protocolVersion: 1,
  requestId: "decision-1",
  command: "decisionRequest",
  decisionType: "missingSkeleton",
  skeletonName: "missing_skeleton",
  message: "A skeleton is not present.",
};

afterEach(() => {
  window.api = originalApi;
});

const renderModal = () => {
  let listener: ((event: Electron.IpcRendererEvent, request: Wh3AssetHostDecisionRequest) => void) | undefined;
  let cancelledListener: ((event: Electron.IpcRendererEvent, value: { requestId: string }) => void) | undefined;
  const respond = vi.fn().mockResolvedValue({ success: true });
  window.api = {
    onWh3AssetHostDecisionRequest: (nextListener) => {
      listener = nextListener;
      return () => {
        listener = undefined;
      };
    },
    onWh3AssetHostDecisionCancelled: (nextListener) => {
      cancelledListener = nextListener;
      return () => {
        cancelledListener = undefined;
      };
    },
    respondWh3AssetHostDecision: respond,
  } as unknown as NonNullable<Window["api"]>;

  render(
    <LocalizationContext.Provider value={enTranslation}>
      <Wh3AssetHostDecisionModal />
    </LocalizationContext.Provider>,
  );

  return {
    listener: (request = decisionRequest) => act(() => listener?.({} as Electron.IpcRendererEvent, request)),
    cancelled: (requestId: string) => act(() => cancelledListener?.({} as Electron.IpcRendererEvent, { requestId })),
    respond,
  };
};

describe("Wh3AssetHostDecisionModal", () => {
  it("shows the host request and sends the continue action", async () => {
    const user = userEvent.setup();
    const { listener, respond } = renderModal();

    listener();
    expect(screen.getByRole("dialog")).toHaveTextContent("missing_skeleton");

    await user.click(screen.getByTestId("wh3-asset-host-continue-skeleton"));

    expect(respond).toHaveBeenCalledWith("decision-1", "continueWithoutSkeleton");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("cancels when the modal is dismissed", async () => {
    const user = userEvent.setup();
    const { listener, respond } = renderModal();

    listener();
    await user.click(screen.getByRole("button", { name: "Close" }));

    expect(respond).toHaveBeenCalledWith("decision-1", "cancelExport");
  });

  it("closes only when the matching decision was cancelled by the host", () => {
    const { listener, cancelled, respond } = renderModal();
    listener();
    cancelled("another-decision");
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    cancelled("decision-1");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(respond).not.toHaveBeenCalled();
  });

  it("does not let an older response completion replace a newer decision", async () => {
    const user = userEvent.setup();
    const { listener, cancelled, respond } = renderModal();
    let resolveResponse!: (result: { success: boolean }) => void;
    respond.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveResponse = resolve;
      }),
    );

    listener();
    await user.click(screen.getByTestId("wh3-asset-host-continue-skeleton"));
    cancelled("decision-1");
    listener({ ...decisionRequest, requestId: "decision-2", skeletonName: "new_skeleton" });
    await act(async () => {
      resolveResponse({ success: true });
    });

    expect(screen.getByRole("dialog")).toHaveTextContent("new_skeleton");
    cancelled("decision-2");
  });
});
