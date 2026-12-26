"""End-to-end wide XLSX regression for the frozen splitter or local worker.py."""

import ctypes
import hashlib
import json
import subprocess
import sys
import time
from decimal import Decimal
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory, TemporaryFile
from zipfile import ZIP_DEFLATED, ZipFile

import duckdb
from openpyxl import Workbook
from openpyxl.utils import get_column_letter

ROWS = 28_000
HEADERS = ["年", "月", "日", "客户名称", "合同编号", "金额", *(f"C{i}" for i in range(154))]
TAIL = [f"abcdef0123456789{i:03d}" for i in range(154)]
AMOUNT = Decimal("1234.56")


def record(i):
    return [2026, 4, i % 28 + 1, f"Client{i % 200}", f"CT{i:06d}", AMOUNT, *TAIL]


def make_book(path, *, headers=HEADERS, values=TAIL):
    # Use a real Excel package and header. Stream the repetitive XML directly
    # into the ZIP so the runner never builds millions of cells in memory.
    template = BytesIO()
    wb = Workbook(write_only=True)
    wb.create_sheet("合同明细").append(headers)
    wb.save(template)
    wb.close()
    tail = "".join(
        f'<c r="{get_column_letter(col)}{{row}}" t="inlineStr"><is><t>{value}</t></is></c>'
        for col, value in enumerate(values, 7)
    )
    pattern = (
        '<row r="{row}"><c r="A{row}"><v>2026</v></c><c r="B{row}"><v>4</v></c>'
        '<c r="C{row}"><v>{day}</v></c>'
        '<c r="D{row}" t="inlineStr"><is><t>Client{client}</t></is></c>'
        '<c r="E{row}" t="inlineStr"><is><t>CT{index:06d}</t></is></c>'
        '<c r="F{row}"><v>1234.56</v></c>' + tail + '</row>'
    )
    with ZipFile(template) as source, ZipFile(path, "w", ZIP_DEFLATED, compresslevel=1) as target:
        for name in source.namelist():
            data = source.read(name)
            if name != "xl/worksheets/sheet1.xml":
                target.writestr(name, data)
                continue
            head, end = data.split(b"</sheetData>")
            with target.open(name, "w") as sheet:
                sheet.write(head)
                for i in range(ROWS):
                    sheet.write(pattern.format(row=i + 2, day=i % 28 + 1, client=i % 200, index=i).encode())
                sheet.write(b"</sheetData>" + end)


def peak_bytes(child):
    if sys.platform == "win32":
        # PROCESS_MEMORY_COUNTERS starts with two DWORDs then eight SIZE_Ts.
        class Counters(ctypes.Structure):
            _fields_ = [("size", ctypes.c_uint32), ("faults", ctypes.c_uint32),
                        ("peak", ctypes.c_size_t), ("rest", ctypes.c_size_t * 7)]

        stats = Counters(ctypes.sizeof(Counters))
        handle = ctypes.c_void_p(int(child._handle))
        if ctypes.windll.psapi.GetProcessMemoryInfo(handle, ctypes.byref(stats), stats.size):
            return stats.peak
        return 0
    import resource
    return resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss * (1 if sys.platform == "darwin" else 1024)


def invoke(command, op, **args):
    start = time.monotonic()
    measured = op in {"import_preview", "import_checked", "compact_copy"}
    timeout = 600 if measured else 60
    peak = 0
    with TemporaryFile() as output, subprocess.Popen(command, stdin=subprocess.PIPE, stdout=output) as child:
        try:
            # EOF is cancellation in the worker protocol. Keep stdin open until exit.
            child.stdin.write(json.dumps({"op": op, "args": args}).encode() + b"\n")
            child.stdin.flush()
            while child.poll() is None:
                if time.monotonic() - start > timeout:
                    raise subprocess.TimeoutExpired(command, timeout)
                try:
                    child.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    peak = max(peak, peak_bytes(child))
        except BaseException:
            child.kill()
            child.wait()
            raise
        peak = max(peak, peak_bytes(child))
        if child.returncode:
            raise subprocess.CalledProcessError(child.returncode, command)
        output.seek(0)
        frames = [json.loads(line) for line in output]
        for frame in frames:
            if "error" in frame:
                raise RuntimeError(frame["error"])
            if "progress" in frame:
                print(frame["progress"], flush=True)
        if measured:
            print(f"Wide {op}: {time.monotonic()-start:.1f} s, peak working set {peak/2**20:.1f} MiB")
        return frames[-1]["result"]


