import React from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { Provider } from "react-redux";
import { configureStore } from "@reduxjs/toolkit";
import { describe, beforeEach, afterEach, expect, it, vi } from "vitest";

import initialState from "../src/initialAppState";
import appReducer, { setSkillsData } from "../src/appSlice";
import SkillsViewer from "../src/components/skillsViewer/SkillsViewer";

vi.mock("re-resizable", () => ({
  Resizable: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));

vi.mock("../src/components/skillsViewer/SkillsTreeView", () => ({
  default: ({
    tableFilter,
    onSelect,
    onHover,
    onDoubleClick,
    isSelectionCleared,
  }: {
    tableFilter: string;
    onSelect?: (subtype: string, subtypeIndex: number) => void;
    onHover?: (subtype: string, subtypeIndex: number) => void;
    onDoubleClick?: (subtype: string, subtypeIndex: number, firstClickSelected: boolean) => void;
    isSelectionCleared?: boolean;
  }) => (
    <div>
      <div data-testid="tree-filter">{tableFilter}</div>
      <div data-testid="tree-selection-cleared">{String(!!isSelectionCleared)}</div>
      <button onClick={() => onSelect?.("beta", 0)}>select-beta</button>
      <button onClick={() => onHover?.("beta", 0)}>hover-beta</button>
      <button onClick={() => onSelect?.("delta", 0)}>select-delta</button>
      <button onClick={() => onDoubleClick?.("gamma", 0, false)}>open-gamma</button>
      <button onClick={() => onDoubleClick?.("beta", 0, true)}>open-beta</button>
    </div>
  ),
}));

vi.mock("../src/components/skillsViewer/SkillsView", async () => {
  const React = await import("react");

  const MockSkillsView = React.memo(
    React.forwardRef(
      (
        {
          skillsData,
        }: {
          skillsData: SkillsData;
          initialSnapshot?: unknown;
        },
        ref: React.ForwardedRef<{ getSnapshot: () => object }>,
      ) => {
        React.useImperativeHandle(ref, () => ({
          getSnapshot: () => ({
            nodes: [],
            edges: [],
            isEditMode: false,
            isRequirementsMode: false,
            isSkillLocksMode: false,
            editGroups: {},
            nextGroupId: 1,
            factionFilter: "all",
            isShowingHiddentSkills: true,
            isShowingHiddenModifiersInsideSkills: true,
            isCheckingSkillRequirements: true,
            savedEditEdges: [],
            savedLocksEdges: [],
            allLockEdges: [],
            lockEdgeLevels: {},
            localNodeToSkillLocks: null,
          }),
        }));

        return (
          <div data-testid="skills-view">{`view-${skillsData.currentSubtype}-${skillsData.currentSubtypeIndex}`}</div>
        );
      },
    ),
  );

  return {
    __esModule: true,
    default: MockSkillsView,
  };
});

const createSkillsData = (subtype: string, subtypeIndex = 0, requestId?: string): SkillsData =>
  ({
    requestId,
    currentSubtype: subtype,
    currentSubtypeIndex: subtypeIndex,
    currentSkills: [],
    subtypeToNumSets: {
      alpha: 1,
      beta: 1,
      delta: 1,
      gamma: 1,
    },
    subtypesToSet: {
      alpha: ["alpha"],
      beta: ["beta"],
      delta: ["delta"],
      gamma: ["gamma"],
    },
    nodeLinks: {},
    nodeRequirements: {},
    icons: {},
    subtypes: ["alpha", "beta", "delta", "gamma"],
    subtypesToLocalizedNames: {},
    nodeToSkillLocks: {},
    abilityTooltipsByKey: {},
    effectToUnitAbilityEnables: {},
    taggedImages: {},
    effectAttributes: {},
    skillLockTexts: {},
  }) as SkillsData;

const renderViewer = (skillsData = createSkillsData("alpha")) => {
  const store = configureStore({
    reducer: {
      app: appReducer,
    },
    preloadedState: {
      app: {
        ...initialState,
        skillsData,
      },
    },
  });

  render(
    <Provider store={store}>
      <SkillsViewer />
    </Provider>,
  );

  return store;
};

describe("SkillsViewer", () => {
  let getSkillsForSubtypeMock: ReturnType<typeof vi.fn>;
  let prefetchSkillsForSubtypeMock: ReturnType<typeof vi.fn>;
  let setSkillsSelectionMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    vi.useFakeTimers();
    getSkillsForSubtypeMock = vi.fn();
    prefetchSkillsForSubtypeMock = vi.fn((subtype: string, subtypeIndex: number) =>
      Promise.resolve(createSkillsData(subtype, subtypeIndex)),
    );
    setSkillsSelectionMock = vi.fn();
    window.api = {
      ...window.api,
      getSkillsForSubtype: getSkillsForSubtypeMock,
      prefetchSkillsForSubtype: prefetchSkillsForSubtypeMock,
      setSkillsSelection: setSkillsSelectionMock,
    } as NonNullable<Window["api"]>;
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("clears the filter input and applied tree filter together", () => {
    renderViewer();

    const input = screen.getByPlaceholderText("Filter");
    fireEvent.change(input, { target: { value: "abc" } });

    expect(input).toHaveValue("abc");
    expect(screen.getByTestId("tree-filter")).toHaveTextContent("");

    act(() => {
      vi.advanceTimersByTime(150);
    });

    expect(screen.getByTestId("tree-filter")).toHaveTextContent("abc");

    const clearButton = input.parentElement?.querySelector("button");
    expect(clearButton).not.toBeNull();
    fireEvent.click(clearButton!);

    expect(input).toHaveValue("");
    expect(screen.getByTestId("tree-filter")).toHaveTextContent("");
  });

  it("hides repeated key prefixes by default and allows the list to show them", () => {
    const store = renderViewer();

    fireEvent.click(screen.getByRole("button", { name: "Options" }));
    const prefixCheckbox = screen.getByRole("checkbox", { name: "Hide Repeated Key Prefixes" });
    expect(prefixCheckbox).toBeChecked();

    fireEvent.click(prefixCheckbox);

    expect(prefixCheckbox).not.toBeChecked();
    expect(store.getState().app.hideRepeatedKeyPrefixes).toBe(false);
  });

  it("ignores stale async updates when a new tab request is still pending", () => {
    const store = renderViewer();

    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-alpha-0");

    fireEvent.click(screen.getByRole("button", { name: "select-beta" }));
    fireEvent.click(screen.getByRole("button", { name: "open-gamma" }));

    expect(getSkillsForSubtypeMock).toHaveBeenNthCalledWith(1, "beta", 0, expect.any(String));
    expect(getSkillsForSubtypeMock).toHaveBeenNthCalledWith(2, "gamma", 0, expect.any(String));

    act(() => {
      store.dispatch(setSkillsData(createSkillsData("beta")));
    });

    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-beta-0");
    expect(screen.queryByText("gamma")).not.toBeInTheDocument();

    act(() => {
      store.dispatch(setSkillsData(createSkillsData("gamma")));
    });

    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-gamma-0");
    expect(screen.getByText("beta")).toBeInTheDocument();
    expect(screen.getByText("gamma")).toBeInTheDocument();

    // The beta response can still arrive after gamma has been accepted. It must not
    // overwrite the newly opened tab with the older selection.
    act(() => {
      store.dispatch(setSkillsData(createSkillsData("beta")));
    });

    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-gamma-0");
  });

  it("ignores an older exact-token response after a newer active selection", () => {
    const store = renderViewer();

    fireEvent.click(screen.getByRole("button", { name: "select-beta" }));
    fireEvent.click(screen.getByRole("button", { name: "select-delta" }));

    const betaRequestId = getSkillsForSubtypeMock.mock.calls[0][2];
    const deltaRequestId = getSkillsForSubtypeMock.mock.calls[1][2];

    act(() => {
      store.dispatch(setSkillsData(createSkillsData("delta", 0, deltaRequestId)));
    });
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-delta-0");

    act(() => {
      store.dispatch(setSkillsData(createSkillsData("beta", 0, betaRequestId)));
    });
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-delta-0");
  });

  it("sends a double-clicked tree to a new tab when its first click is still loading", () => {
    const store = renderViewer();

    fireEvent.click(screen.getByRole("button", { name: "select-beta" }));
    fireEvent.click(screen.getByRole("button", { name: "open-beta" }));

    expect(getSkillsForSubtypeMock).toHaveBeenCalledTimes(1);
    act(() => {
      store.dispatch(setSkillsData(createSkillsData("beta", 0, getSkillsForSubtypeMock.mock.calls[0][2])));
    });

    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-beta-0");
    fireEvent.click(screen.getByText("alpha"));
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-alpha-0");
  });

  it("moves a double-clicked tree to a new tab once its first click has loaded", () => {
    const store = renderViewer();

    fireEvent.click(screen.getByRole("button", { name: "select-beta" }));
    act(() => {
      store.dispatch(setSkillsData(createSkillsData("beta", 0, getSkillsForSubtypeMock.mock.calls[0][2])));
    });
    expect(screen.queryByText("alpha")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "open-beta" }));

    expect(getSkillsForSubtypeMock).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-beta-0");
    fireEvent.click(screen.getByText("alpha"));
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-alpha-0");
    fireEvent.click(screen.getByText("beta"));
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-beta-0");
  });

  it("keeps an older tab's tree when switching back to it", () => {
    const store = renderViewer();

    fireEvent.click(screen.getByRole("button", { name: "open-gamma" }));
    act(() => {
      store.dispatch(setSkillsData(createSkillsData("gamma", 0, getSkillsForSubtypeMock.mock.calls[0][2])));
    });
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-gamma-0");

    fireEvent.click(screen.getByText("alpha"));
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-alpha-0");
  });

  it("closes the only tab, clears the list selection and opens the next clicked tree in a new tab", () => {
    const store = renderViewer();
    expect(screen.getByTestId("tree-selection-cleared")).toHaveTextContent("false");

    fireEvent.click(screen.getByText("alpha").parentElement!.querySelector("button")!);
    expect(screen.queryByText("alpha")).not.toBeInTheDocument();
    expect(screen.queryByTestId("skills-view")).not.toBeInTheDocument();
    expect(screen.getByTestId("tree-selection-cleared")).toHaveTextContent("true");

    fireEvent.click(screen.getByRole("button", { name: "select-beta" }));
    act(() => {
      store.dispatch(setSkillsData(createSkillsData("beta", 0, getSkillsForSubtypeMock.mock.calls[0][2])));
    });
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-beta-0");
    expect(screen.getByTestId("tree-selection-cleared")).toHaveTextContent("false");

    // A double-click finds the tree already in its own tab, so it opens no second one.
    fireEvent.click(screen.getByRole("button", { name: "open-beta" }));
    expect(getSkillsForSubtypeMock).toHaveBeenCalledTimes(1);
    expect(screen.getAllByText("beta")).toHaveLength(1);
  });

  it("closes a tab on middle click", () => {
    renderViewer();

    fireEvent(screen.getByText("alpha"), new MouseEvent("auxclick", { bubbles: true, button: 1 }));
    expect(screen.queryByText("alpha")).not.toBeInTheDocument();
    expect(screen.queryByTestId("skills-view")).not.toBeInTheDocument();
  });

  it("shows a hovered tree on click without asking main again", async () => {
    renderViewer();

    fireEvent.click(screen.getByRole("button", { name: "hover-beta" }));
    fireEvent.click(screen.getByRole("button", { name: "hover-beta" }));
    expect(prefetchSkillsForSubtypeMock).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: "select-beta" }));
    await act(async () => {});

    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-beta-0");
    expect(getSkillsForSubtypeMock).not.toHaveBeenCalled();
    expect(setSkillsSelectionMock).toHaveBeenCalledWith("beta", 0);
  });

  it("drops hovered trees when main pushes rebuilt data", async () => {
    const store = renderViewer();

    fireEvent.click(screen.getByRole("button", { name: "hover-beta" }));
    await act(async () => {});
    act(() => {
      store.dispatch(setSkillsData(createSkillsData("alpha")));
    });

    fireEvent.click(screen.getByRole("button", { name: "select-beta" }));
    await act(async () => {});
    expect(getSkillsForSubtypeMock).toHaveBeenCalledWith("beta", 0, expect.any(String));
    expect(screen.getByTestId("skills-view")).toHaveTextContent("view-alpha-0");
  });
});
