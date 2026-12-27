"""Exercise the public worker path with a synthetic, committed history, never user data.

Run 'python splitter/verify_scale.py --full' to write and reopen every workbook.
The default exercises a single day/customer delivery plus a full query stream.
"""
import argparse
import csv
import hashlib
import json
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
from time import monotonic

from openpyxl import Workbook, load_workbook

from core import MAX_DATA_ROWS
from scale_fixture import CUSTOMER, HEADERS, ROWS, create_history
from worker import SOURCE_BYTES, dispatch


def require(ok, reason):
    if not ok:
        raise AssertionError(reason)


def digest(path):
    with path.open("rb") as fp:
        return hashlib.file_digest(fp, "sha256").hexdigest()


def validate_books(result, start, stop, customers, source_size):
    """Read back every cell in manifest order, independently of DuckDB."""
    cursor = {i: start + i for i in customers}
    checked = 0
    with open(result["manifest"], newline="", encoding="utf-8-sig") as fp:
        reader = csv.reader(fp)
        require(next(reader) == ["相对路径", "明细行数"], "Unexpected manifest header")
        entries = list(reader)
    require(len(entries) == len(set(row[0] for row in entries)) == result["files"], "Missing book")
    for file, rows in entries:
        path = Path(result["output"]) / file
        customer = int(path.stem.split("_")[0].removeprefix("客户"))
        step = 5 if customer == 0 else 20
        require(int(rows) == min(MAX_DATA_ROWS, len(range(cursor[customer], stop, step))), "Bad part size")
        with_book = load_workbook(path, read_only=True)
        try:
            data = with_book.active.iter_rows(values_only=True, max_col=len(HEADERS))
            require(list(next(data)) == HEADERS, "Incorrect headers")
            n = 0
            for row in data:
                i = cursor[customer]
                j = i % source_size
                expected = (2026, 4, i // (source_size // 2) + 1, f"客户{customer:02d}", f"OP-{i:08d}",
                            (i % 10001 - 5000) / 100, "北区" if j % 7 < 3 else "南区",
                            f"项目{j % 503}" if j % 19 else None)
                require(row == expected, f"Incorrect Excel row for sequence {i}: {row!r}")
                cursor[customer] += step
                n += 1
            require(n == int(rows), "Incorrect manifest row count")
            checked += n
        finally:
            with_book.close()
        print(f"verified xlsx rows={checked:,}", flush=True)
    require(checked == result["rows"] and min(cursor.values()) >= stop, "Incomplete customer stream")
    return checked


