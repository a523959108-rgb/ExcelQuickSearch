"""Exercise the ingestion path under a budget below the former CSV buffer."""

import unittest
from contextlib import closing
from decimal import Decimal
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event

import duckdb

from core import ExportCancelled, ImportStore
from test_integrity import write_excel
from warehouse import DDL, FORMAT, Warehouse


class ImportMemoryTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.path = self.root / "O'Brien 的库存.duckdb"
        # Create the file with the old direct connection and default storage.
        with closing(duckdb.connect(str(self.path))) as old:
            old.execute(DDL)
            old.execute("INSERT INTO library_format VALUES (?)", [FORMAT])
            self.block = old.execute("SELECT block_size FROM pragma_database_size()").fetchone()
        self.store = Warehouse(self.path, must_exist=True)
        self.addCleanup(self.store.close)
        self.store.db.execute("SET threads=1")
        self.store.db.execute("SET memory_limit='96MiB'")
        self.store.db.execute("SET write_buffer_row_group_count=1")

    def changing_headers(self):
        # Cross an 8192-row group before introducing the next file's new
        # column. Interleaving INSERT / ALTER / INSERT breaks DuckDB 1.5.4.
        def rows(name):
            yield ["客户", name]
            for i in range(8193):
                yield [name, i]

        return [write_excel(self.root / f"{name}.xlsx", rows(name)) for name in ("合同号", "订单号")]

    def check_changing_headers(self):
        self.assertEqual(list(self.store.fields()), ["客户", "合同号", "订单号"])
        self.assertEqual(self.store.db.execute(
            "SELECT f0, count(*), count(f1), count(f2), count(DISTINCT coalesce(f1,f2)) "
            "FROM details GROUP BY source_id,f0 ORDER BY source_id"
        ).fetchall(), [("合同号", 8193, 8193, 0, 8193), ("订单号", 8193, 0, 8193, 8193)])

    def test_new_columns_after_large_excel_file(self):
        self.store.import_files(self.changing_headers())
        self.check_changing_headers()

    def test_new_columns_after_large_legacy_batch(self):
        legacy = self.root / "历史.sqlite3"
        with closing(ImportStore(legacy)) as source:
            for path in self.changing_headers():
                source.import_files([path])
        self.store.migrate_sqlite(legacy)
        self.check_changing_headers()

    def test_new_library_reopens_in_original_tool(self):
        path = self.root / "新库.duckdb"
        source = write_excel(self.root / "甲客户.xlsx", [["客户", "合同号"], ["甲", "000120"]])
        messages = []
        with closing(Warehouse(path)) as store:
            store.import_files([source], messages.append)
        self.assertTrue(any("1/1" in text and "1 行、2 列" in text for text in messages))
        self.assertFalse(any(source.name in text for text in messages))
        with closing(duckdb.connect(str(path), read_only=True)) as old:
            self.assertEqual(old.execute("SELECT block_size FROM pragma_database_size()").fetchone(), (65536,))
            self.assertEqual(old.execute("FROM library_format").fetchall(), [(FORMAT,)])
            self.assertEqual(old.execute("FROM analysis_details").fetchall(), [("甲", "000120")])

    def test_wide_multiline_and_atomic_replacement(self):
        # A quoted record >256 KiB, including Unicode, embedded quotes and LF.
        notes = ['长备注,"原文"\n' * 2400] * 9
        headers = ["年", "月", "日", "客户", "金额", "编码", *[f"备注{i}" for i in range(len(notes))]]
        original = [2026, 2, 1, "甲", 120.01, "0001", *notes]
        book = write_excel(self.root / "原表.xlsx", [headers, original])
        state = self.store.import_files([book])
        replacement = write_excel(self.root / "更正.xlsx", [
            headers + ["新增"], [2026, 2, 1, "乙", 0, "0002", *notes, True],
        ])
        event = Event()

        def cancel_after_write(message):
            if message.startswith("已读取"):
                event.set()

        with self.assertRaises(ExportCancelled):
            self.store.import_files([replacement], cancel_after_write, event)
        self.assertEqual(self.store.restore(), state)
        self.store.close()
        # The original tool can still read the file directly after cancellation.
        with closing(duckdb.connect(str(self.path), read_only=True)) as old:
            self.assertEqual(old.execute("SELECT block_size FROM pragma_database_size()").fetchone(), self.block)
            self.assertEqual(old.execute("FROM analysis_details").fetchall(),
                             [(2026, 2, 1, "甲", Decimal("120.01"), "0001", *notes)])
        self.assertFalse(list(self.root.glob(".split-import-*")))

    def test_multiple_legacy_batches_rollback_and_retry(self):
        legacy = self.root / "历史.sqlite3"
        headers = ["年", "月", "日", "客户", "金额", "编码"]
        with closing(ImportStore(legacy)) as source:
            for i in range(2):
                source.import_files([write_excel(self.root / f"{i}.xlsx", [
                    headers, [2025, 5, 1, "甲", 100.25 + i, f"00{i}"],
                    [2025, 5, 2 + i, "乙", -0.12, "001"],
                ])])
        original = legacy.read_bytes()
        event = Event()
        with self.assertRaises(ExportCancelled):
            self.store.migrate_sqlite(legacy, lambda text: event.set() if "核对通过" in text else None, event)
        self.assertEqual(self.store.restore(), (None, []))
        self.assertEqual(self.store.db.execute("SELECT count(*) FROM migrated_tasks").fetchone(), (0,))
        state = self.store.migrate_sqlite(legacy)
        self.assertEqual(self.store.migrate_sqlite(legacy), state)
        self.assertEqual(legacy.read_bytes(), original)
        self.assertEqual(self.store.db.execute(
            "SELECT f2,f4 FROM details ORDER BY business_date"
        ).fetchall(), [(1, Decimal("101.25")), (2, Decimal("-0.12")), (3, Decimal("-0.12"))])


if __name__ == "__main__":
    unittest.main()
