"""Wide exports should preserve each cell type, grouping, and published batch boundaries."""
from contextlib import closing
from decimal import Decimal
from itertools import count
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
import unittest
from unittest.mock import patch

import duckdb
from openpyxl import Workbook, load_workbook

from core import ExportCancelled
from test_integrity import write_excel
from warehouse import CELL, WIDE_EXPORT_COLUMNS, pack_sql, row_progress, unpack_cell
from worker import dispatch


class WideDeliveryTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.db = str(self.root / "测试.duckdb")
        dispatch("create", dict(db=self.db))

    def test_all_native_members_roundtrip_including_null_empty_and_extreme_values(self):
        cases = [
            ("b", True), ("b", False), ("i", -(2**63)), ("i", 2**63-1),
            ("m", Decimal("99999999999999999999999999.999999999999")),
            ("m", Decimal("-0.000000000001")), ("n", -0.0), ("n", 1.7e+308),
            ("n", 5e-324), ("n", 1.2345678901234567),
            ("s", "001"), ("s", ""), ("s", "  "), ("s", "NULL"),
            *((tag, None) for tag in "simnb"),
            ("s", "btrue\nm1000 🧾"), ("s", "i-123"), ("s", "=1+1"),
        ]
        with closing(duckdb.connect()) as sql:
            for tag, item in cases:
                with self.subTest(tag=tag, value=item):
                    # Construct an exact member type without Python decimal type inference.
                    cast = dict(i="BIGINT", m="DECIMAL(38,12)", s="VARCHAR", n="DOUBLE", b="BOOLEAN")[tag]
                    raw, packed = sql.execute(f"""
                        SELECT c, {pack_sql("c")}
                        FROM (SELECT union_value({tag}:=?::{cast})::{CELL} AS c)
                    """, [str(item) if tag == "m" and item is not None else item]).fetchone()
                    value = unpack_cell(packed)
                    self.assertIs(type(value), type(raw))
                    self.assertEqual(value, raw)
                    if isinstance(item, float):
                        self.assertEqual(item.hex(), value.hex())
            self.assertIsNone(unpack_cell(None))
            with self.assertRaises(ValueError):
                unpack_cell("bunknown")

    def test_wide_reordered_matches_standard_export_and_preserves_literal_formula(self):
        book = Workbook()
        sheet = book.active
        fixed = ["客户", "客户编码", "合同金额", "成交", "系数", "说明", "空白", "混合"]
        other = [f"备注{k}" for k in range(WIDE_EXPORT_COLUMNS - len(fixed))]
        sheet.append(fixed + other)
        for i, mixed in enumerate(("001", False, 23, -1.25, None, "i32")):
            sheet.append(["甲" if i%2 else "乙", "001234567891234567", -12.25, bool(i%2), 0.125,
                          "=1+1", None, mixed] + [f"第{i}行\n{key}" for key in other])
            sheet.cell(i+2, 6).data_type = "s"
        sheet.append(["不交付"] + ["无"] * (len(other)+len(fixed)-1))
        path = self.root / "宽表.xlsx"
        book.save(path)
        book.close()
        dispatch("import", dict(db=self.db, files=[str(path)]))
        before = Path(self.db).read_bytes()
        common = list(reversed(fixed))
        results = []
        for selected in (common, common + list(reversed(other))):
            args = dict(db=self.db, selected=selected, customer="客户", region="", regionConfig="",
                        names=["乙", "甲"], start="", end="", output=str(self.root / "结果"), separate=True)
            preview = dispatch("preview", args)
            logs = []
            result = dispatch("export", dict(args, stamp=preview["stamp"]), progress=logs.append)
            self.assertEqual((result["rows"], result["files"]), (6, 2))
            self.assertEqual(any("低内存排序" in line for line in logs), len(selected) == WIDE_EXPORT_COLUMNS)
            tables = {}
            for file in Path(result["output"]).rglob("*.xlsx"):
                with closing(load_workbook(file, read_only=True)) as out:
                    rows = []
                    for cells in out.active.rows:
                        if rows:
                            self.assertEqual(cells[common.index("说明")].data_type, "s")
                        rows.append(tuple(c.value for c in cells))
                self.assertEqual(rows[0], tuple(selected))
                owner = rows[1][common.index("客户")]
                self.assertIn(owner, ["甲", "乙"])
                tables[owner] = []
                for i, row in enumerate(rows[1:]):
                    data = dict(zip(selected, row))
                    self.assertEqual(data["客户"], owner)
                    self.assertEqual(data["客户编码"], "001234567891234567")
                    self.assertIs(type(data["成交"]), bool)
                    self.assertEqual(data["说明"], "=1+1")
                    self.assertIsNone(data["空白"])
                    self.assertEqual(data["合同金额"], -12.25)
                    for key in selected[len(common):]:
                        self.assertEqual(data[key], f"第{i*2+int(owner=='甲')}行\n{key}")
                    tables[owner].append([(type(v), v) for v in row[:len(common)]])
            self.assertEqual(sorted(tables), ["乙", "甲"])
            results.append(tables)
        self.assertEqual(*results)
        self.assertEqual(Path(self.db).read_bytes(), before)

    def test_throttled_counts_and_cancel_during_write_leave_no_partial_delivery(self):
        logs = []
        with patch("warehouse.monotonic", side_effect=[1, 1.01, 1.15, 2, 2.98, 3.2]):
            tick = row_progress(logs.append, "已解析")
            for i in range(1, 321):
                tick(i)
        self.assertEqual(logs, ["已解析 192 行", "已解析 320 行"])
        path = write_excel(self.root / "测试.xlsx", [["客户", "订单"]] + [["甲", i] for i in range(130)])
        args = dict(db=self.db, files=[str(path)])
        with patch("warehouse.monotonic", side_effect=count()):
            preview = dispatch("import_preview", args, progress=logs.append)
            dispatch("import_checked", dict(args, stamp=preview["stamp"]), progress=logs.append)
        self.assertIn("文件 1/1 已预检 64 行", logs)
        self.assertIn("文件 1/1 已解析 128 行", logs)
        before = Path(self.db).read_bytes()
        event = Event()
        out = self.root / "交付"
        out.mkdir()
        options = dict(db=self.db, selected=["订单"], customer="客户", region="", regionConfig="",
                       start="", end="", names=[], output=str(out), separate=True)
        stamp = dispatch("preview", options)["stamp"]

        def stop(message):
            if "已写入待交付工作簿 64 行" in message:
                event.set()

        with patch("warehouse.monotonic", side_effect=count()), self.assertRaises(ExportCancelled):
            dispatch("export", dict(options, stamp=stamp), progress=stop, event=event)
        self.assertFalse(list(out.iterdir()))
        self.assertEqual(Path(self.db).read_bytes(), before)
