#!/usr/bin/env python3
"""Export the built-in native Lua logging package for stock 9.0.6; never writes an executable or a pack.

The logger is `native_logging/logger.c`, compiled position independent. The RVAs below are only used to build the
byte-pattern signatures at export time; at launch every address comes from a pattern or an operand decoded from one.
No write covers a rel32 or RIP-relative displacement, so a rebuilt game with the same code still resolves.

The Lua half is the bootstrap the option pack carries too; the manifest requires exactly those bytes.
Needs GCC, GNU binutils, Python capstone, keystone and pefile.

    python3 -B tools/nativePatchPackages/export_logging.py [exe] [--output DIR] [--analysis-deps DIR]
"""
import argparse
import bisect
import hashlib
import json
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile

import export as shared
import export_load_patches as load
import materialize

SOURCE = Path(__file__).resolve().parent / "native_logging/logger.c"
BOOTSTRAP_PATH = "script/_lib/mod/wh3_ext_native_logging.lua"
BOOTSTRAP = load.OUTPUT / "wh3_ext_native_logging.lua"

CODE_BASE = 0x10000000  # export/link layout only; never a runtime address
BACKEND_BASE = CODE_BASE + 32

# 9.0.6, export time only.
IO = 0x184ECB8  # luaopen_io
CLOSE = 0x183D9B4  # lua_close
OPENLIBS = 0x183EB38  # luaL_openlibs, to confirm IO is the io library's initializer
LUA = dict(lua_type=0x183B484, lua_tolstring=0x183B330, lua_pushstring=0x183ACA0, lua_pushnil=0x1355464,
           lua_pushboolean=0x183AAE0, lua_pushcclosure=0x183AAFC, lua_setfield=0x183B0AC)
IMPORTS = ("CreateFileA", "WriteFile", "CloseHandle", "GetLastError", "GetCurrentProcessId",
           "AcquireSRWLockExclusive", "ReleaseSRWLockExclusive", "CreateThread", "Sleep", "ExitProcess")
# Exit paths. "crt" (__crtExitProcess) and "shutdown" (a shutdown routine ending in ExitProcess(0)) are hooked at
# their entry: flush, then run on. At the two "quit" sites "test eax, eax; je; xor ecx, ecx; call ExitProcess" the
# call is replaced by logging_exit.
EXIT_CRT = 0x1132A58
EXIT_SHUTDOWN = 0x3377FF4
EXIT_QUIT = ((0x337610C, 0x33761A9), (0x33770EC, 0x337719C))  # (function start, the test instruction)


def run(*args):
    return subprocess.check_output([str(a) for a in args], stderr=subprocess.STDOUT).decode()


class Image(materialize.Image):
    def __init__(self, path, decoder):
        super().__init__(path)
        self.md = decoder
        pe = struct.unpack_from("<I", self.data, 0x3C)[0]
        pdata, length = struct.unpack_from("<II", self.data, pe + 24 + 136)
        self.runtime = list(struct.iter_unpack("<III", self.read(pdata, length)))
        self.starts = [entry[0] for entry in self.runtime]

    def function(self, rva):
        index = bisect.bisect_right(self.starts, rva) - 1
        if index >= 0:
            start, end, _ = self.runtime[index]
            if start <= rva < end and end - start <= 65536:
                return list(self.md.disasm(self.read(start, end - start), start))
        return list(self.md.disasm(self.read(rva, 256), rva))

    def imports(self):
        """{kernel32 function name: RVA of its import address table slot}."""
        pe = struct.unpack_from("<I", self.data, 0x3C)[0]
        at = struct.unpack_from("<I", self.data, pe + 24 + 120)[0]
        result = {}
        while True:
            lookup, _, _, name, table = struct.unpack("<IIIII", self.read(at, 20))
            if not name:
                return result
            at += 20
            if self.cstring(name).lower() != "kernel32.dll":
                continue
            for index in range(65536):
                entry = struct.unpack("<Q", self.read((lookup or table) + 8 * index, 8))[0]
                if not entry:
                    break
                if not entry >> 63:
                    result[self.cstring(entry + 2)] = table + 8 * index

    def cstring(self, rva):
        for size in (64, 32, 16, 8, 4, 2, 1):
            try:
                data = self.read(rva, size)
            except ValueError:
                continue
            if b"\0" in data:
                return data.split(b"\0")[0].decode("ascii")
        raise ValueError(f"unterminated string at {rva:#x}")


