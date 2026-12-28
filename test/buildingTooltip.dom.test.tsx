import React from "react";
import { render, screen } from "@testing-library/react";
import { expect, it } from "vitest";

import BuildingTooltip from "../src/components/buildings/BuildingTooltip";
import type { BuildingsTile } from "../src/buildingsData/types";

it("applies the game's text tags instead of showing them", () => {
  const tile = {
    title: "[[b]]Drill[[/b]]",
    shortDescription: "one\\ntwo",
    longDescription: "[[col:red]]deep[[/col]]",
    effects: [{ effectKey: "e", scope: "", localizedKey: "[[col:yellow]]Workload: +300[[/col]]" }],
    garrison: [{ unitKey: "u", localizedName: "[[i]]Miners[[/i]]" }],
    recruitable: [],
  } as unknown as BuildingsTile;
  const { container } = render(<BuildingTooltip tile={tile} />);
  expect(container.textContent).not.toMatch(/\[\[|\\n/);
  expect(screen.getByText("Workload: +300")).toHaveStyle({ color: "#FFB900" });
  expect(screen.getByText("Miners")).toHaveStyle({ fontStyle: "italic" });
});
