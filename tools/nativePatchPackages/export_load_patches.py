#!/usr/bin/env python3
"""Export the five built-in "faster campaign loading" packages; never writes an executable or a pack.

Each package finds its code by byte patterns (rel32 and RIP-relative displacements wildcarded), derives every other
address from matched instructions, and guards the callees whose struct offsets its payload relies on. A pattern that
is missing or ambiguous skips that package at launch (`on_failure: "warn"`). The patterns below are the audited
9.0.6 code; this exporter only verifies them against the given EXE, so a changed layout stops the export too.

    python3 -B tools/nativePatchPackages/export_load_patches.py [exe] [--output DIR] [--analysis-deps DIR]
"""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import struct
import sys

import export as shared
import materialize

OUTPUT = shared.ROOT / "native/crates/whmm-backend/resources/launch-patches"
VERSION = "1.0.0"
EXTERNAL = 0x40000000  # placeholder addresses of external targets while assembling; replaced by fixups

# Signatures (audited on 9.0.6).
POST = (
    "48 8B CE E8 ?? ?? ?? ?? 49 8B 47 38 49 8D 57 18 48 8B 88 90 00 00 00 48 81 C1 D0 1A 00 00 E8 ?? ?? ?? ?? 48 "
    "8D 4D E0 E8 ?? ?? ?? ?? 48 8B 9C 24 90 00 00 00")
REGISTER = (
    "48 89 5C 24 10 48 89 74 24 18 57 48 83 EC 20 48 8B D9 48 8B FA 48 8B 49 10 8B 43 0C 48 8D 14 C1 EB 09 48 39 "
    "39 74 79 48 83 C1 08 48 3B CA 75 F2 48 8B 4B 20 8B 43 1C 48 8D 14 C1 EB 09 48 39 39 74 5E 48 83 C1 08 48 3B "
    "CA 75 F2 8B 43 18 48 8B 73 20 39 43 1C 72 5C 03 C0 B9 01 00 00 00 3B C1 0F 47 C8 89 4B 18 48 C1 E1 03 E8 ?? "
    "?? ?? ?? 48 89 43 20 48 8B C8 8B 43 1C 48 89 3C C1 8B 43 1C 48 8B 53 20 4C 8D 04 C6 48 8B C6 49 3B C0 74 14 "
    "48 8B 08 48 83 C0 08 48 89 0A 48 83 C2 08 EB EB 32 C0 EB 2E 48 85 F6 74 11 48 8B CE E8 ?? ?? ?? ?? EB 07 8B "
    "4B 1C 48 89 3C CE FF 43 1C 48 8D 4F 10 48 8D 54 24 30 48 89 5C 24 30 E8 ?? ?? ?? ?? B0 01 48 8B 5C 24 38 48 "
    "8B 74 24 40 48 83 C4 20 5F C3")
FIND = (
    "48 89 5C 24 08 48 89 6C 24 10 48 89 74 24 18 57 48 83 EC 60 48 8B 59 18 48 8B EA 8B 41 14 48 8D 3C C3 EB 4A "
    "48 8B 33 48 8D 54 24 40 48 8D 8E 70 01 00 00 E8 ?? ?? ?? ?? 48 8D 54 24 50 48 8B CD 0F 10 00 F3 0F 7F 44 24 "
    "20 E8 ?? ?? ?? ?? 48 8D 54 24 20 48 8D 4C 24 30 0F 10 00 F3 0F 7F 44 24 30 E8 ?? ?? ?? ?? 84 C0 75 21 48 83 "
    "C3 08 48 3B DF 75 B1 33 C0 4C 8D 5C 24 60 49 8B 5B 10 49 8B 6B 18 49 8B 73 20 49 8B E3 5F C3 48 8B C6 EB E5")
