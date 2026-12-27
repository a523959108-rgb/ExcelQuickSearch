"""Reproduce the review's split boundaries, including actual XLSX readback."""
import json
from contextlib import closing
from decimal import Decimal
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase
from unittest.mock import patch

from core import ImportStore, export_task, resolve_region
from test_integrity import read_excel, write_excel
from warehouse import Warehouse
from worker import dispatch


class DeliveryScopeTests(TestCase):
    def setUp(self):
        work = TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.db = str(self.root / "样例.duckdb")
        dispatch("create", {"db": self.db})
        self.plan = dict(db=self.db, selected=["编号"], customer="客户", names=[], region="",
                         regionConfig="", start="", end="", separate=True, output=str(self.root / "输出"))

    def load(self, name, rows):
        path = write_excel(self.root / name, rows)
        args = dict(db=self.db, files=[str(path)])
        pre = dispatch("import_preview", args)
        return dispatch("import_checked", dict(args, stamp=pre["stamp"]))

    def config(self, contents):
        path = self.root / "名单.json"
        path.write_text(contents, encoding="utf-8")
        return dispatch("config", dict(customerConfig=str(path), regionConfig=""))

    def deliver(self, **options):
        plan = dict(self.plan, **options)
        preview = dispatch("preview", plan)
        result = dispatch("export", dict(plan, stamp=preview["stamp"]))
        files = {p.stem: read_excel(p) for p in Path(result["output"]).rglob("*.xlsx")}
        self.assertEqual(preview["files"], len(files))
        self.assertEqual(preview["rows"], sum(len(rows)-1 for rows in files.values()))
        return preview, files

    def test_s01_exact_customer_identity_in_list_preview_and_workbooks(self):
        self.load("客户.xlsx", [["客户", "编号"], ["A B", "A06"], ["AB", "A07"],
                                ["ab", "A08"], [" AB ", "A09"], ["A  B", "A10"]])
        config = self.config('{"customers":["A B","AB",{"name":"A B"},"ab"," AB ","A  B"]}')
        self.assertEqual(config["customers"], ["A B", "AB", "ab", " AB ", "A  B"])
        for i, name in enumerate(config["customers"], 6):
            with self.subTest(name=name):
                preview, files = self.deliver(names=[name])
                self.assertEqual([g["customer"] for g in preview["groups"]], [name])
                self.assertEqual(list(files.values()), [[("编号",), (f"A{i:02d}",)]])
        _, both = self.deliver(names=["A B", "AB"])
        self.assertEqual({name: rows[1] for name, rows in both.items()}, {"A B": ("A06",), "AB": ("A07",)})

    def test_s02_zero_false_missing_and_literal_customer_group_owners(self):
        self.load("客户.xlsx", [["客户", "编号"], [0, "A01"], [None, "A02"], ["0", "A03"],
                                ["未识别客户", "A04"], [False, "A05"], ["  ", "A06"],
                                ["未识别客户（空值）", "A07"]])
        preview, files = self.deliver()
        self.assertEqual({g["customer"]: g["rows"] for g in preview["groups"]},
                         {"0": 2, None: 2, "未识别客户": 1, "False": 1, "未识别客户（空值）": 1})
        self.assertCountEqual([tuple(row[0] for row in rows[1:]) for rows in files.values()],
                              [("A01", "A03"), ("A02", "A06"), ("A04",), ("A05",), ("A07",)])
        _, single = self.deliver(names=["未识别客户"])
        self.assertEqual(single, {"未识别客户": [("编号",), ("A04",)]})
        self.assertEqual(self.deliver(names=["0"])[1]["0"][1:], [("A01",), ("A03",)])

    def test_s01_s02_legacy_export_also_uses_exact_customer_and_distinct_null(self):
        source = write_excel(self.root / "旧.xlsx", [["客户", "编号"], ["A B", "A06"], ["AB", "A07"],
                                                   [0, "A01"], [None, "A02"], ["未识别客户", "A04"]])
        with closing(ImportStore(self.root / "旧.sqlite3")) as old:
            task, _ = old.import_files([source])
            for name, expected in [("A B", "A06"), ("0", "A01"), ("未识别客户", "A04")]:
                folder = self.root / expected
                result = export_task(old, task, folder, ["编号"], "客户", None, None, customer_names=[name])
                self.assertEqual(result["rows"], 1)
                self.assertEqual(read_excel(next(folder.rglob("*.xlsx")))[1], (expected,))
            self.assertEqual(export_task(old, task, self.root / "全部", ["编号"], "客户", None, None)["files"], 5)

    def test_s03_only_explicit_arrays_accepted_for_customer_config(self):
        for bad in [{}, {"customer": ["甲"]}, {"customers": "甲乙"}, {"customers": None},
                    {"customers": [], "customer": ["甲"]}, {"customers": {}}, [None], ["  "], [0],
                    [False], [["甲"]], [{"name": 42}], [{"nome": "甲"}], ["甲", ""]]:
            with self.subTest(value=bad), self.assertRaisesRegex(ValueError, "客户名单"):
                self.config(json.dumps(bad))
        with self.assertRaisesRegex(ValueError, "重复"):
            self.config('{"customers":["甲"],"customers":[]}')
        self.assertEqual(self.config('{"customers":[]}')["customers"], [])
        self.assertEqual(self.config('[]')["customers"], [])
        names = self.config('["甲",{"name":"乙"}]')
        self.assertEqual(names["customers"], ["甲", "乙"])
        self.assertNotEqual(names["customerStamp"], self.config('["乙","甲"]')["customerStamp"])

    def test_s04_stable_key_survives_new_literal_header_and_label_reuse(self):
        first = self.load("第一批.xlsx", [["年", "月", "日", "客户名称", "代表处", "金额", "金额"],
                                       [2026, 1, 1, "甲", "京区", 100, 111]])
        key = first["fieldKeys"][first["fields"].index("金额（同名2）")]
        latest = self.load("第二批.xlsx", [["年", "月", "日", "客户名称", "代表处", "金额", "金额（同名2）"],
                                       [2026, 1, 2, "乙", "申区", 200, 222]])
        self.assertEqual(latest["fields"][latest["fieldKeys"].index(key)], "金额（同名2）*")
        plan = dict(self.plan, fieldKeys=True, selected=[key], customer="客户名称")
        preview, files = self.deliver(**plan)
        self.assertEqual((preview["rows"], preview["files"]), (2, 2))
        self.assertEqual(preview["conflicts"], [dict(source="金额", label="金额（同名2）*", alias="金额（同名2）")])
        # Even a newly opened workspace must flag the ambiguous literal name.
        literal = dispatch("preview", dict(plan, selected=["金额（同名2）"]))
        self.assertEqual(literal["conflicts"], preview["conflicts"])
        self.assertEqual(files["甲"], [("金额",), (111,)])
        self.assertEqual(files["乙"][0], ("金额",))
        self.assertFalse(any(v is not None for v in files["乙"][1]))
        with self.assertRaisesRegex(ValueError, "字段"):
            dispatch("preview", dict(plan, selected=["金额（同名2）*"]))
        with self.assertRaisesRegex(ValueError, "重新预览"):
            dispatch("export", dict(plan, selected=["金额"], stamp=preview["stamp"]))
        # A literal header beginning with @ can have the same spelling as
        # another field's key. The selection mode must be bound to the stamp.
        regular = dict(plan, selected=["金额"])
        stamp = dispatch("preview", regular)["stamp"]
        with self.assertRaisesRegex(ValueError, "重新预览"):
            dispatch("export", dict(regular, fieldKeys=False, stamp=stamp))
        self.load("第三批.xlsx", [["年", "月", "日", "客户名称", "金额（同名2）*"],
                               [2026, 1, 3, "丙", 333]])
        for alias in ["金额（同名2）", "金额（同名2）*"]:
            preview = dispatch("preview", dict(plan, selected=[alias]))
            self.assertEqual(preview["conflicts"], [dict(source="金额", label="金额（同名2）**", alias=alias)])
        preview, files = self.deliver(**plan)
        self.assertEqual(preview["conflicts"][0]["label"], "金额（同名2）**")
        self.assertEqual(files["甲"][1], (111,))
        self.assertFalse(any(v is not None for v in files["丙"][1]))

    def test_s05_no_region_plan_keeps_neutral_directory_across_batches(self):
        config = self.root / "分区.json"
        rules = [dict(name="北区", matchValues=["京区"]), dict(name="东区", matchValues=["申区"])]
        config.write_text(json.dumps({"regions": rules}), encoding="utf-8")
        for day, name, office in [(1, "甲", "京区"), (2, "乙", "申区")]:
            self.load(f"{day}.xlsx", [["年", "月", "日", "客户", "代表处", "编号"],
                                      [2026, 1, day, name, office, day]])
            preview, _ = self.deliver(region="", regionConfig=str(config), fieldKeys=True)
            self.assertEqual({g["region"] for g in preview["groups"]}, {"未分区"})
        self.assertEqual({p.parent.name for p in (self.root / "输出").rglob("*.xlsx")}, {"未分区"})

    def test_s06_conflict_rejected_in_both_orders_before_preview_or_delivery(self):
        self.load("边界.xlsx", [["客户", "编号", "区域"], ["A B", "A06", "华东"]])
        path = self.root / "分区.json"
        plan = dict(self.plan, region="区域", regionConfig=str(path))
        rules = [dict(name="第一组", matchValues=["华 东"]), dict(name="第二组", matchValues=["华东"])]
        for order in [rules, rules[::-1]]:
            path.write_text(json.dumps({"regions": order}), encoding="utf-8")
            for op, args in [("config", dict(customerConfig="", regionConfig=str(path))),
                             ("preview", plan), ("export", dict(plan, stamp="invalid"))]:
                with self.subTest(op=op, first=order[0]["name"]), self.assertRaises(ValueError) as error:
                    dispatch(op, args)
                self.assertIn("第一组", str(error.exception))
                self.assertIn("第二组", str(error.exception))
                self.assertIn("华东", str(error.exception).replace(" ", ""))
            with self.assertRaisesRegex(ValueError, "分区规则冲突"):
                resolve_region("华东", order)
            self.assertFalse(Path(plan["output"]).exists())
        path.write_text(json.dumps({"regions": [rules[0], rules[0]]}), encoding="utf-8")
        self.assertEqual(self.deliver(**plan)[0]["groups"][0]["region"], "第一组")

    def test_s07_single_task_precision_is_retained(self):
        for index, value in enumerate([1.12, 1.123456789012, 1.1234567890123, 3.333333333333333]):
            with self.subTest(value=value):
                source = write_excel(self.root / f"{index}.xlsx", [
                    ["年", "月", "日", "客户名称", "金额"], [2026, 1, 1, "甲", value]])
                legacy = self.root / f"{index}.sqlite3"
                with closing(ImportStore(legacy)) as old:
                    old.import_files([source])
                before = legacy.read_bytes()
                db = str(self.root / f"{index}.duckdb")
                dispatch("create", dict(db=db))
                info = dispatch("migrate", dict(db=db, path=str(legacy)))
                self.assertEqual((info["rows"], info["batches"]), (1, 1))
                with closing(Warehouse(db, read_only=True)) as store:
                    amount, tag = store.db.execute("SELECT f4, union_tag(f4) FROM details").fetchone()
                    self.assertEqual(Decimal(str(amount)), Decimal(str(value)))
                    self.assertEqual(tag, "m" if index < 2 else "n")
                self.assertEqual(before, legacy.read_bytes())

    def test_s07_second_task_sub_cent_drift_identifies_column_rolls_back_and_retries(self):
        legacy = self.root / "旧库.sqlite3"
        with closing(ImportStore(legacy)) as old:
            for day in [1, 2]:
                source = write_excel(self.root / f"{day}.xlsx", [
                    ["年", "月", "日", "客户", "金额", "金额"],
                    [2026, 1, day, "甲", -1.1234567890123, 1.1234567890123],
                    [2026, 1, day, "乙", 1.12, 3.333333333333333]])
                second, _ = old.import_files([source])
        before = legacy.read_bytes()
        original = Warehouse.load_file

        def change_second(store, batch, file, catalog):
            fid, columns = original(store, batch, file, catalog)
            if fid == 2:
                # Change only digit 13. A comparison rounded to scale 12
                # would hide this mismatch instead of rejecting the import.
                store.db.execute("UPDATE details SET f5=union_value(n:=1.1234567890124::DOUBLE) "
                                 "WHERE source_id=2 AND source_row=2")
            return fid, columns

        args = dict(db=self.db, path=str(legacy))
        with patch.object(Warehouse, "load_file", change_second), self.assertRaises(ValueError) as error:
            dispatch("migrate", args)
        for term in ("旧库对账失败", second, "2026-01", "金额（同名2）"):
            self.assertIn(term, str(error.exception))
        with closing(Warehouse(self.db, read_only=True)) as store:
            for table in ["batches", "details", "columns_catalog", "migrated_tasks"]:
                self.assertEqual(store.db.execute(f"SELECT count(*) FROM {table}").fetchone()[0], 0)
        for _ in range(2):
            info = dispatch("migrate", args)
            self.assertEqual((info["rows"], info["batches"]), (4, 2))
        self.assertEqual(before, legacy.read_bytes())
