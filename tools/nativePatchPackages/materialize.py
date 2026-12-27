#!/usr/bin/env python3
"""Test tool: apply patch manifests to an EXE image the way the native loader does, and write the patched image.

Never run against an image that will be launched as a game; the output is for offline fixtures.
A package that fails to resolve or verify is skipped with a warning and the others stay (`on_failure: warn`).

    python3 -B materialize.py <exe> <output> <manifest.wh3patch.json>...
"""
import base64
import hashlib
import json
from pathlib import Path
import re
import struct
import sys

import export as shared

CODE_SECTION = 0x60000020
DATA_SECTION = 0xC0000040


class Image(shared.OriginalImage):
    """An x64 PE as the loader sees it (any build)."""

    def __init__(self, path):
        super().__init__(path, sha256=None)
        pe = struct.unpack_from("<I", self.data, 0x3C)[0]
        self.optional = pe + 24
        self.image_size = struct.unpack_from("<I", self.data, self.optional + 56)[0]
        self.section_alignment, self.file_alignment = struct.unpack_from("<II", self.data, self.optional + 32)
        self.count_at = pe + 6
        self.table = pe + 24 + struct.unpack_from("<H", self.data, pe + 20)[0]
        self.matches = {}
        self.sections_mapped = {}

    def mapped(self, flag):
        """[(RVA, bytes as loaded)] of the sections with `flag`."""
        if flag not in self.sections_mapped:
            self.sections_mapped[flag] = [
                (rva, self.data[raw:raw + raw_size] + bytes(size - raw_size))
                for rva, size, raw_size, raw, flags in self.sections if flags & flag]
        return self.sections_mapped[flag]

    def signature(self, pattern, scope="executable"):
        """The one match of a `??`-wildcard pattern in the mapped sections of `scope`."""
        key = (pattern, scope)
        if key not in self.matches:
            # Searched again from the next byte, so that overlapping matches count, as in the loader; unlike a
            # lookahead, this lets `re` skip ahead to the pattern's first bytes.
            expression = re.compile(b"".join(
                b"." if token == "??" else re.escape(bytes.fromhex(token)) for token in pattern.split()
            ), re.DOTALL)
            found = []
            flag = 0x20000000 if scope == "executable" else 0x40000000
            for rva, mapped in self.mapped(flag):
                position = 0
                while match := expression.search(mapped, position):
                    found.append(rva + match.start())
                    position = match.start() + 1
            self.matches[key] = found
        found = self.matches[key]
        if len(found) != 1:
            raise ValueError(f"signature matched {len(found)} locations; expected exactly one")
        return found[0]


def align(value, to):
    return (value + to - 1) // to * to


class Package:
    """One manifest resolved against an image, with its blocks placed from `code_rva` / `state_rva`."""

    def __init__(self, image, manifest, code_rva, state_rva, directory=None):
        self.image = image
        self.manifest = manifest
        self.blocks = {}
        self.at = {}
        cursor = {"rx": code_rva, "r": code_rva, "rw": state_rva}
        for block in manifest["blocks"]:
            data = self.block_bytes(block, directory)
            section = "rw" if block["protection"] == "rw" else "rx"
            at = align(cursor[section], block["alignment"])
            cursor[section] = at + len(data)
            if section == "rx":
                cursor["r"] = cursor[section]
            self.blocks[block["id"]] = data
            self.at[block["id"]] = at
        self.code_end, self.state_end = cursor["rx"], cursor["rw"]
        self.signatures = {
            item["id"]: image.signature(item["pattern"], item.get("scope", "executable")) for item in manifest["signatures"]
        }

    def block_bytes(self, block, directory):
        source = block["source"]
        if "base64" in source:
            data = base64.b64decode(source["base64"])
        elif "hex" in source:
            data = bytes.fromhex(source["hex"])
        elif "file" in source:
            data = (directory / source["file"]).read_bytes()
        else:
            data = bytes(block["size"])
        if len(data) != block["size"]:
            raise ValueError(f"block {block['id']} has the wrong size")
        if "sha256" in source and hashlib.sha256(data).hexdigest() != source["sha256"]:
            raise ValueError(f"block {block['id']} hash mismatch")
        return bytearray(data)

    def resolve(self, reference, depth=0):
        if depth > 64:
            raise ValueError("address reference nesting is too deep")
        if "signature" in reference:
            return self.signatures[reference["signature"]] + reference.get("offset", 0)
        if "symbol" in reference:
            return self.resolve(self.manifest["symbols"][reference["symbol"]], depth + 1)
        if "block" in reference:
            return self.at[reference["block"]] + reference["offset"]
        if "module" in reference:
            return int(reference["rva"], 16)
        derived = reference["relative"]
        start = self.resolve(derived["from"], depth + 1)
        width = 4 if derived["kind"] == "rel32" else 1
        operand = self.image.read(start + derived["operand_offset"], width)
        return start + derived["instruction_end_offset"] + int.from_bytes(operand, "little", signed=True)

    def prepare(self):
        """Verify guards and expected bytes, apply fixups; returns the writes as {rva: bytes}."""
        for guard in self.manifest["guards"]:
            expected = bytes.fromhex(guard["expected"])
            if self.image.read(self.resolve(guard["at"]), len(expected)) != expected:
                raise ValueError(f"guard {guard['id']} does not match")
        writes = {}
        for write in self.manifest["writes"]:
            expected = bytes.fromhex(write["expected"])
            at = self.resolve(write["at"])
            if self.image.read(at, len(expected)) != expected:
                raise ValueError(f"expected bytes do not match at write {write['id']}")
            writes[write["id"]] = (at, bytearray.fromhex(write["bytes"]))
        for fixup in self.manifest["fixups"]:
            field = fixup["at"]
            destination = self.blocks[field["block"]] if "block" in field else writes[field["write"]][1]
            target = self.resolve(fixup["target"]) + fixup["addend"]
            if fixup["kind"] in ("rel32", "rel8"):
                relative_to = fixup["relative_to"]
                if "write" in relative_to:
                    base = writes[relative_to["write"]][0] + relative_to["offset"]
                else:
                    base = self.resolve(relative_to)
                width = 4 if fixup["kind"] == "rel32" else 1
                destination[field["offset"]:field["offset"] + width] = (target - base).to_bytes(width, "little", signed=True)
            elif fixup["kind"] == "rva32":
                destination[field["offset"]:field["offset"] + 4] = (target - self.resolve(fixup["base"])).to_bytes(4, "little")
            elif fixup["kind"] == "abs64":  # the image is used at its preferred base
                destination[field["offset"]:field["offset"] + 8] = (self.image.base + target).to_bytes(8, "little")
            else:
                raise ValueError(f"materializer does not implement fixup kind {fixup['kind']}")
        for function in self.manifest["runtime_functions"]:
            begin, end, unwind = (self.resolve(function[key]) for key in ("begin", "end", "unwind"))
            if not begin < end or unwind % 4:
                raise ValueError("invalid runtime function")
        return {at: bytes(data) for at, data in writes.values()}