SYNERGY = (
    "48 89 5C 24 08 48 89 74 24 18 55 57 41 55 41 56 41 57 48 8B EC 48 83 EC 70 83 65 D0 00 48 8B F2 83 65 D4 00 "
    "49 8B F8 4C 8B 82 E8 00 00 00 49 8B D9 48 8B 92 E0 00 00 00 4C 8B E9 48 83 65 D8 00 4C 8B 9E 18 01 00 00 48 "
    "8B 86 D8 00 00 00 4C 8B 96 20 01 00 00 48 85 D2 74 2B 48 8D 4D D0 4D 85 C0 74 1B 49 3B D0 75 0F 48 89 55 38 "
    "48 8D 55 38 E8 ?? ?? ?? ?? EB 5B E8 ?? ?? ?? ?? EB 54 E8 ?? ?? ?? ?? EB 4D 4D 85 DB 74 11 4D 8B C3 48 8D 55 "
    "D0 48 8B CB E8 ?? ?? ?? ?? EB 37 48 85 C0 74 1E 4C 8B 80 88 00 00 00 48 8D 4D D0 8B 80 84 00 00 00 33 D2 4D "
    "8D 0C C0 E8 ?? ?? ?? ?? EB 14 4D 85 D2 74 0F 4D 8B C2 48 8D 55 D0 48 8B CF E8 ?? ?? ?? ?? 83 65 C0 00 83 65 "
    "C4 00 48 83 65 C8 00 48 8B 96 F8 00 00 00 4C 8B 86 00 01 00 00 4C 8B 8E 28 01 00 00 48 8B 86 F0 00 00 00 48 "
    "8B 8E 30 01 00 00 48 85 D2 74 2B 48 8D 4D C0 4D 85 C0 74 1B 49 3B D0 75 0F 48 89 55 38 48 8D 55 38 E8 ?? ?? "
    "?? ?? EB 5B E8 ?? ?? ?? ?? EB 54 E8 ?? ?? ?? ?? EB 4D 4D 85 C9 74 11 4D 8B C1 48 8D 55 C0 48 8B CB E8 ?? ?? "
    "?? ?? EB 37 48 85 C0 74 1E 4C 8B 80 88 00 00 00 48 8D 4D C0 8B 80 84 00 00 00 33 D2 4D 8D 0C C0 E8 ?? ?? ?? "
    "?? EB 14 48 85 C9 74 0F 4C 8B C1 48 8D 55 C0 48 8B CF E8 ?? ?? ?? ?? 8B 45 D4 85 C0 0F 84 DB 00 00 00 83 7D "
    "C4 00 0F 84 D1 00 00 00 48 8B 5D D8 4C 8D 34 C3 E9 BB 00 00 00 8B 45 C4 48 8B 7D C8 4C 8D 3C C7 E9 9E 00 00 "
    "00 41 8B 45 04 49 8B 55 08 4C 8B 0F 4C 8B 13 48 8D 0C 40 4C 8D 04 CA EB 0F 4C 39 0A 75 06 4C 39 52 08 74 09 "
    "48 83 C2 18 49 3B D0 75 EC 48 8B 86 08 01 00 00 49 3B D0 74 4A 48 8B 4A 10 8B 40 20 39 41 20 7D 56 48 8D 42 "
    "18 49 3B C0 74 1A 0F 10 00 0F 11 02 F2 0F 10 48 10 48 83 C0 18 F2 0F 11 4A 10 48 83 C2 18 EB E1 41 FF 4D 04 "
    "48 8B 07 48 89 45 E0 48 8B 03 48 89 45 E8 48 8B 86 08 01 00 00 EB 08 4C 89 4D E0 4C 89 55 E8 48 8D 55 E0 48 "
    "89 45 F0 49 8B CD E8 ?? ?? ?? ?? 48 83 C7 08 49 3B FF 0F 85 59 FF FF FF 48 83 C3 08 49 3B DE 0F 85 3C FF FF "
    "FF 48 8B 7D C8 48 85 FF 74 28 48 8B D7 48 8D 4D E0 E8 ?? ?? ?? ?? 48 8B 4D E0 E8 ?? ?? ?? ?? 48 8B 05 ?? ?? "
    "?? ?? 48 85 C0 74 07 33 D2 48 8B CF FF D0 48 8B 5D D8 48 85 DB 74 28 48 8B D3 48 8D 4D E0 E8 ?? ?? ?? ?? 48 "
    "8B 4D E0 E8 ?? ?? ?? ?? 48 8B 05 ?? ?? ?? ?? 48 85 C0 74 07 33 D2 48 8B CB FF D0 4C 8D 5C 24 70 49 8B 5B 30 "
    "49 8B 73 40 49 8B E3 41 5F 41 5E 41 5D 5F 5D C3")
