"""Windows half of unwind_check.py: unwind_windows.py <plan.json>. The image is copied into private memory (nothing
runs) and both its function table and the packages' entries are registered as the helper registers them."""
import ctypes
from ctypes import wintypes as w
import json
import struct
import sys

k = ctypes.WinDLL("kernel32", use_last_error=True)
n = ctypes.WinDLL("ntdll")
V, Q = ctypes.c_void_p, ctypes.c_uint64
k.VirtualAlloc.argtypes = [V, ctypes.c_size_t, w.DWORD, w.DWORD]
k.VirtualAlloc.restype = V
k.LoadLibraryExW.argtypes = [w.LPCWSTR, V, w.DWORD]
k.LoadLibraryExW.restype = V
n.RtlLookupFunctionEntry.argtypes = [Q, V, V]
n.RtlLookupFunctionEntry.restype = V
n.RtlVirtualUnwind.argtypes = [w.DWORD, Q, Q, V, V, V, V, V]
n.RtlVirtualUnwind.restype = V
n.RtlAddFunctionTable.argtypes = [V, w.DWORD, Q]
n.RtlAddFunctionTable.restype = ctypes.c_ubyte

plan = json.load(open(sys.argv[1]))
data = open(plan["image"], "rb").read()
pe = struct.unpack_from("<I", data, 60)[0]
size = struct.unpack_from("<I", data, pe + 24 + 56)[0]
base = k.VirtualAlloc(None, size, 0x3000, 0x04)
assert base
table = pe + 24 + struct.unpack_from("<H", data, pe + 20)[0]
for index in range(struct.unpack_from("<H", data, pe + 6)[0]):
    virtual, rva, raw_size, raw = struct.unpack_from("<IIII", data, table + 40 * index + 8)
    if raw_size > 100_000_000:
        continue
    if virtual:
        raw_size = min(raw_size, virtual)
    ctypes.memmove(base + rva, data[raw:raw + raw_size], raw_size)
# Stock addresses are unwound with the replaced bytes put back: a jump written there would read as a tail call.
for rva, original in plan["restore"]:
    ctypes.memmove(base + rva, bytes.fromhex(original), len(original) // 2)
pdata, length = struct.unpack_from("<II", data, pe + 24 + 112 + 24)
assert n.RtlAddFunctionTable(base + pdata, length // 12, base)
entries = (ctypes.c_uint32 * (3 * len(plan["functions"])))(*[v for f in plan["functions"] for v in f])
assert n.RtlAddFunctionTable(entries, len(plan["functions"]), base)

stack = (Q * 4096)(*[0x500000000000 + 8 * i for i in range(4096)])
sp = (ctypes.addressof(stack) + 8192) & ~15
slot = (sp - ctypes.addressof(stack)) // 8
REGISTERS = "rax rcx rdx rbx rsp rbp rsi rdi r8 r9 r10 r11 r12 r13 r14 r15".split()
NONVOLATILE = [REGISTERS.index(r) for r in "rbx rbp rsi rdi r12 r13 r14 r15".split()]


def unwind(rip, module_base=None):
    raw = ctypes.create_string_buffer(1232 + 16)
    address = (ctypes.addressof(raw) + 15) & ~15
    context = (Q * 154).from_address(address)
    for i in range(16):
        context[15 + i] = 0x1111 * (i + 1)
    context[15 + 4] = sp
    context[31] = rip
    found_base = Q()
    function = n.RtlLookupFunctionEntry(rip, ctypes.byref(found_base), None)
    if not function:  # a leaf: the return address is at rsp
        return [0x1111 * (i + 1) for i in NONVOLATILE], stack[slot], sp + 8
    handler, frame = V(), Q()
    n.RtlVirtualUnwind(0, found_base.value, rip, function, address, ctypes.byref(handler), ctypes.byref(frame), None)
    return [context[15 + i] for i in NONVOLATILE], context[31], context[15 + 4]


counts, bad = {}, 0
for name, rva, state in plan["checks"]:
    got = unwind(base + rva)
    if state[0] == "stock":
        wanted = unwind(base + state[1])
        ok = got == wanted and wanted[2] > sp + 8  # these stock frames are never empty
    else:
        depth, saved = state[1], dict(state[2])
        registers = [0x1111 * (i + 1) for i in NONVOLATILE]
        for register, level in saved.items():
            registers[NONVOLATILE.index(REGISTERS.index(register))] = stack[slot + (depth - level) // 8]
        wanted = registers, stack[slot + depth // 8], sp + depth + 8
        ok = got == wanted
        if not ok and name == "whmm.load.light-probes":
            # After "mov rsi, [rsp+0x40]" the register and its slot hold the same value; either source is right.
            registers[NONVOLATILE.index(6)] = stack[slot + (depth + 0x18) // 8]
            ok = got == wanted or got == (registers, wanted[1], wanted[2])
    counts[name] = counts.get(name, 0) + 1
    if not ok:
        bad += 1
        if bad <= 8:
            print("WRONG", name, hex(rva), state, "rsp", got[2] - sp, "wanted", wanted[2] - sp)
for name, count in counts.items():
    print(f"{name}: {count} instructions")
print("instructions checked", sum(counts.values()), "wrong", bad)

if plan["blob"]:
    dll = k.LoadLibraryExW(plan["blob_file"], None, 1)
    assert dll
    read = lambda a, c: ctypes.string_at(dll + a, c)
    e = struct.unpack("<I", read(60, 4))[0]
    table_rva, table_size = struct.unpack("<II", read(e + 24 + 112 + 24, 8))
    blob = [struct.unpack("<III", read(table_rva + i, 12)) for i in range(0, table_size, 12)]
    delta = plan["blob"]["rva"] - 0x1000

    def relative(rip, module_base):  # addresses inside an instruction can send the unwinder to nonsense: on both sides
        try:
            registers, ip, rsp = unwind(rip)
        except OSError:
            return "fault"
        inside = lambda v: v - module_base if module_base <= v < module_base + 0x20000000 else v
        return [inside(v) for v in registers], inside(ip), rsp

    addresses = wrong = 0
    for begin, end, _ in blob:
        for rva in range(begin, end):
            wrong += relative(dll + rva, dll) != relative(base + delta + rva, base + delta)
            addresses += 1
    print("zstd code: entries", len(blob), "of", plan["blob"]["functions"], "addresses", addresses, "wrong", wrong)
    bad += wrong + (len(blob) != plan["blob"]["functions"])
sys.exit(1 if bad else 0)
