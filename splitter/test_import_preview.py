"""Read-only import checks must agree with the committed daily snapshot."""
import os
import unittest
from contextlib import closing
from datetime import date, timedelta
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
from unittest.mock import patch

import duckdb
from openpyxl import Workbook

from core import ExportCancelled, ImportStore
from test_integrity import write_excel
from test_xlsx_memory import write_source
from warehouse import DDL, FORMAT, Warehouse
from worker import dispatch


HEAD = ["客户", "年", "月", "日"]


class ImportPreviewTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.db = self.root / "正式库.duckdb"
        # A historical library with the original direct connection and block size.
        with closing(duckdb.connect(str(self.db))) as db:
            db.execute(DDL)
            db.execute("INSERT INTO library_format VALUES (?)", [FORMAT])
        self.first = write_excel(self.root / "全量.xlsx", [
            HEAD, ["甲", 2026, 1, 15], ["乙", 2026, 1, 15], ["丙", 2026, 1, 15],
            ["保留", 2026, 1, 16], ["无日期", None, None, None],
        ])
        self.partial = self.root / "部分.xlsx"
        book = Workbook()
        book.active.title = "一月明细"
        for row in (["业务区"], [], HEAD, ["甲", 2026, 1, 15], ["新增", 2026, 1, 17],
                    [None, " "], ["无效日", 2026, 2, 29]):
            book.active.append(row)
        book.create_sheet("忽略").append(["不读取", 2026, 1, 18])
        book.save(self.partial)
        book.close()
        dispatch("import", self.args(self.first))

    def args(self, *files):
        return dict(db=str(self.db), files=list(map(str, files)))

    def state(self):
        return self.db.read_bytes(), self.db.stat().st_mtime_ns, set(self.root.iterdir())

    def test_single_file_warns_before_losing_other_customers(self):
        before = self.state()
        args = self.args(self.partial)
        preview = dispatch("import_preview", args)
        self.assertEqual(self.state(), before)
        self.assertEqual(preview["sheets"], [dict(sheet="一月明细", sheetCount=2, headerRow=3,
                         columns=4, rows=3, undated=1, hasDateFields=True)])
        self.assertEqual(preview["days"], [
            dict(date="2026-01-15", oldRows=3, newRows=1),
            dict(date="2026-01-17", oldRows=0, newRows=1),
        ])
        self.assertEqual((preview["rows"], preview["dayCount"], preview["overlapDays"],
                          preview["replacedRows"], preview["shrinkingDays"], preview["undated"],
                          preview["undatedReplaced"]), (3, 2, 1, 3, 1, 1, 0))
        result = dispatch("import_checked", dict(args, stamp=preview["stamp"]))
        self.assertEqual((result["rows"], result["batches"]), (5, 2))
        self.assertEqual(result["dates"], ["2026-01-15", "2026-01-16", "2026-01-17"])
        self.assertIn("覆盖 1 个已有日期的 3 条旧明细", result["message"])

    def test_batch_combines_same_day_and_counts_undated_replay(self):
        args = self.args(self.partial, self.first)
        preview = dispatch("import_preview", args)
        self.assertEqual(preview["days"][0], dict(date="2026-01-15", oldRows=3, newRows=4))
        self.assertEqual((preview["overlapDays"], preview["shrinkingDays"], preview["undated"],
                          preview["undatedReplaced"]), (2, 0, 2, 1))
        with self.assertRaisesRegex(ValueError, "重新预检"):
            dispatch("import_checked", dict(self.args(self.first, self.partial), stamp=preview["stamp"]))
        result = dispatch("import_checked", dict(args, stamp=preview["stamp"]))
        self.assertEqual(result["rows"], 8)
        self.assertIn("替换同一文件的无日期旧明细 1 行", result["message"])

    def assert_rejected(self, args, message):
        before = self.state()
        for op in ("import_preview", "import_checked", "import"):
            with self.subTest(op=op), self.assertRaisesRegex(ValueError, message):
                dispatch(op, dict(args, stamp="0" * 64) if op == "import_checked" else args)
            self.assertEqual(self.state(), before)

    def test_reject_duplicate_files_but_keep_repeated_business_rows(self):
        copy = self.root / "副本.xlsx"
        copy.write_bytes(self.partial.read_bytes())
        self.assert_rejected(self.args(self.partial, copy), "第 2 份与第 1 份文件内容完全相同")
        row = ["甲", 2026, 1, 15]
        args = self.args(write_excel(copy, [HEAD, row, row]), self.partial)
        preview = dispatch("import_preview", args)
        self.assertEqual(preview["days"][0]["newRows"], 3)
        dispatch("import_checked", dict(args, stamp=preview["stamp"]))
        with closing(Warehouse(self.db, read_only=True)) as store:
            self.assertEqual(store.db.execute("SELECT count(*) FROM details WHERE business_date='2026-01-15'"
                                              " AND f0::VARCHAR='甲'").fetchone(), (3,))

    def test_empty_first_sheet_stops_the_whole_batch(self):
        empty = self.root / "缺首表.xlsx"
        book = Workbook()
        book.create_sheet("明细").append(["乙", 2026, 1, 15])
        book.save(empty)
        self.assert_rejected(self.args(empty), "首张工作表没有可导入的明细")
        book.active.append(HEAD)
        book.active.append([None, " "])
        book.save(empty)
        book.close()
        self.assert_rejected(self.args(self.partial, empty), "第 2 份文件的首张工作表没有可导入的明细")

    def test_boolean_date_cells_never_replace_a_business_day(self):
        args = self.args(write_excel(self.partial, [HEAD, ["甲", 2026, True, 15],
                                                    ["乙", 2026, 1, True], ["丙", True, 2, 1]]))
        preview = dispatch("import_preview", args)
        self.assertEqual((preview["days"], preview["undated"]), ([], 3))
        result = dispatch("import_checked", dict(args, stamp=preview["stamp"]))
        self.assertEqual((result["rows"], result["dates"]), (8, ["2026-01-15", "2026-01-16"]))

    def test_legacy_undated_rows_never_guessed_from_the_original_filename(self):
        old = self.root / "旧库.sqlite"
        with closing(ImportStore(old)) as src:
            src.import_files([self.first])
        before = old.read_bytes()
        db = str(self.root / "新库.duckdb")
        dispatch("create", dict(db=db))
        result = dispatch("migrate", dict(db=db, path=str(old)))
        self.assertEqual(result["rows"], 5)
        args = dict(db=db, files=[str(self.first)])
        # First Excel replay preserves the undated SQLite row. Subsequent
        # replays only replace the copy for which we actually have a digest.
        for replaced in (0, 1):
            preview = dispatch("import_preview", args)
            self.assertEqual((preview["undated"], preview["undatedReplaced"]), (1, replaced))
            result = dispatch("import_checked", dict(args, stamp=preview["stamp"]))
            self.assertEqual(result["rows"], 6)
        self.assertEqual(old.read_bytes(), before)

    def test_changed_file_or_library_rejects_stale_confirmation(self):
        args = self.args(self.partial)
        checked = dict(args, stamp=dispatch("import_preview", args)["stamp"])
        previous = self.partial.stat()
        # Even a same-size change with a restored mtime must invalidate the check.
        content = bytearray(self.partial.read_bytes())
        content[10] ^= 1  # ZIP local header time, leaves the worksheet intact.
        self.partial.write_bytes(content)
        os.utime(self.partial, ns=(previous.st_atime_ns, previous.st_mtime_ns))
        before = self.state()
        with self.assertRaisesRegex(ValueError, "重新预检"):
            dispatch("import_checked", checked)
        self.assertEqual(self.state(), before)
        checked = dict(args, stamp=dispatch("import_preview", args)["stamp"])
        dispatch("import", self.args(self.first))
        before = self.state()
        with self.assertRaisesRegex(ValueError, "重新预检"):
            dispatch("import_checked", checked)
        self.assertEqual(self.state(), before)

    def test_spill_is_readonly_cancel_safe_and_no_detail_spool(self):
        write_source(self.partial, large=True)
        args = self.args(self.partial)
        event = Event()
        scratch = []
        before = self.state()

        def observe(message):
            if message.startswith("正在读取文件"):
                mode, threads, external, tmp = event.store.db.execute(
                    "SELECT current_setting('access_mode'),current_setting('threads'),"
                    "current_setting('enable_external_access'),current_setting('temp_directory')"
                ).fetchone()
                self.assertEqual((mode.lower(), threads, external), ("read_only", 1, False))
                scratch.append(Path(tmp).parent)
                self.assertTrue(scratch[-1].is_dir())
                self.assertNotIn(self.root, scratch[-1].parents)
            if message.startswith("文件 "):
                event.set()

        with patch("warehouse.spool_rows", side_effect=AssertionError("preview wrote details")):
            with self.assertRaises(ExportCancelled):
                dispatch("import_preview", args, observe, event)
            self.assertIsNone(event.store)
            self.assertEqual(len(scratch), 1)
            self.assertFalse(scratch[0].exists())
            preview = dispatch("import_preview", args)
        self.assertEqual((preview["rows"], preview["undated"], preview["days"]), (2, 2, []))
        self.assertFalse(preview["sheets"][0]["hasDateFields"])
        self.assertEqual(self.state(), before)

    def test_file_changed_while_database_is_writing_rolls_back(self):
        args = self.args(self.partial)
        preview = dispatch("import_preview", args)

        def change(message):
            if message.startswith("已读取"):
                write_excel(self.partial, [HEAD, ["替换", 2026, 1, 16]])

        with self.assertRaisesRegex(ValueError, "重新预检"):
            dispatch("import_checked", dict(args, stamp=preview["stamp"]), change)
        with closing(Warehouse(self.db, read_only=True)) as store:
            self.assertEqual(store.db.execute("SELECT count(*) FROM batches").fetchone(), (1,))
            self.assertEqual(store.db.execute("SELECT count(*) FROM details").fetchone(), (5,))
        self.assertFalse(list(self.root.glob(".split-import-*")))

    def test_missing_formula_cache_rejects_whole_preview(self):
        bad = write_excel(self.partial, [HEAD, ["甲", 2026, 1, "=14+1"]])
        before = self.state()
        with self.assertRaisesRegex(ValueError, "公式缺少缓存结果"):
            dispatch("import_preview", self.args(self.first, bad))
        self.assertEqual(self.state(), before)

    def test_bounded_day_list_keeps_shrinking_day_and_exact_totals(self):
        start = date(2000, 1, 1)
        rows = [HEAD]
        for offset in range(4200):
            day = start + timedelta(days=offset)
            rows.append(["历史", day.year, day.month, day.day])
        rows.extend([rows[1], ["甲", 2026, 1, 15]])
        args = self.args(write_excel(self.partial, rows))
        preview = dispatch("import_preview", args)
        self.assertEqual((preview["dayCount"], preview["rows"]), (4201, 4202))
        self.assertLessEqual(len(preview["days"]), 366)
        self.assertEqual(preview["days"][:2], [dict(date="2026-01-15", oldRows=3, newRows=1),
                                                dict(date="2000-01-01", oldRows=0, newRows=2)])

    def test_strict_boundary_and_cancel_checked_before_commit(self):
        args = self.args(self.partial)
        for bad in (self.args(), self.args(self.first, self.first), dict(args, rows=[])):
            with self.assertRaises(ValueError):
                dispatch("import_preview", bad)
        for bad in (args, dict(args, stamp=""), dict(args, stamp=None)):
            with self.assertRaises(ValueError):
                dispatch("import_checked", bad)
        preview = dispatch("import_preview", args)
        event = Event()
        with self.assertRaises(ExportCancelled):
            dispatch("import_checked", dict(args, stamp=preview["stamp"]),
                     lambda line: event.set() if line.startswith("已读取") else None, event)
        with closing(Warehouse(self.db, read_only=True)) as store:
            self.assertEqual(store.db.execute("SELECT count(*) FROM batches").fetchone(), (1,))
            self.assertEqual(store.db.execute("SELECT count(*) FROM details").fetchone(), (5,))
        self.assertFalse(list(self.root.glob(".split-import-*")))


if __name__ == "__main__":
    unittest.main()