INFLUENCE = (
    "48 8B C4 48 89 58 08 48 89 68 10 48 89 70 18 48 89 78 20 41 54 41 56 41 57 48 81 EC 80 00 00 00 49 8B D8 48 "
    "8B FA 4C 8B E1 E8 ?? ?? ?? ?? 48 8D 4C 24 20 E8 ?? ?? ?? ?? 4C 8B C3 48 8D 4C 24 20 48 8B D7 E8 ?? ?? ?? ?? "
    "33 FF 33 DB 44 8B C7 48 8D 4C 24 20 8B D3 E8 ?? ?? ?? ?? 48 85 C0 74 3C 33 F6 44 8D 34 37 8B EB 41 BF 08 00 "
    "00 00 45 8B C6 48 8D 4C 24 20 8B D5 E8 ?? ?? ?? ?? 0F 28 D8 45 8B C6 8B D5 49 8B CC E8 ?? ?? ?? ?? FF C5 49 "
    "83 EF 01 75 D9 FF C6 83 FE 08 72 C6 83 C3 08 81 FB 00 08 00 00 72 A5 83 C7 08 81 FF 00 08 00 00 72 98 48 8D "
    "4C 24 20 E8 ?? ?? ?? ?? 4C 8D 9C 24 80 00 00 00 49 8B 5B 20 49 8B 6B 28 49 8B 73 30 49 8B 7B 38 49 8B E3 41 "
    "5F 41 5E 41 5C C3")
WALK = (
    "40 53 48 83 EC 20 3B 51 20 48 8D 1D ?? ?? ?? ?? 45 8B D0 44 8B DA 4D 1B C9 41 83 E1 08 44 3B 41 24 48 1B C0 "
    "33 D2 83 E0 04 4C 03 C8 41 8B 04 19 4C 8B 04 C1 4D 85 C0 74 31 45 3B 58 20 48 1B C9 83 E1 08 45 3B 50 24 48 "
    "1B C0 83 E0 04 48 03 C8 8B 04 19 49 8B 0C C0 48 85 C9 74 0E 45 8B C2 41 8B D3 E8 ?? ?? ?? ?? 48 8B D0 48 8B "
    "C2 48 83 C4 20 5B C3 CC 40 53 48 83 EC 20 3B 51 20 48 8D 1D ?? ?? ?? ?? 45 8B D0 44 8B DA 4D 1B C9 41 83 E1 "
    "08 44 3B 41 24 48 1B C0 33 D2 83 E0 04 4C 03 C8 41 8B 04 19 4C 8B 04 C1 4D 85 C0 74 31 45 3B 58 20 48 1B C9 "
    "83 E1 08 45 3B 50 24 48 1B C0 83 E0 04 48 03 C8 8B 04 19 49 8B 0C C0 48 85 C9 74 0E 45 8B C2 41 8B D3 E8 25 "
    "FF FF FF 48 8B D0 48 8B C2 48 83 C4 20 5B C3")
OUTER = (
    "48 89 5C 24 08 48 89 74 24 10 57 48 83 EC 20 48 8D 79 20 48 8B F1 48 8B 07 48 8B CF FF 50 10 48 8B C8 E8 ?? "
    "?? ?? ?? 48 8B 17 48 8B CF 48 8B D8 FF 52 10 45 33 C9 4C 8B C3 48 8B CE 48 8B 90 D0 00 00 00 48 8B 5C 24 30 "
    "48 8B 74 24 38 48 83 C4 20 5F E9 ?? ?? ?? ??")
CALLBACK = (
    "48 89 5C 24 08 48 89 6C 24 10 48 89 74 24 18 57 48 83 EC 20 48 8D 79 20 48 8B E9 48 8B 07 48 8B CF 8B F2 FF "
    "50 10 48 8B C8 E8 ?? ?? ?? ?? 4C 8B 07 48 8B CF 48 8B D8 41 FF 50 10 44 8B CE 4C 8B C3 48 8B CD 48 8B 90 D0 "
    "00 00 00 48 8B 5C 24 30 48 8B 6C 24 38 48 8B 74 24 40 48 83 C4 20 5F E9 ?? ?? ?? ??")

# Guard bytes of derived callees: the instructions that carry the struct offsets the payloads rely on.
GUARD_REGISTER = (  # subject.add(observer) up to the first external call: arrays at +0x10/+0xc/+0x20/+0x1c/+0x18
    "48895c24104889742418574883ec20488bd9488bfa488b49108b430c488d14c1eb0948393974794883c108483bca75f2488b4b208b431c"
    "488d14c1eb09483939745e4883c108483bca75f28b4318488b732039431c725c03c0b9010000003bc10f47c8894b1848c1e103")
GUARD_PUSH = (  # array push_back used for observer+0x10 (count at +4, so observer+0x14)
    "48895c24084889742410574883ec208b01488bf2488bd9488b7908394104725e03c041b801000000413bc0440f47c0448901418bc848c1e103")
GUARD_STRING = (  # CA string to (data, length): length at +0, data or inline tag at +8
    "4c8b410849b900000000000000f0498bc04923c149b90000000000000080493bc174108b01498bc848894208488bc248890ac349c1e838"
    "4183e00f48890a418bc048894208488bc2c3")
