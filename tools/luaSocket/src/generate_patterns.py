#!/usr/bin/env python3
"""Writes api_generated.h: the byte patterns by which the LuaSocket DLL finds the game's Lua API at run time.

    generate_patterns.py <reference exe> [--check <exe>]... [--out api_generated.h]

The reference exe is the one whose addresses verified-api.json lists (9.0.5, Warhammer3_orig.exe). Each --check
exe (the current build) must give exactly one match for every pattern. Needs pefile and capstone.

A pattern is a whole function with rel32 branch targets leaving it and RIP-relative displacements masked, so it
covers every struct offset the function uses. Four functions start with a jump into protected code whose bytes
differ in each build; their addresses come from the call instructions of uniquely matched callers instead.
"""
import argparse, hashlib, json, pathlib, struct, sys
import capstone, pefile

HERE = pathlib.Path(__file__).resolve().parent
# Callers (reference exe addresses) of the functions that cannot be matched themselves; two independent ones each.
CALLERS = {
    "lua_replace": (0x1852F88, 0x18541B8),
    "lua_tointeger": (0x1847AE8, 0x185547C),
    "lua_setfenv": (0x1853D7C, 0x185A664),
    "luaL_checkinteger": (0x18479AC, 0x1852A64),
}
MAX_LENGTH = 1024

md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
md.detail = True


class Image:
    def __init__(self, path):
        data = pathlib.Path(path).read_bytes()
        self.name = pathlib.Path(path).name
        self.sha256 = hashlib.sha256(data).hexdigest()
        self.pe = pefile.PE(data=data, fast_load=True)
        self.bytes = bytes(self.pe.get_memory_mapped_image())
        self.executable = [(s.VirtualAddress, s.VirtualAddress + s.Misc_VirtualSize)
                           for s in self.pe.sections if s.Characteristics & 0x20000000]

    def matches(self, pattern, mask, limit=2):
        """Addresses where the pattern matches, searching for its longest fixed run."""
        best, start = (0, 0), None
        for i, fixed in enumerate(mask + [False]):
            if fixed and start is None:
                start = i
            elif not fixed and start is not None:
                if i - start > best[1] - best[0]:
                    best = (start, i)
                start = None
        first, last = best
        needle = bytes(pattern[first:last])
        found = []
        for low, high in self.executable:
            at = self.bytes.find(needle, low + first, high)
            while at >= 0 and len(found) < limit:
                begin = at - first
                if begin + len(pattern) <= high and all(
                        not mask[i] or self.bytes[begin + i] == pattern[i] for i in range(len(pattern))):
                    found.append(begin)
                at = self.bytes.find(needle, at + 1, high)
        return found


def function_end(image, rva):
    """End of the function: the first ret or jmp that no earlier branch jumps past."""
    far = rva
    for i in md.disasm(image.bytes[rva:rva + MAX_LENGTH], rva):
        if i.mnemonic.startswith("j") and i.op_str.startswith("0x"):
            target = int(i.op_str, 16)
            if rva <= target < rva + MAX_LENGTH and i.mnemonic != "jmp":
                far = max(far, target)
        if i.mnemonic in ("ret", "jmp", "int3") and i.address >= far:
            return i.address + i.size
    raise SystemExit(f"No end found for the function at {rva:#x}")


def build(image, rva):
    """(bytes, mask, [(rel32 offset, target)]) of the function, extended into what follows until unique."""
    end = function_end(image, rva)
    mask, branches, length = [], [], 0
    for i in md.disasm(image.bytes[rva:rva + MAX_LENGTH], rva):
        fixed = [True] * i.size
        # E8/E9 rel32 and 0F 8x rel32: masked when the target is outside the function.
        if (i.opcode[0] in (0xE8, 0xE9) or (i.opcode[0] == 0x0F and 0x80 <= i.opcode[1] <= 0x8F)) \
                and i.op_str.startswith("0x"):
            target = int(i.op_str, 16)
            if not rva <= target < end:
                fixed[-4:] = [False] * 4
                branches.append((length + i.size - 4, target))
        elif i.disp_size == 4 and any(o.type == capstone.x86.X86_OP_MEM and o.mem.base == capstone.x86.X86_REG_RIP
                                      for o in i.operands):
            fixed[i.disp_offset:i.disp_offset + 4] = [False] * 4
        mask += fixed
        length += i.size
        if rva + length >= end and length >= 8:
            found = image.matches(image.bytes[rva:rva + length], mask)
            if found == [rva]:
                return image.bytes[rva:rva + length], mask, branches
    raise SystemExit(f"No unique pattern for the function at {rva:#x}")


