// The Rust app state through the real addon: the snapshot, the start-up events with their window targets, the versioned
// delta channel and the main.log writer. Gated on the addon (skipped with WHMM_NATIVE=off).
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, describe, expect, it } from "vitest";

import { createNativeBackend } from "../../src/backend/native";
import { createBackendCommands } from "../../src/backend/client";
import { getNativeBinding } from "../../src/native/loader";
import { MIRRORED_KEYS } from "../../src/appStateMirror";

const root = path.join(os.tmpdir(), `app-state-${process.pid}`);

describe.skipIf(!getNativeBinding())("Rust app state through the addon", () => {
  afterAll(() => fs.rmSync(root, { recursive: true, force: true }));

  it("snapshot, handshake events with targets, log writer", async () => {
    const events: { name: string; json: string; target?: string }[] = [];
    const backend = createNativeBackend(
      (name, json, target) => events.push({ name, json, target: target ?? undefined }),
      () => undefined,
    );
    const commands = createBackendCommands((name, argsJson, requestId) => backend.command(name, argsJson, requestId));

    // No send before the init.
    await expect(commands.appSendApiExists({})).rejects.toThrow();

    const userData = path.join(root, "user");
    const snapshot = JSON.parse(
      backend.appStateInit(
        JSON.stringify({ isDev: false, appVersion: "1.2.3", userDataDir: userData, startArgs: ["-nogpu"] }),
      ),
    );
    expect(snapshot.version).toBe(1);
    expect(snapshot.changes).toMatchObject({ startArgs: ["-nogpu"], isWH3Running: false, currentGame: "wh3" });
    // The mirror's field list and Rust's are the same.
    expect(Object.keys(snapshot.changes).sort()).toEqual([...MIRRORED_KEYS].sort());
    expect(typeof snapshot.changes.isAdmin).toBe("boolean");
    expect(typeof snapshot.changes.canCreateSymbolicLinks).toBe("boolean");
    expect(() => backend.appStateInit("{}")).toThrow();

    await commands.appSendApiExists({});
    const windowEvents = events.filter((event) => event.target).map((event) => [event.name, event.target, event.json]);
    expect(windowEvents).toEqual([
      ["handleLog", "main", '"API now exists"'],
      ["setIsDev", "main", "false"],
      ["setStartArgs", "main", '["-nogpu"]'],
      ["setIsAdmin", "main", JSON.stringify(snapshot.changes.isAdmin)],
      ["setCanCreateSymbolicLinks", "main", JSON.stringify(snapshot.changes.canCreateSymbolicLinks)],
      ["setSkillsViewOptions", "main", expect.stringContaining('"isShowingHiddenSkills":true')],
    ]);
    // Plain backend events carry no target.
    expect(events.filter((event) => !event.target).every((event) => event.name !== "setIsDev")).toBe(true);

    // `saveConfig` on the calling thread: before the config was read nothing is written, but the settings apply and the
    // result carries every field changed after the version the mirror has.
    const payload = JSON.stringify({
      currentGame: "wh3",
      config: { moddersPrefix: "mp_", currentGame: "wh3", skillTreesDisplayMode: "docked" },
    });
    const delta = JSON.parse(backend.appSaveConfigSync(payload, snapshot.version));
    expect(delta.version).toBeGreaterThan(snapshot.version);
    expect(delta.changes.skillTreesDisplayMode).toBe("docked");
    expect(delta.changes.currentGame).toBeUndefined();
    expect(fs.existsSync(path.join(userData, "config.json"))).toBe(false);
    const caughtUp = JSON.parse(await commands.appChangesSince({ since: snapshot.version }));
    expect(caughtUp.changes.skillTreesDisplayMode).toBe("docked");
    expect(JSON.parse(await commands.appChangesSince({ since: delta.version })).changes).toEqual({});

    backend.appLogWrite("info", Date.now(), "hello from the test");
    backend.appLogWrite("error", Date.now(), "bad thing");
    const text = fs.readFileSync(path.join(userData, "logs", "main.log"), "utf8");
    expect(text).toMatch(/\[\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3}\] \[info\]  hello from the test/);
    expect(text).toMatch(/\] \[error\] bad thing/);
    expect(text).toMatch(/\[info\]  isAdmin: (true|false)/);
  });
});