GUARD_TREE_INIT = (  # influence quadtree root: centres at +0x20 and +0x24
    "48895c2408574883ec200f57c0b8000400000f1101bf88000000488bd90f11411089412089412448836128004883613000897938")
GUARD_WALK_ENTRY = "40534883ec203b5120"
GUARD_WALK_TABLE = "01000000030000000000000002000000"  # child index of (x<cx, y<cy)
GUARD_LOOP = (  # the whole light-probe bake loop (vtable calls only): flags 0/1/4 bake, result at self+0x18
    "48895c240848896c2410488974241857415641574881ec00040000418be9498bd84c8bf2488bf941f7c1faffffff0f85e30000004183f9"
    "050f84d9000000498b00488bd1488bcbff9058010000488b03488bcbff9018010000488b77108b470c48c1e0054803c6483bf00f849b00"
    "00004883c61c4533ff8b064c8d84243804000089842438040000488d542420488b03458bcf488bcbff90e0000000440fb646fc488d5424"
    "20488b074183e0024183c808488bcf41d1e8ff50088b06488d94243804000089842438040000458bc7488b03488bcbff90e8000000488b"
    "03488bcbff90f000000041ffc74183ff0672888b4f0c4883c62048c1e10548034f10488d46e4483bc10f8569ffffff488b03488bcbff90"
    "20010000488b038bd5488bcbff9008010000498b06498bceff90000900004c8d9c24000400008bc0498b5b20498b6b28498b7330488947"
    "18498be3415f415e5fc3")