def pattern_for(instructions):
    """Pattern of whole instructions with every branch and RIP-relative displacement wildcarded."""
    import capstone
    from capstone.x86 import X86_OP_IMM, X86_OP_MEM, X86_REG_RIP

    result = []
    for instruction in instructions:
        tokens = [f"{byte:02X}" for byte in instruction.bytes]
        if any(op.type == X86_OP_MEM and op.mem.base == X86_REG_RIP for op in instruction.operands):
            at, size = instruction.disp_offset, instruction.disp_size
            tokens[at:at + size] = ["??"] * size
        if instruction.group(capstone.CS_GRP_CALL) or instruction.group(capstone.CS_GRP_JUMP):
            if any(op.type == X86_OP_IMM for op in instruction.operands):
                at, size = instruction.imm_offset, instruction.imm_size
                tokens[at:at + size] = ["??"] * size
        result.extend(tokens)
    return " ".join(result)


def signature(manifest, image, name, rva, kind="start"):
    """Add a unique signature and return a reference to `rva`.

    "start": a growing prefix of the function at `rva`. "function": the whole function containing `rva`.
    "callsite": a window of instructions around `rva`.
    """
    if kind == "callsite":
        instructions = image.function(rva)
        index = next(i for i, instruction in enumerate(instructions) if instruction.address == rva)
        after = list(image.md.disasm(image.read(rva, 256), rva))
        candidates = [instructions[max(0, index - before):index] + after[:count]
                      for before in (0, 4, 8, 16, 32) for count in (4, 8, 16, 32)]
        candidates.sort(key=lambda items: sum(instruction.size for instruction in items))
    elif kind == "function":
        candidates = [image.function(rva)]
    else:
        instructions = list(image.md.disasm(image.read(rva, 176), rva))
        candidates = []
        for minimum in (12, 20, 28, 40, 56, 80, 112, 152):
            selected = []
            for instruction in instructions:
                selected.append(instruction)
                if instruction.address + instruction.size - rva >= minimum:
                    break
            candidates.append(selected)
    for selected in candidates:
        pattern = pattern_for(selected)
        start = selected[0].address
        try:
            if image.signature(pattern) != start:
                continue
        except ValueError:
            continue
        manifest["signatures"].append({"id": name, "module": "game", "scope": "executable", "pattern": pattern})
        return {"signature": name, "offset": rva - start}
    raise ValueError(f"{name}: could not form a unique signature")


def import_calls(image, slot):
    """RVAs of the first few RIP-relative indirect CALLs to an import slot."""
    found = []
    for section_rva, _, raw_size, raw, flags in image.sections:
        if not flags & 0x20000000:
            continue
        data = image.data[raw:raw + raw_size]
        for match in re.finditer(b"\xff\x15", data):
            rva = section_rva + match.start()
            if match.start() + 6 <= len(data) and rva + 6 + struct.unpack_from("<i", data, match.start() + 2)[0] == slot:
                if any(i.address == rva for i in image.function(rva)):
                    found.append(rva)
                    if len(found) == 8:
                        return found
    return found


def parse_symbols(elf):
    symbols = {}
    for line in run("nm", "-S", "--defined-only", elf).splitlines():
        fields = line.split()
        if len(fields) == 4:
            at, size, kind, name = fields
            symbols[name] = (int(at, 16), int(size, 16), kind)
    return symbols


