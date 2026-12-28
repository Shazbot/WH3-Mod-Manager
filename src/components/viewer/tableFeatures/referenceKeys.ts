/** The keys the reference picker offers: searching them, and one cached list per referenced table and column. */
import type { ReferenceKeysResult } from "../../../dbTableTools/keys";
import type { PackOrigin, RunDbTableTool } from "../../../dbTableTools/types";

export interface ReferenceKeyList extends ReferenceKeysResult {
  lowerKeys: string[];
  lowerNames: string[];
  keySet: Set<string>;
}

export interface ReferenceKeyOption {
  key: string;
  name: string;
  /** Undefined for a vanilla key. */
  source?: { label: string; origin: PackOrigin };
}

export const buildReferenceKeyList = (result: ReferenceKeysResult): ReferenceKeyList => ({
  ...result,
  lowerKeys: result.keys.map((key) => key.toLowerCase()),
  lowerNames: result.names.map((name) => name.toLowerCase()),
  keySet: new Set(result.keys),
});

const optionAt = (list: ReferenceKeyList, index: number): ReferenceKeyOption => {
  const sourceIndex = list.sources[String(index)];
  return {
    key: list.keys[index],
    name: list.names[index] ?? "",
    source: sourceIndex === undefined ? undefined : list.packs[sourceIndex],
  };
};

/**
 * The best `limit` matches of `text`: keys that start with it, names that start with it, then keys and names that
 * contain it. Within each group the list's own order stays.
 */
export const findReferenceKeys = (
  list: ReferenceKeyList,
  text: string,
  limit: number,
): { options: ReferenceKeyOption[]; total: number } => {
  const query = text.trim().toLowerCase();
  const groups: number[][] = [[], [], [], []];
  let total = 0;
  for (let index = 0; index < list.keys.length; index++) {
    const inKey = list.lowerKeys[index].indexOf(query);
    const inName = list.lowerNames.length > 0 ? list.lowerNames[index].indexOf(query) : -1;
    if (inKey < 0 && inName < 0) continue;
    total += 1;
    const group = groups[inKey === 0 ? 0 : inName === 0 ? 1 : inKey > 0 ? 2 : 3];
    if (group.length < limit) group.push(index);
  }
  return {
    options: groups
      .flat()
      .slice(0, limit)
      .map((index) => optionAt(list, index)),
    total,
  };
};

/** The value and the keys after it, for a cell that was opened but not typed in: searching would only find itself. */
export const listReferenceKeysFrom = (
  list: ReferenceKeyList,
  value: string,
  limit: number,
): { options: ReferenceKeyOption[]; total: number } | undefined => {
  if (!list.keySet.has(value)) return undefined;
  const start = list.keys.indexOf(value);
  const total = list.keys.length - start;
  return {
    options: Array.from({ length: Math.min(limit, total) }, (_value, offset) => optionAt(list, start + offset)),
    total,
  };
};

export interface ReferenceKeyEntry {
  /** The newest list that arrived; kept while a newer one loads and after a failed reload. */
  list?: ReferenceKeyList;
  status: "loading" | "ready" | "error";
}

export interface ReferenceKeyRequest {
  packPath: string;
  table: string;
  column: string;
  /** Changes with every edit of the open table, and with the table itself. */
  revision: unknown;
}

export interface ReferenceKeyStore {
  subscribe: (listener: () => void) => () => void;
  get: (request: ReferenceKeyRequest) => ReferenceKeyEntry | undefined;
  /** Loads the keys unless a list for this revision is there or on its way. */
  load: (request: ReferenceKeyRequest, run: RunDbTableTool) => void;
}

/** Edits made elsewhere (another tab, a mod switched on) do not change the revision, so a list also ages. */
const MAX_AGE_MS = 10_000;
/** A list can hold tens of thousands of keys. */
const MAX_ENTRIES = 12;

const requestId = ({ packPath, table, column }: ReferenceKeyRequest) => `${packPath}|${table}|${column}`;

export const createReferenceKeyStore = (): ReferenceKeyStore => {
  interface Slot {
    entry: ReferenceKeyEntry;
    revision: unknown;
    requestedAt: number;
    /** The newest request and the newest one whose list arrived. */
    requested: number;
    landed: number;
  }
  const slots = new Map<string, Slot>();
  const listeners = new Set<() => void>();
  const setEntry = (slot: Slot, entry: ReferenceKeyEntry) => {
    slot.entry = entry;
    for (const listener of listeners) listener();
  };

  return {
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    get: (request) => slots.get(requestId(request))?.entry,
    load: (request, run) => {
      const id = requestId(request);
      const known = slots.get(id);
      const now = Date.now();
      if (
        known &&
        known.revision === request.revision &&
        known.entry.status !== "error" &&
        now - known.requestedAt < MAX_AGE_MS
      ) {
        return;
      }

      const slot: Slot = known ?? {
        entry: { status: "loading" },
        revision: undefined,
        requestedAt: 0,
        requested: 0,
        landed: 0,
      };
      slot.revision = request.revision;
      slot.requestedAt = now;
      slot.requested += 1;
      const requested = slot.requested;
      // Set again so that the map's order is the order of use.
      slots.delete(id);
      slots.set(id, slot);
      if (slots.size > MAX_ENTRIES) {
        const [oldest] = slots.keys();
        slots.delete(oldest);
      }
      setEntry(slot, { list: slot.entry.list, status: "loading" });

      run("referenceKeys", request.packPath, { table: request.table, column: request.column }).then(
        (result) => {
          // An older answer still beats none while edits keep starting new requests.
          if (requested < slot.landed) return;
          slot.landed = requested;
          setEntry(slot, {
            list: buildReferenceKeyList(result),
            status: requested === slot.requested ? "ready" : "loading",
          });
        },
        (error) => {
          console.error("Could not load the reference keys", error);
          if (requested === slot.requested) setEntry(slot, { list: slot.entry.list, status: "error" });
        },
      );
    },
  };
};