# subject.add(observer) scans two arrays for a duplicate; observer+0x14 counts its registrations, so when it is zero no
# array can hold it: replay the prologue and enter after the scans. Reached from the CHARACTER_POST constructor in
# place of "add rcx, 0x1ad0" before its call.
POST_ADD = """
 add rcx, 0x1ad0
 cmp dword ptr [rdx + 0x14], 0
 jne {call_site}
 lea rax, [rip + {after_call}]
 push rax
 mov qword ptr [rsp + 0x10], rbx
 mov qword ptr [rsp + 0x18], rsi
 push rdi
 sub rsp, 0x20
 mov rbx, rcx
 mov rdi, rdx
 jmp {append}
"""
# rcx=list, rdx=CA string; returns the first object whose string at +0x170 is equal, else 0.
# Leaf: volatile registers only and no stack use, so it needs no unwind entry.
FIND_BY_NAME = """
 mov r8, qword ptr [rcx + 0x18]
 mov eax, dword ptr [rcx + 0x14]
 lea r9, [r8 + rax*8]
 cmp r8, r9
 je none
 mov r10, qword ptr [rdx + 8]
 mov rax, r10
 shr rax, 60
 cmp eax, 8
 je needle_inline
 mov r11d, dword ptr [rdx]
 jmp scan
needle_inline:
 shr r10, 56
 and r10d, 15
 mov r11d, r10d
 mov r10, rdx
scan:
 mov rdx, qword ptr [r8]
 mov rcx, qword ptr [rdx + 0x178]
 mov rax, rcx
 shr rax, 60
 cmp eax, 8
 je item_inline
 cmp dword ptr [rdx + 0x170], r11d
 jne next
compare:
 mov edx, r11d
 cmp rdx, 8
 jb bytes
words:
 mov rax, qword ptr [rcx + rdx - 8]
 cmp rax, qword ptr [r10 + rdx - 8]
 jne next
 sub rdx, 8
 cmp rdx, 8
 jae words
 test rdx, rdx
 je found
 mov rax, qword ptr [rcx]
 cmp rax, qword ptr [r10]
 jne next
found:
 mov rax, qword ptr [r8]
 ret
bytes:
 test edx, edx
 je found
 movzx eax, byte ptr [rcx + rdx - 1]
 cmp al, byte ptr [r10 + rdx - 1]
 jne next
 dec edx
 jmp bytes
item_inline:
 shr rcx, 56
 and ecx, 15
 cmp ecx, r11d
 jne next
 lea rcx, [rdx + 0x170]
 jmp compare
next:
 add r8, 8
 cmp r8, r9
 jne scan
none:
 xor eax, eax
 ret
"""
# AI building synergies: decide once per rule whether any potential/existing pair can be in the table.
# rsi=rule, r13=table{cap,count,ptr of 24-byte (potential,existing,level)}, rbx/r14=existing begin/end, potential
# count/ptr at rbp-3c/-38. rbp-8 is otherwise unused by the function; rdi and r15 are dead at this point.
SYNERGY_CHECK = """
 mov qword ptr [rbp - 8], 0
 mov rdi, qword ptr [rbp - 0x38]
 mov eax, dword ptr [rbp - 0x3c]
 lea r15, [rdi + rax*8]
 mov r9, qword ptr [r13 + 8]
 mov eax, dword ptr [r13 + 4]
 lea rax, [rax + rax*2]
 lea r10, [r9 + rax*8]
 jmp entry_test
entry:
 mov rax, qword ptr [r9]
 mov rcx, rdi
potential:
 cmp qword ptr [rcx], rax
 je hit
 add rcx, 8
 cmp rcx, r15
 jne potential
entry_next:
 add r9, 0x18
entry_test:
 cmp r9, r10
 jne entry
 mov r8, rdi
 mov r11, r15
 xor r10d, r10d
unique:
 mov rax, qword ptr [r8]
 lea rcx, [r8 + 8]
 jmp unique_test
unique_scan:
 cmp qword ptr [rcx], rax
 je done
 add rcx, 8
unique_test:
 cmp rcx, r11
 jne unique_scan
 add r8, 8
 cmp r8, r11
 jne unique
 test r10d, r10d
 jne clean
 inc r10d
 mov r8, rbx
 mov r11, r14
 jmp unique
clean:
 mov qword ptr [rbp - 8], 1
done:
 jmp {loop}
hit:
 mov rax, qword ptr [r9 + 8]
 mov rcx, rbx
existing:
 cmp qword ptr [rcx], rax
 je done
 add rcx, 8
 cmp rcx, r14
 jne existing
 jmp entry_next
"""
# Replaces the two loads that start each pair's search. Clean rule: report "not found" (rdx == r8).
SYNERGY_PAIR = """
 cmp qword ptr [rbp - 8], 0
 jne skip
 mov eax, dword ptr [r13 + 4]
 mov rdx, qword ptr [r13 + 8]
 jmp {pair_scan}
skip:
 mov r9, qword ptr [rdi]
 mov r10, qword ptr [rbx]
 xor edx, edx
 xor r8d, r8d
 jmp {pair_result}
"""
# Replaces "add ebx,8 / cmp ebx,0x800" of the influence-map sweep. ebx=x, edi=y, rsp+0x20=temporary quadtree root.
# Repeats the stock 8-level walk. If it ends at a null child, every x below the smallest centre greater than x on this
# path takes the same branches, so continue there. No calls, stack changes or memory writes.
INFLUENCE_STEP = """
 lea rcx, [rsp + 0x20]
 mov r8d, 0x800
 mov r9d, 8
level:
 mov r10d, dword ptr [rcx + 0x20]
 xor eax, eax
 cmp ebx, r10d
 jae right
 cmp r10d, r8d
 cmovb r8d, r10d
 jmp vertical
right:
 inc eax
vertical:
 xor edx, edx
 cmp edi, dword ptr [rcx + 0x24]
 setb dl
 lea eax, [rax + rdx*2]
 mov rcx, qword ptr [rcx + rax*8]
 test rcx, rcx
 je empty
 dec r9d
 jne level
 add ebx, 8
 jmp finish
empty:
 lea ebx, [r8 + 7]
 and ebx, 0xfffffff8
finish:
 cmp ebx, 0x800
 jmp {next}
"""
# Light probes. Both call sites end "mov rsi, [rsp+N]; add rsp, 0x20; pop rdi; jmp loop"; the first three are replaced
# by a jump here and replayed. The outer site then owns the bake (thread, fiber, self, stack depth); a bake of the same
# object nested inside it on the same fiber returns the previous result, everything else runs as before. A claim left
# behind by an unwound frame (same thread and fiber, but the stack is no deeper than it was) may be taken again.
PROBE_OUTER = """
 mov rsi, qword ptr [rsp + 0x38]
 add rsp, 0x20
 pop rdi
 test r9d, 0xfffffffa
 jne tail
 cmp r9d, 5
 je tail
 xor eax, eax
 mov r10d, dword ptr gs:[rax + 0x48]
 lock cmpxchg dword ptr [rip + {owner}], r10d
 je claimed
 cmp eax, r10d
 jne tail
 mov rax, qword ptr gs:[0x20]
 cmp qword ptr [rip + {fiber}], rax
 jne tail
 cmp rsp, qword ptr [rip + {stack}]
 jb tail
claimed:
 mov rax, qword ptr gs:[0x20]
 mov qword ptr [rip + {fiber}], rax
 mov qword ptr [rip + {self}], rcx
 mov qword ptr [rip + {stack}], rsp
 sub rsp, 0x28
 call {loop}
 mov dword ptr [rip + {owner}], 0
 add rsp, 0x28
 ret
tail:
 jmp {loop}
"""
PROBE_CALLBACK = """
 mov rsi, qword ptr [rsp + 0x40]
 add rsp, 0x20
 pop rdi
 test r9d, 0xfffffffa
 jne tail
 cmp r9d, 5
 je tail
 xor eax, eax
 mov eax, dword ptr gs:[rax + 0x48]
 cmp dword ptr [rip + {owner}], eax
 jne tail
 mov rax, qword ptr gs:[0x20]
 cmp qword ptr [rip + {fiber}], rax
 jne tail
 cmp qword ptr [rip + {self}], rcx
 jne tail
 cmp rsp, qword ptr [rip + {stack}]
 jae tail
 mov rax, qword ptr [rcx + 0x18]
 ret
tail:
 jmp {loop}
"""
# Unwind data of the light-probe stubs. Version 1, no handler.
UNWIND_OUTER_EPILOG = "010004000064070000320070"  # parent frame: rsi saved at rsp+0x38, 0x20 bytes, rdi pushed
UNWIND_CALLBACK_EPILOG = "010004000064080000320070"  # the same with rsi at rsp+0x40
UNWIND_POP = "0100010000700000"  # only rdi left to pop
UNWIND_CALL = "0104010004420000"  # sub rsp, 0x28


