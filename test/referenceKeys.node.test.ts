import { describe, expect, it, vi } from "vitest";
import {
  buildReferenceKeyList,
  createReferenceKeyStore,
  findReferenceKeys,
  listReferenceKeysFrom,
} from "../src/components/viewer/tableFeatures/referenceKeys";
import type { ReferenceKeysResult } from "../src/dbTableTools/keys";
import type { RunDbTableTool } from "../src/dbTableTools/types";

const result = (keys: string[], more: Partial<ReferenceKeysResult> = {}): ReferenceKeysResult => ({
  keys,
  names: [],
  packs: [],
  sources: {},
  complete: true,
  ...more,
});

const list = buildReferenceKeyList(
  result(["emp_sword", "old_Emp", "orc", "zzz"], {
    names: ["Swordsmen", "", "Emperor's Orc", "The empire"],
    packs: [{ label: "My mod", origin: "enabledMod" }],
    sources: { "1": 0 },
  }),
);
const keysOf = (found: { options: Array<{ key: string }> } | undefined) => found?.options.map((option) => option.key);

describe("searching reference keys", () => {
  it("puts what starts with the text first, keys before names", () => {
    expect(keysOf(findReferenceKeys(list, "EMP", 10))).toEqual(["emp_sword", "orc", "old_Emp", "zzz"]);
    expect(findReferenceKeys(list, "old", 10).options).toEqual([
      { key: "old_Emp", name: "", source: { label: "My mod", origin: "enabledMod" } },
    ]);
  });

  it("limits what it returns to the best matches and counts the rest", () => {
    const found = findReferenceKeys(list, "emp", 2);
    expect([keysOf(found), found.total]).toEqual([["emp_sword", "orc"], 4]);
    expect(findReferenceKeys(list, "", 2).total).toBe(4);
  });

  it("lists from a known value onwards", () => {
    expect(keysOf(listReferenceKeysFrom(list, "orc", 10))).toEqual(["orc", "zzz"]);
    expect(listReferenceKeysFrom(list, "or", 10)).toBeUndefined();
  });
});

describe("the reference key cache", () => {
  const request = { packPath: "p", table: "t", column: "c", revision: 1 };
  /** A tool whose answers are given by hand. */
  const createRun = () => {
    const calls: Array<{ resolve: (keys: string[]) => void; reject: () => void }> = [];
    const run = vi.fn(
      () =>
        new Promise((resolve, reject) => {
          calls.push({ resolve: (keys) => resolve(result(keys)), reject: () => reject(new Error("no")) });
        }),
    ) as unknown as RunDbTableTool;
    return { run, calls };
  };
  const settle = () => new Promise((resolve) => setTimeout(resolve));

  it("loads once per revision and shows the old list while a new one loads", async () => {
    const store = createReferenceKeyStore();
    const { run, calls } = createRun();
    store.load(request, run);
    store.load(request, run);
    expect(calls).toHaveLength(1);
    calls[0].resolve(["a"]);
    await settle();
    store.load(request, run);
    expect(calls).toHaveLength(1);

    store.load({ ...request, revision: 2 }, run);
    expect(calls).toHaveLength(2);
    expect(store.get(request)).toMatchObject({ status: "loading", list: { keys: ["a"] } });
    calls[1].resolve(["a", "b"]);
    await settle();
    expect(store.get(request)).toMatchObject({ status: "ready", list: { keys: ["a", "b"] } });
  });

  it("never replaces a newer list with an older answer", async () => {
    const store = createReferenceKeyStore();
    const { run, calls } = createRun();
    store.load(request, run);
    store.load({ ...request, revision: 2 }, run);
    calls[1].resolve(["new"]);
    await settle();
    calls[0].resolve(["old"]);
    await settle();
    expect(store.get(request)).toMatchObject({ status: "ready", list: { keys: ["new"] } });
  });

  it("tries again after an error", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const store = createReferenceKeyStore();
    const { run, calls } = createRun();
    store.load(request, run);
    calls[0].reject();
    await settle();
    expect(store.get(request)?.status).toBe("error");
    store.load(request, run);
    expect(calls).toHaveLength(2);
  });
});
