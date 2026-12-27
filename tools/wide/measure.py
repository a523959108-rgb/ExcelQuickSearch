"""Benchmark fresh generated files only. Stages run in separate processes for peak RSS."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import threading
from time import monotonic

import psutil

from checks import query, align, check, repeated, left, order


def size(path):
    try:
        return path.stat().st_size
    except FileNotFoundError:
        return 0


def digest(path):
    with open(path, "rb") as file:
        return hashlib.file_digest(file, "sha256").digest()


def sample(done, peak, root):
    parent = psutil.Process()
    free = shutil.disk_usage(root).free
    while not done.is_set():
        total = 0
        for proc in [parent, *parent.children()]:
            try:
                m = proc.memory_info()
                role = "driver" if proc.pid == parent.pid else "engine"
                total += m.rss
                for k, value in ((role+"Rss", m.rss), (role+"PeakWS", getattr(m, "peak_wset", 0)),
                                 (role+"Private", getattr(m, "private", 0))):
                    if value:
                        peak[k] = max(value, peak.get(k, 0))
            except (psutil.NoSuchProcess, psutil.AccessDenied):
                pass
        for k, value in (("rssTogether", total), ("wal", size(root / "wide.db-wal")),
                         ("diskDelta", free-shutil.disk_usage(root).free)):
            peak[k] = max(value, peak.get(k, 0))
        done.wait(.05)


@contextmanager
def client(opts, result):
    env = dict(os.environ, TMP=str(opts.root), TEMP=str(opts.root), TMPDIR=str(opts.root))
    with subprocess.Popen([opts.engine, opts.root], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env) as p:
        try:
            engine = psutil.Process(p.pid)

            def read(label):
                line = p.stdout.readline()
                if not line:
                    raise RuntimeError(f"Engine stopped at {label} exit={p.poll()}")
                record = json.loads(line)
                elapsed = record["elapsedUs"]/1000
                result["ms"][label] = elapsed
                if "_link_" not in label:
                    mem = engine.memory_info()
                    cpu = engine.cpu_times()
                    io = engine.io_counters() if hasattr(engine, "io_counters") else None
                    result.setdefault("afterCall", {})[label] = dict(
                        rss=mem.rss, peakWS=getattr(mem, "peak_wset", 0),
                        private=getattr(mem, "private", 0), cpuSec=round(cpu.user+cpu.system, 4),
                        readBytes=getattr(io, "read_bytes", None))
                    print(f"{label} ms={elapsed}", flush=True)
                return record.get("data")

            def call(label, op, **args):
                p.stdin.write(json.dumps(dict(op=op, args=args)).encode()+b"\n")
                p.stdin.flush()
                return read(label)
            read("open")
            yield call
        finally:
            p.stdin.close()
            p.wait(timeout=30)
        check(p.returncode == 0, "Engine returned nonzero")


def run(opts, result):
    stage, root, n = opts.stage, opts.root, opts.rows
    if stage == "long":
        from fixture import long_text
        long_text(root, result)
    elif stage.startswith("seed"):
        from fixture import create
        side = stage[-1]
        lib = root / f"{side}.duckdb"
        result["sourceBytes"] = create(lib, side, n, opts.reserve_mib)
    elif stage.startswith("ingest"):
        from fixture import Warehouse  # Also sets up the production worker path.
        from worker import dispatch
        side = stage[-1]
        lib = root / f"{side}.duckdb"
        result["sourceBytes"] = size(lib)
        original = digest(lib)
        started = monotonic()
        with subprocess.Popen([opts.engine, root, side, str(n), str(opts.reserve_mib)],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as p:
            try:
                sent = dispatch("query_source", dict(db=str(lib)), emit=p.stdin.write)
            finally:
                p.stdin.close()
            reply = json.loads(p.stdout.readline())
            check(p.wait() == 0 and sent["rows"] == n, "Bad ingestion")
        result["ms"].update(index=reply["elapsedUs"]/1000, pipe=round(1000*(monotonic()-started), 3))
        check(digest(lib) == original, "Production query modified the split source")
        result["unchanged"] = True
    elif stage == "warehouse":
        from fixture import Warehouse
        from worker import dispatch
        for side in ("A", "B"):
            lib = root / f"{side}.duckdb"
            for label, field, q, offset in (("last", "", "", n-10), ("match", "明细唯一序号", f"LN-{n-1:08d}", 0)):
                t = monotonic()
                v = dispatch("lookup", dict(db=str(lib), q=q, field=field, offset=offset, limit=10))
                result["ms"][side+label] = round(1000*(monotonic()-t), 3)
                check(v["total"] == (1 if q else n) and len(v["rows"][0]) == 100, "Bad split lookup")
    else:
        with client(opts, result) as call:
            if stage == "repeat":
                repeated(call, n, result)
            elif stage == "order":
                order(call, n, result)
            elif stage == "left":
                left(call, n, result)
            elif stage in ("single", "lookup"):
                query(call, n, result, stage == "lookup", opts.extended)
            else:
                align(call, n, result, stage[:2], not opts.first_only, stage.endswith("tail"), stage.endswith("multi"))


if __name__ == "__main__":
    cmd = argparse.ArgumentParser(description=__doc__)
    cmd.add_argument("stage", choices=["seedA", "seedB", "ingestA", "ingestB", "single",
                                      "warehouse", "lookup", "AB", "BA", "ABtail", "BAtail", "ABmulti", "BAmulti", "repeat", "long", "left", "order"])
    cmd.add_argument("--rows", type=int, default=100_000)
    cmd.add_argument("--engine", type=Path, default=Path("src-tauri/target/release/examples/wide"))
    cmd.add_argument("--root", type=Path, required=True)
    cmd.add_argument("--report", type=Path, required=True)
    cmd.add_argument("--reserve-mib", type=int, default=4096)
    cmd.add_argument("--first-only", action="store_true")
    cmd.add_argument("--extended", action="store_true", help="Also verify scattered keys and frequent values")
    opts = cmd.parse_args()
    opts.engine = opts.engine.resolve()
    opts.root = opts.root.resolve()
    opts.root.mkdir(parents=True, exist_ok=True)
    opts.report.mkdir(parents=True, exist_ok=True)
    done = threading.Event()
    result = dict(rows=opts.rows, columns=100, stage=opts.stage, peakBytes={}, ms={},
                  platform=platform.platform(), cores=os.cpu_count(), ram=psutil.virtual_memory().total,
                  commit=os.getenv("GITHUB_SHA"), passed=False)
    sampler = threading.Thread(target=sample, args=(done, result["peakBytes"], opts.root), daemon=True)
    start = monotonic()
    sampler.start()
    try:
        run(opts, result)
        check(result["peakBytes"].get("rssTogether", 0) > 0, "Memory sampling failed")
        result["passed"] = True
    finally:
        done.set()
        sampler.join()
        result["wallSec"] = round(monotonic()-start, 3)
        result["dbBytes"] = size(opts.root/"wide.db")
        result["remainingWalBytes"] = size(opts.root/"wide.db-wal")
        result["freeBytes"] = shutil.disk_usage(opts.root).free
        (opts.report/f"{opts.stage}.json").write_text(json.dumps(result, indent=2, ensure_ascii=False), encoding="utf-8")
        print({k: v for k, v in result.items() if k not in ("ms", "afterCall")}, flush=True)

