/**
 * The part of `yarn tauri:smoke` that opens the skills and technology windows on the synthetic game folder
 * (`test/fixtures/tauriSmokeGame`) and calls their members. The other windows report what Rust sent them through
 * `smoke_window_report`; `tauriShim.ts` supplies the calls.
 */
export type TreeWindowLabel = "skills" | "tech_trees";

/** What a secondary window tells: the channels it received so far and, for the skills window, the tree it got. */
export interface TreeWindowDetail {
  channels: string[];
  errors: string[];
  tree?: { subtype: string; index: number; requestId?: string };
}

export interface TreeWindowMessage {
  label: string;
  closed?: boolean;
  detail?: TreeWindowDetail;
}

export interface TreeSmokeDeps {
  api: Pick<
    NonNullable<Window["api"]>,
    | "requestOpenSkillsWindow"
    | "requestOpenTechTreesWindow"
    | "requestSkillsData"
    | "getSkillsForSubtype"
    | "prefetchSkillsForSubtype"
    | "setSkillsSelection"
    | "createNewSkillTree"
    | "getSkillsEditorData"
    | "saveSkillsPack"
    | "saveSkillsChanges"
    | "getTechnologyNodeSets"
    | "getTechnologyTree"
    | "getTechnologyModelKey"
    | "getTechnologyCatalog"
    | "saveTechnologyPack"
    | "saveTechnologyChanges"
  >;
  setDisplayModes: (mode: "tab" | "window") => Promise<unknown>;
  /** Every message of the other windows, in arrival order. */
  messages: () => TreeWindowMessage[];
  /** Where the saved packs go (a scratch folder). */
  saveDirectory: string;
  timeoutMs?: number;
}

const SKILLS_STARTUP = [
  "setStartArgs",
  "setCurrentLanguage",
  "setIsFeaturesForModdersEnabled",
  "setModdersPrefix",
  "setSkillsViewOptions",
  "setSkillsData",
];
const TECH_STARTUP = SKILLS_STARTUP.slice(0, 4);

export async function runTreeSmoke(deps: TreeSmokeDeps): Promise<void> {
  const { api } = deps;
  let seen = 0;
  const waitFor = async (what: string, match: (message: TreeWindowMessage) => boolean): Promise<TreeWindowMessage> => {
    const deadline = Date.now() + (deps.timeoutMs ?? 15_000);
    for (;;) {
      const found = deps.messages().slice(seen).find(match);
      if (found) return found;
      if (Date.now() >= deadline) throw new Error(`Timed out waiting for ${what}: ${JSON.stringify(deps.messages())}`);
      await new Promise((resolve) => setTimeout(resolve, 20));
    }
  };
  const opened = async (label: TreeWindowLabel, channels: string[]) => {
    const message = await waitFor(
      `the ${label} window`,
      (one) => one.label === label && channels.every((channel) => one.detail?.channels.includes(channel)),
    );
    const errors = message.detail?.errors ?? [];
    if (errors.length) throw new Error(`${label} window: ${errors.join("; ")}`);
    return message.detail as TreeWindowDetail;
  };
  const check = (ok: boolean, what: string) => {
    if (!ok) throw new Error(what);
  };
  const open = async () => {
    // twice before it exists: one window
    api.requestOpenSkillsWindow([]);
    api.requestOpenSkillsWindow([]);
    api.requestOpenTechTreesWindow();
    api.requestOpenTechTreesWindow();
    const skills = await opened("skills", SKILLS_STARTUP);
    await opened("tech_trees", TECH_STARTUP);
    if (!skills.tree) throw new Error("The skills window got no tree");
    return skills.tree;
  };
  const tree = (what: string, match: (tree: NonNullable<TreeWindowDetail["tree"]>) => boolean) =>
    waitFor(what, (one) => !!one.detail?.tree && match(one.detail.tree));

  await deps.setDisplayModes("window");
  const first = await open();

  seen = deps.messages().length;
  api.requestSkillsData([]);
  await tree("the requested tree", (one) => one.subtype === first.subtype);
  api.getSkillsForSubtype(first.subtype, 0, "smoke-1");
  await tree("the selected tree", (one) => one.requestId === "smoke-1");
  check(!!(await api.prefetchSkillsForSubtype(first.subtype, 0)), "No prefetched tree");
  api.setSkillsSelection(first.subtype, 0);
  api.createNewSkillTree(first.subtype);
  const created = (await tree("the new tree", (one) => one.index > 0)).detail!.tree!;
  check(!!(await api.getSkillsEditorData()), "No skills editor data");
  const skillsSave = {
    packDirectory: deps.saveDirectory,
    subtype: first.subtype,
    subtypeIndex: 0,
    edges: [],
    generationTimestamp: "1",
  };
  for (const [name, saved] of [
    ["skills pack", await api.saveSkillsPack({ ...skillsSave, packName: "smoke_skills", nodes: [] } as never)],
    [
      "skills changes",
      await api.saveSkillsChanges({
        ...skillsSave,
        packName: "smoke_skills_changes",
        overrideNodes: [{ originalNodeKey: "smoke_node", characterSkillKey: "smoke_skill", tier: 0, indent: 0 }],
        newNodes: [],
        replacedNodes: [],
        deletedNodeKeys: [],
      } as never),
    ],
  ] as const) {
    check(saved.success, `Could not save the ${name}: ${saved.error}`);
  }
  check(Array.isArray(await api.getTechnologyNodeSets()), "No technology node sets");
  check((await api.getTechnologyTree("smoke_missing_set")) === undefined, "A tree of a set that does not exist");
  await api.getTechnologyModelKey();
  await api.getTechnologyCatalog();
  // The synthetic world has no technology tables: only the answer's shape is checked.
  for (const answer of [await api.saveTechnologyPack({} as never), await api.saveTechnologyChanges({} as never)]) {
    check(typeof answer.success === "boolean", "A technology save answered no result");
  }

  seen = deps.messages().length;
  await deps.setDisplayModes("tab");
  await waitFor("the skills window to close", (one) => one.label === "skills" && !!one.closed);
  await waitFor("the technology window to close", (one) => one.label === "tech_trees" && !!one.closed);
  seen = deps.messages().length;
  await deps.setDisplayModes("window");
  const again = await open();
  check(again.index === created.index, `The reopened window did not get its tree again: ${JSON.stringify(again)}`);
}
