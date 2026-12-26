"""Real XLSX -> confirmed same-day replacement in a copy under a 1 GiB DuckDB budget."""

import argparse
import hashlib
from itertools import chain
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import duckdb
from openpyxl import Workbook, load_workbook

import worker
from verify_wide import AMOUNT, HEADERS, ROWS, make_book
from warehouse import DDL, FORMAT


WIDTH = 320
COLUMNS = HEADERS[:6] + [f"C{i}" for i in range(WIDTH - 6)]
VALUES = [f"abcdef0123456789{i:03d}" for i in range(WIDTH - 6)]


def seed_legacy(root):
    db = root / "正式.duckdb"
    # Same schema as the current library, with the original 256 KiB block size.
    with duckdb.connect(str(db)) as con:
        con.execute(DDL)
        con.execute("INSERT INTO library_format VALUES (?)", [FORMAT])
    seed = root / "原批次.xlsx"
    sheet = Workbook(write_only=True)
    tab = sheet.create_sheet("合同明细")
    tab.append(COLUMNS[:6])
    tab.append([2026, 4, 1, "原客户", "OLD001", 88.88])
    tab.append([2026, 4, 1, "原客户", "OLD002", 11.12])
    sheet.save(seed)
    sheet.close()
    meta = worker.dispatch("import", dict(db=str(db), files=[str(seed)]))
    if (meta["rows"], meta["batches"], meta["blockBytes"]) != (2, 1, 262144):
        raise AssertionError("Expected a populated legacy warehouse")
    return db


def check_data(db):
    with duckdb.connect(str(db), read_only=True) as con:
        con.execute("SET threads=1")
        con.execute("SET memory_limit='1GiB'")
        metrics = con.execute("""
            SELECT count(*), count(DISTINCT source_row), min(source_row), max(source_row),
                   sum(union_extract(f5,'m')), count(DISTINCT business_date),
                   (SELECT sum(row_count) FROM calendar) FROM details
        """).fetchone()
        if metrics != (ROWS, ROWS, 2, ROWS + 1, AMOUNT * ROWS, 28, ROWS):
            raise AssertionError(f"Incorrect row totals or dates: {metrics}")
        batch = con.execute("""
            SELECT input_rows, replaced_rows, overlap_days FROM batches ORDER BY rowid DESC LIMIT 1
        """).fetchone()
        if batch != (ROWS, 2, 1):
            raise AssertionError(f"Incorrect replacement history: {batch}")
        differences = [
            "union_extract(f0,'i') IS DISTINCT FROM 2026",
            "union_extract(f1,'i') IS DISTINCT FROM 4",
            "union_extract(f2,'i') IS DISTINCT FROM (source_row-2)%28+1",
            "union_extract(f3,'s') IS DISTINCT FROM 'Client'||((source_row-2)%200)::VARCHAR",
            "union_extract(f4,'s') IS DISTINCT FROM 'CT'||lpad((source_row-2)::VARCHAR,6,'0')",
            "union_extract(f5,'m') IS DISTINCT FROM 1234.56",
            *[f"union_extract(f{i},'s') IS DISTINCT FROM '{v}'" for i, v in enumerate(VALUES, 6)],
        ]
        for start in range(0, WIDTH, 12):
            expr = " OR ".join(differences[start:start + 12])
            wrong = con.execute(f"SELECT source_row FROM details WHERE {expr} LIMIT 1").fetchone()
            if wrong:
                raise AssertionError(f"Incorrect value near column {start+1}, row {wrong[0]}")


def verify_delivery(target, output, *, all_customers=False):
    """Check every column of a scoped delivery, including deterministic source order."""
    expected = {f"Client{i}": range(i, ROWS, 200) for i in (range(200) if all_customers else [7])}
    total = sum(map(len, expected.values()))
    args = dict(db=str(target), selected=COLUMNS, customer="客户名称", region="", regionConfig="",
                start="2026-04-01", end="2026-04-28", names=[] if all_customers else list(expected),
                output=str(output), separate=True)
    preview = worker.dispatch("preview", args)
    result = worker.dispatch("export", dict(args, stamp=preview["stamp"]))
    for operation in (preview, result):
        if (operation["rows"], operation["files"]) != (total, len(expected)):
            raise AssertionError("Unexpected customer or row count in wide delivery")
    for path in Path(result["output"]).rglob("*.xlsx"):
        book = load_workbook(path, read_only=True)
        try:
            rows = book.active.values
            if list(next(rows)) != COLUMNS:
                raise AssertionError("Export columns changed")
            first = next(rows)
            client = first[3]
            if client not in expected:
                raise AssertionError("Unexpected or duplicate customer")
            for i, row in zip(expected.pop(client), chain([first], rows), strict=True):
                wanted = [2026, 4, i % 28 + 1, client, f"CT{i:06d}", float(AMOUNT), *VALUES]
                if list(row) != wanted:
                    raise AssertionError(f"Incorrect delivery for source row {i+2}")
        finally:
            book.close()
    if expected:
        raise AssertionError("Missing customer workbooks")
    scope = "200 customers" if all_customers else "one customer"
    print(f"Verified wide delivery: {total} x {WIDTH} for {scope}, ordered values match")


def verify(root, *, all_customers=False):
    old = seed_legacy(root)
    digest = hashlib.sha256(old.read_bytes()).digest()
    target = root / "低内存副本.duckdb"
    source = root / "新批次.xlsx"
    make_book(source, headers=COLUMNS, values=VALUES)
    # Simulate only the OS memory reading. All file I/O and SQL are real.
    with patch.object(worker, "available_memory_mib", return_value=3072):
        if worker.import_budget_mib(worker.available_memory_mib()) != 1024:
            raise AssertionError("Expected a 1 GiB buffer budget")
        copied = worker.dispatch("compact_copy", dict(db=str(old), path=str(target)))
        if (copied["rows"], copied["blockBytes"]) != (2, 32768):
            raise AssertionError("Unexpected compact copy")
        args = dict(db=str(target), files=[str(source)])
        preview = worker.dispatch("import_preview", args)
        if (preview["rows"], preview["overlapDays"], preview["dayCount"]) != (ROWS, 1, 28):
            raise AssertionError("Incorrect impact preview")
        meta = worker.dispatch("import_checked", dict(args, stamp=preview["stamp"]))
        if (meta["fields"], meta["rows"], meta["batches"], meta["blockBytes"]) != (COLUMNS, ROWS, 2, 32768):
            raise AssertionError("Missing columns, rows or history after replacement")
    check_data(target)
    verify_delivery(target, root / "核对交付", all_customers=all_customers)
    if hashlib.sha256(old.read_bytes()).digest() != digest:
        raise AssertionError("Original library changed")
    print(f"Verified compact replacement: {ROWS} x {WIDTH}, {ROWS * WIDTH} values, 1024 MiB buffer, original unchanged")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--all-customers", action="store_true", help="Export and read back all 200 workbooks")
    options = parser.parse_args()
    with TemporaryDirectory(prefix="eqs-budget-") as tmp:
        verify(Path(tmp), all_customers=options.all_customers)
