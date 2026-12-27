"""Independent delivery directories must be published only as a complete batch."""
import csv
import json
import subprocess
import sys
import unittest
from contextlib import closing
from datetime import date
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Event
from unittest.mock import patch

from core import ExportCancelled
from test_integrity import read_excel, write_excel
from warehouse import Warehouse
from worker import dispatch, revision


class BatchDeliveryTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.output = self.root / "交付 根目录"
        self.output.mkdir()
        self.db = str(self.root / "正式库.duckdb")
        source = write_excel(self.root / "同日.xlsx", [
            ["年", "月", "日", "客户", "编号"],
            [2026, 1, 2, "甲", "001"], [2026, 1, 2, "乙", "002"], [2026, 1, 2, "甲", "003"],
        ])
        dispatch("create", dict(db=self.db))
        dispatch("import", dict(db=self.db, files=[str(source)]))
        self.plan = dict(db=self.db, selected=["客户", "编号"], customer="客户", region="",
                         regionConfig="", start="", end="", names=[], output=str(self.output), separate=True)

    def snapshot(self):
        return {p.relative_to(self.output): p.read_bytes() if p.is_file() else None
                for p in self.output.rglob("*")}

    def deliver(self, args, **options):
        preview = dispatch("preview", args)
        return dispatch("export", dict(args, stamp=preview["stamp"]), **options)

    def test_disjoint_customer_groups_abort_instead_of_overwriting_delivery(self):
        self.deliver(self.plan)
        before = self.snapshot()
        unordered = [("2026-01-02", "未分区", c, c, n)
                     for c, n in (("甲", "001"), ("乙", "002"), ("甲", "003"))]
        with patch("warehouse.ordered_rows", return_value=iter(unordered)):
            with self.assertRaisesRegex(ValueError, "分组顺序异常"):
                self.deliver(self.plan)
        self.assertEqual(self.snapshot(), before)

    def test_repeated_deliveries_keep_previous_manifests_and_exact_workbooks(self):
        before = Path(self.db).read_bytes()
        with patch("core.MAX_DATA_ROWS", 1):
            first = self.deliver(self.plan)
        old = self.snapshot()
        second = self.deliver(dict(self.plan, selected=["编号"], names=["甲"]))
        first_root, second_root = Path(first["output"]), Path(second["output"])
        self.assertNotEqual(first_root, second_root)
        self.assertEqual(set(self.output.iterdir()), {first_root, second_root})
        new = self.snapshot()
        self.assertEqual({k: new[k] for k in old}, old)
        self.assertEqual((first["files"], second["files"]), (3, 1))
        for result in (first, second):
            folder, manifest = Path(result["output"]), Path(result["manifest"])
            self.assertEqual(folder.parent, self.output)
            self.assertTrue(folder.name.startswith("交付-"))
            self.assertEqual(manifest.parent, folder)
            with manifest.open(encoding="utf-8-sig", newline="") as report:
                entries = list(csv.reader(report))[1:]
            self.assertEqual(sum(int(n) for _, n in entries), result["rows"])
            self.assertEqual({folder / path for path, _ in entries}, set(folder.rglob("*.xlsx")))
        self.assertEqual(read_excel(next(second_root.rglob("*.xlsx"))), [("编号",), ("001",), ("003",)])
        self.assertEqual(Path(self.db).read_bytes(), before)

    def test_cancel_and_publication_failure_clean_only_this_job(self):
        first = self.deliver(self.plan)
        # Neither an earlier delivery, an unrelated document nor another job's scratch
        # may be matched by cleanup, even if their names look like this job's paths.
        (self.output / ".未完成-请勿交付-其他任务").mkdir()
        (self.output / ".未完成-请勿交付-其他任务" / "用户资料.txt").write_bytes(b"keep")
        (self.output / "保留.xlsx").write_bytes(b"keep")
        old = self.snapshot()
        event = Event()

        def stop(message):
            self.assertIn("待交付", message)
            self.assertEqual(list(self.output.glob("交付-*")), [Path(first["output"])])
            event.set()

        with self.assertRaises(ExportCancelled):
            self.deliver(self.plan, progress=stop, event=event)
        self.assertEqual(self.snapshot(), old)
        with patch.object(Path, "rename", side_effect=PermissionError("目录占用")):
            with self.assertRaises(PermissionError):
                self.deliver(self.plan)
        self.assertEqual(self.snapshot(), old)

    def test_region_names_cannot_share_a_windows_directory(self):
        config = self.root / "分区.json"
        plan = dict(self.plan, region="编号", regionConfig=str(config))
        for a, b in (("北区/一部", "北区_一部"), ("North", "NORTH"), ("东区.", "东区 "),
                     ("CON", "_CON"), ("x" * 120 + "1", "x" * 120 + "2"), ("其他", "未分区.")):
            rules = [dict(name=a, matchValues=["001"]), dict(name=b, matchValues=["002"])]
            config.write_text(json.dumps({"regions": rules}), encoding="utf-8")
            with self.subTest(name=a), self.assertRaisesRegex(ValueError, "分区规则.*同名目录"):
                dispatch("preview", plan)
            # Even a client that skips the normal preview must not publish.
            with closing(Warehouse(self.db, read_only=True)) as store:
                stamp = revision(store, plan, rules, date.today().isoformat())
            with self.assertRaisesRegex(ValueError, "分区规则.*同名目录"):
                dispatch("export", dict(plan, stamp=stamp))
            self.assertEqual(self.snapshot(), {})
        self.assertEqual(dispatch("preview", dict(plan, region=""))["files"], 2)
        for rule in rules:
            rule["name"] = "同一分区"
        config.write_text(json.dumps({"regions": rules}), encoding="utf-8")
        self.assertEqual(self.deliver(plan)["files"], 3)

    def test_missing_modified_and_extra_workbooks_never_publish(self):
        self.deliver(self.plan)
        old = self.snapshot()
        export = Warehouse.export
        for action in ("remove", "truncate", "extra", "manifest"):
            def damage(store, staging, *args, **kwargs):
                result = export(store, staging, *args, **kwargs)
                path = next(staging.rglob("*.xlsx"))
                if action == "remove":
                    path.unlink()
                elif action == "truncate":
                    path.write_bytes(b"truncated")
                elif action == "extra":
                    (staging / "其他.xlsx").write_bytes(b"unexpected")
                else:
                    with result["manifest"].open("ab") as f:
                        f.write(b"unexpected,1\r\n")
                return result

            with self.subTest(action=action), patch.object(Warehouse, "export", damage):
                with self.assertRaisesRegex(ValueError, "本批未发布"):
                    self.deliver(self.plan)
            self.assertEqual(self.snapshot(), old)

    def test_mode_is_bound_to_preview_and_legacy_contract_stays_flat(self):
        legacy = self.plan.copy()
        del legacy["separate"]
        for source, target in ((legacy, self.plan), (self.plan, legacy)):
            preview = dispatch("preview", source)
            with self.assertRaisesRegex(ValueError, "重新预览"):
                dispatch("export", dict(target, stamp=preview["stamp"]))
        for bad in (dict(self.plan, separate="false"), dict(self.plan, delivery="其他目录")):
            with self.assertRaises(ValueError):
                dispatch("preview", bad)
        self.assertEqual(self.snapshot(), {})
        for args in (legacy, dict(self.plan, separate=False)):
            result = self.deliver(args)
            self.assertEqual(set(result), {"rows", "files", "manifest"})
            self.assertEqual(Path(result["manifest"]).parent, self.output)
            self.assertTrue((self.output / "2026-01-02" / "未分区" / "甲.xlsx").is_file())
        self.assertFalse(list(self.output.glob("交付-*")))

    def test_flat_export_preserves_reimported_workbooks_and_hard_links(self):
        plan = dict(self.plan, separate=False, selected=["年", "月", "日", "客户", "编号"])
        self.deliver(plan)
        folder = self.output / "2026-01-02" / "未分区"
        first, second = folder / "甲.xlsx", folder / "乙.xlsx"
        alias = self.root / "乙原件.xlsx"
        alias.hardlink_to(second)
        originals = {path: path.read_bytes() for path in (first, second, alias)}
        args = dict(db=self.db, files=[str(first), str(alias)])
        preview = dispatch("import_preview", args)
        dispatch("import_checked", dict(args, stamp=preview["stamp"]))

        # A later snapshot replaces these rows but not the input workbooks.
        dispatch("import", dict(db=self.db, files=[str(self.root / "同日.xlsx")]))
        previous = None
        for column in ("客户", "编号"):
            result = self.deliver(dict(plan, selected=[column]))
            with Path(result["manifest"]).open(encoding="utf-8-sig", newline="") as report:
                entries = list(csv.reader(report))[1:]
            outputs = {self.output / name for name, _ in entries}
            self.assertEqual(len(outputs), 2)
            self.assertEqual(sum(int(n) for _, n in entries), 3)
            self.assertTrue(outputs.isdisjoint(originals))
            self.assertTrue(all("~" in p.name and read_excel(p)[0] == (column,) for p in outputs))
            if previous is not None:
                self.assertEqual(outputs, previous)
            previous = outputs
            self.assertTrue(alias.samefile(second))
            self.assertEqual({p: p.read_bytes() for p in originals}, originals)

        # Missing originals must not silently reappear as narrower reports.
        first.unlink()
        self.deliver(dict(plan, selected=["客户"]))
        self.assertFalse(first.exists())
        self.assertEqual(set(folder.glob("*.xlsx")), previous | {second})

    def test_flat_export_through_directory_alias_preserves_import(self):
        alias = self.root / "输出别名"
        try:
            alias.symlink_to(self.output, target_is_directory=True)
        except OSError as exc:
            self.skipTest(f"Directory symlinks unavailable: {exc}")
        plan = dict(self.plan, separate=False, names=["甲"], selected=["年", "月", "日", "客户", "编号"])
        self.deliver(plan)
        source, = self.output.rglob("*.xlsx")
        before = source.read_bytes()
        dispatch("import", dict(db=self.db, files=[str(source)]))
        self.deliver(dict(plan, output=str(alias), selected=["编号"]))
        self.assertEqual(source.read_bytes(), before)
        other, = set(self.output.rglob("*.xlsx")) - {source}
        self.assertEqual(read_excel(other), [("编号",), ("001",), ("003",)])

    def test_pipe_cancellation_does_not_publish_a_partial_batch(self):
        source = write_excel(self.root / "多客户.xlsx", [
            ["年", "月", "日", "客户", "编号"],
            *[[2026, 1, 2, f"客户{i}", str(i)] for i in range(120)],
        ])
        dispatch("import", dict(db=self.db, files=[str(source)]))
        preview = dispatch("preview", self.plan)
        request = dict(op="export", args=dict(self.plan, stamp=preview["stamp"]))
        (self.output / "其他文件.txt").write_bytes(b"keep")
        before = self.snapshot()
        with subprocess.Popen([sys.executable, str(Path(__file__).with_name("worker.py"))],
                              stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
            child.stdin.write((json.dumps(request) + "\n").encode())
            child.stdin.flush()
            first = json.loads(child.stdout.readline())
            self.assertIn("待交付", first.get("progress", ""))
            output, _ = child.communicate(b"cancel\n", timeout=30)
        last = json.loads(output.splitlines()[-1])
        self.assertIn("本批未发布", last["error"])
        self.assertEqual(child.returncode, 0)
        self.assertEqual(self.snapshot(), before)


if __name__ == "__main__":
    unittest.main()
