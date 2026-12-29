#!/usr/bin/env python3
"""Run read_files_windows.c, the fixture of load.read-files: stock against the image with every package applied, on the
game's own pack files. It is a Windows program, so it is apart from run.py. Needs WSL, Visual Studio's C++ tools and the
Python with keystone and capstone. Nothing of the game is started, and the game folder is only read.

    python3 -B read_files.py <Warhammer3.exe 9.0.6> <work directory> [--vcvars vcvars64.bat] [--seed N]
"""
import argparse
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import export_load_patches as load
import materialize

THREADS, ROUNDS = 12, 600
VSWHERE = "/mnt/c/Program Files (x86)/Microsoft Visual Studio/Installer/vswhere.exe"


def windows(path):
    return subprocess.run(["wslpath", "-w", str(path)], capture_output=True, text=True, check=True).stdout.strip()


def find_vcvars():
    found = subprocess.run(
        [VSWHERE, "-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
         "-find", r"VC\Auxiliary\Build\vcvars64.bat"], capture_output=True, text=True, check=True).stdout.split("\n")
    if not found[0].strip():
        raise SystemExit("Visual Studio's C++ tools were not found; pass --vcvars")
    return found[0].strip()


def loadable(image):
    """Windows only maps an image whose sections are adjacent: stretch materialize's code section to its data section."""
    data = bytearray(image)
    pe = struct.unpack_from("<I", data, 0x3C)[0]
    table = pe + 24 + struct.unpack_from("<H", data, pe + 20)[0]
    headers = {bytes(data[at:at + 8]).rstrip(b"\0"): at
               for at in range(table, table + 40 * struct.unpack_from("<H", data, pe + 6)[0], 40)}
    code, state = headers[b".whmmc"], headers[b".whmmd"]
    start, end = (struct.unpack_from("<I", data, at + 12)[0] for at in (code, state))
    struct.pack_into("<I", data, code + 8, end - start)
    return bytes(data)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("exe", type=Path)
    parser.add_argument("work", type=Path)
    parser.add_argument("--vcvars", help="Windows path of vcvars64.bat")
    parser.add_argument("--seed", type=int, default=1)
    args = parser.parse_args()
    work = args.work.resolve()
    work.mkdir(parents=True, exist_ok=True)
    stock = work / "stock.exe"
    if not stock.exists():
        shutil.copyfile(args.exe, stock)
    manifests = [(path, json.loads(path.read_text(encoding="utf8"))) for path in sorted(load.OUTPUT.glob("*.wh3patch.json"))
                 if path.name != "mimalloc.wh3patch.json"]
    data, applied = materialize.materialize(stock, manifests)
    if len(applied) != len(manifests):
        raise SystemExit("not every package applied")
    for name in ("all.exe", "all2.exe"):
        (work / name).write_bytes(loadable(data))
    package = applied["whmm.load.read-files"]
    print(f"all.exe: {len(applied)} packages")

    packs = sorted((args.exe.resolve().parent / "data").glob("*.pack"))
    (work / "packs.txt").write_text("".join(windows(path) + "\n" for path in packs), encoding="utf8")
    program = work / "read_files_windows.exe"
    batch = work / "run.bat"
    arguments = " ".join([
        f'"{windows(program)}"', *(f'"{windows(work / name)}"' for name in ("stock.exe", "all.exe", "all2.exe")),
        hex(package.at["data"]), hex(package.at["state"]), f'"{windows(work / "packs.txt")}"',
        str(args.seed), str(ROUNDS), str(THREADS)])
    batch.write_text("\r\n".join([
        "@echo off",
        f'call "{args.vcvars or find_vcvars()}" >nul || exit /b 1',
        f'cl /nologo /O2 /Fo"{windows(work / "read_files_windows.obj")}" /Fe"{windows(program)}" '
        f'"{windows(HERE / "read_files_windows.c")}" || exit /b 1',
        arguments, "exit /b %errorlevel%", ""]), newline="")
    sys.stdout.flush()
    sys.exit(subprocess.run(["/mnt/c/Windows/System32/cmd.exe", "/d", "/c", windows(batch)], cwd="/mnt/c").returncode)


if __name__ == "__main__":
    main()