def main():
    command = sys.argv[1:] or [sys.executable, str(Path(__file__).with_name("worker.py"))]
    with TemporaryDirectory(prefix="eqs-wide-") as tmp:
        path = Path(tmp) / "合同明细.xlsx"
        db = str(Path(tmp) / "宽表.duckdb")
        make_book(path)
        invoke(command, "create", db=db)
        preview = invoke(command, "import_preview", db=db, files=[str(path)])
        if (preview["rows"] != ROWS or preview["sheets"][0]["columns"] != len(HEADERS)
                or preview["dayCount"] != 28 or preview["overlapDays"] or preview["undated"]
                or any(day["newRows"] != ROWS // 28 for day in preview["days"])):
            raise AssertionError("Wide import preview is incorrect")
        result = invoke(command, "import_checked", db=db, files=[str(path)], stamp=preview["stamp"])
        if result["rows"] != ROWS or result["fields"] != HEADERS or result["batches"] != 1:
            raise AssertionError("Wide import has incorrect row, field or batch metadata")
        with duckdb.connect(db, read_only=True) as conn:
            totals = conn.execute("""
                SELECT count(*), count(DISTINCT source_row), count(DISTINCT source_id),
                       sum(union_extract(f5, 'm')) FROM details
            """).fetchone()
            if totals != (ROWS, ROWS, 1, AMOUNT * ROWS):
                raise AssertionError(f"Incorrect source rows or amount: {totals}")
            days = [(f"2026-04-{i:02d}", ROWS // 28) for i in range(1, 29)]
            if conn.execute("SELECT day::VARCHAR, row_count FROM calendar ORDER BY day").fetchall() != days:
                raise AssertionError("Incorrect calendar")
            if conn.execute("SELECT business_date::VARCHAR, count(*) FROM details GROUP BY 1 ORDER BY 1").fetchall() != days:
                raise AssertionError("Incorrect rows per day")
            edges = conn.execute("""
                SELECT * EXCLUDE (source_id, source_row, business_date)
                FROM details WHERE source_row IN (2, ?) ORDER BY source_row
            """, [ROWS + 1]).fetchall()
            if edges != [tuple(record(0)), tuple(record(ROWS - 1))]:
                raise AssertionError("First or last row differs from the XLSX input")
        print(f"Verified {ROWS} distinct rows x {len(HEADERS)} fields, 28 days, total {totals[-1]:.2f}")
        copy = str(Path(tmp) / "新的低内存拆分库.duckdb")
        before = hashlib.sha256(Path(db).read_bytes()).digest()
        saved = invoke(command, "compact_copy", db=db, path=copy)
        if saved["blockBytes"] != 32768 or any(saved[k] != result[k] for k in ("fields", "rows", "batches", "dates")):
            raise AssertionError("Compact copy metadata does not match the formal library")
        if hashlib.sha256(Path(db).read_bytes()).digest() != before:
            raise AssertionError("The source file changed during the compact copy")
        with duckdb.connect(copy, read_only=True) as conn:
            restored = conn.execute("""
                SELECT count(*), count(DISTINCT source_row), count(DISTINCT source_id),
                       sum(union_extract(f5, 'm')) FROM details
            """).fetchone()
            if restored != totals:
                raise AssertionError("Unexpected row counts or amounts in the compact copy")
        print("Compact split database verified, original unchanged")


if __name__ == "__main__":
    main()