def verify_daily(root, db, rows, daily_rows=2):
    require(1 <= daily_rows <= MAX_DATA_ROWS, "Each daily file must fit in one Excel worksheet")
    for day, replaced, remaining in ((21, 0, rows + daily_rows),
                                     (20, rows // 20, rows + 2 * daily_rows - rows // 20)):
        path = root / f"daily-{day}.xlsx"
        book = Workbook(write_only=True)
        sheet = book.create_sheet("正式明细")
        sheet.append(HEADERS)
        for index in range(daily_rows):
            sheet.append([2026, 4, day, CUSTOMER, f"NEW-{day}-{index}", -1.23, "北区", "项目"])
        book.save(path)
        book.close()
        args = dict(db=str(db), files=[str(path)])
        preview = dispatch("import_preview", args)
        require(preview["rows"] == daily_rows and preview["replacedRows"] == replaced, "Bad daily preflight")
        info = dispatch("import_checked", dict(args, stamp=preview["stamp"]))
        require(info["rows"] == remaining, "Incorrect append/replace")
        print(f"day={day} inserted={daily_rows} replaced={replaced} rows={remaining}", flush=True)
    with_query = dict(db=str(db), offset=0, limit=10, field=HEADERS[4])
    for key, n in [(f"OP-{rows - 1:08d}", 0), ("NEW-", 2*daily_rows), ("OP-00000000", 1),
                   ("NEW-21-", daily_rows), ("NEW-20-", daily_rows)]:
        require(dispatch("lookup", dict(with_query, q=key))["total"] == n, "Wrong post-commit lookup")
    return info["rows"]


def check_stream(db, rows):
    seen = frames = 0

    def emit(line):
        nonlocal seen, frames
        require(len(line) <= SOURCE_BYTES, "Oversized frame")
        obj = json.loads(line)
        if "source" in obj:
            require(not frames and obj["source"] == dict(headers=HEADERS, total=rows), "Wrong stream header")
        else:
            chunk = obj["chunk"]
            require(frames and 0 < len(chunk) <= 256, "Unexpected stream chunk")
            for item in chunk:
                require(item[4] == f"OP-{seen:08d}", f"Out-of-order source row at {seen}")
                seen += 1
        frames += 1

    result = dispatch("query_source", dict(db=str(db)), emit=emit)
    require(result["rows"] == seen == rows, "Wrong snapshot total")
    return frames


def peak_process_bytes():
    """Peak resident working set for this process, including the test harness."""
    if sys.platform == "win32":
        import ctypes as ct
        class Counters(ct.Structure):
            _fields_ = [("cb", ct.c_uint32), ("faults", ct.c_uint32), ("peak", ct.c_size_t),
                        ("rest", ct.c_size_t * 7)]
        kernel = ct.WinDLL("kernel32", use_last_error=True)
        counters = Counters()
        counters.cb = ct.sizeof(counters)
        if not kernel.K32GetProcessMemoryInfo(ct.c_void_p(-1), ct.byref(counters), counters.cb):
            raise ct.WinError(ct.get_last_error())
        return counters.peak
    import resource
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss * (1 if sys.platform == "darwin" else 1024)


def run(root, rows=ROWS, full=False, daily_rows=2):
    report = {"rows": rows, "columns": len(HEADERS), "full": full}
    started = tick = monotonic()

    def milestone(label, **values):
        nonlocal tick
        now = monotonic()
        report[label] = {"seconds": round(now - tick, 3), "peakProcessBytes": peak_process_bytes(), **values}
        print(label, json.dumps(report[label], ensure_ascii=True), flush=True)
        tick = now

    db = root / "history.duckdb"
    create_history(db, rows)
    before = digest(db)
    milestone("seed", bytes=db.stat().st_size, sources=10, days=20)
    args = dict(db=str(db), selected=HEADERS, customer=HEADERS[3], region="", regionConfig="",
                start="2026-04-01", end="2026-04-20", names=[], output=str(root / "out"), separate=True)
    preview = dispatch("preview", args)
    largest = rows // 5
    books = (largest - 1) // MAX_DATA_ROWS + 1 + 16
    require(preview["rows"] == rows and preview["files"] == books, "Wrong preview totals")
    require((preview["groupCount"], preview["largestGroupRows"], preview["multipartGroups"])
            == (17, largest, int(largest > MAX_DATA_ROWS) + 16 * int(rows // 20 > MAX_DATA_ROWS)),
            "Wrong group and volume counts")
    require(max(group["rows"] for group in preview["groups"]) == largest, "Wrong largest group")
    milestone("preview", files=books, largest=largest)
    page = dispatch("lookup", dict(db=str(db), q="", field="", offset=rows - 25, limit=25))
    require(page["total"] == rows and page["rows"][-1][4] == f"OP-{rows - 1:08d}", "Wrong last page")
    milestone("lastPage", rows=len(page["rows"]))
    begin, end = 0, rows
    customers = [0, *[i for i in range(1, 20) if i % 5]]
    if not full:
        args.update(start="2026-04-20", names=[CUSTOMER])
        preview = dispatch("preview", args)
        customers = [0]
        begin = rows * 19 // 20
    last_log = 0

    def progress(msg):
        nonlocal last_log
        if monotonic() - last_log > 15:
            print(msg, flush=True)
            last_log = monotonic()

    result = dispatch("export", dict(args, stamp=preview["stamp"]), progress)
    require(result["files"] == preview["files"] and result["rows"] == preview["rows"], "Wrong delivery")
    milestone("delivered", rows=result["rows"], files=result["files"])
    checked = validate_books(result, begin, end, customers, rows // 10)
    milestone("reopened", rows=checked)
    frames = check_stream(db, rows)
    require(before == digest(db), "Read-only operation modified the split database")
    milestone("queryStream", frames=frames, rows=rows, unchanged=True)
    remaining = verify_daily(root, db, rows, daily_rows)
    milestone("daily", appended=daily_rows, replacedOld=rows // 20, replacedNew=daily_rows, remaining=remaining)
    report["elapsedSeconds"] = round(monotonic() - started, 3)
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rows", type=int, default=ROWS)
    parser.add_argument("--full", action="store_true")
    parser.add_argument("--day-rows", type=int, default=2)
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory(prefix="eqs-scale-") as tmp:
        data = run(Path(tmp), args.rows, args.full, args.day_rows)
    if args.report:
        args.report.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    print("Scale check passed", flush=True)
