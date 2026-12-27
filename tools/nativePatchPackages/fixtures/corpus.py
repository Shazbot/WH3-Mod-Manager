#!/usr/bin/env python3
"""Build the unpacking fixture's corpus from real packs (read only): records of u32 packed size, u32 unpacked size, frame.

    python3 -B corpus.py <output> <pack>...
Frames are found by their magic number and kept if the system's libzstd decodes all of them.
"""
import ctypes
import re
import struct
import sys

zstd = ctypes.CDLL("libzstd.so.1")
for name in ("ZSTD_findFrameCompressedSize", "ZSTD_decompress", "ZSTD_getFrameContentSize"):
    getattr(zstd, name).restype = ctypes.c_uint64
zstd.ZSTD_findFrameCompressedSize.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
zstd.ZSTD_getFrameContentSize.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
zstd.ZSTD_decompress.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_char_p, ctypes.c_size_t]

LIMIT, PER_PACK, READ = 64 << 20, 96 << 20, 128 << 20
output, *packs = sys.argv[1:]
room = ctypes.create_string_buffer(LIMIT)
total = frames = 0
with open(output, "wb") as out:
    for pack in packs:
        with open(pack, "rb") as file:
            data = file.read(READ)
        taken = count = end = 0
        for match in re.finditer(re.escape(bytes.fromhex("28b52ffd")), data):
            at = match.start()
            if at < end or taken >= PER_PACK or count >= 500:
                continue
            tail = data[at:at + LIMIT]
            size = zstd.ZSTD_findFrameCompressedSize(tail, len(tail))
            if size > len(tail):
                continue
            unpacked = zstd.ZSTD_decompress(room, LIMIT, tail, size)
            if not 0 < unpacked <= LIMIT:
                continue
            out.write(struct.pack("<II", size, unpacked) + data[at:at + size])
            end, taken, count = at + size, taken + unpacked, count + 1
        print(f"{pack.rsplit('/', 1)[-1]}: {count} frames, {taken >> 20} MB")
        total, frames = total + taken, frames + count
print(f"corpus: {frames} frames, {total >> 20} MB unpacked")
