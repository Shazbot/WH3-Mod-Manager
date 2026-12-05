import type { FlowParityFixture } from "../types";
import { aliasingCases } from "./aliasing";
import { deepCloneCases } from "./deepclone";
import { mergeAliasCases } from "./mergealias";
import { xmlEdgeCases, xmlTargetCases } from "./xmledges";
import { onnxCases } from "./onnx";
import { nativePatchHazardCases, nativePatchTaintCases } from "./nativepatch";
import { packOpHazardCases } from "./packopshazards";
import { referenceCases } from "./reference";
import { saveChangesCases } from "./savechanges";
import { smokeCases } from "./smoke";
import { executorCases } from "./executor";
import { generateCases } from "./generate";
import { generateMoreCases } from "./generatemore";
import { packOpCases } from "./packops";
import { launchCases } from "./launch";
import { sourceCases } from "./sources";
import { specialCases } from "./special";
import { tableCases } from "./tables";
import { tableOpsCases } from "./tableops";
import { textFileCases } from "./textfiles";
import { valueCases } from "./values";
import { vanillaCases } from "./vanilla";
import { writerCases } from "./writers";
import { writerStepTwoCases } from "./writerssteptwo";

/** Every fixture, built from the case definitions. This is the single source the fixture folder is generated from. */
export const buildAllFixtures = async (): Promise<FlowParityFixture[]> => {
  const fixtures = [
    ...(await smokeCases()),
    ...(await sourceCases()),
    ...(await tableCases()),
    ...(await tableOpsCases()),
    ...(await valueCases()),
    ...(await generateCases()),
    ...(await writerCases()),
    ...(await executorCases()),
    ...(await textFileCases()),
    ...(await packOpCases()),
    ...(await specialCases()),
    ...(await launchCases()),
    ...(await vanillaCases()),
    ...(await aliasingCases()),
    ...(await saveChangesCases()),
    ...(await writerStepTwoCases()),
    ...(await generateMoreCases()),
    ...(await referenceCases()),
    ...(await mergeAliasCases()),
    ...(await deepCloneCases()),
    ...(await nativePatchHazardCases()),
    ...(await nativePatchTaintCases()),
    ...(await xmlEdgeCases()),
    ...(await xmlTargetCases()),
    ...(await packOpHazardCases()),
    ...(await onnxCases()),
  ];
  const names = new Set<string>();
  for (const fixture of fixtures) {
    if (names.has(fixture.name)) throw new Error(`Duplicate flow parity fixture ${fixture.name}`);
    names.add(fixture.name);
  }
  return fixtures;
};
