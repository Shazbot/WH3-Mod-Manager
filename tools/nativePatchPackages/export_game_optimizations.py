#!/usr/bin/env python3
"""Export the "Optimize game" launch packages; never writes an executable or a pack.

Each package finds its code by byte patterns (branch and RIP-relative displacements wildcarded), derives every other
address from matched instructions, and guards the code it calls or relies on. A pattern that is missing or ambiguous,
or a guard or expected byte that differs, skips that package at launch (`on_failure: "warn"`). The RVAs below are used
only here, to read the audited 9.0.6 code; no manifest contains one. Only the audited EXE is accepted.

    python3 -B tools/nativePatchPackages/export_game_optimizations.py [exe] [--output DIR] [--analysis-deps DIR]
"""
import argparse
import bisect
import hashlib
import json
from pathlib import Path
import struct
import sys

import export as shared
import export_load_patches as load
import export_logging
import materialize

AUDITED_SHA256 = "1cc5f0d28af854586e1c66322954bab63b3ce08c3c3cf4121772cbe5a23c4b1e"
ZSTD = Path(__file__).resolve().parent / "zstd"
ZSTD_BLOB_SHA256 = "462e279289039e1fe524ecd3f02da390550def5c2913fe578cbe811b5331b420"
GAME_BASE = {"module": "game", "rva": "0x0"}


