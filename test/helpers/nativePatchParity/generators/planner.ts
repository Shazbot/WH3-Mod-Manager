import type { PlannerInput } from "../types";
import "./plannerDiscovery";
import "./plannerContrib";
import "./plannerRules";
import "./plannerIndex";
import { fixtures } from "./plannerKit";

export const plannerFixtures = (): PlannerInput[] => fixtures;