def anchor(image, pattern, mask):
    """Offset of the seven fixed bytes whose four-byte pieces are rarest in the reference code: the scanner looks
    for those pieces at aligned addresses (resolver.c)."""
    low, high = image.executable[0]
    high = min(high, low + 0x1000000)  # a sample is enough to tell rare from common
    candidates = [i for i in range(len(pattern) - 6) if all(mask[i:i + 7])]
    if not candidates:
        raise SystemExit("A pattern has no seven fixed bytes in a row")
    step = max(1, len(candidates) // 8)
    return min(candidates[::step],
               key=lambda i: max(image.bytes.count(pattern[i + k:i + k + 4], low, high) for k in range(4)))


def c_bytes(values):
    return ",".join(f"0x{v:02x}" for v in values)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("reference")
    parser.add_argument("--check", action="append", default=[])
    parser.add_argument("--out", default=str(HERE / "api_generated.h"))
    args = parser.parse_args()

    spec = json.loads((HERE / "verified-api.json").read_text())
    names = [e["name"] for e in spec["entries"]]
    index_of = {e["rva"]: i for i, e in enumerate(spec["entries"])}
    exported = [line.split()[1] for line in (HERE / "forward.asm").read_text().splitlines()
                if line.startswith("PUBLIC ") and not line.endswith("wh3_api")]
    if exported != names:
        raise SystemExit("forward.asm and verified-api.json list different functions or a different order")
    reference = Image(args.reference)
    if reference.sha256 != spec["reference_sha256"]:
        raise SystemExit("The reference exe is not the one verified-api.json was recorded from")

    wanted = [(name, None if name in CALLERS else e["rva"]) for name, e in zip(names, spec["entries"])]
    wanted += [(f"caller {n + 1} of {name}", rva) for name, rvas in CALLERS.items() for n, rva in enumerate(rvas)]
    patterns, refs = [], []
    for number, (name, rva) in enumerate(wanted):
        if rva is None:
            patterns.append((name, b"", [], 0))
            continue
        pattern, mask, branches = build(reference, rva)
        patterns.append((name, pattern, mask, anchor(reference, pattern, mask)))
        end = function_end(reference, rva)
        # Calls of other API functions: they must agree with that function's own match, or locate it.
        refs += [(number, index_of[target], offset) for offset, target in branches
                 if target in index_of and offset < end - rva]
    for name, callers in CALLERS.items():
        target = names.index(name)
        for n in range(len(callers)):
            caller = [p[0] for p in patterns].index(f"caller {n + 1} of {name}")
            if not any(r[0] == caller and r[1] == target for r in refs):
                raise SystemExit(f"Caller {n + 1} of {name} does not call it")

    for path in args.check:
        image = Image(path)
        bad = [f"{p[0]}: {len(found)} matches" for p in patterns if p[1]
               for found in [image.matches(p[1], p[2])] if len(found) != 1]
        print(f"{image.name}: {len(bad)} patterns without exactly one match", *bad, sep="\n  ")
        if bad:
            raise SystemExit(1)

    lines = [f"/* Generated by generate_patterns.py from {reference.name}; do not edit. */",
             f"#define API_COUNT {len(names)}",
             f"#define PATTERN_COUNT {len(patterns)}"]
    for i, (name, pattern, mask, _) in enumerate(patterns):
        if pattern:
            lines.append(f"static const unsigned char b{i}[]={{{c_bytes(b if m else 0 for b, m in zip(pattern, mask))}}};")
            lines.append(f"static const unsigned char m{i}[]={{{c_bytes(255 if m else 0 for m in mask)}}};")
    lines.append("/* The first API_COUNT entries are the API functions in forward.asm order; length 0: found by refs only. */")
    lines.append("static const ApiPattern patterns[PATTERN_COUNT]={")
    lines += [f'{{"{name}",b{i},m{i},{len(pattern)},{a}}},' if pattern else f'{{"{name}",0,0,0,0}},'
              for i, (name, pattern, _, a) in enumerate(patterns)]
    lines.append("};")
    lines.append("/* {pattern, api it calls, offset of that call's rel32 in the pattern} */")
    lines.append("static const ApiRef refs[]={")
    lines += [f"{{{p},{a},{o}}}," for p, a, o in refs]
    lines.append("};")
    pathlib.Path(args.out).write_text("\n".join(lines) + "\n", newline="\n")
    print(f"{args.out}: {sum(1 for p in patterns if p[1])} patterns, {len(refs)} refs, "
          f"longest {max(len(p[1]) for p in patterns)} bytes")


if __name__ == "__main__":
    main()