def make_unwind(decoder, code, start):
    """GCC restricted to integer registers, no shrink wrapping/scheduling.

    Rejects any unmodelled stack change or register save in its prologue.
    """
    regs = dict(rax=0, rcx=1, rdx=2, rbx=3, rsp=4, rbp=5, rsi=6, rdi=7,
                r8=8, r9=9, r10=10, r11=11, r12=12, r13=13, r14=14, r15=15)
    operations = []
    prolog_end = 0
    in_body = False
    for insn in decoder.disasm(code, start):
        offset = insn.address + insn.size - start
        if insn.mnemonic == "push":
            if in_body or insn.op_str not in regs or insn.op_str in ("rax", "rcx", "rdx", "r8", "r9", "r10", "r11"):
                raise ValueError(f"Unsupported PUSH in function {start:x}: {insn}")
            operations.append(bytes([offset, regs[insn.op_str] << 4]))
            prolog_end = offset
        elif insn.mnemonic == "sub" and insn.op_str.startswith("rsp, "):
            if in_body:
                raise ValueError("Unsupported secondary stack allocation")
            count = int(insn.op_str.split(", ")[1], 0)
            if count % 8 or count > 4096:
                raise ValueError("Unsupported stack allocation")
            op = bytes([offset, ((count - 8) // 8 << 4) | 2]) if count <= 128 else bytes([offset, 1]) + struct.pack("<H", count // 8)
            operations.append(op)
            prolog_end = offset
        elif insn.mnemonic == "pop" or (insn.mnemonic == "add" and insn.op_str.startswith("rsp, ")):
            in_body = True
        elif insn.mnemonic in ("call", "ret", "jmp"):
            in_body = True
        elif insn.op_str.startswith("rsp,"):
            raise ValueError(f"Unmodelled stack instruction: {insn}")
    if prolog_end > 255:
        raise ValueError("Prologue too long")
    body = b"".join(reversed(operations))
    result = bytes([1, prolog_end, len(body) // 2, 0]) + body
    return result + b"\0" * (-len(result) % 4)


def compile_backend(externals, tmp):
    """Compile logger.c and link it at BACKEND_BASE with `externals` as symbol values.

    Returns (blob, symbols, (state address, state size), ELF with its relocations).
    """
    obj, elf = tmp / "logger.o", tmp / "logger.elf"
    flags = ["-std=c11", "-O2", "-ffreestanding", "-fno-builtin", "-fpie",
             "-fvisibility=hidden", "-fno-stack-protector", "-mno-red-zone",
             "-mgeneral-regs-only", "-maccumulate-outgoing-args",
             "-fomit-frame-pointer", "-fno-shrink-wrap", "-fno-shrink-wrap-separate",
             "-fno-schedule-insns", "-fno-schedule-insns2",
             "-fno-optimize-sibling-calls", "-fno-ipa-cp", "-fno-ipa-sra",
             "-fno-jump-tables", "-fasynchronous-unwind-tables", "-Wall", "-Wextra", "-Werror"]
    run("gcc", *flags, "-c", SOURCE, "-o", obj)
    # Absolute code/data relocations would break ASLR. PC-relative only.
    if re.search(r"R_X86_64_(?:64|32S?)(?:\s)", run("readelf", "-rW", obj)):
        raise ValueError("Absolute relocation in compiled backend")
    script = "\n".join(f"{name} = 0x{value:x};" for name, value in externals.items())
    script += f"""\nSECTIONS {{
        . = 0x{BACKEND_BASE:x};
        .payload : {{ *(.text .text.*) *(.rodata .rodata.*) }}
        .eh_frame : {{ *(.eh_frame) }}
        . = ALIGN(0x1000);
        .state (NOLOAD) : {{ *(.bss .bss.*) *(COMMON) }}
        /DISCARD/ : {{ *(.comment) *(.note*) }}
    }}\n"""
    (tmp / "logger.ld").write_text(script)
    run("ld", "--emit-relocs", "-T", tmp / "logger.ld", "-o", elf, obj)
    sections = run("readelf", "-SW", elf)
    # --emit-relocs keeps an empty .data; anything with a size would be writable data in the code block.
    if any(re.search(rf"\.{x}\s+\w+\s+[0-9a-f]+\s+[0-9a-f]+\s+0*[1-9a-f]", sections) for x in ("got", "data", "plt")):
        raise ValueError("Unexpected compiled sections: " + sections)
    payload = tmp / "payload.bin"
    run("objcopy", "-O", "binary", "--only-section=.payload", elf, payload)
    match = re.search(r"\.state\s+NOBITS\s+([0-9a-f]+)\s+[0-9a-f]+\s+([0-9a-f]+)", sections)
    if not match:
        raise ValueError("Missing native state")
    return payload.read_bytes(), parse_symbols(elf), tuple(int(x, 16) for x in match.groups()), elf


def relocations(elf):
    selected = False
    result = []
    for line in run("readelf", "-rW", elf).splitlines():
        if line.startswith("Relocation section"):
            selected = "'.rela.payload'" in line
        if not selected or not re.match(r"^[0-9a-f]{16}\s", line):
            continue
        match = re.fullmatch(r"([0-9a-f]+)\s+[0-9a-f]+\s+(R_X86_64_\w+)\s+([0-9a-f]+)\s+(\S+)\s+([+-])\s+([0-9a-f]+)", line)
        if not match:
            raise ValueError(f"Unrecognized ELF relocation: {line}")
        offset, kind, value, name, sign, addend = match.groups()
        if kind not in ("R_X86_64_PC32", "R_X86_64_PLT32"):
            raise ValueError(f"Non-relative code relocation: {line}")
        result.append((int(offset, 16), int(value, 16), name, int(addend, 16) * (-1 if sign == "-" else 1)))
    if not result:
        raise ValueError("No retained backend relocations")
    return result


def check_io_registration(image):
    """luaL_openlibs walks a {name, initializer} table; confirm IO is registered as "io"."""
    base = struct.unpack_from("<Q", image.data, image.optional + 24)[0]
    for instruction in image.function(OPENLIBS):
        if instruction.mnemonic == "lea" and "rip" in instruction.op_str:
            table = instruction.address + instruction.size + instruction.disp
            for index in range(16):
                name, initializer = struct.unpack("<QQ", image.read(table + 16 * index, 16))
                if not name:
                    break
                if initializer - base == IO and image.read(name - base, 3) == b"io\0":
                    return
    raise ValueError("luaL_openlibs does not register the hooked function as the io library")


def check_writes_are_not_branch_targets(image, manifest, resolve):
    """No branch of the enclosing function may land inside a replaced range (except at its start)."""
    for write in manifest["writes"]:
        start = resolve(write["at"])
        end = start + len(write["expected"]) // 2
        for instruction in image.function(start):
            if instruction.mnemonic.startswith("j") and instruction.op_str.startswith("0x"):
                if start < int(instruction.op_str, 16) < end:
                    raise ValueError(f"{write['id']}: a branch lands inside the replaced instructions")


def export(image, temporary):
    check_io_registration(image)
    slots = image.imports()
    # The two trampolines sit right before the backend, at the start of its block.
    externals = dict(LUA, original_io=CODE_BASE, original_close=CODE_BASE + 16)
    externals.update({"win_" + name: slots[name] for name in IMPORTS})
    blob, values, (state_rva, state_size), elf = compile_backend(externals, temporary)
    records = relocations(elf)
    functions = {name: (start, size) for name, (start, size, kind) in values.items() if kind.lower() == "t" and size}
    print(f"Compiled backend: {len(blob)} bytes, {len(functions)} functions, {state_size} state bytes", flush=True)
    offset_of = {name: start - CODE_BASE for name, (start, _) in functions.items()}

    package = load.Package("wh3.native-logging", "Buffered native Lua logging",
                           "Script and mod logs are written by a buffered native writer.")
    manifest = package.manifest
    manifest["package"]["version"] = "2.0.0"
    manifest["claims"] = [{"domain": "lua-io-library", "key": "wh3-native-logging-v2"},
                          {"domain": "lua-file-wrapper", "key": BOOTSTRAP_PATH}]
    bootstrap = BOOTSTRAP.read_bytes()
    if b"\r" in bootstrap:
        raise ValueError("the bootstrap must have LF line endings")
    manifest["assets"] = [{"id": "logging_bootstrap", "virtual_path": BOOTSTRAP_PATH,
                           "sha256": hashlib.sha256(bootstrap).hexdigest(), "type": "pack_entry", "required": True}]

    def add(name, rva, kind="start"):
        manifest["symbols"][name] = signature(manifest, image, name, rva, kind)
        return {"symbol": name}

    def offset(name, delta):
        reference = manifest["symbols"][name]
        return {**reference, "offset": reference["offset"] + delta}

    def write(write_id, reference, expected, target_block, target_offset):
        """Replace whole instructions with a jump, padded with NOPs."""
        manifest["writes"].append({"id": write_id, "at": reference, "expected": expected,
                                   "bytes": "e900000000" + "90" * (len(expected) // 2 - 5)})
        manifest["fixups"].append(shared.fixup({"write": write_id}, 1, {"block": target_block, "offset": target_offset}, 5))

    # Lua entry points: a trampoline keeps the 5-byte prolog instruction and continues in the stock function.
    prefix = bytes.fromhex("48895c2408e900000000") + b"\x90" * 6
    code = bytearray(prefix * 2 + blob)
    for name, rva, at, function in (("original_io", IO, 0, "logging_io"), ("original_close", CLOSE, 16, "logging_close")):
        entry = add(name, rva)
        if image.read(rva, 5) != prefix[:5]:
            raise ValueError(f"{name}: unsupported prolog")
        write(name, entry, prefix[:5].hex(), "logging_code", offset_of[function])
        manifest["fixups"].append(shared.fixup({"block": "logging_code"}, at + 6, offset(name, 5), at + 10))

    # Exit paths.
    assembler = load.Assembler()
    stubs = bytearray()
    unwind = bytearray()

    def describe(block_name, begin, end, info):
        unwind.extend(bytes(-len(unwind) % 4))
        at = len(unwind)
        unwind.extend(info)
        manifest["runtime_functions"].append({"begin": {"block": block_name, "offset": begin},
                                              "end": {"block": block_name, "offset": end},
                                              "unwind": {"block": "logging_unwind", "offset": at}})

    def stub(text, targets):
        stubs.extend(b"\xcc" * (-len(stubs) % 16))
        start = len(stubs)
        encoded, fixups, instructions = assembler.stub(text, targets)
        stubs.extend(encoded)
        for at, target, addend, end in fixups:
            manifest["fixups"].append({"kind": "rel32", "at": {"block": "logging_stubs", "offset": start + at},
                                       "target": target, "addend": addend,
                                       "relative_to": {"block": "logging_stubs", "offset": start + end}})
        return start, encoded, instructions

    flush = ({"block": "logging_code", "offset": offset_of["flush_all"]}, 0)
    stop = ({"block": "logging_code", "offset": offset_of["logging_exit"]}, 0)

    # __crtExitProcess(code): push rbx; sub rsp,0x20; mov ebx,ecx
    crt = add("exit_crt", EXIT_CRT, "function")
    if image.read(EXIT_CRT, 8).hex() != "40534883ec208bd9":
        raise ValueError("unexpected CRT exit prolog")
    at, encoded, _ = stub("push rbx\n sub rsp, 0x20\n mov ebx, ecx\n call {flush}\n mov ecx, ebx\n jmp {back}",
                          {"flush": flush, "back": (offset("exit_crt", 8), 0)})
    describe("logging_stubs", at, at + len(encoded), make_unwind(image.md, encoded, 0))
    write("exit_crt_hook", crt, "40534883ec208bd9", "logging_stubs", at)

    # Shutdown routine: mov [rsp+8],rbx; push rdi. rcx and rdx wait in the two free home slots while flushing.
    shutdown = add("exit_shutdown", EXIT_SHUTDOWN, "function")
    if image.read(EXIT_SHUTDOWN, 6).hex() != "48895c240857":
        raise ValueError("unexpected shutdown prolog")
    at, encoded, instructions = stub(
        "mov qword ptr [rsp + 8], rbx\n push rdi\n mov qword ptr [rsp + 0x18], rcx\n mov qword ptr [rsp + 0x20], rdx\n"
        " sub rsp, 0x20\n call {flush}\n add rsp, 0x20\n mov rcx, qword ptr [rsp + 0x18]\n"
        " mov rdx, qword ptr [rsp + 0x20]\n jmp {back}", {"flush": flush, "back": (offset("exit_shutdown", 6), 0)})
    release = next(i for i in instructions if i.mnemonic == "add")
    split = release.address + release.size
    describe("logging_stubs", at, at + split, make_unwind(image.md, encoded[:split], 0))
    describe("logging_stubs", at + split, at + len(encoded), bytes([1, 0, 1, 0, 0, 0x70, 0, 0]))  # rdi pushed
    write("exit_shutdown_hook", shutdown, "48895c240857", "logging_stubs", at)

    # Quit sites: test eax,eax; je not_exit; xor ecx,ecx; call ExitProcess; int3; not_exit:
    for index, (start, site) in enumerate(EXIT_QUIT, 1):
        name = f"exit_quit_{index}"
        add(name, start, "function")
        reference = offset(name, site - start)
        call = image.read(site + 6, 6)
        if image.read(site, 6).hex() != "85c0740933c9" or call[:2] != b"\xff\x15" or \
                site + 12 + struct.unpack_from("<i", call, 2)[0] != slots["ExitProcess"]:
            raise ValueError(f"{name}: unexpected ExitProcess site")
        # logging_exit gets the original call's return address, so the parent's unwind data still describes it.
        at, _, _ = stub("test eax, eax\n je {not_exit}\n xor ecx, ecx\n lea rax, [rip + {after_call}]\n push rax\n jmp {stop}",
                        {"not_exit": ({**reference, "offset": reference["offset"] + 13}, 0),
                         "after_call": ({**reference, "offset": reference["offset"] + 12}, 0), "stop": stop})
        write(name + "_hook", reference, "85c0740933c9", "logging_stubs", at)
        if index == 1:
            manifest["symbols"]["win_ExitProcess"] = shared.relative(
                {**reference, "offset": reference["offset"] + 6}, 2, 6)

    # Lua functions, and each other import decoded from a call site of its own.
    used = {name for _, _, name, _ in records if name.startswith(("lua_", "win_"))}
    for name in sorted(used):
        if name.startswith("lua_"):
            add(name, LUA[name])
        elif name != "win_ExitProcess":
            for rva in import_calls(image, slots[name[4:]]):
                try:
                    add(name + "_call", rva, "callsite")
                except ValueError:
                    continue
                manifest["symbols"][name] = shared.relative({"symbol": name + "_call"}, 2, 6)
                break
            else:
                raise ValueError(f"{name}: no unique import call site")

    # Backend unwind data and relocations.
    instructions = []
    for name, (start, size) in sorted(functions.items(), key=lambda item: item[1][0]):
        body = blob[start - BACKEND_BASE:start - BACKEND_BASE + size]
        decoded = list(image.md.disasm(body, start))
        if sum(insn.size for insn in decoded) != size:
            raise ValueError(f"{name}: incomplete instruction decoding")
        instructions.extend(decoded)
        describe("logging_code", start - CODE_BASE, start - CODE_BASE + size, make_unwind(image.md, body, start))

    consumed = set()
    for position, value, name, addend in records:
        instruction = next((i for i in instructions if i.address <= position and position + 4 <= i.address + i.size), None)
        if instruction is None:
            raise ValueError(f"Relocation outside a decoded instruction: {position:#x}")
        consumed.add(position)
        field = position - CODE_BASE
        if struct.unpack_from("<i", code, field)[0] != value + addend - position:
            raise ValueError("Linked displacement does not agree with ELF relocation")
        end = instruction.address + instruction.size
        correction = addend + end - position
        target = value + correction
        if CODE_BASE <= value < CODE_BASE + len(code):
            if not CODE_BASE <= target < CODE_BASE + len(code):
                raise ValueError("Internal code reference escapes the payload")
            continue  # same-block displacements are invariant under relocation
        if state_rva <= value <= state_rva + state_size:
            state_offset = target - state_rva
            if not 0 <= state_offset <= state_size:
                raise ValueError("State reference escapes the zero block")
            target_ref = {"block": "logging_state", "offset": state_offset}
            correction = 0
        elif name in used:
            target_ref = {"symbol": name}
        else:
            raise ValueError(f"Unaudited backend reference: {name}")
        item = shared.fixup({"block": "logging_code"}, field, target_ref, end - CODE_BASE)
        item["addend"] = correction
        manifest["fixups"].append(item)
        code[field:field + 4] = bytes(4)
    # Every game-relative or state operand must have a retained relocation.
    from capstone.x86 import X86_OP_IMM, X86_OP_MEM, X86_REG_RIP
    for insn in instructions:
        for operand in insn.operands:
            if operand.type == X86_OP_MEM and operand.mem.base == X86_REG_RIP:
                target = insn.address + insn.size + operand.mem.disp
                if not CODE_BASE <= target < CODE_BASE + len(code) and insn.address + insn.disp_offset not in consumed:
                    raise ValueError("RIP-relative operand lacks an ELF relocation")
            if (insn.mnemonic == "call" or insn.mnemonic.startswith("j")) and operand.type == X86_OP_IMM:
                if not CODE_BASE <= operand.imm < CODE_BASE + len(code) and insn.address + insn.imm_offset not in consumed:
                    raise ValueError("External branch lacks an ELF relocation")

    manifest["blocks"] = [load.block("logging_code", code, "rx", 16), load.block("logging_stubs", stubs, "rx", 16),
                          load.block("logging_unwind", unwind, "r", 4),
                          {"id": "logging_state", "size": state_size, "alignment": 32, "protection": "rw",
                           "source": {"zero": True}}]
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, nargs="?", default=shared.GAME / "Warhammer3.exe")
    parser.add_argument("--output", type=Path, default=load.OUTPUT)
    parser.add_argument("--analysis-deps", type=Path)
    args = parser.parse_args()
    if args.analysis_deps:
        sys.path.insert(0, str(args.analysis_deps))
    import capstone

    decoder = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
    decoder.detail = True
    destination = args.output / "native_logging.wh3patch.json"
    image = Image(args.exe, decoder)
    try:
        with tempfile.TemporaryDirectory(prefix="wh3-logger-") as temporary:
            manifest = export(image, Path(temporary))
        # Resolve the result the way the loader does, and check the replaced ranges.
        failures = []
        _, applied = materialize.materialize(args.exe, [(destination, manifest)],
                                             lambda name, message: failures.append(f"{name}: {message}"))
        if failures:
            raise SystemExit("Not exported:\n" + "\n".join(failures))
        check_writes_are_not_branch_targets(image, manifest, applied["wh3.native-logging"].resolve)
    finally:
        image.close()
    args.output.mkdir(parents=True, exist_ok=True)
    destination.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf8", newline="\n")
    print(destination)


if __name__ == "__main__":
    main()
