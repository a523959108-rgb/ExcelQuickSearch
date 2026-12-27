"""Fast forcing cases for the large-history paths used by verify_scale.py."""
from contextlib import closing, redirect_stdout
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import duckdb

from ordered import _bounds, ordered_rows, row_budget
from scale_fixture import create_history
from verify_scale import run
from worker import dispatch


class ScaleTest(unittest.TestCase):
    def test_source_bytes_split_only_long_bands_with_gaps_and_multiple_sources(self):
        with closing(duckdb.connect()) as db, patch("ordered.MAX_TEXT_BYTES", 12), patch("ordered.MAX_ROWS", 10):
            db.execute("CREATE TABLE t(source_id INTEGER,source_row INTEGER,s VARCHAR)")
            # A small first band, a long middle band with holes and a single
            # oversized row, then two short bands in different sources.
            rows = [(1, 2, "先"), (1, 10, "前"), (1, 12, "文字"), (1, 15, "月底"),
                    (1, 16, "一条非常长的备注"), (1, 19, "尾"),
                    (1, 24, None), (2, 2, "后"), (3, 2, "另一批次")]
            db.executemany("INSERT INTO t VALUES (?,?,?)", rows[::-1])
            query = "SELECT * FROM t WHERE source_id<=?"
            sizes = "SELECT source_id,source_row,coalesce(strlen(s),0) raw_bytes FROM t WHERE source_id<=?"
            bands = list(_bounds(db, query, [2], 10, False, lambda: None, sizes=sizes))
            self.assertEqual(bands, [
                ((1, 2), (1, 2), 1), ((1, 10), (1, 12), 2), ((1, 15), (1, 15), 1),
                ((1, 16), (1, 16), 1), ((1, 19), (1, 19), 1), ((1, 24), (2, 2), 2)])
            # This fits into a single window by count. It still needs the
            # text guard, even when there are no previous batches.
            streamed = ordered_rows(db, query, [2], 1, 8, lambda: None, sizes=sizes)
            self.assertEqual(list(streamed), [(s,) for _, _, s in rows[:8]])
            self.assertEqual(db.execute("SELECT count(*) FROM duckdb_tables() "
                                        "WHERE table_name='eqs_ordered_bands'").fetchone()[0], 0)

    def test_deep_lookup_skips_bands_and_projects_only_the_page(self):
        with TemporaryDirectory() as tmp, patch("ordered.MAX_ROWS", 128):
            source = Path(tmp) / "history.duckdb"
            create_history(source, 6000)
            for field, q, expected in (
                ("", "", list(range(6000))),
                ("客户名称", "客户00", list(range(0, 6000, 5))),
                ("", "op-00005", list(range(5000, 6000))),
            ):
                for offset in [0, 92, 120, 758, len(expected)-4, len(expected)]:
                    page = dispatch("lookup", dict(db=str(source), field=field, q=q, limit=53, offset=offset))
                    self.assertEqual(page["total"], len(expected))
                    self.assertEqual([r[4] for r in page["rows"]],
                                     [f"OP-{i:08}" for i in expected[offset:offset+53]])

    def test_parallel_default_cannot_reorder_single_window(self):
        # A real split worker starts with these settings. Without the serial
        # relation, 2048-row chunks intermittently arrive out of order.
        query = """SELECT 'D' AS folder,'A' AS area, i%17 AS customer_name,i,
                          i//1000 AS source_id, i%1000+2 AS source_row FROM range(10000) t(i)"""
        expected = sorted(("D", "A", i%17, i) for i in range(10000))
        with closing(duckdb.connect()) as db:
            db.execute("SET preserve_insertion_order=false")
            for _ in range(4):
                db.execute("SET threads=4")
                actual = list(ordered_rows(db, query, [], 4, 10000, lambda: None, grouped=True))
                self.assertEqual(actual, expected)

    def test_entire_flow_with_tiny_sort_budget(self):
        with TemporaryDirectory() as tmp, patch("ordered.MAX_ROWS", 1024), redirect_stdout(StringIO()):
            report = run(Path(tmp), 6000, full=True)
        self.assertEqual(report["reopened"]["rows"], 6000)
        self.assertEqual(report["queryStream"]["rows"], 6000)
        self.assertEqual(report["daily"]["remaining"], 5704)
        self.assertEqual(row_budget(8), 131_072)
        self.assertEqual(row_budget(320), 3276)
        self.assertEqual(row_budget(16384), 64)

    def test_sparse_bands_cross_pages_with_null_customers_and_filters(self):
        # Several thousand source ranges, with gaps left by replacing dates.
        # Include empty and NULL customers adjacent to genuine names.
        query = """SELECT 'D'||(i%3) AS folder,'A'||(i%4) AS area,
                          CASE WHEN i%17=0 THEN NULL WHEN i%13=0 THEN ''
                          WHEN i%7=0 THEN 'a' ELSE 'A' END AS customer_name,
                          i AS cell, i//5 AS source_id, i%5*1048+2 AS source_row
                   FROM range(7007) t(i) WHERE i%11<>? AND i%13<>?"""
        with closing(duckdb.connect()) as db, patch("ordered.MAX_ROWS", 1024):
            db.execute("SET threads=3")
            db.execute("SET preserve_insertion_order=false")
            for grouped in (True, False):
                order = ("folder,area,customer_name NULLS LAST," if grouped else "") + "source_id,source_row"
                args = [1, 4]
                expected = db.execute(f"SELECT * EXCLUDE(source_id,source_row) FROM ({query}) ORDER BY {order}",
                                      args).fetchall()
                self.assertGreater(len(expected), 4096)
                actual = list(ordered_rows(db, query, args, 4, 7007, lambda: None, grouped=grouped))
                self.assertEqual(actual, expected)
                self.assertEqual(db.execute("SHOW TABLES").fetchall(), [])

    def test_cancel_between_windows_and_abandon_consumer(self):
        query = "SELECT 0 source_id,i source_row,i FROM range(3000) t(i)"
        with closing(duckdb.connect()) as db, patch("ordered.MAX_ROWS", 1024):
            db.execute("CREATE TABLE eqs_ordered_bands AS SELECT 42 AS sentinel")
            seen = 0

            def stop():
                if seen >= 1024:
                    raise InterruptedError("stop")

            with self.assertRaises(InterruptedError):
                for _ in ordered_rows(db, query, [], 1, 3000, stop):
                    seen += 1
            self.assertEqual(seen, 1024)
            self.assertEqual(db.execute("SELECT * FROM eqs_ordered_bands").fetchall(), [(42,)])
            with closing(ordered_rows(db, query, [], 1, 3000, lambda: None)) as stream:
                self.assertEqual(next(stream), (0,))
            self.assertEqual(db.execute("SELECT * FROM eqs_ordered_bands").fetchall(), [(42,)])

    def test_duplicate_coordinates_cannot_silently_overflow_window(self):
        query = "SELECT 1 source_id,2 source_row,i FROM range(2048) t(i)"
        with closing(duckdb.connect()) as db, patch("ordered.MAX_ROWS", 1024):
            with self.assertRaisesRegex(ValueError, "行号重复"):
                list(ordered_rows(db, query, [], 1, 2048, lambda: None))
            self.assertEqual(db.execute("SHOW TABLES").fetchall(), [])