def signature(sig):
    return {"signature": sig}


def at(sig, offset):
    return {"signature": sig, "offset": offset}


def symbol(name):
    return {"symbol": name}


def relative(source, operand, end):
    return {"relative": {"from": source, "kind": "rel32", "operand_offset": operand, "instruction_end_offset": end}}


class Assembler:
    def __init__(self):
        import capstone
        from keystone import Ks, KS_ARCH_X86, KS_MODE_64

        self.capstone = capstone
        self.ks = Ks(KS_ARCH_X86, KS_MODE_64)
        self.md = capstone.Cs(capstone.CS_ARCH_X86, capstone.CS_MODE_64)
        self.md.detail = True

    def stub(self, text, targets):
        """Assemble position independent code. `targets` maps {name} to (address reference, addend).

        Returns (code, fixups as [(offset, reference, addend, instruction end)], instructions).
        """
        from capstone.x86 import X86_OP_IMM, X86_OP_MEM, X86_REG_RIP

        places = {name: EXTERNAL + 0x10000 * index for index, name in enumerate(targets)}
        encoded = bytearray(self.ks.asm(text.format(**{name: hex(value) for name, value in places.items()}), 0)[0])
        by_place = {value: targets[name] for name, value in places.items()}
        instructions = list(self.md.disasm(bytes(encoded), 0))
        if sum(instruction.size for instruction in instructions) != len(encoded):
            raise ValueError("stub does not decode")
        fixups = []
        for instruction in instructions:
            for operand in instruction.operands:
                field = None
                if operand.type == X86_OP_IMM and operand.imm in by_place and instruction.imm_size == 4:
                    field, place = instruction.imm_offset, operand.imm
                elif operand.type == X86_OP_MEM and operand.mem.base == X86_REG_RIP and operand.mem.disp in by_place:
                    field, place = instruction.disp_offset, operand.mem.disp
                elif operand.type == X86_OP_MEM and operand.mem.base == X86_REG_RIP:
                    # keystone makes a bare [0x48] RIP-relative too, which would point somewhere else once moved.
                    raise ValueError(f"stub has a RIP-relative operand without a target: {instruction.op_str}")
                if field is not None:
                    offset = instruction.address + field
                    reference, addend = by_place[place]
                    fixups.append((offset, reference, addend, instruction.address + instruction.size))
                    encoded[offset:offset + 4] = bytes(4)
        if len(fixups) != sum(text.count("{" + name + "}") for name in targets):
            raise ValueError("not every external reference became a fixup")
        return bytes(encoded), fixups, instructions


def block(block_id, data, protection, alignment):
    return {"id": block_id, "size": len(data), "alignment": alignment, "protection": protection,
            "source": {"base64": base64.b64encode(data).decode("ascii"), "sha256": hashlib.sha256(data).hexdigest()}}


