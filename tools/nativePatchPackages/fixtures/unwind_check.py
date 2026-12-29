#!/usr/bin/env python3
"""Check the unwind data of all new code with Windows' own unwinder.

    python3 -B unwind_check.py <stock.exe> <work directory> <manifest.wh3patch.json>...

Materializes the manifests, follows every stub from the writes that reach it to learn the stack frame at each
instruction, and has unwind_windows.py (run with Windows Python; nothing of the game runs) unwind from each one. A stub
running in a stock frame must unwind like the replaced stock instruction; other code must lead to its caller.
"""
import json
from pathlib import Path
import struct
import subprocess
import sys

import capstone

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import export_logging
import materialize

NEW_LOAD = ("whmm.load.read-files", "whmm.load.light-probes")
REGISTERS = "rax rcx rdx rbx rsp rbp rsi rdi r8 r9 r10 r11 r12 r13 r14 r15".split()


def main():
    exe, work, *paths = sys.argv[1:]
    work = Path(work)
    manifests = [(path, json.loads(Path(path).read_text(encoding="utf8"))) for path in paths]
    data, applied = materialize.materialize(Path(exe), manifests)
    if len(applied) != len(manifests):
        raise SystemExit("not every manifest applied")
    image_path = work / "unwind.exe"
    image_path.write_bytes(data)
    md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    md.detail = True
    stock = export_logging.Image(Path(exe), md)
    patched = materialize.Image(image_path)
    starts = set(stock.starts)

    functions, checks, blob, restore = [], [], None, []
    for name, package in applied.items():
        manifest = package.manifest
        for function in manifest["runtime_functions"]:
            functions.append([package.resolve(function[key]) for key in ("begin", "end", "unwind")])
        code_blocks = {b["id"] for b in manifest["blocks"] if b["protection"] == "rx"}
        if not code_blocks:
            continue
        if name == "whmm.load.unpacking":  # compiled code: compared with blob.dll itself instead
            blob = {"rva": package.at["code"], "functions": len(manifest["runtime_functions"])}
            continue
        # Only the packages of export_game_optimizations.py and the light probes; the older ones were checked when made.
        if not (name.startswith(("whmm.ai.", "whmm.save.", "whmm.mimalloc")) or name in NEW_LOAD):
            continue
        for write in manifest["writes"]:
            restore.append([package.resolve(write["at"]), write["expected"]])
        low = min(package.at[b] for b in code_blocks)
        high = max(package.at[b] + len(package.blocks[b]) for b in code_blocks)

        work_list = []
        for fixup in manifest["fixups"]:
            if "write" in fixup["at"] and "block" in fixup["target"]:
                write = next(w for w in manifest["writes"] if w["id"] == fixup["at"]["write"])
                site, target = package.resolve(write["at"]), package.resolve(fixup["target"])
                if write["bytes"].startswith("e8") or site in starts or write["id"] == "fiber_end":  # the last: a leaf
                    state = ("own", 0, ())
                elif name == "whmm.load.light-probes":  # in the epilogue: rdi pushed, 0x20 bytes, rsi at rsp+0x40
                    state = ("own", 0x28, (("rdi", 8), ("rsi", 0x28 - 0x40)))
                else:
                    state = ("stock", site)
                work_list.append((target, state))
        seen = {}
        while work_list:
            rva, state = work_list.pop()
            if rva in seen:
                if seen[rva] != state:
                    raise SystemExit(f"{name}: two stack states at {rva:#x}: {seen[rva]} and {state}")
                continue
            seen[rva] = state
            instruction = next(md.disasm(patched.read(rva, 16), rva))
            mnemonic, operands = instruction.mnemonic, instruction.op_str
            after = state
            if mnemonic in ("push", "pop") or (mnemonic in ("add", "sub") and operands.startswith("rsp,")):
                if state[0] != "own":
                    raise SystemExit(f"{name}: a stub in a stock frame moves rsp at {rva:#x}")
                depth, saved = state[1], dict(state[2])
                if mnemonic == "push":
                    depth += 8
                    saved[operands] = depth
                elif mnemonic == "pop":
                    depth -= 8
                    saved.pop(operands, None)
                else:
                    depth += int(operands.split(",")[1], 0) * (1 if mnemonic == "sub" else -1)
                after = ("own", depth, tuple(sorted(saved.items())))
            elif name == "whmm.load.light-probes" and mnemonic == "mov" and operands.startswith("rsi, qword ptr [rsp"):
                after = ("own", state[1], tuple((r, level) for r, level in state[2] if r != "rsi"))
            checks.append([name, rva, list(state)])
            following = rva + instruction.size
            target = None
            if (mnemonic.startswith("j") or mnemonic == "call") and operands.startswith("0x"):
                target = int(operands, 16)
            if mnemonic == "ret":
                if state[0] != "own" or state[1]:
                    raise SystemExit(f"{name}: ret with a frame at {rva:#x}")
                continue
            if target is not None and low <= target < high:
                work_list.append((target, ("own", 0, ()) if mnemonic == "call" else after))
            elif target is not None and mnemonic != "call" and state[0] == "own" and state[1] not in (0, 0x58):
                raise SystemExit(f"{name}: leaves the stub with a frame at {rva:#x}")
            if mnemonic != "jmp":
                work_list.append((following, after))
    stock.close()
    patched.close()

    plan = {"image": str(image_path), "functions": sorted(functions), "checks": checks, "blob": blob, "restore": restore,
            "blob_file": str(Path(__file__).resolve().parents[1] / "zstd/blob.dll")}
    plan_path = work / "unwind_plan.json"

    def windows(path):
        return subprocess.run(["wslpath", "-w", str(path)], capture_output=True, text=True, check=True).stdout.strip()

    plan["image"], plan["blob_file"] = windows(plan["image"]), windows(plan["blob_file"])
    plan_path.write_text(json.dumps(plan))
    script = work / "unwind_windows.py"
    script.write_text((Path(__file__).parent / "unwind_windows.py").read_text())
    command = ["cmd.exe", "/d", "/c", "python", "-I", "-B", windows(script), windows(plan_path)]
    sys.exit(subprocess.run(command, cwd="/mnt/c").returncode)

if __name__ == "__main__":
    main()
