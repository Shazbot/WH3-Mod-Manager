#!/usr/bin/env python3
"""Run the offline fixtures of the "Optimize game" packages: each calls the stock code and the patched code of the same
functions natively. Needs Linux (WSL), gcc, libzstd.so.1 and the Python with keystone and capstone. Nothing of the game
is started, and the game folder is only read.

    python3 -B run.py <Warhammer3.exe 9.0.6> <work directory> [fixture name...]

The fixture of load.read-files is a Windows program with its own runner, read_files.py.
"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import export_game_optimizations as export
import export_load_patches as load
import materialize

PARALLEL = 3  # the heap fixtures need several hundred MB each
PACKS = ("db.pack", "data.pack", "variants_dds4.pack")


def main():
    exe, work, *only = sys.argv[1:]
    work = Path(work).resolve()
    work.mkdir(parents=True, exist_ok=True)
    stock = work / "stock.exe"
    if not stock.exists():
        shutil.copyfile(exe, stock)  # reading a copy is much faster than the Windows drive
    manifests = [(path, json.loads(path.read_text(encoding="utf8"))) for path in sorted(load.OUTPUT.glob("*.wh3patch.json"))
                 if path.name != "mimalloc.wh3patch.json"]  # replaces the small blocks; tools/mimalloc/src/check.py
    data, applied = materialize.materialize(stock, manifests)
    if len(applied) != len(manifests):
        raise SystemExit("not every package applied")
    (work / "all.exe").write_bytes(data)
    print(f"all.exe: {len(applied)} packages")

    steps = [item for item in manifests if item[1]["package"]["id"] == "whmm.load.memory-steps"]
    (work / "steps.exe").write_bytes(materialize.materialize(stock, steps)[0])

    assembler = load.Assembler()
    image = export.open_image(stock, assembler)
    broken = [kind for kind in export.BROKEN if kind]
    for kind in broken:
        manifest = export.small_blocks(image, assembler, kind)
        (work / f"broken-{kind}.exe").write_bytes(materialize.materialize(stock, [(load.OUTPUT / "x", manifest)])[0])
    image.close()

    corpus = work / "corpus.bin"
    if not corpus.exists():
        packs = [str(Path(exe).parent / "data" / name) for name in PACKS]
        subprocess.run([sys.executable, "-B", str(HERE / "corpus.py"), str(corpus), *packs], check=True)

    for source in sorted(HERE.glob("*.c")):
        if source.stem.endswith("_windows"):  # a Windows program, run by read_files.py
            continue
        subprocess.run(["gcc", "-O2", "-w", "-pthread", str(source), "-o", str(work / source.stem)], check=True)

    pair = ["stock.exe", "all.exe"]
    jobs = [("fp_check", ["fp_check", *pair]), ("sorted_lookup", ["sorted_lookup", *pair, "exhaustive"]),
            ("text_filter", ["text_filter", *pair]), ("text_compare", ["text_compare", *pair]),
            ("pool_free threads", ["pool_free", *pair, "1", "2000000", "threads"]),
            ("pool_free bench", ["pool_free", *pair, "2", "6000000", "bench"]),
            ("pool_free seed 3", ["pool_free", *pair, "3", "6000000"]),
            ("save_affinity", ["save_affinity", *pair]), ("light_probes", ["light_probes", *pair]),
            ("trade_and_erase", ["trade_and_erase", *pair]),
            ("unpacking", ["unpacking", *pair, "corpus.bin", "114488c"])]
    for mode, size in (("mix", 300000), ("churn", 200), ("imbalance", 500000), ("dfree", 100), ("cap", 100),
                       ("detach", 50), ("tlsfail", 100000), ("tlshigh", 100000), ("bench", 2000000)):
        for name in pair:
            jobs.append((f"small_blocks {mode} {name}", ["small_blocks", name, mode, "1", str(size)]))
    for name in ("stock.exe", "steps.exe", "all.exe"):
        jobs.append((f"small_blocks grow {name}", ["small_blocks", name, "grow", "1", "600"]))
    for kind in broken:
        for mode, size in (("mix", 300000), ("dfree", 100), ("cap", 100), ("detach", 50)):
            jobs.append((f"broken {kind} {mode}", ["small_blocks", f"broken-{kind}.exe", mode, "1", str(size)]))
    # The pool fixture must reject a reset that does not clear the tables.
    jobs.append(("broken noclear pool", ["pool_free", *pair, "1", "2000000", "noclear"]))
    if only:
        jobs = [job for job in jobs if any(job[0].startswith(wanted) for wanted in only)]

    def run(job):
        name, command = job
        environment = dict(os.environ, **({"GAP": "1"} if " grow " in name else {}))
        start = time.time()
        try:
            done = subprocess.run([str(work / command[0]), *command[1:]], cwd=work, env=environment, timeout=400,
                                  capture_output=True, text=True, errors="replace")
            code, output = done.returncode, done.stdout + done.stderr
        except subprocess.TimeoutExpired:
            code, output = "timeout", ""
        return name, code, output, time.time() - start

    failed, caught = [], {}
    with ThreadPoolExecutor(PARALLEL) as pool:
        for name, code, output, seconds in pool.map(run, jobs):
            lines = output.strip().splitlines()
            print(f"== {name}: exit {code}, {seconds:.0f} s")
            if name.startswith("broken "):
                kind = name.split()[1] + (" pool" if name.endswith("pool") else "")
                caught[kind] = caught.get(kind, False) or code != 0
                print("\n".join(lines[-1:]))
            else:
                print("\n".join(lines[-12:]))
                if code != 0:
                    failed.append(name)
    for kind, was in caught.items():
        print(f"broken build {kind}: {'rejected' if was else 'NOT REJECTED'}")
        if not was:
            failed.append("broken " + kind)
    print("FAILED: " + ", ".join(failed) if failed else "all fixtures passed")
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