class Package:
    def __init__(self, package_id, name, description):
        self.code = bytearray()
        self.manifest = {
            "format": "wh3-native-patch", "format_version": 2, "on_failure": "warn",
            "package": {"id": package_id, "version": VERSION, "name": name, "description": description},
            "requires_loader": {"min_version": "2.1.0", "capabilities": [
                "blocks.v1", "fixups.v1", "win64-unwind.v1", "startup-activation.v1", "signatures.v2"]},
            "target": {"id": "game", "filename": "Warhammer3.exe", "machine": "amd64"},
            "lifecycle": {"apply": "startup", "before": "game_initialization", "change": "restart", "lifetime": "process"},
            "allocation_policy": {"type": "module_window", "module": "game", "min_rva": "after_image",
                                  "max_rva_exclusive": "0x80000000"},
            "requires": [], "conflicts": [], "claims": [], "blocks": [], "signatures": [], "symbols": {},
            "guards": [], "writes": [], "fixups": [], "runtime_functions": [], "parameters": [], "assets": [],
        }

    def signature(self, name, pattern):
        self.manifest["signatures"].append(
            {"id": name, "module": "game", "scope": "executable", "pattern": pattern})

    def guard(self, name, target, expected):
        self.manifest["symbols"][name] = target
        self.manifest["guards"].append({"id": name, "at": symbol(name), "expected": expected})

    def append(self, code, fixups):
        """Add a stub to the code block; returns its offset in it."""
        self.code.extend(b"\xcc" * (-len(self.code) % 64))
        start = len(self.code)
        self.code.extend(code)
        for offset, target, addend, end in fixups:
            self.manifest["fixups"].append({
                "kind": "rel32", "at": {"block": "code", "offset": start + offset}, "target": target,
                "addend": addend, "relative_to": {"block": "code", "offset": start + end}})
        return start

    def jump(self, write_id, where, expected, stub_offset):
        """Replace whole instructions at `where` with a jump to a stub, padded with NOPs."""
        length = len(bytes.fromhex(expected))
        self.manifest["writes"].append({"id": write_id, "at": where, "expected": expected,
                                        "bytes": "e900000000" + "90" * (length - 5)})
        self.manifest["fixups"].append({
            "kind": "rel32", "at": {"write": write_id, "offset": 1}, "target": {"block": "code", "offset": stub_offset},
            "addend": 0, "relative_to": {"write": write_id, "offset": 5}})

    def finish(self, extra_blocks=()):
        self.manifest["blocks"] = [block("code", self.code, "rx", 64), *extra_blocks]
        return self.manifest


def character_posts(assembler):
    package = Package("whmm.load.character-posts", "Faster character post registration",
                      "Skips the duplicate search when a new CHARACTER_POST registers its observer.")
    package.signature("post_call", POST)
    package.signature("register", REGISTER)
    package.guard("register_callee", relative(signature("post_call"), 0x1F, 0x23), GUARD_REGISTER)
    package.guard("push", relative(symbol("register_callee"), 0xCC, 0xD0), GUARD_PUSH)
    code, fixups, _ = assembler.stub(POST_ADD, {
        "call_site": (at("post_call", 0x1E), 0),
        "after_call": (at("post_call", 0x23), 0),
        "append": (symbol("register_callee"), 0x4B),
    })
    start = package.append(code, fixups)
    package.jump("post_add", at("post_call", 0x17), "4881c1d01a0000", start)
    return package.finish()


def find_by_name(assembler):
    package = Package("whmm.load.find-by-name", "Faster find by name", "Compares string lengths before the bytes.")
    package.signature("find", FIND)
    package.guard("string_view", relative(signature("find"), 0x34, 0x38), GUARD_STRING)
    code, fixups, _ = assembler.stub(FIND_BY_NAME, {})
    start = package.append(code, fixups)
    package.jump("find_by_name", signature("find"), "48895c2408", start)
    return package.finish()


def building_synergies(assembler):
    package = Package("whmm.load.building-synergies", "Faster AI building synergies",
                      "Checks once per rule whether any building pair can overlap.")
    package.signature("synergy", SYNERGY)
    code, fixups, _ = assembler.stub(SYNERGY_CHECK, {"loop": (at("synergy", 0x25C), 0)})
    check = package.append(code, fixups)
    code, fixups, _ = assembler.stub(SYNERGY_PAIR, {"pair_scan": (at("synergy", 0x1B9), 0),
                                                    "pair_result": (at("synergy", 0x1DD), 0)})
    pair = package.append(code, fixups)
    package.jump("synergy_check", at("synergy", 0x19C), "e9bb000000", check)
    package.jump("synergy_pair", at("synergy", 0x1B1), "418b4504498b5508", pair)
    return package.finish()