class Builder(load.Package):
    """A package being built against the audited image."""

    def __init__(self, image, assembler, package_id, name, description, limitations=None):
        super().__init__(package_id, name, description)
        self.image = image
        self.assembler = assembler
        self.unwind = bytearray()
        self.blocks = []
        if limitations:
            self.manifest["validation"] = {"limitations": limitations}

    # --- addresses -----------------------------------------------------------------------------------------------
    def entry(self, rva):
        """(start, end, unwind info RVA) of the function table entry containing `rva`."""
        entry = self.image.runtime[bisect.bisect_right(self.image.starts, rva) - 1]
        if not entry[0] <= rva < entry[1]:
            raise ValueError(f"{rva:#x} has no function table entry")
        return entry

    def site(self, name, rva, kind="function"):
        """A reference to `rva` through a new unique signature around it."""
        return export_logging.signature(self.manifest, self.image, name, rva, kind)

    def signed(self, name, rva):
        """Signature of the whole function containing `rva`, or of a window around `rva`."""
        for kind in ("function", "callsite", "start"):
            try:
                return self.site(name, rva, kind)
            except (ValueError, StopIteration):
                continue
        raise ValueError(f"{name}: no unique signature")

    def derived(self, instruction_rva, source):
        """Reference to the target of the branch or RIP operand of the instruction at `instruction_rva`.

        `source` is a reference to a signature, at some offset."""
        instruction = next(self.assembler.md.disasm(self.image.read(instruction_rva, 16), instruction_rva))
        base = self.resolve(source)
        if instruction.disp_size == 4 and any(
                op.type == 3 and instruction.reg_name(op.mem.base) == "rip" for op in instruction.operands):
            field, target = instruction.disp_offset, instruction.address + instruction.size + instruction.disp
        else:
            field, target = instruction.imm_offset, instruction.operands[0].imm
            if instruction.imm_size != 4:
                raise ValueError("expected a rel32 branch")
        reference = load.relative(source, instruction_rva - base + field, instruction_rva - base + instruction.size)
        return reference, target

    def resolve(self, reference):
        return materialize.Package(self.image, {**self.manifest, "blocks": []}, 0, 0).resolve(reference)

    # --- guards and writes ---------------------------------------------------------------------------------------
    def callee(self, name, reference, rva, end=None):
        """Guard a derived callee: the bytes up to its first displacement, and a signature of all of it."""
        end = end or self.entry(rva)[1]
        head = bytearray()
        for instruction in self.assembler.md.disasm(self.image.read(rva, end - rva), rva):
            if "rip" in instruction.op_str or instruction.mnemonic == "call" or (
                    instruction.mnemonic.startswith("j") and instruction.size > 2):
                break
            head.extend(instruction.bytes)
        if not head:
            raise ValueError(f"{name}: nothing to guard")
        self.guard(name, reference, head.hex())
        if len(head) < end - rva:
            instructions = list(self.assembler.md.disasm(self.image.read(rva, end - rva), rva))
            pattern = export_logging.pattern_for(instructions)
            try:
                if self.image.signature(pattern) == rva:
                    self.signature(name + "_body", pattern)
                    return
            except ValueError:
                pass
            # Not unique on its own: guard every byte instead.
            self.manifest["guards"][-1]["expected"] = self.image.read(rva, end - rva).hex()

    def write(self, write_id, where, expected, data):
        rva = self.resolve(where)
        if self.image.read(rva, len(data) // 2).hex() != expected:
            raise ValueError(f"{write_id}: unexpected bytes at {rva:#x}")
        self.manifest["writes"].append({"id": write_id, "at": where, "expected": expected, "bytes": data})

    def hook(self, write_id, where, expected, stub):
        """Jump from `where` (whole instructions `expected`) to the code block offset `stub`."""
        rva = self.resolve(where)
        if self.image.read(rva, len(expected) // 2).hex() != expected:
            raise ValueError(f"{write_id}: unexpected bytes at {rva:#x}")
        self.jump(write_id, where, expected, stub)

    def redirect(self, write_id, where, target):
        """Point the `call rel32` at `where` to `target` (a reference)."""
        rva = self.resolve(where)
        expected = self.image.read(rva, 5)
        if expected[0] != 0xE8:
            raise ValueError(f"{write_id}: not a call")
        self.manifest["writes"].append(
            {"id": write_id, "at": where, "expected": expected.hex(), "bytes": "e800000000"})
        self.manifest["fixups"].append({
            "kind": "rel32", "at": {"write": write_id, "offset": 1}, "target": target, "addend": 0,
            "relative_to": {"write": write_id, "offset": 5}})

    # --- code and unwind data ------------------------------------------------------------------------------------
    def assemble(self, text, targets=None):
        """Append a stub; returns (offset in the code block, instructions)."""
        code, fixups, instructions = self.assembler.stub(text, targets or {})
        return self.append(code, fixups), instructions

    def add_unwind(self, data):
        self.unwind.extend(bytes(-len(self.unwind) % 4))
        offset = len(self.unwind)
        self.unwind.extend(data)
        return offset

    def describe(self, begin, end, unwind_offset):
        self.manifest["runtime_functions"].append({
            "begin": {"block": "code", "offset": begin}, "end": {"block": "code", "offset": end},
            "unwind": {"block": "unwind", "offset": unwind_offset}})

    def framed(self, start, instructions, info):
        """Function table entries for each `sub rsp` .. `add rsp`[, pops] stretch of a stub with one prologue."""
        unwind = self.add_unwind(bytes.fromhex(info))
        end = max(i.address + i.size for i in instructions
                  if i.mnemonic == "ret" or i.mnemonic == "pop" or (i.mnemonic == "add" and i.op_str.startswith("rsp")))
        self.describe(start, start + end, unwind)

    def chained(self, begin, end, parent, label):
        """Unwind code block range [begin, end), which runs in the stack frame of the stock function at `parent`.

        `label` is a signature reference to `parent`'s start. The entry is chained to a copy of that function's own
        unwind data, with the stock function's range as the parent, so jumps back into it are not epilogues."""
        start, stop, info = self.entry(parent)
        header = self.image.read(info, 4)
        if header[0] != 1:
            raise ValueError(f"unwind data of {start:#x} has flags; cannot chain to it")
        copy = self.add_unwind(self.image.read(info, 4 + 2 * ((header[2] + 1) & ~1)))
        record = self.add_unwind(bytes([0x21, 0, 0, 0]) + bytes(12))
        base = self.resolve(label)
        if base != start:
            raise ValueError("parent label is not the function start")
        name, offset = label["signature"], label.get("offset", 0)
        for index, target in enumerate((
                {"signature": name, "offset": offset},
                {"signature": name, "offset": offset + stop - start},
                {"block": "unwind", "offset": copy})):
            self.manifest["fixups"].append({
                "kind": "rva32", "at": {"block": "unwind", "offset": record + 4 + 4 * index}, "target": target,
                "addend": 0, "base": GAME_BASE})
        self.describe(begin, end, record)

    def parent_start(self, site_reference, parent):
        start = self.entry(parent)[0]
        return {"signature": site_reference["signature"],
                "offset": site_reference.get("offset", 0) + start - self.resolve(site_reference)}

    def done(self):
        blocks = []
        if self.code:
            blocks.append(load.block("code", self.code, "rx", 64))
        if self.unwind:
            blocks.append(load.block("unwind", self.unwind, "r", 4))
        self.manifest["blocks"] = blocks + self.blocks
        return self.manifest


def block_reference(offset=0):
    """A code block address that can be filled in after the code it points to was appended."""
    return {"block": "code", "offset": offset}


# --- AI: floating-point mode check --------------------------------------------------------------------------------
# The campaign event dispatcher runs this check before and after every script listener and never uses its result.
def fp_check(image, assembler):
    package = Builder(image, assembler, "whmm.ai.fp-check", "Skip the floating-point mode check",
                      "The campaign event dispatcher no longer reads the floating-point settings before and after every "
                      "script listener; the result of that check was never used.")
    site = package.site("dispatcher", 0x2493FD0)
    first = {**site, "offset": site["offset"] + 0x6C}
    second = {**site, "offset": site["offset"] + 0x7D}
    callee, rva = package.derived(0x249403C, site)
    if package.derived(0x249404D, site)[1] != rva:
        raise ValueError("the two checks call different functions")
    for name, where in (("check_before", first), ("check_after", second)):
        expected = image.read(package.resolve(where), 5).hex()
        package.write(name, where, expected, "0f1f440000")
    package.callee("fp_check", callee, rva)
    body = package.signatures_of("fp_check_body")
    calls = [i for i in assembler.md.disasm(image.read(rva, package.entry(rva)[1] - rva), rva) if i.mnemonic == "call"]
    for index, call in enumerate(calls):
        target, target_rva = package.derived(call.address, body)
        package.callee(f"fp_read_{index}", target, target_rva)
    return package.done()


def signatures_of(self, name):
    if not any(item["id"] == name for item in self.manifest["signatures"]):
        raise ValueError(f"missing signature {name}")
    return {"signature": name, "offset": 0}


Builder.signatures_of = signatures_of


# --- AI: sorted lookup --------------------------------------------------------------------------------------------
def sorted_lookup(image, assembler):
    package = Builder(image, assembler, "whmm.ai.sorted-lookup", "Faster sorted lookups",
                      "Halves a search range with a shift instead of a 64-bit division.")
    for name, rva in (("lookup_a", 0x15123A6), ("lookup_b", 0x151245E)):
        site = package.site(name, rva)
        package.write(name, site, "b902000000498bc2489948f7f9", "498bc248d1e80f1f8000000000")
    return package.done()


# --- AI: string filter --------------------------------------------------------------------------------------------
# rcx=rule, rdx=CA string, r8/r9/[rsp+0x28]=other keys; returns al. Leaf: volatile registers and home space only.
TEXT_FILTER = """
 mov r10, qword ptr [rcx + 0x48]
 mov rax, r10
 shr rax, 60
 cmp eax, 8
 je rule_inline
 mov eax, dword ptr [rcx + 0x40]
have_rule:
 test eax, eax
 je rest
 mov qword ptr [rsp + 8], r8
 mov r11, qword ptr [rdx + 8]
 mov r8, r11
 shr r8, 60
 cmp r8d, 8
 je arg_inline
 cmp eax, dword ptr [rdx]
 jne no
bytes:
 mov edx, eax
 cmp edx, 8
 jb tail
words:
 mov r8, qword ptr [r10 + rdx - 8]
 cmp r8, qword ptr [r11 + rdx - 8]
 jne no
 sub rdx, 8
 cmp rdx, 8
 jae words
 test edx, edx
 je equal
 mov r8, qword ptr [r10]
 cmp r8, qword ptr [r11]
 jne no
equal:
 mov r8, qword ptr [rsp + 8]
rest:
 mov rax, qword ptr [rcx + 0x58]
 test rax, rax
 je second
 cmp rax, r8
 jne no
second:
 mov rax, qword ptr [rcx + 0x60]
 test rax, rax
 je third
 cmp rax, r9
 jne no
third:
 mov rax, qword ptr [rcx + 0x50]
 test rax, rax
 je yes
 cmp rax, qword ptr [rsp + 0x28]
 je yes
no:
 xor eax, eax
 ret
yes:
 mov eax, 1
 ret
rule_inline:
 shr r10, 56
 and r10d, 15
 mov eax, r10d
 lea r10, [rcx + 0x40]
 jmp have_rule
arg_inline:
 shr r11, 56
 and r11d, 15
 cmp r11d, eax
 jne no
 mov r11, rdx
 jmp bytes
tail:
 movzx r8d, byte ptr [r10 + rdx - 1]
 cmp r8b, byte ptr [r11 + rdx - 1]
 jne no
 dec edx
 jne tail
 jmp equal
"""


def string_guards(package, view_call, view_source, compare_call, compare_source):
    """The two string helpers whose layout the inline comparisons replace: (data, length) view and equality."""
    view, view_rva = package.derived(view_call, view_source)
    compare, compare_rva = package.derived(compare_call, compare_source)
    package.callee("string_view", view, view_rva, view_rva + 0x49)
    package.callee("string_differs", compare, compare_rva)


def text_filter(image, assembler):
    package = Builder(image, assembler, "whmm.ai.text-filter", "Faster AI rule filter",
                      "Compares the rule name in registers instead of through temporaries that stall the CPU.")
    site = package.site("filter", 0x2ADCF70)
    calls = [i for i in image.function(0x2ADCF70) if i.mnemonic == "call"]
    view = [i for i in calls if i.operands[0].imm == 0x4DC480]
    compare = [i for i in calls if i.operands[0].imm == 0x4D0B70]
    string_guards(package, view[0].address, site, compare[0].address, site)
    start, _ = package.assemble(TEXT_FILTER)
    package.hook("filter", site, "4c8bdc49895b08", start)
    return package.done()


# Replaces the two temporaries, the copy and the compare call of one loop element. r13 = searched string, r15 = element
# (its string at +0x10). Only volatile registers, no stack use.
TEXT_COMPARE = """
 mov r8, qword ptr [r13 + 8]
 mov rax, r8
 shr rax, 60
 cmp eax, 8
 je a_inline
 mov eax, dword ptr [r13]
 jmp a_done
a_inline:
 shr r8, 56
 and r8d, 15
 mov eax, r8d
 mov r8, r13
a_done:
 mov r9, qword ptr [r15 + 0x18]
 mov rdx, r9
 shr rdx, 60
 cmp edx, 8
 je b_inline
 mov edx, dword ptr [r15 + 0x10]
 jmp b_done
b_inline:
 shr r9, 56
 and r9d, 15
 mov edx, r9d
 lea r9, [r15 + 0x10]
b_done:
 cmp eax, edx
 jne differ
 cmp eax, 8
 jb bytes
words:
 mov rcx, qword ptr [r8 + rax - 8]
 cmp rcx, qword ptr [r9 + rax - 8]
 jne differ
 sub rax, 8
 cmp rax, 8
 jae words
 test eax, eax
 je equal
 mov rcx, qword ptr [r8]
 cmp rcx, qword ptr [r9]
 jne differ
equal:
 jmp {same}
bytes:
 test eax, eax
 je equal
 movzx ecx, byte ptr [r8 + rax - 1]
 cmp cl, byte ptr [r9 + rax - 1]
 jne differ
 dec eax
 jmp bytes
differ:
 jmp {different}
"""


def text_compare(image, assembler):
    package = Builder(image, assembler, "whmm.ai.text-compare", "Faster AI name comparison",
                      "Compares two names in registers instead of through temporaries that stall the CPU.")
    site = package.site("lookup_by_name", 0x2D6ADAC)
    base = site["offset"]

    def here(offset):
        return {**site, "offset": base + offset}

    string_guards(package, 0x2D6AE18, site, 0x2D6AE42, site)
    start, _ = package.assemble(TEXT_COMPARE, {
        "same": (here(0x2D6AE4B - 0x2D6ADAC), 0), "different": (here(0x2D6AE97 - 0x2D6ADAC), 0)})
    end = len(package.code)
    package.chained(start, end, 0x2D6ADAC, site)
    package.hook("compare_names", here(0x2D6AE11 - 0x2D6ADAC), "488d55e7498bcd", start)
    return package.done()


# --- AI: pool free ------------------------------------------------------------------------------------------------
# rcx = pool, rdx = address. A slot only ever holds the base of a chunk that was found in that pool's list, or 0.
# r8 = the chunk for the stock code at `found`; `missing` is the stock "not in this pool" code.
POOL_SEARCH = """
 mov r10, rdx
 mov rdx, rcx
 mov ecx, dword ptr [rdx + 0x50]
 shl ecx, SHIFT
 mov r9, r10
 shr r9, GRAN
 and r9d, 4095
 lea r11, [rip + {table}]
 mov r8, qword ptr [r11 + r9*8]
 mov rax, r10
 sub rax, r8
 cmp rax, rcx
 jae second
 test r8, r8
 jne hit
second:
 xor r9d, 1
 mov r8, qword ptr [r11 + r9*8]
 mov rax, r10
 sub rax, r8
 cmp rax, rcx
 jae walk
 test r8, r8
 jne hit
walk:
 mov r8, qword ptr [rdx + 0x48]
 jmp check
next:
 mov r8, qword ptr [r8 + 8]
check:
 test r8, r8
 je none
 mov rax, qword ptr [r8]
 cmp r10, rax
 jb next
 add rax, rcx
 cmp r10, rax
 jae next
 mov rax, qword ptr [r8]
 xor r9d, 1
 mov r8, qword ptr [r11 + r9*8]
 mov qword ptr [r11 + r9*8], rax
 xor r9d, 1
 mov qword ptr [r11 + r9*8], r8
hit:
 jmp {found}
none:
 jmp {missing}
"""
# The pool reset after it detached its chunk list (r14) and before it frees the first chunk: forget every slot.
# rax and rdx are dead here.
POOL_CLEAR = """
 test r14, r14
 je nothing
 lea rdx, [rip + {tables}]
 xor eax, eax
again:
 mov qword ptr [rdx + rax*8], 0
 inc eax
 cmp eax, 12288
 jne again
 jmp {free}
nothing:
 jmp {empty}
"""


def pool_free(image, assembler):
    package = Builder(image, assembler, "whmm.ai.pool-free", "Faster pool free",
                      "Remembers which chunk of a small-object pool covers an address instead of walking the list.")
    for index, (function, shift, gran) in enumerate(((0x2A8F31C, 5, 16), (0x2A8E470, 4, 16), (0x2A8E354, 3, 8))):
        size = 1 << shift
        site = package.site(f"pool_free_{size}", function)
        base = site["offset"]
        start, _ = package.assemble(POOL_SEARCH.replace("SHIFT", str(shift)).replace("GRAN", str(gran)), {
            "table": ({"block": "tables", "offset": index * 0x8000}, 0),
            "found": ({**site, "offset": base + 0x33}, 0), "missing": ({**site, "offset": base + 0x2C}, 0)})
        package.chained(start, len(package.code), function, site)
        package.hook(f"search_{size}", {**site, "offset": base + 4}, "4c8b41484c8bd2488bd1", start)
    site = package.site("pool_reset", 0x2A90A9C)
    base = site["offset"]
    start, _ = package.assemble(POOL_CLEAR, {
        "tables": ({"block": "tables", "offset": 0}, 0),
        "free": ({**site, "offset": base + 0x2A90AD5 - 0x2A90A9C}, 0),
        "empty": ({**site, "offset": base + 0x2A90AF1 - 0x2A90A9C}, 0)})
    package.chained(start, len(package.code), 0x2A90A9C, site)
    package.hook("clear", {**site, "offset": base + 0x2A90AD0 - 0x2A90A9C}, "4d85f6741c", start)
    package.blocks.append({"id": "tables", "size": 0x18000, "alignment": 16, "protection": "rw",
                           "source": {"zero": True}})
    return package.done()


# --- AI: trade prices ---------------------------------------------------------------------------------------------
# The trade price update (at every faction's round start) walks all factions once per resource and adds up an integer
# per faction and resource. The new code walks the factions once and fills all sums.
# Why this is safe: the sums are 32-bit integers added mod 2^32, so their order does not matter. The only thing the
# per-faction function writes is its own cache slot (when it holds -1), which gets the same value whenever it is first
# asked for, because the loop writes only the price records. The float steps that turn a sum into a price are the stock
# instructions in the stock order (the AI uses the prices; do not simplify them). With more than 256 resources the
# stock loop runs.
# In the stock frame: r14 = trade system, r13 = world, r12d = resources (> 0), ecx = scale, r15d = amount added to
# every sum, [rbp-0x18] = percent per faction. All are only read.
TRADE = """
 cmp r12d, 256
 ja stock
 call {sums}
 jmp {done}
stock:
 mov eax, ecx
 xorps xmm2, xmm2
 jmp {loop}
"""
# rsp+0x20: 256 sums. rsi, rdi and rbx are redefined by the stock code after `done`; the pushes keep them anyway.
SUMS = """
 push rbx
 push rsi
 push rdi
 push rbp
 sub rsp, 0x428
 mov ebx, ecx
 mov r10, qword ptr [rbp - 0x18]
 lea rdi, [rsp + 0x20]
 mov ecx, r12d
 xor eax, eax
 rep stosd dword ptr [rdi], eax
 mov rsi, qword ptr [r13 + 0xa8]
 mov eax, dword ptr [r13 + 0xa4]
 lea rdi, [rsi + rax*8]
 cmp rsi, rdi
 je prices
faction:
 mov rcx, qword ptr [rsi]
 cmp byte ptr [rcx + 0x10c0], 0
 jne next
 mov edx, dword ptr [rcx + 8]
 dec edx
 movd xmm1, dword ptr [r10 + rdx*4]
 cvtdq2ps xmm1, xmm1
 mulss xmm1, dword ptr [rip + {per_percent}]
 addss xmm1, dword ptr [rip + {base}]
 mov r11, qword ptr [rcx + 0x1b90]
 xor edx, edx
resource:
 mov eax, dword ptr [r11 + rdx*4]
 cmp eax, -1
 je fill
have:
 xorps xmm0, xmm0
 cvtsi2ss xmm0, rax
 movaps xmm3, xmm1
 mulss xmm3, xmm0
 cvttss2si rax, xmm3
 add dword ptr [rsp + rdx*4 + 0x20], eax
 inc edx
 cmp edx, r12d
 jne resource
next:
 add rsi, 8
 cmp rsi, rdi
 jne faction
prices:
 mov eax, ebx
 xorps xmm2, xmm2
 cvtsi2ss xmm2, rax
 xor esi, esi
price:
 mov rdi, qword ptr [r14 + 0xf0]
 lea rbx, [rsi + rsi*2]
 mov eax, dword ptr [rsp + rsi*4 + 0x20]
 movss xmm1, dword ptr [rdi + rbx*8 + 4]
 add eax, r15d
 ucomiss xmm1, dword ptr [rip + {unpriced}]
 jne known
 mov ecx, eax
 xorps xmm1, xmm1
 imul ecx, dword ptr [rdi + rbx*8 + 8]
 cvtsi2ss xmm1, rcx
 divss xmm1, xmm2
 movss dword ptr [rdi + rbx*8 + 4], xmm1
known:
 movaps xmm0, xmm2
 mulss xmm0, xmm1
 xorps xmm1, xmm1
 cvtsi2ss xmm1, rax
 divss xmm0, xmm1
 call {to_count}
 mov ecx, 1
 cmp eax, ecx
 cmova ecx, eax
 mov eax, dword ptr [rdi + rbx*8 + 0xc]
 inc esi
 lea ecx, [rcx + rax*4]
 mov eax, 0xcccccccd
 mul ecx
 shr edx, 2
 mov dword ptr [rdi + rbx*8 + 8], edx
 cmp esi, r12d
 jne price
 add rsp, 0x428
 pop rbp
 pop rdi
 pop rsi
 pop rbx
 ret
fill:
 mov r8, qword ptr [rcx + 0xf40]
 mov eax, dword ptr [rcx + 0xf3c]
 lea r9, [r8 + rax*8]
 xor eax, eax
more:
 cmp r8, r9
 je filled
 mov rbp, qword ptr [r8]
 mov rbp, qword ptr [rbp]
 mov rbp, qword ptr [rbp + 0x158]
 add eax, dword ptr [rbp + rdx*4]
 add r8, 8
 jmp more
filled:
 mov dword ptr [r11 + rdx*4], eax
 jmp have
"""
UNWIND_SUMS = "010b06000b0185000450037002600130"  # push rbx, rsi, rdi, rbp; sub rsp, 0x428


def trade_prices(image, assembler):
    package = Builder(image, assembler, "whmm.ai.trade-prices", "Faster trade price update",
                      "Adds up every faction's resources in one pass over the factions instead of one per resource.")
    function, hook_at = 0x23EFD24, 0x23EFE4E
    site = package.site("trade_prices", hook_at, "function")

    def here(rva):
        return {**site, "offset": site["offset"] + rva - hook_at}

    # The constants and the helpers whose work SUMS does inline, all reached from matched instructions.
    by_resource, by_resource_rva = package.derived(0x23EFE79, site)
    package.callee("sum_by_resource", by_resource, by_resource_rva)
    per_faction, per_faction_rva = package.derived(0x2385C1A, by_resource)
    package.callee("faction_resource", per_faction, per_faction_rva)
    per_percent, _ = package.derived(0x26E06CF, per_faction)
    base, _ = package.derived(0x26E06D7, per_faction)
    unpriced, _ = package.derived(0x23EFE87, site)
    to_count, _ = package.derived(0x23EFEBC, site)
    package.guard("float_to_count", to_count, "0f2f05")  # comiss: a leaf, called as the stock loop calls it

    sums_start, instructions = package.assemble(SUMS, {
        "per_percent": (per_percent, 0), "base": (base, 0), "unpriced": (unpriced, 0), "to_count": (to_count, 0)})
    package.describe(sums_start, len(package.code), package.add_unwind(bytes.fromhex(UNWIND_SUMS)))
    start, _ = package.assemble(TRADE, {"sums": (block_reference(sums_start), 0), "done": (here(0x23EFEEB), 0),
                                        "loop": (here(0x23EFE53), 0)})
    package.chained(start, len(package.code), function, package.parent_start(site, function))
    package.hook("trade_prices", here(hook_at), "8bc10f57d2", start)
    return package.done()


# --- AI: list erase -----------------------------------------------------------------------------------------------
# Erasing from a hash list scans its buckets backwards while the previous bucket holds the node. The new code compares
# eight at a time and ends at the same bucket.
# Why this is safe: it reads only buckets the stock loop would read (never below the first one), and like the stock code
# changes only rbx, rax and the flags. No XMM or other register, because callers may rely on what this function leaves
# alone.
SCAN = """
wide:
 lea rax, [r10 + 64]
 cmp rbx, rax
 jb one
 cmp qword ptr [rbx - 8], rdi
 jne one
 cmp qword ptr [rbx - 16], rdi
 jne one
 cmp qword ptr [rbx - 24], rdi
 jne one
 cmp qword ptr [rbx - 32], rdi
 jne one
 cmp qword ptr [rbx - 40], rdi
 jne one
 cmp qword ptr [rbx - 48], rdi
 jne one
 cmp qword ptr [rbx - 56], rdi
 jne one
 cmp qword ptr [rbx - 64], rdi
 jne one
 sub rbx, 64
 jmp wide
one:
 cmp rbx, r10
 je out
 cmp qword ptr [rbx - 8], rdi
 jne out
 add rbx, -8
 jmp one
out:
 jmp {exit}
"""


def list_erase(image, assembler):
    package = Builder(image, assembler, "whmm.ai.list-erase", "Faster hash list erase",
                      "Scans the buckets of an erased entry eight at a time.")
    function, hook_at = 0x2AD0D28, 0x2AD0D6F
    site = package.site("list_erase", hook_at, "function")

    def here(rva):
        return {**site, "offset": site["offset"] + rva - hook_at}

    start, _ = package.assemble(SCAN, {"exit": (here(0x2AD0D80), 0)})
    package.chained(start, len(package.code), function, package.parent_start(site, function))
    package.hook("list_erase", here(hook_at), "493bda740c", start)
    return package.done()


# --- AI: per-thread small blocks ----------------------------------------------------------------------------------
CAP = 1024
KEY = 0x9D3C5A71E4B6F283
# State block at rw "state": +0 init (0 none, 1 initialising, 2 ready, 3 off), +4 TLS index.
# A thread's TlsSlots value: 0 nothing yet, 1 closed (creating, failed or detached), else its 8 lists of
# {head, count} (128 bytes from the stock malloc).
SMALL_MALLOC = """
 cmp rcx, 136
 ja {stock_malloc}
 cmp dword ptr [rip + {init}], 2
 jne {start}
 mov eax, dword ptr [rip + {index}]
 mov rax, qword ptr gs:[rax*8 + 0x1480]
 cmp rax, 1
 jb {create}
 je {stock_malloc}
 lea edx, [rcx + 0x17]
 shr edx, 4
 cmp edx, 2
 adc edx, 0
 shl edx, 4
 lea r8, [rax + rdx - 32]
 mov rax, qword ptr [r8]
 test rax, rax
 je {stock_malloc}
 mov r9, qword ptr [rax]
 mov qword ptr [r8], r9
 dec dword ptr [r8 + 8]
 and qword ptr [rax + 8], 0
 ret
"""
SMALL_START = """
 cmp dword ptr [rip + {init}], 0
 jne {stock_malloc}
 xor eax, eax
 mov edx, 1
 lock cmpxchg dword ptr [rip + {init}], edx
 jne {stock_malloc}
 jmp {allocate_index}
"""
SMALL_INDEX = """
 sub rsp, 0x28
 mov qword ptr [rsp + 0x20], rcx
 call qword ptr [rip + {tls_alloc}]
 mov edx, 3
 cmp eax, 64
 jae off
 mov dword ptr [rip + {index}], eax
 mov edx, 2
off:
 mov dword ptr [rip + {init}], edx
 mov rcx, qword ptr [rsp + 0x20]
 add rsp, 0x28
 jmp {malloc_entry}
"""
# The slot reads "closed" while the state is allocated; the block is zeroed before it is published.
SMALL_CREATE = """
 sub rsp, 0x28
 mov qword ptr [rsp + 0x20], rcx
 mov eax, dword ptr [rip + {index}]
 mov qword ptr gs:[rax*8 + 0x1480], 1
 mov ecx, 128
 call {stock_malloc}
 test rax, rax
 je failed
 xor edx, edx
zero:
 mov qword ptr [rax + rdx*8], 0
 inc edx
 cmp edx, 16
 jne zero
 mov edx, dword ptr [rip + {index}]
 mov qword ptr gs:[rdx*8 + 0x1480], rax
 mov rcx, qword ptr [rsp + 0x20]
 add rsp, 0x28
 jmp {malloc_entry}
failed:
 mov edx, dword ptr [rip + {index}]
 mov qword ptr gs:[rdx*8 + 0x1480], 0
 mov rcx, qword ptr [rsp + 0x20]
 add rsp, 0x28
 jmp {stock_malloc}
"""
# The same tests as the stock free before it keeps a block: a plain in-use block of 32..144 bytes above `least`.
SMALL_FREE = """
 test rcx, rcx
 je done
 lea rdx, [rcx - 16]
 cmp rdx, qword ptr [rip + {least}]
 jb slow
 mov rax, qword ptr [rcx - 8]
 mov r9, rax
 and r9, -8
 lea r8, [r9 - 32]
 cmp r8, 112
 ja slow
 test al, 8
 jne slow
 test al, 2
 je slow
 test byte ptr [rdx + r9 + 8], 1
 je slow
 movabs r8, KEY
 xor r8, rcx
 KEYCHECK
 cmp dword ptr [rip + {init}], 2
 jne slow
 mov eax, dword ptr [rip + {index}]
 mov rax, qword ptr gs:[rax*8 + 0x1480]
 cmp rax, 1
 jbe slow
 lea rdx, [rax + r9 - 32]
 cmp dword ptr [rdx + 8], CAPACITY
 jae slow
 mov rax, qword ptr [rdx]
 mov qword ptr [rcx], rax
 mov qword ptr [rcx + 8], r8
 mov qword ptr [rdx], rcx
 inc dword ptr [rdx + 8]
done:
 ret
slow:
 jmp {stock_free}
"""
# The stock free from its start: its two replaced instructions, then the rest of it.
SMALL_STOCK_FREE = """
 sub rsp, 0x58
 test rcx, rcx
 jmp {back}
"""
SMALL_EXIT = """
 cmp edx, 3
 jne {replay}
 cmp dword ptr [rip + {init}], 2
 jne {replay}
 jmp {flush}
"""
# Thread detach: close the cache first, so that the destructors the callback runs next free through the stock code.
SMALL_FLUSH = """
 push rbx
 push rsi
 push rdi
 sub rsp, 0x40
 mov qword ptr [rsp + 0x20], rcx
 mov qword ptr [rsp + 0x28], rdx
 mov qword ptr [rsp + 0x30], r8
 mov eax, dword ptr [rip + {index}]
 mov rbx, qword ptr gs:[rax*8 + 0x1480]
 mov qword ptr gs:[rax*8 + 0x1480], 1
 cmp rbx, 1
 jbe done
 xor edi, edi
class_loop:
 mov rsi, qword ptr [rbx + rdi]
block_loop:
 test rsi, rsi
 je next_class
 mov rcx, rsi
 mov rsi, qword ptr [rsi]
 mov qword ptr [rcx + 8], 0
 call {stock_free}
 jmp block_loop
next_class:
 add edi, 16
 cmp edi, 128
 jne class_loop
 mov rcx, rbx
 call {stock_free}
done:
 mov rcx, qword ptr [rsp + 0x20]
 mov rdx, qword ptr [rsp + 0x28]
 mov r8, qword ptr [rsp + 0x30]
 add rsp, 0x40
 pop rdi
 pop rsi
 pop rbx
 jmp {replay}
"""
SMALL_REPLAY = """
 mov rax, rsp
 mov qword ptr [rax + 8], rbx
 jmp {back}
"""
UNWIND_SUB28 = "0104010004420000"  # sub rsp, 0x28
UNWIND_FLUSH = "010704000772037002600130"  # push rbx, rsi, rdi; sub rsp, 0x40
BROKEN = ("", "nocap", "class", "count", "pop", "noclear", "nokey", "noexit")


def small_blocks(image, assembler, broken=""):
    """`broken` builds the variants the fixture must reject; only "" is ever exported."""
    if broken not in BROKEN:
        raise ValueError(broken)
    package = Builder(
        image, assembler, "whmm.ai.small-blocks", "Per-thread cache of small allocations",
        "Each thread keeps freed blocks of up to 144 bytes and reuses them without taking the heap lock.",
        "A thread that only frees keeps nothing. TerminateThread leaves that thread's kept blocks allocated. "
        "Needs a TLS index below 64; otherwise the cache stays off.")
    wrapper = package.site("alloc_wrapper", 0x4D58F0)
    free = package.site("heap_free", 0x52EEB0)
    detach = package.site("tls_destructors", 0x111BC38)
    call = 0x4D591C
    stock_malloc, malloc_rva = package.derived(call, wrapper)
    least, _ = package.derived(0x52EEF3, free)
    package.callee("stock_malloc", stock_malloc, malloc_rva)
    for kind_rva in (0x88F2BC, 0x949D10):
        try:
            tls_wrapper = package.site("tls_alloc_wrapper", kind_rva)
            break
        except ValueError:
            continue
    else:
        raise ValueError("no unique TlsAlloc caller")
    call_at = next(i.address for i in image.function(kind_rva) if i.mnemonic == "call")
    tls_alloc, slot = package.derived(call_at, tls_wrapper)
    if image.imports().get("TlsAlloc") != slot:
        raise ValueError("not the TlsAlloc import slot")

    labels = {name: block_reference() for name in (
        "malloc_entry", "start", "allocate_index", "create", "stock_free", "flush", "replay", "free_entry", "exit")}
    state = {"init": ({"block": "state", "offset": 0}, 0), "index": ({"block": "state", "offset": 4}, 0)}
    known = {**state, "stock_malloc": (stock_malloc, 0), "tls_alloc": (tls_alloc, 0), "least": (least, 0),
             **{name: (reference, 0) for name, reference in labels.items()}}

    def add(label, text, targets=None):
        used = {name: value for name, value in {**known, **(targets or {})}.items() if "{" + name + "}" in text}
        start, instructions = package.assemble(text, used)
        if label:
            labels[label]["offset"] = start
        return start, instructions

    malloc_text, free_text, exit_text = SMALL_MALLOC, SMALL_FREE, SMALL_FLUSH

    def replaced(text, old, new):
        if old not in text:
            raise ValueError("broken variant does not apply: " + old)
        return text.replace(old, new, 1)

    if broken == "class":
        malloc_text = replaced(malloc_text, "cmp rcx, 136", "cmp rcx, 140")
        malloc_text = replaced(malloc_text, "lea edx, [rcx + 0x17]", "lea edx, [rcx + 0x13]")
    if broken == "count":
        free_text = replaced(free_text, " inc dword ptr [rdx + 8]\n", "")
    if broken == "pop":
        malloc_text = replaced(malloc_text, " mov qword ptr [r8], r9\n", "")
    if broken == "noclear":
        malloc_text = replaced(malloc_text, " and qword ptr [rax + 8], 0\n", "")
    free_text = free_text.replace("KEY\n", f"{KEY:#x}\n").replace(
        " KEYCHECK\n", "" if broken == "nokey" else " cmp qword ptr [rcx + 8], r8\n je done\n")
    free_text = free_text.replace("CAPACITY", "0x7fffffff" if broken == "nocap" else str(CAP))

    add("malloc_entry", malloc_text)
    add("start", SMALL_START)
    for label, text, info in (("allocate_index", SMALL_INDEX, UNWIND_SUB28), ("create", SMALL_CREATE, UNWIND_SUB28)):
        start, instructions = add(label, text)
        unwind = package.add_unwind(bytes.fromhex(info))
        epilogues = [i for i in instructions if i.mnemonic == "add" and i.op_str == "rsp, 0x28"]
        # A function table entry for each path that ends in "add rsp; jmp"; the jumps themselves are outside.
        begin = 0
        for index, epilogue in enumerate(epilogues):
            end = epilogue.address + epilogue.size
            if index == 0:
                package.describe(start, start + end, unwind)
            else:  # reached by a branch with the frame already set up
                body = package.add_unwind(bytes([1, 0, 1, 0, 0, 0x42, 0, 0]))
                package.describe(start + begin, start + end, body)
            jump = next(i for i in instructions if i.address == end)
            begin = jump.address + jump.size
    add("free_entry", free_text)
    stock, instructions = add("stock_free", SMALL_STOCK_FREE, {"back": ({**free, "offset": free["offset"] + 7}, 0)})
    package.chained(stock + instructions[1].address, len(package.code), 0x52EEB0,
                    package.parent_start(free, 0x52EEB0))
    add("exit", SMALL_EXIT)
    start, instructions = add("flush", exit_text)
    package.framed(start, instructions, UNWIND_FLUSH)
    add("replay", SMALL_REPLAY, {"back": ({**detach, "offset": detach["offset"] + 7}, 0)})

    package.redirect("cache_malloc", {**wrapper, "offset": wrapper["offset"] + call - 0x4D58F0},
                     block_reference(labels["malloc_entry"]["offset"]))
    package.hook("cache_free", free, "4883ec584885c9", labels["free_entry"]["offset"])
    if broken != "noexit":
        package.hook("thread_exit", detach, "488bc448895808", labels["exit"]["offset"])
    package.blocks.append({"id": "state", "size": 16, "alignment": 16, "protection": "rw", "source": {"zero": True}})
    return package.done()


# --- mimalloc -----------------------------------------------------------------------------------------------------
# Loads tools/mimalloc/WHMMMimalloc.dll on the first allocation and sends the game's general allocator to it. Off unless
# the user turns it on. It patches the same places as the small-block cache, so WHMM never adds both.
# State block: +0 free, +8 malloc, +16 realloc (0: use the stock code), +24 0 until a thread started loading the DLL.
# `dll_path` is empty here; WHMM writes the UTF-16 path at launch (`mimalloc_manifest` in launch_packs.rs).
MIMALLOC_PATH_BYTES = 2080
MIMALLOC_MALLOC = """
 mov rax, qword ptr [rip + {malloc_slot}]
 test rax, rax
 je {first}
 jmp rax
"""
MIMALLOC_FIRST = """
 cmp dword ptr [rip + {started}], 0
 jne {stock_malloc}
 xor eax, eax
 mov edx, 1
 lock cmpxchg dword ptr [rip + {started}], edx
 jne {stock_malloc}
 jmp {attach}
"""
# If anything fails the pointers stay 0 and the stock allocator goes on.
MIMALLOC_ATTACH = """
 sub rsp, 0x28
 mov qword ptr [rsp + 0x20], rcx
 lea rcx, [rip + {path}]
 call qword ptr [rip + {load_library}]
 test rax, rax
 je failed
 mov rcx, rax
 lea rdx, [rip + {name}]
 call qword ptr [rip + {get_address}]
 test rax, rax
 je failed
 lea rcx, [rip + {free_slot}]
 lea rdx, [rip + {stock_free}]
 lea r8, [rip + {stock_resize}]
 call rax
failed:
 mov rcx, qword ptr [rsp + 0x20]
 add rsp, 0x28
 jmp {malloc_entry}
"""
MIMALLOC_FREE = """
 mov rax, qword ptr [rip + {free_slot}]
 test rax, rax
 je {stock_free}
 jmp rax
"""
MIMALLOC_REALLOC = """
 mov rax, qword ptr [rip + {realloc_slot}]
 test rax, rax
 je {stock_resize}
 jmp rax
"""
# The end of the fiber constructor, plus the saved SubSystemTib field (+0xb8) that stock leaves unset: in reused memory
# the leftover value crashed 9.0.5 inside ntdll.
MIMALLOC_FIBER = """
 mov rcx, 1
 mov qword ptr [rax], rcx
 mov qword ptr [rax + 0xb8], 0
 ret
"""


def mimalloc(image, assembler):
    package = Builder(
        image, assembler, "whmm.mimalloc", "mimalloc memory allocator",
        "Replaces the game's general memory allocator with mimalloc 3.6.1, loaded from WHMM's own folder.",
        "Experimental. If the DLL cannot be loaded the stock allocator stays. Stock ignores a second free of the same "
        "block; mimalloc does not check for it.")
    wrapper = package.site("alloc_wrapper", 0x4D58F0)
    free = package.site("heap_free", 0x52EEB0)
    resize_call = package.site("resize_call", 0x17AF64E, "start")
    fiber = package.site("fiber_constructor", 0x7EDD030, "function")
    malloc_call = {**wrapper, "offset": wrapper["offset"] + 0x4D591C - 0x4D58F0}
    stock_malloc, malloc_rva = package.derived(0x4D591C, wrapper)
    package.callee("stock_malloc", stock_malloc, malloc_rva)
    stock_resize, resize_rva = package.derived(0x17AF64E, resize_call)
    package.callee("stock_resize", stock_resize, resize_rva)
    library_call, address_call = 0x6B8DCB, 0x110C53
    load_library, library_slot = package.derived(library_call, package.site("load_library", library_call, "callsite"))
    get_address, address_slot = package.derived(address_call, package.site("get_address", address_call, "callsite"))
    imports = image.imports()
    if (imports.get("LoadLibraryW"), imports.get("GetProcAddress")) != (library_slot, address_slot):
        raise ValueError("not the LoadLibraryW/GetProcAddress import slots")

    malloc_entry, first, attach, stock_free, name = (block_reference() for _ in range(5))
    slot = {key: ({"block": "state", "offset": offset}, 0) for key, offset in
            (("free_slot", 0), ("malloc_slot", 8), ("realloc_slot", 16), ("started", 24))}
    malloc_entry["offset"], _ = package.assemble(
        MIMALLOC_MALLOC, {"malloc_slot": slot["malloc_slot"], "first": (first, 0)})
    free_entry, _ = package.assemble(MIMALLOC_FREE, {"free_slot": slot["free_slot"], "stock_free": (stock_free, 0)})
    realloc_entry, _ = package.assemble(
        MIMALLOC_REALLOC, {"realloc_slot": slot["realloc_slot"], "stock_resize": (stock_resize, 0)})
    stock_free["offset"], instructions = package.assemble(
        SMALL_STOCK_FREE, {"back": ({**free, "offset": free["offset"] + 7}, 0)})
    package.chained(stock_free["offset"] + instructions[1].address, len(package.code), 0x52EEB0,
                    package.parent_start(free, 0x52EEB0))
    first["offset"], _ = package.assemble(
        MIMALLOC_FIRST, {"started": slot["started"], "stock_malloc": (stock_malloc, 0), "attach": (attach, 0)})
    attach["offset"], instructions = package.assemble(MIMALLOC_ATTACH, {
        "path": ({"block": "dll_path", "offset": 0}, 0), "load_library": (load_library, 0), "name": (name, 0),
        "get_address": (get_address, 0), "free_slot": slot["free_slot"], "stock_free": (stock_free, 0),
        "stock_resize": (stock_resize, 0), "malloc_entry": (malloc_entry, 0)})
    package.framed(attach["offset"], instructions, UNWIND_SUB28)
    fiber_end, _ = package.assemble(MIMALLOC_FIBER)
    name["offset"] = package.append(b"WhmmMimallocAttach\0", [])

    package.redirect("malloc_call", malloc_call, malloc_entry)
    package.redirect("resize_call", resize_call, block_reference(realloc_entry))
    package.hook("free_entry", free, "4883ec584885c9", free_entry)
    package.hook("fiber_end", {**fiber, "offset": fiber["offset"] + 0x7EDD085 - 0x7EDD030}, "48c7c101000000488908c3", fiber_end)
    package.blocks += [
        {"id": "state", "size": 32, "alignment": 16, "protection": "rw", "source": {"zero": True}},
        {"id": "dll_path", "size": MIMALLOC_PATH_BYTES, "alignment": 16, "protection": "r", "source": {"zero": True}}]
    return package.done()


# --- load: read files ---------------------------------------------------------------------------------------------
# A pack entry is used through a file mapping; what is not in RAM comes in as many small blocking page faults. Before
# the view of an entry of 40 KB to 64 MB is made (both calls of the view function), the new code reads exactly the
# entry's bytes with ordinary ReadFile calls, 1 MB at a time, into a scratch buffer and throws them away. Windows keeps
# them in its file cache, which the mapping shares, so the stock code then finds them in RAM.
# Why this is safe: both paths end by jumping to the stock view function with its original four arguments and stack, so
# the game maps the same range, sees the same data and runs in the same order. Every failure just means no read. Only
# packs (the reader borrows the pack's handle; bit 0 of its flags is clear), only on an SSD (the game's own check), not
# when less than 64 KB of a compressed entry is wanted, at most 8 reads at a time. The game's pack handle is
# unbuffered, so one buffered handle per pack is made with ReOpenFile and kept until the game ends; it shares read,
# write and delete, so it blocks nothing.
# Arguments of the view function: rcx = reader {+4 flags, +8 file, +0x10 mapping}, rdx = place for the result,
# r8 = offset in the pack, r9 = bytes. At the packed site r14 = request {bytes (0 = all), offset}.
# The Windows functions are looked up once through the game's GetModuleHandleA/GetProcAddress. Threads can get there
# together: each stores the same pointers and only then the ready flag (x86 keeps the order of stores), so a thread
# that sees 1 sees all of them. 2 means one is missing; it is never written over 1, and no pointer is stored then.
READ_TABLE, READ_SLOTS, READ_CHUNK = 512, 8, 0x100000
# data block: READ_TABLE x {pack handle, its mapping, our handle, -}; READ_SLOTS x 64 {lock, event, OVERLAPPED at +16};
# then, page aligned, one buffer of READ_CHUNK bytes per slot.
READ_SLOT_AT = READ_TABLE * 32
READ_BUFFERS_AT = (READ_SLOT_AT + READ_SLOTS * 64 + 4095) & ~4095
READ_DATA_SIZE = READ_BUFFERS_AT + READ_SLOTS * READ_CHUNK
READ_FUNCTIONS = ("ReOpenFile", "CreateEventW", "ReadFile", "GetLastError", "WaitForSingleObject")
# Leaf stubs: rax and flags only. A partial read of 1 to 0xffff bytes goes straight to the stock code.
READ_PACKED = """
 mov rax, qword ptr [r14]
 dec rax
 cmp rax, 0xffff
 jb plain
 jmp {raw}
plain:
 jmp {map}
"""
READ_RAW = """
 lea rax, [r9 - 0xa000]
 cmp rax, 0x3ff6000
 ja plain
 test byte ptr [rcx + 4], 1
 je {read}
plain:
 jmp {map}
"""
# FILE_FLAG_OVERLAPPED is built with a shift: the literal 0x40000000 is the assembler's placeholder for external targets.
# TABLE_MASK, SLOT_AT, SLOT_COUNT, BUFFERS_AT, CHUNK_SIZE and CHUNK_SHIFT are replaced by the numbers above.
READ_FILE = """
 push rbx
 push rsi
 push rdi
 push rbp
 push r12
 push r13
 sub rsp, 0x78
 mov qword ptr [rsp + 0x40], rcx
 mov qword ptr [rsp + 0x48], rdx
 mov qword ptr [rsp + 0x50], r8
 mov qword ptr [rsp + 0x58], r9
 mov rbx, rcx
 call {ssd}
 test al, al
 je out
 cmp dword ptr [rip + {ready}], 1
 je resolved
 call {resolve}
 test eax, eax
 je out
resolved:
 mov rbp, qword ptr [rbx + 8]
 lea rax, [rbp + 1]
 cmp rax, 1
 jbe out
 lea r13, [rip + {data}]
 mov r12d, ebp
 shr r12d, 2
 mov edi, 8
probe:
 and r12d, TABLE_MASK
 mov esi, r12d
 shl esi, 5
 add rsi, r13
 mov rax, qword ptr [rsi]
 cmp rax, rbp
 je known
 test rax, rax
 jne next
 lock cmpxchg qword ptr [rsi], rbp
 je claimed
 cmp rax, rbp
 je known
next:
 inc r12d
 dec edi
 jne probe
 jmp out
claimed:
 mov rax, qword ptr [rbx + 0x10]
 mov qword ptr [rsi + 8], rax
 mov rcx, rbp
 mov edx, 0x80000000
 mov r8d, 7
 mov r9d, 1
 shl r9d, 30
 call qword ptr [rip + {ReOpenFile}]
 mov qword ptr [rsi + 0x10], rax
known:
 mov rax, qword ptr [rbx + 0x10]
 cmp rax, qword ptr [rsi + 8]
 jne out
 mov rbp, qword ptr [rsi + 0x10]
 lea rax, [rbp + 1]
 cmp rax, 1
 jbe out
 lea rsi, [r13 + SLOT_AT]
 xor r12d, r12d
slot:
 mov eax, 1
 xchg dword ptr [rsi], eax
 test eax, eax
 je got
 add rsi, 64
 inc r12d
 cmp r12d, SLOT_COUNT
 jne slot
 jmp out
got:
 cmp qword ptr [rsi + 8], 0
 jne ready
 xor ecx, ecx
 mov edx, 1
 xor r8d, r8d
 xor r9d, r9d
 call qword ptr [rip + {CreateEventW}]
 mov qword ptr [rsi + 8], rax
 test rax, rax
 je free
ready:
 shl r12, CHUNK_SHIFT
 lea r12, [r12 + r13 + BUFFERS_AT]
 mov rbx, qword ptr [rsp + 0x50]
 mov rdi, rbx
 add rdi, qword ptr [rsp + 0x58]
 and rbx, -4096
chunk:
 mov r8, rdi
 sub r8, rbx
 jbe free
 mov eax, CHUNK_SIZE
 cmp r8, rax
 cmova r8, rax
 mov r13, r8
 xor eax, eax
 mov qword ptr [rsi + 16], rax
 mov qword ptr [rsi + 24], rax
 mov qword ptr [rsi + 32], rbx
 mov rax, qword ptr [rsi + 8]
 mov qword ptr [rsi + 40], rax
 mov rcx, rbp
 mov rdx, r12
 xor r9d, r9d
 lea rax, [rsi + 16]
 mov qword ptr [rsp + 0x20], rax
 call qword ptr [rip + {ReadFile}]
 test eax, eax
 jne wait
 call qword ptr [rip + {GetLastError}]
 cmp eax, 997
 jne free
wait:
 mov rcx, qword ptr [rsi + 8]
 or edx, -1
 call qword ptr [rip + {WaitForSingleObject}]
 test eax, eax
 jne out
 cmp dword ptr [rsi + 16], 0
 jne free
 add rbx, r13
 jmp chunk
free:
 mov dword ptr [rsi], 0
out:
 mov rcx, qword ptr [rsp + 0x40]
 mov rdx, qword ptr [rsp + 0x48]
 mov r8, qword ptr [rsp + 0x50]
 mov r9, qword ptr [rsp + 0x58]
 add rsp, 0x78
 pop r13
 pop r12
 pop rbp
 pop rdi
 pop rsi
 pop rbx
 jmp {map}
"""
UNWIND_READ_FILE = "010c07000ce208d006c004500370026001300000"  # push rbx, rsi, rdi, rbp, r12, r13; sub rsp, 0x78
UNWIND_SUB58 = "0104010004a20000"  # sub rsp, 0x58


def read_resolver():
    """Returns eax = 1 with all pointers stored, or 0. [rsp+0x20] module, [rsp+0x28..0x48] the pointers."""
    text = """
 sub rsp, 0x58
 cmp dword ptr [rip + {ready}], 2
 je missing
 lea rcx, [rip + {module}]
 call qword ptr [rip + {get_module}]
 test rax, rax
 je missing
 mov qword ptr [rsp + 0x20], rax
"""
    for index, name in enumerate(READ_FUNCTIONS):
        text += f""" mov rcx, qword ptr [rsp + 0x20]
 lea rdx, [rip + {{name_{name}}}]
 call qword ptr [rip + {{get_address}}]
 test rax, rax
 je missing
 mov qword ptr [rsp + {0x28 + 8 * index:#x}], rax
"""
    for index, name in enumerate(READ_FUNCTIONS):
        text += f""" mov rax, qword ptr [rsp + {0x28 + 8 * index:#x}]
 mov qword ptr [rip + {{{name}}}], rax
"""
    return text + """ mov dword ptr [rip + {ready}], 1
 mov eax, 1
 jmp done
missing:
 xor eax, eax
 mov edx, 2
 lock cmpxchg dword ptr [rip + {ready}], edx
 xor eax, eax
done:
 add rsp, 0x58
 ret
"""


def read_files(image, assembler):
    package = Builder(image, assembler, "whmm.load.read-files", "Read pack entries with ordinary reads",
                      "On an SSD, reads a pack entry into Windows' file cache before the game uses its mapping.",
                      "Keeps one more file handle per pack and 8 MB of buffers until the game ends.")
    raw_call, packed_call, ssd_call = 0x658112, 0x1358EAF, 0x65814A
    raw = package.site("read_raw", raw_call, "callsite")
    packed = package.site("read_packed", packed_call, "callsite")
    view, view_rva = package.derived(raw_call, raw)
    if package.derived(packed_call, packed)[1] != view_rva:
        raise ValueError("the two sites call different functions")
    package.callee("map_view", view, view_rva)
    ssd, ssd_rva = package.derived(ssd_call, package.site("ssd_call", ssd_call, "callsite"))
    package.callee("ssd_check", ssd, ssd_rva)
    resolver = package.site("module_lookup", 0x6582F0)
    get_module, module_slot = package.derived(0x658313, resolver)
    get_address, address_slot = package.derived(0x658328, resolver)
    imports = image.imports()
    if (imports.get("GetModuleHandleA"), imports.get("GetProcAddress")) != (module_slot, address_slot):
        raise ValueError("not the GetModuleHandleA/GetProcAddress import slots")

    raw_stub, read, resolve, module = (block_reference() for _ in range(4))
    names = {name: block_reference() for name in READ_FUNCTIONS}
    state = {"ready": ({"block": "state", "offset": 0}, 0),
             **{name: ({"block": "state", "offset": 8 + 8 * index}, 0) for index, name in enumerate(READ_FUNCTIONS)}}
    packed_stub, _ = package.assemble(READ_PACKED, {"raw": (raw_stub, 0), "map": (view, 0)})
    raw_stub["offset"], _ = package.assemble(READ_RAW, {"read": (read, 0), "map": (view, 0)})

    text = READ_FILE
    for token, value in (("TABLE_MASK", READ_TABLE - 1), ("SLOT_AT", READ_SLOT_AT), ("SLOT_COUNT", READ_SLOTS),
                         ("BUFFERS_AT", READ_BUFFERS_AT), ("CHUNK_SIZE", READ_CHUNK),
                         ("CHUNK_SHIFT", READ_CHUNK.bit_length() - 1)):
        text = text.replace(token, str(value))
    known = {"ssd": (ssd, 0), "resolve": (resolve, 0), "map": (view, 0), "data": ({"block": "data", "offset": 0}, 0),
             "module": (module, 0), "get_module": (get_module, 0), "get_address": (get_address, 0),
             **{"name_" + name: (reference, 0) for name, reference in names.items()}, **state}

    def used(source):
        return {name: value for name, value in known.items() if "{" + name + "}" in source}

    read["offset"], instructions = package.assemble(text, used(text))
    package.framed(read["offset"], instructions, UNWIND_READ_FILE)
    resolve["offset"], instructions = package.assemble(read_resolver(), used(read_resolver()))
    package.framed(resolve["offset"], instructions, UNWIND_SUB58)
    module["offset"] = package.append(b"kernel32\0", [])
    for name, reference in names.items():
        reference["offset"] = package.append(name.encode() + b"\0", [])

    package.redirect("read_raw", raw, block_reference(raw_stub["offset"]))
    package.redirect("read_packed", packed, block_reference(packed_stub))
    package.blocks += [
        {"id": "state", "size": 8 + 8 * len(READ_FUNCTIONS), "alignment": 16, "protection": "rw",
         "source": {"zero": True}},
        {"id": "data", "size": READ_DATA_SIZE, "alignment": 4096, "protection": "rw", "source": {"zero": True}}]
    return package.done()


# --- load: file mapping -------------------------------------------------------------------------------------------
def file_mapping(image, assembler):
    package = Builder(image, assembler, "whmm.load.file-mapping", "Map pack entries directly",
                      "Lets Windows choose the view address instead of probing for one first.")
    view = package.site("view", 0x6581E4)
    call = 0x658271
    fallback, rva = package.derived(0x6582C0, view)
    package.signed("fallback", rva)
    if image.read(package.resolve(view) + call - 0x6581E4, 6)[:2] != b"\xff\x15":
        raise ValueError("expected the VirtualAlloc call")
    where = {**view, "offset": view["offset"] + call - 0x6581E4}
    package.write("view_address", where, image.read(call, 6).hex(), "e90000000090")
    package.manifest["fixups"].append({
        "kind": "rel32", "at": {"write": "view_address", "offset": 1}, "target": fallback, "addend": 0,
        "relative_to": {"write": "view_address", "offset": 5}})
    head = bytearray()
    for instruction in assembler.md.disasm(image.read(rva, 64), rva):
        if "rip" in instruction.op_str or instruction.mnemonic in ("call", "jmp"):
            break
        head.extend(instruction.bytes)
    package.guard("map_fallback", fallback, head.hex())
    return package.done()


# --- load: unpacking ----------------------------------------------------------------------------------------------
POOL_SIZE = 16 * 98304 + 128
MARK = 0x1122334455667788


def read_blob():
    """The sections of zstd/blob.dll: (text RVA, text, pdata, entry RVA)."""
    data = (ZSTD / "blob.dll").read_bytes()
    if hashlib.sha256(data).hexdigest() != ZSTD_BLOB_SHA256:
        raise ValueError("zstd/blob.dll is not the tested build")
    pe = struct.unpack_from("<I", data, 60)[0]
    count = struct.unpack_from("<H", data, pe + 6)[0]
    table = pe + 24 + struct.unpack_from("<H", data, pe + 20)[0]
    sections = {}
    for index in range(count):
        name, size, rva, _, raw = struct.unpack_from("<8sIIII", data, table + 40 * index)
        sections[name.rstrip(b"\0").decode()] = (rva, data[raw:raw + size])
    directories = [struct.unpack_from("<II", data, pe + 24 + 112 + 8 * index) for index in range(16)]
    if set(sections) != {".text", ".pdata"} or directories[1] != (0, 0) or directories[5] != (0, 0):
        raise ValueError("zstd/blob.dll has imports, relocations or other sections")
    text_rva, text = sections[".text"]
    functions = struct.unpack_from("<I", text, directories[0][0] - text_rva + 28)[0]
    entry = struct.unpack_from("<I", text, functions - text_rva)[0]
    return text_rva, text, sections[".pdata"][1], entry


def unpacking(image, assembler):
    package = Builder(
        image, assembler, "whmm.load.unpacking", "Faster unpacking",
        "Decompresses zstd pack entries with zstd 1.5.6; anything it does not handle goes to the game's decoder.",
        "Damaged data that the new decoder accepts and the old one rejects, or the reverse, is not proven impossible.")
    call = 0x1347A60
    site = package.signed("decompress_call", call)
    stock, stock_rva = package.derived(call, site)
    package.callee("stock_decompress", stock, stock_rva)
    copy = package.site("memory_copy", 0x1125040, "start")
    fill = package.site("memory_set", 0x11265C0, "start")

    base, text, pdata, entry = read_blob()
    code = bytearray(text)
    # Absolute addresses compiled into the blob: each must occur exactly once, as the immediate of a movabs.
    for value, target in ((MARK, {"block": "pool", "offset": 0}), (0x141357E5C, stock),
                          (0x141125040, copy), (0x1411265C0, fill)):
        raw = struct.pack("<Q", value)
        if code.count(raw) != 1:
            raise ValueError(f"blob: {value:#x} does not occur exactly once")
        offset = code.index(raw)
        if code[offset - 2] not in (0x48, 0x49) or not 0xB8 <= code[offset - 1] <= 0xBF:
            raise ValueError(f"blob: {value:#x} is not a movabs immediate")
        code[offset:offset + 8] = bytes(8)
        package.manifest["fixups"].append({
            "kind": "abs64", "at": {"block": "code", "offset": offset}, "target": target, "addend": 0})
    unwind_done = set()
    for index in range(0, len(pdata), 12):
        begin, end, info = struct.unpack_from("<III", pdata, index)
        package.manifest["runtime_functions"].append({
            "begin": {"block": "code", "offset": begin - base}, "end": {"block": "code", "offset": end - base},
            "unwind": {"block": "code", "offset": info - base}})
        while info not in unwind_done:  # unwind data that holds RVAs (handlers or chains) must be relocated
            unwind_done.add(info)
            flags, _, count, _ = code[info - base:info - base + 4]
            flags >>= 3
            if flags == 0:
                break
            if flags != 4:
                raise ValueError("blob: unwind handlers are not supported")
            record = info - base + 4 + 2 * ((count + 1) & ~1)
            fields = struct.unpack_from("<III", code, record)
            for part, value in enumerate(fields):
                package.manifest["fixups"].append({
                    "kind": "rva32", "at": {"block": "code", "offset": record + 4 * part},
                    "target": {"block": "code", "offset": value - base}, "addend": 0, "base": GAME_BASE})
            info = fields[2]
    block = load.block("code", code, "rx", 4096)
    package.redirect("zstd_call", {**site, "offset": site["offset"]}, {"block": "code", "offset": entry - base})
    package.manifest["blocks"] = [block, {"id": "pool", "size": POOL_SIZE, "alignment": 64, "protection": "rw",
                                          "source": {"zero": True}}]
    return package.manifest


# --- load: heap growth --------------------------------------------------------------------------------------------
def memory_steps(image, assembler):
    package = Builder(image, assembler, "whmm.load.memory-steps", "Grow the heap in larger steps",
                      "The game's heap takes memory from Windows in 256 KB steps.")
    for name, rva, expected, data in (("heap_step", 0x68B137, "488b050aea8d03", "b8000004006690"),
                                      ("heap_step_grow", 0x17B1E67, "488b0dda7c7b02", "b9000004006690")):
        site = package.signed(name, rva)
        package.write(name, site, expected, data)
    return package.done()


# --- save: affinity -----------------------------------------------------------------------------------------------
# The compression job's affinity: with at least four job queues, queue 5 (mask 8), which no stock job uses.
SAVE_JOB = """
 mov rax, qword ptr [rip + {scheduler}]
 mov dword ptr [rcx + 0x10], 0xffffffff
 test rax, rax
 je done
 mov r10, qword ptr [rax + 0x18]
 sub r10, qword ptr [rax + 0x10]
 cmp r10, 0x20
 jb done
 mov dword ptr [rcx + 0x10], 8
done:
 lea rax, [rip + {vtable}]
 jmp {back}
"""
# Taking a job from another thread's queue: a job marked queue 5 may be taken by job threads 3 and up.
# rax = first job of the queue, rcx = this thread's TLS block, r12 = offset of its thread index, r8 = queue.
SAVE_TAKE = """
 cmp dword ptr [rax + 0x10], 3
 jl go
 cmp dword ptr [rax + 0x10], 5
 jne {skip}
 cmp dword ptr [rcx + r12], 3
 jb {skip}
go:
 mov rcx, r8
 jmp {take}
"""


def save_affinity(image, assembler):
    package = Builder(image, assembler, "whmm.save.affinity", "Keep saving off the render threads",
                      "Runs save compression on job thread 3 or later, so frames do not wait for it.")
    job = package.site("save_job", 0x23A51CA)
    steal = package.site("job_steal", 0x17AEF97)
    queue = package.site("scheduler_use", 0x17B07C0)
    scheduler, _ = package.derived(0x17B07DA, queue)
    package.site("job_queue_insert", 0x17A2CAC)  # the scheduler layout and the queue numbering of an affinity mask

    def near(site, rva, base):
        return {**site, "offset": site["offset"] + rva - base}

    vtable, _ = package.derived(0x23A51CE, job)
    start, _ = package.assemble(SAVE_JOB, {"scheduler": (scheduler, 0), "vtable": (vtable, 0),
                                           "back": (near(job, 0x23A51D5, 0x23A51CA), 0)})
    package.chained(start, len(package.code), 0x23A51C0, package.parent_start(job, 0x23A51C0))
    take, _ = package.assemble(SAVE_TAKE, {"skip": (near(steal, 0x17AEFA8, 0x17AEF97), 0),
                                           "take": (near(steal, 0x17AEFA0, 0x17AEF97), 0)})
    package.chained(take, len(package.code), 0x17AEDA0, package.parent_start(steal, 0x17AEDA0))
    package.hook("save_affinity", job, "834910ff488d0593bd4f01", start)
    package.hook("save_take", steal, "837810037d0b498bc8", take)
    return package.done()


FILES = (
    ("ai_fp_check", fp_check), ("ai_small_blocks", small_blocks), ("ai_pool_free", pool_free),
    ("ai_sorted_lookup", sorted_lookup), ("ai_text_filter", text_filter), ("ai_text_compare", text_compare),
    ("ai_trade_prices", trade_prices), ("ai_list_erase", list_erase),
    ("load_read_files", read_files), ("load_file_mapping", file_mapping), ("load_unpacking", unpacking),
    ("load_memory_steps", memory_steps), ("save_affinity", save_affinity),
    ("mimalloc", mimalloc),
)
# These two replace the same code; the app adds one of them.
ALTERNATIVES = ("ai_small_blocks.wh3patch.json", "mimalloc.wh3patch.json")


def functions_of(image):
    """{entry start: start of its function}, and {function start: its entries}, following unwind chains."""
    owners, parts = {}, {}
    for entry in image.runtime:
        current = entry
        for _ in range(32):
            header = image.read(current[2], 4)
            if not header[0] >> 3 & 4:
                break
            current = struct.unpack("<III", image.read(current[2] + 4 + 2 * ((header[2] + 1) & ~1), 12))
        else:
            raise ValueError("unwind chain too long")
        owners[entry[0]] = current[0]
        parts.setdefault(current[0], []).append(entry)
    return owners, parts


def check_branches(image, manifest, functions):
    """No branch of any part of the patched function may land inside a replaced range (except at its start)."""
    owners, parts = functions
    resolver = materialize.Package(image, {**manifest, "blocks": []}, 0, 0)
    for write in manifest["writes"]:
        start = resolver.resolve(write["at"])
        end = start + len(write["expected"]) // 2
        index = bisect.bisect_right(image.starts, start) - 1
        if index < 0 or not image.runtime[index][0] <= start < image.runtime[index][1]:
            continue
        for entry in parts[owners[image.runtime[index][0]]]:
            for instruction in image.md.disasm(image.read(entry[0], entry[1] - entry[0]), entry[0]):
                if instruction.mnemonic.startswith("j") and instruction.op_str.startswith("0x"):
                    if start < int(instruction.op_str, 16) < end:
                        raise ValueError(f"{write['id']}: a branch lands inside the replaced instructions")


def open_image(exe, assembler):
    if hashlib.sha256(Path(exe).read_bytes()).hexdigest() != AUDITED_SHA256:
        raise SystemExit("Not exported: this is not the audited 9.0.6 Warhammer3.exe")
    return export_logging.Image(exe, assembler.md)


def build_all(image, assembler):
    result, functions = [], functions_of(image)
    for name, build in FILES:
        manifest = build(image, assembler)
        check_branches(image, manifest, functions)
        result.append((name, manifest))
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, nargs="?", default=shared.GAME / "Warhammer3.exe")
    parser.add_argument("--output", type=Path, default=load.OUTPUT)
    parser.add_argument("--analysis-deps", type=Path)
    args = parser.parse_args()
    if args.analysis_deps:
        sys.path.insert(0, str(args.analysis_deps))
    assembler = load.Assembler()
    image = open_image(args.exe, assembler)
    manifests = [(args.output / f"{name}.wh3patch.json", manifest) for name, manifest in build_all(image, assembler)]
    image.close()
    others = [(path, json.loads(path.read_text(encoding="utf8")))
              for path in sorted(load.OUTPUT.glob("*.wh3patch.json")) if path.name not in {p.name for p, _ in manifests}]
    failures = []
    for left_out in ALTERNATIVES:
        together = [item for item in manifests + others if item[0].name != left_out]
        materialize.materialize(args.exe, together, lambda package, message: failures.append(f"{package}: {message}"))
    if failures:
        raise SystemExit("Not exported; the packages do not resolve together:\n" + "\n".join(failures))
    args.output.mkdir(parents=True, exist_ok=True)
    for path, manifest in manifests:
        path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf8", newline="\n")
        print(path)


if __name__ == "__main__":
    main()
