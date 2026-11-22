import React from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import CompatCollapsibleSection from "../src/components/CompatCollapsibleSection";

describe("CompatCollapsibleSection", () => {
  it("starts collapsed, mounts its body only once opened", async () => {
    render(
      <CompatCollapsibleSection title="example.pack">
        <span>diagnostic result</span>
      </CompatCollapsibleSection>,
    );

    const details = screen.getByText("example.pack").closest("details") as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(screen.queryByText("diagnostic result")).toBeNull();

    fireEvent.click(screen.getByText("example.pack"));

    expect(details.open).toBe(true);
    expect(await screen.findByText("diagnostic result")).toBeVisible();
  });
});