def influence_maps(assembler):
    package = Package("whmm.load.influence-maps", "Faster AI influence maps", "Skips empty tree branches.")
    package.signature("influence", INFLUENCE)
    package.signature("walk", WALK)
    package.guard("tree_init", relative(signature("influence"), 0x34, 0x38), GUARD_TREE_INIT)
    package.manifest["symbols"]["lookup"] = relative(signature("influence"), 0x57, 0x5B)
    package.guard("walk_entry", relative(symbol("lookup"), 0x62, 0x66), GUARD_WALK_ENTRY)
    package.guard("walk_table", relative(signature("walk"), 0x0C, 0x10), GUARD_WALK_TABLE)
    code, fixups, _ = assembler.stub(INFLUENCE_STEP, {"next": (at("influence", 0xA5), 0)})
    start = package.append(code, fixups)
    package.jump("influence_step", at("influence", 0x9C), "83c30881fb00080000", start)
    return package.finish()


def light_probes(assembler):
    package = Package("whmm.load.light-probes", "Skip the duplicate light probe bake",
                      "A light probe bake started inside the same bake returns the previous result.")
    package.signature("outer", OUTER)
    package.signature("callback", CALLBACK)
    package.guard("loop_outer", relative(signature("outer"), 0x53, 0x57), GUARD_LOOP)
    package.guard("loop_callback", relative(signature("callback"), 0x60, 0x64), GUARD_LOOP)
    state = {name: ({"block": "state", "offset": offset}, 0)
             for name, offset in (("owner", 0), ("fiber", 8), ("self", 0x10), ("stack", 0x18))}
    unwind = bytearray()

    def describe(start, begin, end, info):
        package.manifest["runtime_functions"].append({
            "begin": {"block": "code", "offset": start + begin}, "end": {"block": "code", "offset": start + end},
            "unwind": {"block": "unwind", "offset": len(unwind)}})
        unwind.extend(bytes.fromhex(info))

    for name, text, epilog_info, site, expected, loop in (
            ("outer", PROBE_OUTER, UNWIND_OUTER_EPILOG, 0x48, "488b7424384883c4205f", "loop_outer"),
            ("callback", PROBE_CALLBACK, UNWIND_CALLBACK_EPILOG, 0x55, "488b7424404883c4205f", "loop_callback")):
        targets = {key: value for key, value in state.items() if "{" + key + "}" in text}
        targets["loop"] = (symbol(loop), 0)
        code, fixups, instructions = assembler.stub(text, targets)
        start = package.append(code, fixups)
        pop = next(i for i in instructions if i.mnemonic == "pop")
        describe(start, 0, pop.address, epilog_info)
        describe(start, pop.address, pop.address + pop.size, UNWIND_POP)
        if name == "outer":
            sub = next(i for i in instructions if i.mnemonic == "sub" and i.op_str == "rsp, 0x28")
            ret = next(i for i in instructions if i.mnemonic == "ret")
            describe(start, sub.address, ret.address + ret.size, UNWIND_CALL)
        package.jump(name, at(name, site), expected, start)
    package.manifest["validation"] = {
        "limitations": "A nested bake reached through the third caller of the loop or on another fiber is not detected."}
    return package.finish([block("unwind", unwind, "r", 4),
                           {"id": "state", "size": 0x20, "alignment": 16, "protection": "rw", "source": {"zero": True}}])


FILES = (("load_character_posts", character_posts), ("load_find_by_name", find_by_name),
         ("load_building_synergies", building_synergies), ("load_influence_maps", influence_maps),
         ("load_light_probes", light_probes))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, nargs="?", default=shared.GAME / "Warhammer3.exe")
    parser.add_argument("--output", type=Path, default=OUTPUT)
    parser.add_argument("--analysis-deps", type=Path)
    args = parser.parse_args()
    if args.analysis_deps:
        sys.path.insert(0, str(args.analysis_deps))
    assembler = Assembler()
    manifests = [(args.output / f"{name}.wh3patch.json", build(assembler)) for name, build in FILES]
    failures = []
    materialize.materialize(args.exe, manifests, lambda package, message: failures.append(f"{package}: {message}"))
    if failures:
        raise SystemExit("Not exported; the EXE does not match:\n" + "\n".join(failures))
    image = materialize.Image(args.exe)
    probes = materialize.Package(image, manifests[-1][1], 0, 0)
    if probes.resolve({"symbol": "loop_outer"}) != probes.resolve({"symbol": "loop_callback"}):
        raise SystemExit("Not exported; the two light-probe sites no longer call the same loop")
    image.close()
    args.output.mkdir(parents=True, exist_ok=True)
    for path, manifest in manifests:
        path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf8", newline="\n")
        print(path)


if __name__ == "__main__":
    main()
