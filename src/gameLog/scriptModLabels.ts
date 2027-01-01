// The "which mod is this script from" labels of the Game Log tab. Renderer-side: no node: or fs imports.

export type ScriptModLabel = { text: string; title: string; packPath: string };

type LabelMod = { path: string; name: string; humanName: string };

/**
 * A label per script error header line. `providers` maps a script to the packs that have it; `enabledMods` are the mods
 * that load, in load order, so the first one holding a script is the one the game ran.
 */
export const scriptModLabels = (
  scriptErrors: ReadonlyMap<number, string>,
  providers: Readonly<Record<string, readonly string[]>>,
  allMods: readonly LabelMod[],
  enabledMods: readonly LabelMod[],
): Map<number, ScriptModLabel> => {
  const modsByPath = new Map([...allMods, ...enabledMods].map((mod) => [mod.path, mod]));
  const nameOf = (mod: LabelMod) => mod.humanName || mod.name;
  const labels = new Map<number, ScriptModLabel>();
  for (const [lineIndex, script] of scriptErrors) {
    const paths = new Set(providers[script]);
    const enabled = enabledMods.filter((mod) => paths.has(mod.path));
    const found = [
      ...enabled,
      ...[...paths].flatMap((path) => (enabled.some((mod) => mod.path === path) ? [] : (modsByPath.get(path) ?? []))),
    ];
    const winner = found[0];
    if (!winner) continue;
    const others = found.slice(1).map(nameOf);
    const fileName = script.slice(Math.max(script.lastIndexOf("\\"), script.lastIndexOf("/")) + 1);
    labels.set(lineIndex, {
      text: `${fileName} · ${nameOf(winner)}${enabled.length === 0 ? " (not enabled now)" : ""}`,
      title: [script, `Pack: ${winner.name}`, ...(others.length > 0 ? [`Also in: ${others.join(", ")}`] : [])].join(
        "\n",
      ),
      packPath: winner.path,
    });
  }
  return labels;
};
