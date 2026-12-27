"""Acceptance checks at the process and two-workbench boundaries."""
import csv
import json
from contextlib import closing
from decimal import Decimal
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Event
import unittest
from unittest.mock import patch
from xml.etree import ElementTree
from zipfile import ZipFile

import duckdb
from core import ExportCancelled, ImportStore
from test_integrity import read_excel, write_excel
from warehouse import Warehouse
from worker import (SOURCE_BYTES, available_memory_mib, dispatch, failure_message,
                    import_budget_mib, self_test)

BASE = Path(__file__).resolve().parent


class SplitWorkerTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.db = str(self.root / "拆分数据.duckdb")
        self.plan = dict(db=self.db, selected=["客户", "编码"], customer="客户",
                         region="地区", regionConfig=str(BASE / "regions.json"), start="",
                         end="", names=[], output=str(self.root / "输出"))
        self.query = dict(db=self.db, q="", field="", offset=0, limit=200)
        self.source = write_excel(self.root / "正式数据.xlsx", [
            ["客户", "编码", "年", "月", "日", "地区", "金额"],
            ["星河", "AbC-001", 2026, 1, 1, "浙江", 1.2],
            ["星河", "AbC-002", 2026, 1, 2, "上海", 3.45],
            ["远航", "001", 2026, 1, 2, "福建", 12],
        ])

    def populate(self):
        dispatch("create", dict(db=self.db))
        dispatch("import", dict(db=self.db, files=[str(self.source)]))

    def test_import_buffer_budget_and_worker_settings(self):
        if sys.platform == "win32":
            self.assertIsInstance(available_memory_mib(), int)
        for available, expected in ((None, 1024), (1024, 512), (4608, 1536), (64000, 2048)):
            self.assertEqual(import_budget_mib(available), expected)
        dispatch("create", {"db": self.db})
        legacy = self.root / "旧库.sqlite3"
        with closing(ImportStore(legacy)) as old:
            old.import_files([self.source])
        for op, options, method in (("import", {"files": [str(self.source)]}, "import_files"),
                                    ("migrate", {"path": str(legacy)}, "migrate_sqlite")):
            settings, progress = [], []

            def inspect(store, *args):
                settings.append(store.db.execute(
                    "SELECT current_setting('memory_limit'), current_setting('threads'),"
                    "current_setting('write_buffer_row_group_count'), current_setting('preserve_insertion_order')"
                ).fetchone())

            with patch("worker.available_memory_mib", return_value=4608), patch.object(Warehouse, method, inspect):
                dispatch(op, dict(db=self.db, **options), progress.append)
            self.assertEqual(settings, [("1.5 GiB", 1, 1, False)])
            self.assertIn("1536 MiB", progress[0])

    def test_memory_diagnostics_keep_numbers_separate_from_disk_and_lock(self):
        line = "Out of Memory Error: could not allocate block of size 256.0 KiB (1023.8 MiB/1.0 GiB used)"
        detail = failure_message(duckdb.OutOfMemoryException(line + "\n\nPossible solutions:\nSET threads=X"), "import")
        self.assertIn("内存不足", detail)
        self.assertIn("同一业务日", detail)
        self.assertIn(line, detail)
        self.assertNotIn("SET threads", detail)
        self.assertNotIn("同一业务日", failure_message(duckdb.OutOfMemoryException(line), "lookup"))
        self.assertIn("内存不足", failure_message(MemoryError(), "import"))
        self.assertIn("空间不足", failure_message(OSError(28, "No space left on device"), "migrate"))
        self.assertIn("空间不足", failure_message(duckdb.OutOfMemoryException("max_temp_directory_size"), "import"))
        self.assertIn("占用", failure_message(duckdb.IOException("could not lock database"), "import"))
        self.assertEqual(failure_message(ValueError("无效的表头"), "import"), "无效的表头")

    def test_injected_oom_before_commit_keeps_original_batch(self):
        self.populate()
        before = dispatch("lookup", self.query)
        new = write_excel(self.root / "替换.xlsx", [
            ["客户", "年", "月", "日", "新增列"], ["新客户", 2026, 1, 1, 1],
        ])
        with patch.object(Warehouse, "refresh_analysis_view", side_effect=duckdb.OutOfMemoryException("OOM")):
            with self.assertRaises(duckdb.OutOfMemoryException):
                dispatch("import", dict(db=self.db, files=[str(new)]))
        self.assertEqual(dispatch("lookup", self.query), before)
        self.assertEqual(dispatch("info", {"db": self.db})["batches"], 1)
        self.assertFalse(list(self.root.glob(".split-import-*")))

    def test_worker_memory_report_includes_stage_without_source_or_data(self):
        from worker import main
        dispatch("create", {"db": self.db})
        request = dict(op="import", args=dict(db=self.db, files=[str(self.source)]))
        failure = duckdb.OutOfMemoryException("Out of Memory Error: 1023.8 MiB/1.0 GiB used")
        with (patch("worker.receive", return_value=request), patch("worker.send") as send,
              patch.object(Warehouse, "load_file", side_effect=failure)):
            main()
        message = send.call_args.args[0]["error"]
        for text in ("1023.8 MiB/1.0 GiB", "DuckDB 缓冲预算", "正在写入 3 行、7 列"):
            self.assertIn(text, message)
        for text in ("星河", self.source.name, self.db):
            self.assertNotIn(text, message)

    def read_source(self):
        frames = []
        result = dispatch("query_source", {"db": self.db}, emit=frames.append)
        self.assertTrue(all(line.endswith(b"\n") and len(line) <= SOURCE_BYTES for line in frames))
        header, *chunks = map(json.loads, frames)
        self.assertTrue(all(0 < len(c["chunk"]) <= 256 for c in chunks))
        rows = [row for c in chunks for row in c["chunk"]]
        self.assertEqual(result, {"rows": len(rows)})
        self.assertEqual(header["source"]["total"], len(rows))
        self.assertTrue(all(isinstance(value, str) for row in rows for value in row))
        return header["source"]["headers"], rows

    def test_original_duckdb_readonly_and_no_search_data_in_split(self):
        # Prepare both stores in the same folder with the same customer and day.
        with closing(Warehouse(self.db)) as old:
            old.import_files([self.source])
        self.source.unlink()
        write_excel(self.root / "临时查询表.xlsx", [
            ["客户", "编码", "年", "月", "日"], ["星河", "查询专用", 2026, 1, 2]])
        search_db = self.root / "查询.db"
        with closing(sqlite3.connect(search_db)) as db:
            db.execute("CREATE TABLE rows(customer,code)")
            db.execute("INSERT INTO rows VALUES ('星河','查询专用')")
            db.commit()
        tracked = (Path(self.db), search_db)
        before = [f.read_bytes() for f in tracked]
        self.assertEqual(dispatch("info", {"db": self.db})["rows"], 3)
        self.assertEqual(dispatch("lookup", dict(self.query, q="查询专用"))["total"], 0)
        lookup = dispatch("lookup", self.query)
        self.assertEqual(self.read_source(), (lookup["fields"], lookup["rows"]))
        with self.assertRaises(ValueError):
            dispatch("lookup", dict(self.query, db=str(search_db)))
        with self.assertRaises(ValueError):
            dispatch("preview", dict(self.plan, rows=[["星河", "查询专用"]]))
        with self.assertRaises(ValueError):
            dispatch("import", dict(db=self.db, files=[str(self.root)]))
        preview = dispatch("preview", self.plan)
        self.assertEqual((preview["rows"], preview["files"]), (3, 3))
        result = dispatch("export", dict(self.plan, stamp=preview["stamp"]))
        self.assertEqual(result["rows"], 3)
        files = list(Path(self.plan["output"]).rglob("*.xlsx"))
        self.assertCountEqual([row for f in files for row in read_excel(f)[1:]],
                              [("星河", "AbC-001"), ("星河", "AbC-002"), ("远航", "001")])
        self.assertEqual(before, [f.read_bytes() for f in tracked])
        with closing(Warehouse(self.db)) as old:
            self.assertEqual(old.dates(), ["2026-01-01", "2026-01-02"])

    def test_query_source_latest_committed_days_and_readonly_pipe(self):
        self.populate()
        replacement = write_excel(self.root / "更正.xlsx", [
            ["编码", "客户", "年", "月", "日", "备注"],
            ["新002", "星河", 2026, 1, 2, "更正"],
            ["新003", "远航", None, None, None, "无日期"],
        ])
        dispatch("import", {"db": self.db, "files": [str(replacement)]})
        lookup = dispatch("lookup", self.query)
        self.assertEqual([row[1] for row in lookup["rows"]], ["AbC-001", "新002", "新003"])
        path = Path(self.db)
        before = path.read_bytes(), path.stat().st_mtime_ns, set(self.root.iterdir())
        request = {"op": "query_source", "args": {"db": self.db}}
        with subprocess.Popen([sys.executable, str(BASE / "worker.py")],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            child.stdin.write((json.dumps(request) + "\n").encode())
            child.stdin.flush()
            frames = list(map(json.loads, child.stdout))
            self.assertEqual(child.wait(timeout=30), 0)
        self.assertEqual(frames, [
            {"source": {"headers": lookup["fields"], "total": 3}},
            {"chunk": lookup["rows"]},
            {"result": {"rows": 3}},
        ])
        self.assertEqual(before, (path.read_bytes(), path.stat().st_mtime_ns, set(self.root.iterdir())))

    def test_query_source_money_formula_cache_and_duplicate_headers(self):
        book = write_excel(self.root / "公式.xlsx", [
            ["编码", "金额", "金额", "备注"],
            ["0001", "=60+60", 1000, "首行\n下一行"],
            ["0002", "=1-1", 0, None],
            ["0003", "=500*2", 120.03, "1000.00"],
        ])
        # openpyxl does not calculate formulas. Add results just as Excel would.
        with ZipFile(book) as src:
            entries = {name: src.read(name) for name in src.namelist()}
        sheet = "xl/worksheets/sheet1.xml"
        doc = ElementTree.fromstring(entries[sheet])
        for n, value in enumerate(["120.00", "0.00", "1000.00"], start=2):
            doc.find(f".//{{*}}c[@r='B{n}']/{{*}}v").text = value
        entries[sheet] = ElementTree.tostring(doc)
        with ZipFile(book, "w") as dst:
            for name, blob in entries.items():
                dst.writestr(name, blob)
        with closing(Warehouse(self.db)) as old:
            old.import_files([book])
        headers, rows = self.read_source()
        self.assertEqual(headers, ["编码", "金额", "金额（同名2）", "备注"])
        self.assertEqual(rows, [
            ["0001", "120", "1000", "首行\n下一行"],
            ["0002", "0", "0", ""],
            ["0003", "1000", "120.03", "1000.00"],
        ])
        self.assertEqual(dispatch("lookup", self.query)["rows"], rows)

    def test_query_source_chunk_limits_cancellation_and_scratch_cleanup(self):
        rows = [[f"{i:06}", "星河" * 10] for i in range(610)]
        book = write_excel(self.root / "分页.xlsx", [["编号", "客户"], *rows])
        with closing(Warehouse(self.db)) as old:
            old.import_files([book])
        self.assertEqual(self.read_source()[1], rows)
        before = Path(self.db).read_bytes()
        frames = []
        with patch("worker.SOURCE_BYTES", 512):
            dispatch("query_source", {"db": self.db}, emit=frames.append)
        self.assertGreater(len(frames), 4)
        self.assertTrue(all(len(frame) <= 512 for frame in frames))
        self.assertEqual([row for frame in frames[1:] for row in json.loads(frame)["chunk"]], rows)
        with patch("worker.SOURCE_BYTES", 70), self.assertRaisesRegex(ValueError, "明细过长"):
            dispatch("query_source", {"db": self.db}, emit=frames.append)

        event = Event()
        received = []
        scratch = []

        def receive(line):
            frame = json.loads(line)
            if "source" in frame:
                mode, external, tmp = event.store.db.execute(
                    "SELECT current_setting('access_mode'),current_setting('enable_external_access'),"
                    "current_setting('temp_directory')"
                ).fetchone()
                self.assertEqual(mode.lower(), "read_only")
                self.assertFalse(external)
                scratch.append(Path(tmp).parent)
                self.assertTrue(scratch[0].is_dir())
                self.assertNotIn(self.root, scratch[0].parents)
            else:
                received.append(frame["chunk"])
                event.set()

        with self.assertRaises(ExportCancelled):
            dispatch("query_source", {"db": self.db}, event=event, emit=receive)
        self.assertEqual(received, [rows[:256]])
        self.assertFalse(scratch[0].exists())
        self.assertIsNone(event.store)
        self.assertEqual(Path(self.db).read_bytes(), before)

    def test_wide_json_pipe_and_lookup_agree_across_ordering_bands(self):
        from core import sheet_columns
        from ordered import row_budget
        from warehouse import CELL

        headers = ["编号", "金额", "备注", "开关", "折扣"] + [f"列{i}" for i in range(6, 101)]
        n = row_budget(100) + 19
        special = '引号"、反斜杠\\、换行\r\n制表\t符与中文🚆'
        with closing(Warehouse(self.db)) as store, store.transaction():
            store.prepare_columns([sheet_columns(headers)], None)
            store.db.execute("INSERT INTO sources VALUES (1,'test','A','B','test',?)", [n])
            # Interleave every UNION member and NULL, including typed NULL
            # and the literal text 'NULL'. Preserve exact order, not storage order.
            store.db.execute(f"""
                INSERT INTO details (source_id,source_row,f0,f1,f2,f3,f4,f99)
                SELECT 1,i+2,union_value(s:=lpad(i::VARCHAR,8,'0'))::{CELL},
                   union_value(m:=('-12345678901234567890123456.123456789010')::DECIMAL(38,12))::{CELL},
                   CASE i%4 WHEN 0 THEN union_value(s:=?::VARCHAR)::{CELL}
                            WHEN 1 THEN union_value(s:='NULL')::{CELL}
                            WHEN 2 THEN union_value(i:=NULL::BIGINT)::{CELL} END,
                   union_value(b:=i%2=0)::{CELL},union_value(n:=0.125::DOUBLE)::{CELL},
                   union_value(i:=(9223372036854775807-i)::BIGINT)::{CELL}
                FROM range(?) t(i) ORDER BY i DESC
            """, [special, n])
            store.publish("test", None)
        names, rows = self.read_source()
        self.assertEqual(names, headers)
        self.assertEqual(len(rows), n)
        for i, row in enumerate(rows):
            self.assertEqual(row, [f"{i:08}", "-12345678901234567890123456.12345678901",
                                   [special, "NULL", "NULL", ""][i % 4],
                                   "true" if i % 2 == 0 else "false", "0.125"] +
                             [""] * 94 + [str(9223372036854775807 - i)])
        self.assertEqual(dispatch("lookup", dict(self.query, offset=n-24))["rows"], rows[-24:])
        with patch("ordered.MAX_TEXT_BYTES", 64 * 1024):
            self.assertEqual(self.read_source(), (names, rows))

    def test_mid_sheet_long_notes_do_not_change_order_or_rewrite_the_source(self):
        from core import sheet_columns
        from warehouse import CELL
        from ordered import _text_slices
        headers = [f"字段{i}" for i in range(100)]
        note = "长备注\n" * 4000
        with closing(Warehouse(self.db)) as store, store.transaction():
            store.prepare_columns([sheet_columns(headers)], None)
            store.db.execute("INSERT INTO sources VALUES (1,'long','wide.xlsx','明细','hash',1050)")
            store.db.execute(f"""
                INSERT INTO details (source_id,source_row,f0,f99)
                SELECT 1,i+2,union_value(i:=i)::{CELL},
                       CASE WHEN i BETWEEN 400 AND 650 THEN union_value(s:=?::VARCHAR)::{CELL} END
                FROM range(1050) t(i) ORDER BY i DESC
            """, [note])
            store.publish("long", None)
        before = Path(self.db).read_bytes()
        with patch("ordered._text_slices", wraps=_text_slices) as split:
            names, rows = self.read_source()
        split.assert_called_once()
        self.assertEqual(names, headers)
        self.assertEqual(len(rows), 1050)
        for i, row in enumerate(rows):
            self.assertEqual(row, [str(i)] + [""] * 98 + [note if 400 <= i <= 650 else ""])
        self.assertEqual(Path(self.db).read_bytes(), before)

    def test_query_source_rejects_invalid_empty_missing_and_extra_arguments(self):
        db = Path(self.db)
        frames = []
        with self.assertRaisesRegex(ValueError, "不存在"):
            dispatch("query_source", {"db": self.db}, emit=frames.append)
        self.assertFalse(db.exists())
        invalid = self.root / "无效库.duckdb"
        invalid.write_bytes(b"not a DuckDB")
        with self.assertRaisesRegex(ValueError, "无法识别"):
            dispatch("query_source", {"db": str(invalid)}, emit=frames.append)
        dispatch("create", {"db": self.db})
        with self.assertRaisesRegex(ValueError, "暂无"):
            dispatch("query_source", {"db": self.db}, emit=frames.append)
        for extra in ({"sql": "SELECT 1"}, {"output": str(self.root)}, {"offset": 0}, {"rows": []}):
            with self.assertRaisesRegex(ValueError, "参数"):
                dispatch("query_source", dict(db=self.db, **extra), emit=frames.append)
        self.assertEqual(frames, [])

    def test_lookup_boundaries_and_pagination(self):
        self.populate()
        for offset, code in enumerate(("AbC-001", "AbC-002")):
            page = dispatch("lookup", dict(self.query, field="编码", q="aBc", offset=offset, limit=1))
            self.assertEqual(page["total"], 2)
            self.assertEqual(page["rows"][0][1], code)
        self.assertEqual(dispatch("lookup", dict(self.query, q="星河", field="编码"))["total"], 0)
        self.assertEqual(dispatch("lookup", dict(self.query, q="%' OR TRUE --"))["total"], 0)
        self.assertEqual(dispatch("lookup", dict(self.query, q="1.2", field="金额"))["rows"][0][-1], "1.2")
        self.assertEqual(dispatch("lookup", dict(self.query, offset=5))["rows"], [])
        for change in (dict(offset=-1), dict(limit=201), dict(limit=0), dict(field="不存在"), dict(files=[])):
            with self.assertRaises(ValueError):
                dispatch("lookup", dict(self.query, **change))

    def test_create_and_missing_database(self):
        for op in ("lookup", "info", "checkpoint", "import"):
            args = self.query if op == "lookup" else {"db": self.db}
            with self.assertRaises(ValueError):
                dispatch(op, dict(args, files=[str(self.source)]) if op == "import" else args)
        self.assertFalse(Path(self.db).exists())
        self.populate()
        with self.assertRaises(ValueError):
            dispatch("create", {"db": self.db})
        self.assertEqual(dispatch("checkpoint", {"db": self.db})["rows"], 3)

    def test_preview_stamp_detects_changes(self):
        self.populate()
        config = self.root / "分区.json"
        config.write_bytes((BASE / "regions.json").read_bytes())
        plan = dict(self.plan, regionConfig=str(config))
        preview = dispatch("preview", plan)
        with self.assertRaisesRegex(ValueError, "重新预览"):
            dispatch("export", dict(plan, names=["星河"], stamp=preview["stamp"]))
        config.write_text('{"regions":[]}', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "重新预览"):
            dispatch("export", dict(plan, stamp=preview["stamp"]))
        new = dispatch("preview", plan)
        dispatch("import", dict(db=self.db, files=[str(self.source)]))
        with self.assertRaisesRegex(ValueError, "重新预览"):
            dispatch("export", dict(plan, stamp=new["stamp"]))
        self.assertFalse(Path(plan["output"]).exists())

    def test_preview_counts_all_groups_and_parts(self):
        dispatch("create", {"db": self.db})
        rows = [[f"A{i:03}", str(i), "湖北"] for i in range(105)]
        file = write_excel(self.root / "分卷.xlsx", [["客户", "编码", "地区"], *rows, *rows])
        dispatch("import", {"db": self.db, "files": [str(file)]})
        with patch("core.MAX_DATA_ROWS", 1):
            preview = dispatch("preview", self.plan)
            self.assertEqual(len(preview["groups"]), 100)
            self.assertEqual((preview["rows"], preview["files"]), (210, 210))
            self.assertEqual((preview["groupCount"], preview["largestGroupRows"],
                              preview["multipartGroups"], preview["maxDataRows"]), (105, 2, 105, 1))
            self.assertEqual(preview["groups"][0]["rows"], 2)
            selected = dict(self.plan, names=["A001"])
            preview = dispatch("preview", selected)
            result = dispatch("export", dict(selected, stamp=preview["stamp"]))
            self.assertEqual(preview["files"], 2)
            self.assertEqual((preview["groupCount"], preview["multipartGroups"]), (1, 1))
            self.assertEqual(result["files"], 2)

    def test_migration_allows_old_splitter_only(self):
        source = self.root / "legacy.sqlite3"
        search = self.root / "search.sqlite3"
        with closing(sqlite3.connect(search)) as db:
            db.execute("CREATE TABLE rows(id INTEGER)")
        dispatch("create", dict(db=self.db))
        with self.assertRaisesRegex(ValueError, "旧拆分库"):
            dispatch("migrate", dict(db=self.db, path=str(search)))
        with closing(ImportStore(source)) as old:
            old.import_files([self.source])
        for _ in range(2):
            result = dispatch("migrate", dict(db=self.db, path=str(source)))
            self.assertEqual((result["rows"], result["batches"]), (3, 1))

    def test_config_and_scoped_export(self):
        self.populate()
        config = self.root / "客户名单.json"
        config.write_text('{"customers":[{"name":"星河"},"星 河","远航"]}', encoding="utf-8")
        lists = dispatch("config", dict(customerConfig=str(config), regionConfig=self.plan["regionConfig"]))
        self.assertEqual(lists["customers"], ["星河", "星 河", "远航"])
        self.assertIn("华东区", lists["regions"])
        selected = dict(self.plan, names=["星河"], start="2026-01-01", end="2026-01-02")
        preview = dispatch("preview", selected)
        self.assertEqual(preview["groups"], [dict(date="2026-01-01至2026-01-02", region="华东区",
                                                  customer="星河", rows=2)])
        result = dispatch("export", dict(selected, stamp=preview["stamp"]))
        self.assertEqual(result["files"], 1)
        self.assertEqual(result["rows"], 2)

    def test_complex_snapshot_original_totals(self):
        sources = sorted((BASE / "test_samples/复杂快照").glob("*.xlsx"))
        dispatch("create", dict(db=self.db))
        first = dispatch("import", dict(db=self.db, files=[str(sources[0])]))
        self.assertEqual(first["rows"], 5427)
        final = dispatch("import", dict(db=self.db, files=list(map(str, sources[1:]))))
        self.assertEqual((final["rows"], len(final["fields"])), (9038, 29))
        subset = dict(self.plan, selected=["金额", "金额（同名2）"], customer="客户名称", region="代表处")
        # The original fixture includes six rows without a valid business day.
        dated = dict(subset, start=final["dates"][0], end=final["dates"][-1])
        self.assertEqual(dispatch("preview", dated)["rows"], 9032)
        preview = dispatch("preview", subset)
        result = dispatch("export", dict(subset, stamp=preview["stamp"]))
        self.assertEqual((preview["rows"], result["rows"]), (9038, 9038))
        with open(result["manifest"], encoding="utf-8-sig", newline="") as report:
            entries = list(csv.reader(report))[1:]
        self.assertEqual(sum(int(count) for _, count in entries), 9038)
        totals = [Decimal(0), Decimal(0)]
        for name, _ in entries:
            headers, *values = read_excel(Path(subset["output"]) / name)
            self.assertEqual(headers, ("金额", "金额"))
            for row in values:
                for i, value in enumerate(row):
                    if isinstance(value, (int, float)):
                        totals[i] += Decimal(str(value))
        self.assertEqual(totals, [Decimal("29660861.60"), Decimal("31582065.25")])

    def test_ndjson_pipe(self):
        self.populate()
        request = {"op": "lookup", "args": dict(self.query, q="星河")}
        with subprocess.Popen([sys.executable, str(BASE / "worker.py")],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            child.stdin.write((json.dumps(request, ensure_ascii=False) + "\n").encode("utf-8"))
            child.stdin.flush()
            child.wait(timeout=30)
            frames = child.stdout.read().splitlines()
            self.assertEqual(len(frames), 1)
            self.assertEqual(json.loads(frames[0])["result"]["total"], 2)

    def test_packaged_smoke(self):
        self_test()


if __name__ == "__main__":
    unittest.main()
