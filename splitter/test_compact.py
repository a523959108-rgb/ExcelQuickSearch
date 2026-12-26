"""Independent, non-destructive copies of legacy and current split libraries."""
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
from unittest import TestCase
from unittest.mock import patch

import duckdb

from core import ExportCancelled
from test_integrity import write_excel
from warehouse import DDL, FORMAT
from worker import dispatch


class CompactCopyTests(TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.source = self.root / "O'Brien 的旧库.duckdb"
        self.target = self.root / "另存 副本.duckdb"
        # A populated 256 KiB/block database created before the new layout.
        with closing(duckdb.connect(str(self.source))) as con:
            con.execute(DDL)
            con.execute("INSERT INTO library_format VALUES (?)", [FORMAT])
            con.execute("INSERT INTO migrated_tasks VALUES ('already-migrated')")
        self.args = {"db": str(self.source), "path": str(self.target)}

    def seed(self):
        heads = ["年", "月", "日", "客户", "订单号", "金额", "有效", "折扣", "备注"]
        for i, rows in enumerate([
            [[2026, 1, 1, "北", "00012", 1, True, 0.5, None],
             [2026, 1, 2, "南", "00013", 12.31, False, 0.6, "多\n行"]],
            [[2026, 1, 1, "北", "00014", 8.99, True, 0.55, ""]]
        ]):
            path = write_excel(self.root / f"正式批次{i}.xlsx", [heads] + rows)
            dispatch("import", {"db": str(self.source), "files": [str(path)]})

    def test_same_day_replacement_and_history_survive_copy(self):
        self.seed()
        old = self.source.read_bytes()
        self.assertEqual(dispatch("info", {"db": str(self.source)})["blockBytes"], 262144)
        result = dispatch("compact_copy", self.args)
        self.assertEqual((result["rows"], result["batches"], result["blockBytes"]), (2, 2, 32768))
        def extract(path):
            with closing(duckdb.connect(str(path), read_only=True)) as con:
                return [con.execute(f"SELECT * FROM {table} ORDER BY {key}").fetchall() for table, key in (
                    ("details", "source_id, source_row"), ("analysis_details", "订单号"), ("calendar", "day"),
                    ("columns_catalog", "id"), ("batches", "rowid"), ("migrated_tasks", "task"), ("sources", "id")
                )]
        self.assertEqual(extract(self.source), extract(self.target))
        extra = write_excel(self.root / "仅写入副本.xlsx", [["客户", "订单号"], ["东", "00015"]])
        updated = dispatch("import", {"db": str(self.target), "files": [str(extra)]})
        self.assertEqual((updated["rows"], updated["batches"]), (3, 3))
        self.assertEqual(old, self.source.read_bytes())

    def test_empty_warehouse_stays_usable(self):
        copied = dispatch("compact_copy", self.args)
        self.assertEqual(copied["rows"], 0)
        self.assertEqual(copied["fields"], [])
        self.assertEqual(dispatch("info", {"db": str(self.target)})["blockBytes"], 32768)

    def test_copy_refuses_existing_file_or_journal_and_races(self):
        before = self.source.read_bytes()
        for target in [self.source, self.root / "wrong.sqlite", Path("not-absolute.duckdb")]:
            with self.assertRaises(ValueError):
                dispatch("compact_copy", dict(self.args, path=str(target)))
        journal = Path(str(self.target) + ".wal")
        journal.write_bytes(b"other work")
        with self.assertRaises(ValueError):
            dispatch("compact_copy", self.args)
        self.assertEqual(journal.read_bytes(), b"other work")
        def arrive(_):
            if not self.target.exists():
                self.target.write_bytes(b"another library")
        target = self.root / "different.duckdb"
        self.target = target
        args = dict(self.args, path=str(target))
        with self.assertRaises(ValueError):
            dispatch("compact_copy", args, progress=arrive)
        self.assertEqual(target.read_bytes(), b"another library")
        self.assertEqual(before, self.source.read_bytes())

    def test_stop_copy_without_partial_file(self):
        self.seed()
        before = self.source.read_bytes()
        for stage in ("正在只读", "正在复制", "正在重新打开"):
            event = Event()
            files = set(self.root.iterdir())
            with self.assertRaises(ExportCancelled):
                dispatch("compact_copy", self.args,
                         progress=lambda text: event.set() if text.startswith(stage) else None, event=event)
            self.assertIsNone(getattr(event, "store", None))
            self.assertEqual(files, set(self.root.iterdir()))
            self.assertEqual(before, self.source.read_bytes())

    def test_disk_full_and_mismatched_contents_never_publish(self):
        before = self.source.read_bytes()
        with patch("worker.copy_to_compact", side_effect=OSError(28, "disk full")), self.assertRaises(OSError):
            dispatch("compact_copy", self.args)
        self.assertFalse(self.target.exists())
        with patch("compact.signature", side_effect=[{"details": (1,)}, {}]), self.assertRaisesRegex(
            ValueError, "不一致"
        ):
            dispatch("compact_copy", self.args)
        self.assertFalse(self.target.exists())
        self.assertEqual(before, self.source.read_bytes())

    def test_foreign_objects_are_not_silently_dropped(self):
        with closing(duckdb.connect(str(self.source))) as con:
            con.execute("CREATE TABLE user_extension(n BIGINT)")
        before = self.source.read_bytes()
        with self.assertRaisesRegex(ValueError, "额外表"):
            dispatch("compact_copy", self.args)
        self.assertFalse(self.target.exists())
        self.assertEqual(before, self.source.read_bytes())