def materialize(exe, manifests, warn=lambda package, message: print(f"WARNING {package}: skipped: {message}", file=sys.stderr)):
    """Returns (patched image bytes, {package id: Package} of the applied ones)."""
    image = Image(exe)
    start = align(image.image_size, image.section_alignment)
    state_start = start + 0x100000
    code, state = bytearray(), bytearray()
    applied, writes = {}, {}
    for path, manifest in manifests:
        name = manifest["package"]["id"]
        try:
            package = Package(image, manifest, start + len(code), state_start + len(state), Path(path).parent)
            prepared = package.prepare()
            for at, data in prepared.items():
                for other, other_data in writes.items():
                    if at < other + len(other_data) and other < at + len(data):
                        raise ValueError(f"write at {at:#x} overlaps another package")
        except (ValueError, KeyError, IndexError) as error:
            warn(name, str(error))
            continue
        writes.update(prepared)
        for block in manifest["blocks"]:
            buffer, origin = (state, state_start) if block["protection"] == "rw" else (code, start)
            at = package.at[block["id"]] - origin
            buffer.extend(b"\xcc" * (at - len(buffer)) if buffer is code else bytes(at - len(buffer)))
            buffer.extend(package.blocks[block["id"]])
        applied[name] = package
    data = bytearray(image.data[:])
    for rva, replacement in writes.items():
        for section_rva, _, raw_size, raw, _ in image.sections:
            if section_rva <= rva and rva + len(replacement) <= section_rva + raw_size:
                data[raw + rva - section_rva:raw + rva - section_rva + len(replacement)] = replacement
                break
        else:
            raise ValueError(f"write at {rva:#x} is not backed by the file")
    count = struct.unpack_from("<H", data, image.count_at)[0]
    headers = struct.unpack_from("<I", data, image.optional + 60)[0]
    end = start
    for name, rva, content, flags in ((b".whmmc", start, code, CODE_SECTION), (b".whmmd", state_start, state, DATA_SECTION)):
        if not content:
            continue
        entry = image.table + 40 * count
        if entry + 40 > headers or any(data[entry:entry + 40]):
            raise ValueError("no room for another section header")
        raw = align(len(data), image.file_alignment)
        size = align(len(content), image.file_alignment)
        data.extend(bytes(raw - len(data)))
        data.extend(content + bytes(size - len(content)))
        struct.pack_into("<8sIIIIIIHHI", data, entry, name, len(content), rva, size, raw, 0, 0, 0, 0, flags)
        count += 1
        end = rva + len(content)
    struct.pack_into("<H", data, image.count_at, count)
    struct.pack_into("<I", data, image.optional + 56, align(end, image.section_alignment))
    image.close()
    return bytes(data), applied


def main():
    exe, output, *paths = sys.argv[1:]
    manifests = [(path, json.loads(Path(path).read_text(encoding="utf8"))) for path in paths]
    data, applied = materialize(Path(exe), manifests)
    Path(output).write_bytes(data)
    for name, package in applied.items():
        print(name, {key: hex(value) for key, value in package.signatures.items()})
    print(f"{len(applied)}/{len(manifests)} packages applied")


if __name__ == "__main__":
    main()
